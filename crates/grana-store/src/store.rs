use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs::File;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use rayon::prelude::*;

use crate::digest::Digest;
use crate::error::Error;
use crate::page::{Decode, Payload, StoreId};
use crate::scratch::Scratch;

pub const SPILL_BUDGET: u64 = 768 << 20;

const RECLAIM_FACTOR: u64 = 4;

const LRU_SLACK: usize = 1024;

const READ_ATTEMPTS: usize = 8;

const COPY_CHUNK: usize = 8 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreStats {
    resident: u64,
    spilled: u64,
    entries: usize,
}

impl StoreStats {
    pub fn resident(self) -> u64 {
        self.resident
    }

    pub fn spilled(self) -> u64 {
        self.spilled
    }

    pub fn entries(self) -> usize {
        self.entries
    }
}

pub struct SpillStore {
    budget: u64,
    inner: Mutex<Inner>,
    changed: Condvar,
}

struct Inner {
    scratch: Option<Scratch>,
    length: u64,
    resident: u64,
    spilled: u64,
    copies: u64,
    stamp: u64,
    next: u32,
    entries: HashMap<u32, Slot>,
    lru: BinaryHeap<Reverse<(u64, u32)>>,
    spilling: HashMap<u32, u64>,
    pending: usize,
    reclaiming: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Encoded {
    offset: u64,
    length: u64,
}

enum Slot {
    Resident {
        payload: Arc<dyn Payload>,
        bytes: u64,
        encoded: Option<Encoded>,
        digest: Option<Digest>,
        stamp: u64,
    },
    Spilled {
        encoded: Encoded,
        digest: Digest,
        stamp: u64,
    },
}

impl Slot {
    fn bytes(&self) -> u64 {
        match self {
            Self::Resident { bytes, .. } => *bytes,
            Self::Spilled { encoded, .. } => encoded.length,
        }
    }

    fn encoded(&self) -> Option<Encoded> {
        match self {
            Self::Resident { encoded, .. } => *encoded,
            Self::Spilled { encoded, .. } => Some(*encoded),
        }
    }

    fn digest(&self) -> Option<Digest> {
        match self {
            Self::Resident { digest, .. } => *digest,
            Self::Spilled { digest, .. } => Some(*digest),
        }
    }

    fn stamp(&self) -> u64 {
        match self {
            Self::Resident { stamp, .. } | Self::Spilled { stamp, .. } => *stamp,
        }
    }

    fn touch(&mut self, stamp: u64) {
        match self {
            Self::Resident { stamp: used, .. } | Self::Spilled { stamp: used, .. } => {
                *used = stamp;
            }
        }
    }

    fn shift(&mut self, was: u64, now: u64) {
        match self {
            Self::Resident {
                encoded: Some(encoded),
                ..
            } => {
                if encoded.offset == was {
                    encoded.offset = now;
                }
            }
            Self::Spilled { encoded, .. } => {
                if encoded.offset == was {
                    encoded.offset = now;
                }
            }
            Self::Resident { encoded: None, .. } => {}
        }
    }
}

impl Inner {
    fn empty() -> Self {
        Self {
            scratch: None,
            length: 0,
            resident: 0,
            spilled: 0,
            copies: 0,
            stamp: 0,
            next: 0,
            entries: HashMap::new(),
            lru: BinaryHeap::new(),
            spilling: HashMap::new(),
            pending: 0,
            reclaiming: false,
        }
    }

    fn record(&mut self, id: u32) {
        let slot = self.entries.get(&id).expect("a recorded slot stays held");
        self.lru.push(Reverse((slot.stamp(), id)));
    }

    fn victim(&mut self) -> Option<u32> {
        while let Some(Reverse((stamp, id))) = self.lru.pop() {
            if let Some(Slot::Resident { stamp: held, .. }) = self.entries.get(&id)
                && *held == stamp
            {
                return Some(id);
            }
        }
        None
    }

    fn compact(&mut self) {
        if self.lru.len() <= 8 * self.entries.len() + LRU_SLACK {
            return;
        }
        self.lru = self
            .entries
            .iter()
            .filter(|(_, slot)| matches!(slot, Slot::Resident { .. }))
            .map(|(id, slot)| Reverse((slot.stamp(), *id)))
            .collect();
    }

    fn format(&self) -> Error {
        Error::Format { path: self.path() }
    }

    fn path(&self) -> PathBuf {
        self.scratch
            .as_ref()
            .map_or_else(PathBuf::new, |scratch| scratch.path().to_path_buf())
    }

    fn scratch(&mut self) -> Result<&mut Scratch, Error> {
        if self.scratch.is_none() {
            self.scratch = Some(Scratch::acquire(0)?);
        }
        Ok(self.scratch.as_mut().expect("an inner holds its scratch"))
    }

    fn handle(&self) -> Arc<File> {
        self.scratch
            .as_ref()
            .expect("an encoded entry implies a scratch")
            .handle()
    }

    fn bytes(&self, encoded: Encoded) -> Result<&[u8], Error> {
        let start = usize::try_from(encoded.offset).map_err(|_| self.format())?;
        let end = usize::try_from(encoded.offset + encoded.length).map_err(|_| self.format())?;
        self.scratch
            .as_ref()
            .and_then(Scratch::bytes)
            .and_then(|bytes| bytes.get(start..end))
            .ok_or_else(|| self.format())
    }

    fn reseat(&mut self, id: u32, encoded: Encoded, digest: Digest) {
        self.stamp += 1;
        let stamp = self.stamp;
        self.entries.insert(
            id,
            Slot::Spilled {
                encoded,
                digest,
                stamp,
            },
        );
    }
}

enum Held {
    Payload(Arc<dyn Payload>),
    Stored(Encoded, Digest, Arc<File>),
}

struct Reserved {
    id: u32,
    payload: Vec<u8>,
    digest: Digest,
    encoded: Encoded,
}

impl SpillStore {
    pub fn temporary(budget: u64) -> Result<Arc<Self>, Error> {
        assert!(budget > 0, "a spill store holds at least one byte");
        Ok(Arc::new(Self {
            budget,
            inner: Mutex::new(Inner::empty()),
            changed: Condvar::new(),
        }))
    }

    pub fn memory() -> Arc<Self> {
        Arc::new(Self {
            budget: u64::MAX,
            inner: Mutex::new(Inner::empty()),
            changed: Condvar::new(),
        })
    }

    pub fn insert<T: Decode>(&self, payload: T) -> Result<StoreId<T>, Error> {
        let bytes = payload.stored_bytes();
        let mut inner = self.inner();
        let id = inner.next;
        inner.next += 1;
        inner.stamp += 1;
        let stamp = inner.stamp;
        inner.resident += bytes;
        inner.entries.insert(
            id,
            Slot::Resident {
                payload: Arc::new(payload),
                bytes,
                encoded: None,
                digest: None,
                stamp,
            },
        );
        inner.record(id);
        inner.compact();
        drop(inner);
        if let Err(error) = self.settle() {
            self.release(id);
            return Err(error);
        }
        Ok(StoreId::new(id))
    }

    pub(crate) fn insert_encoded<T: Decode>(&self, bytes: Vec<u8>) -> Result<StoreId<T>, Error> {
        if !T::validate(&bytes) {
            return Err(Error::Corrupt);
        }
        let digest = Digest::of(&bytes);
        let (id, encoded, handle, path, stamp) = {
            let mut inner = self.inner();
            while inner.reclaiming {
                inner = self.wait(inner);
            }
            let id = inner.next;
            inner.next += 1;
            inner.stamp += 1;
            let stamp = inner.stamp;
            let encoded = Encoded {
                offset: inner.length,
                length: bytes.len() as u64,
            };
            inner.scratch()?.reserve(encoded.offset + encoded.length)?;
            inner.length += encoded.length;
            inner.copies += encoded.length;
            inner.pending += 1;
            (id, encoded, inner.handle(), inner.path(), stamp)
        };
        if let Err(error) = Scratch::pwrite(&handle, encoded.offset, &bytes) {
            let mut inner = self.inner();
            inner.pending -= 1;
            drop(inner);
            self.changed.notify_all();
            return Err(Error::Spill {
                path,
                detail: error.to_string(),
            });
        }
        let mut inner = self.inner();
        inner.pending -= 1;
        inner.spilled += encoded.length;
        inner.entries.insert(
            id,
            Slot::Spilled {
                encoded,
                digest,
                stamp,
            },
        );
        drop(inner);
        self.changed.notify_all();
        Ok(StoreId::new(id))
    }

    pub fn encoded(&self, id: u32) -> Option<Vec<u8>> {
        let mut attempts = 0;
        loop {
            let (held, resident, stamp) = {
                let mut inner = self.inner();
                inner.stamp += 1;
                let stamp = inner.stamp;
                let handle = inner.scratch.as_ref().map(Scratch::handle);
                let slot = inner.entries.get_mut(&id)?;
                slot.touch(stamp);
                let resident = matches!(slot, Slot::Resident { .. });
                let held = match slot {
                    Slot::Resident {
                        payload,
                        encoded: None,
                        ..
                    } => Held::Payload(Arc::clone(payload)),
                    Slot::Resident {
                        encoded: Some(encoded),
                        digest,
                        ..
                    } => Held::Stored(
                        *encoded,
                        digest.expect("an encoded resident carries its digest"),
                        handle.expect("an encoded entry implies a scratch"),
                    ),
                    Slot::Spilled {
                        encoded, digest, ..
                    } => Held::Stored(
                        *encoded,
                        *digest,
                        handle.expect("an encoded entry implies a scratch"),
                    ),
                };
                (held, resident, stamp)
            };
            match held {
                Held::Payload(payload) => return Some(payload.encode()),
                Held::Stored(encoded, digest, handle) => {
                    if let Some(bytes) = fetch(&handle, encoded, digest) {
                        if resident {
                            let mut inner = self.inner();
                            inner.lru.push(Reverse((stamp, id)));
                        }
                        return Some(bytes);
                    }
                    attempts += 1;
                    if attempts >= READ_ATTEMPTS {
                        return self.encoded_fallback(id);
                    }
                }
            }
        }
    }

    fn encoded_fallback(&self, id: u32) -> Option<Vec<u8>> {
        let mut inner = self.inner();
        while inner.reclaiming {
            inner = self.wait(inner);
        }
        inner.stamp += 1;
        let stamp = inner.stamp;
        let (encoded, resident) = {
            let slot = inner.entries.get_mut(&id)?;
            slot.touch(stamp);
            (
                slot.encoded()
                    .expect("the fallback only serves encoded slots"),
                matches!(slot, Slot::Resident { .. }),
            )
        };
        let bytes = inner.bytes(encoded).ok()?.to_vec();
        if resident {
            inner.lru.push(Reverse((stamp, id)));
        }
        Some(bytes)
    }

    pub fn load<T: Decode>(&self, id: StoreId<T>) -> Result<Arc<T>, Error> {
        let mut inner = self.inner();
        inner.stamp += 1;
        let stamp = inner.stamp;
        let raw = id.raw();
        let resident = match inner.entries.get_mut(&raw) {
            None => return Err(Error::Unknown),
            Some(slot) => {
                slot.touch(stamp);
                match slot {
                    Slot::Resident { payload, .. } => Some(Arc::clone(payload)),
                    Slot::Spilled { .. } => None,
                }
            }
        };
        if let Some(payload) = resident {
            inner.lru.push(Reverse((stamp, raw)));
            inner.compact();
            let outcome = payload.into_any().downcast::<T>();
            return outcome.map_err(|_| inner.format());
        }
        let held = match inner.entries.get(&raw) {
            Some(slot) => Held::Stored(
                slot.encoded().expect("a spilled slot holds its encoding"),
                slot.digest().expect("a spilled slot carries its digest"),
                inner.handle(),
            ),
            None => return Err(Error::Unknown),
        };
        let path = inner.path();
        drop(inner);
        let Held::Stored(encoded, digest, handle) = held else {
            unreachable!("a spilled slot is never a payload")
        };
        let mut fetched = None;
        let mut attempts = 0;
        while fetched.is_none() {
            match fetch(&handle, encoded, digest) {
                Some(bytes) => fetched = Some(bytes),
                None => {
                    attempts += 1;
                    if attempts >= READ_ATTEMPTS {
                        fetched = Some(self.spilled_bytes(raw)?);
                    }
                }
            }
        }
        let bytes = fetched.expect("the fetch loop resolves a payload");
        let payload = Arc::new(T::decode(&bytes).ok_or(Error::Format { path })?);
        let mut inner = self.inner();
        let current = match inner.entries.get(&raw) {
            Some(Slot::Spilled {
                encoded, digest, ..
            }) => Some((*encoded, *digest)),
            _ => None,
        };
        if let Some((encoded, digest)) = current {
            let bytes = payload.stored_bytes();
            inner.entries.insert(
                raw,
                Slot::Resident {
                    payload: Arc::clone(&payload) as Arc<dyn Payload>,
                    bytes,
                    encoded: Some(encoded),
                    digest: Some(digest),
                    stamp,
                },
            );
            inner.resident += bytes;
            inner.spilled = inner.spilled.saturating_sub(encoded.length);
            inner.lru.push(Reverse((stamp, raw)));
            inner.compact();
        }
        drop(inner);
        self.settle()?;
        Ok(payload)
    }

    fn spilled_bytes(&self, id: u32) -> Result<Vec<u8>, Error> {
        let mut inner = self.inner();
        while inner.reclaiming {
            inner = self.wait(inner);
        }
        let slot = inner.entries.get(&id).ok_or(Error::Unknown)?;
        match slot.encoded() {
            Some(encoded) => Ok(inner.bytes(encoded)?.to_vec()),
            None => Err(inner.format()),
        }
    }

    pub fn bytes(&self, id: u32) -> Option<u64> {
        let mut inner = self.inner();
        inner.stamp += 1;
        let stamp = inner.stamp;
        let slot = inner.entries.get_mut(&id)?;
        slot.touch(stamp);
        let bytes = slot.bytes();
        if matches!(slot, Slot::Resident { .. }) {
            inner.lru.push(Reverse((stamp, id)));
        }
        Some(bytes)
    }

    pub fn digest(&self, id: u32) -> Option<Digest> {
        let mut inner = self.inner();
        inner.stamp += 1;
        let stamp = inner.stamp;
        enum Outcome {
            Digest(Digest),
            Pending(Arc<dyn Payload>),
        }
        let (outcome, resident) = {
            let slot = inner.entries.get_mut(&id)?;
            slot.touch(stamp);
            match slot {
                Slot::Resident {
                    payload, digest, ..
                } => match digest {
                    Some(digest) => (Outcome::Digest(*digest), true),
                    None => (Outcome::Pending(Arc::clone(payload)), true),
                },
                Slot::Spilled { digest, .. } => (Outcome::Digest(*digest), false),
            }
        };
        if resident {
            inner.lru.push(Reverse((stamp, id)));
        }
        let pending = match outcome {
            Outcome::Digest(digest) => return Some(digest),
            Outcome::Pending(payload) => payload,
        };
        drop(inner);
        let digest = Digest::of(&pending.encode());
        let mut inner = self.inner();
        match inner.entries.get_mut(&id) {
            Some(Slot::Resident {
                payload,
                digest: held,
                ..
            }) if Arc::ptr_eq(payload, &pending) => {
                if held.is_none() {
                    *held = Some(digest);
                }
                Some(digest)
            }
            _ => None,
        }
    }

    pub fn release(&self, id: u32) {
        let mut inner = self.inner();
        let Some(slot) = inner.entries.remove(&id) else {
            return;
        };
        match slot {
            Slot::Resident {
                bytes,
                encoded: Some(encoded),
                ..
            } => {
                inner.resident = inner.resident.saturating_sub(bytes);
                inner.copies = inner.copies.saturating_sub(encoded.length);
            }
            Slot::Resident {
                bytes,
                encoded: None,
                ..
            } => inner.resident = inner.resident.saturating_sub(bytes),
            Slot::Spilled { encoded, .. } => {
                inner.spilled = inner.spilled.saturating_sub(encoded.length);
                inner.copies = inner.copies.saturating_sub(encoded.length);
            }
        }
    }

    pub fn stats(&self) -> StoreStats {
        let inner = self.inner();
        StoreStats {
            resident: inner.resident,
            spilled: inner.spilled,
            entries: inner.entries.len(),
        }
    }

    fn settle(&self) -> Result<(), Error> {
        self.reclaim()?;
        let mut inner = self.inner();
        let mut victims: Vec<(u32, Arc<dyn Payload>)> = Vec::new();
        let mut pending: u64 = inner.spilling.values().sum();
        while inner.resident.saturating_sub(pending) > self.budget {
            let Some(id) = inner.victim() else {
                break;
            };
            if inner.spilling.contains_key(&id) {
                continue;
            }
            let (payload, bytes, held, digested) = match inner.entries.get(&id) {
                Some(Slot::Resident {
                    payload,
                    bytes,
                    encoded,
                    digest,
                    ..
                }) => (Arc::clone(payload), *bytes, *encoded, *digest),
                _ => continue,
            };
            if let Some(encoded) = held {
                inner.reseat(
                    id,
                    encoded,
                    digested.expect("an encoded resident carries its digest"),
                );
                inner.resident = inner.resident.saturating_sub(bytes);
                inner.spilled += encoded.length;
                continue;
            }
            inner.spilling.insert(id, bytes);
            pending += bytes;
            victims.push((id, payload));
        }
        drop(inner);
        let spilled: Vec<(u32, Vec<u8>, Digest)> = victims
            .into_par_iter()
            .map(|(id, payload)| {
                let bytes = payload.encode();
                let digest = Digest::of(&bytes);
                (id, bytes, digest)
            })
            .collect();
        let (reserved, handle, path, mut failure) = {
            let mut inner = self.inner();
            while inner.reclaiming {
                inner = self.wait(inner);
            }
            let mut reserved = Vec::new();
            let mut failure = None;
            for (id, payload, digest) in spilled {
                inner.spilling.remove(&id);
                let verified = matches!(
                    inner.entries.get(&id),
                    Some(Slot::Resident { encoded: None, .. })
                );
                if !verified {
                    if inner.entries.contains_key(&id) {
                        inner.record(id);
                    }
                    continue;
                }
                let encoded = Encoded {
                    offset: inner.length,
                    length: payload.len() as u64,
                };
                let ready = inner
                    .scratch()
                    .and_then(|scratch| scratch.reserve(encoded.offset + encoded.length));
                if let Err(error) = ready {
                    failure.get_or_insert(error);
                    inner.record(id);
                    continue;
                }
                inner.length += encoded.length;
                inner.copies += encoded.length;
                inner.pending += 1;
                reserved.push(Reserved {
                    id,
                    payload,
                    digest,
                    encoded,
                });
            }
            let handle = inner.scratch.as_ref().map(Scratch::handle);
            let path = inner.path();
            (reserved, handle, path, failure)
        };
        let written: Vec<Option<std::io::Result<()>>> = match &handle {
            Some(handle) => reserved
                .par_iter()
                .map(|item| Some(Scratch::pwrite(handle, item.encoded.offset, &item.payload)))
                .collect(),
            None => reserved.iter().map(|_| None).collect(),
        };
        let mut inner = self.inner();
        for (item, outcome) in reserved.iter().zip(written) {
            inner.pending -= 1;
            let published = matches!(outcome, Some(Ok(())))
                && matches!(
                    inner.entries.get(&item.id),
                    Some(Slot::Resident { encoded: None, .. })
                );
            if !published {
                match outcome {
                    Some(Err(error)) => {
                        failure.get_or_insert(Error::Spill {
                            path: path.clone(),
                            detail: error.to_string(),
                        });
                    }
                    None => {
                        failure.get_or_insert(Error::Spill {
                            path: path.clone(),
                            detail: "the spill file vanished before the write".to_string(),
                        });
                    }
                    Some(Ok(())) => {}
                }
                if inner.entries.contains_key(&item.id) {
                    inner.record(item.id);
                }
                continue;
            }
            let Some(Slot::Resident { bytes, .. }) = inner.entries.get(&item.id) else {
                continue;
            };
            let bytes = *bytes;
            inner.reseat(item.id, item.encoded, item.digest);
            inner.resident = inner.resident.saturating_sub(bytes);
            inner.spilled += item.encoded.length;
        }
        inner.compact();
        drop(inner);
        self.changed.notify_all();
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn reclaim(&self) -> Result<(), Error> {
        let mut inner = self.inner();
        if inner.reclaiming || inner.scratch.is_none() {
            return Ok(());
        }
        if inner.length <= self.budget.saturating_mul(RECLAIM_FACTOR)
            || inner.copies.saturating_mul(2) >= inner.length
        {
            return Ok(());
        }
        inner.reclaiming = true;
        while inner.pending > 0 {
            inner = self.wait(inner);
        }
        let mut plan = inner
            .entries
            .iter()
            .filter_map(|(id, slot)| slot.encoded().map(|encoded| (*id, encoded)))
            .collect::<Vec<_>>();
        plan.sort_unstable_by_key(|(_, encoded)| encoded.offset);
        let handle = inner.handle();
        let path = inner.path();
        drop(inner);
        let mut cursor = 0u64;
        let mut outcome = Ok(());
        for (id, encoded) in plan {
            if encoded.offset != cursor
                && let Err(error) = copy_range(&handle, encoded.offset, cursor, encoded.length)
            {
                outcome = Err(Error::Spill {
                    path: path.clone(),
                    detail: error.to_string(),
                });
                break;
            }
            let mut inner = self.inner();
            if let Some(slot) = inner.entries.get_mut(&id)
                && slot.encoded() == Some(encoded)
            {
                slot.shift(encoded.offset, cursor);
            }
            drop(inner);
            cursor += encoded.length;
        }
        let mut inner = self.inner();
        if outcome.is_ok() {
            match inner.scratch() {
                Ok(scratch) => outcome = scratch.shrink(cursor),
                Err(error) => outcome = Err(error),
            }
            if outcome.is_ok() {
                inner.length = cursor;
            }
        }
        inner.reclaiming = false;
        drop(inner);
        self.changed.notify_all();
        outcome
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, Inner>) -> MutexGuard<'a, Inner> {
        self.changed
            .wait(guard)
            .unwrap_or_else(|error| error.into_inner())
    }
}

fn fetch(handle: &File, encoded: Encoded, digest: Digest) -> Option<Vec<u8>> {
    let length = usize::try_from(encoded.length).ok()?;
    let mut bytes = vec![0u8; length];
    Scratch::pread(handle, encoded.offset, &mut bytes).ok()?;
    (Digest::of(&bytes) == digest).then_some(bytes)
}

fn copy_range(handle: &File, from: u64, to: u64, length: u64) -> std::io::Result<()> {
    let mut done = 0u64;
    let mut buffer = vec![0u8; COPY_CHUNK];
    while done < length {
        let span = usize::try_from((length - done).min(COPY_CHUNK as u64))
            .expect("a copy chunk fits in memory");
        let slice = &mut buffer[..span];
        Scratch::pread(handle, from + done, slice)?;
        Scratch::pwrite(handle, to + done, slice)?;
        done += span as u64;
    }
    Ok(())
}
