use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use rayon::prelude::*;

use crate::digest::Digest;
use crate::error::Error;
use crate::page::{Decode, Payload, StoreId};
use crate::scratch::Scratch;

pub const SPILL_BUDGET: u64 = 768 << 20;

const RECLAIM_FACTOR: u64 = 4;

const LRU_SLACK: usize = 1024;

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

    fn bytes(&self, encoded: Encoded) -> Result<&[u8], Error> {
        let start = usize::try_from(encoded.offset).map_err(|_| self.format())?;
        let end = usize::try_from(encoded.offset + encoded.length).map_err(|_| self.format())?;
        self.scratch
            .as_ref()
            .and_then(Scratch::bytes)
            .and_then(|bytes| bytes.get(start..end))
            .ok_or_else(|| self.format())
    }

    fn write(&mut self, encoded: Encoded, payload: &[u8]) -> Result<(), Error> {
        let start = usize::try_from(encoded.offset).map_err(|_| self.format())?;
        let end = usize::try_from(encoded.offset + encoded.length).map_err(|_| self.format())?;
        let scratch = self.scratch()?;
        scratch.reserve(encoded.offset + encoded.length)?;
        let path = scratch.path().to_path_buf();
        scratch
            .bytes_mut()?
            .get_mut(start..end)
            .ok_or_else(|| Error::Spill {
                path,
                detail: "the spill file outgrew its mapping".to_string(),
            })?
            .copy_from_slice(payload);
        Ok(())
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

impl SpillStore {
    pub fn temporary(budget: u64) -> Result<Arc<Self>, Error> {
        assert!(budget > 0, "a spill store holds at least one byte");
        Ok(Arc::new(Self {
            budget,
            inner: Mutex::new(Inner::empty()),
        }))
    }

    pub fn memory() -> Arc<Self> {
        Arc::new(Self {
            budget: u64::MAX,
            inner: Mutex::new(Inner::empty()),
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
        let mut inner = self.inner();
        let id = inner.next;
        inner.next += 1;
        inner.stamp += 1;
        let stamp = inner.stamp;
        let encoded = Encoded {
            offset: inner.length,
            length: bytes.len() as u64,
        };
        inner.write(encoded, &bytes)?;
        inner.length += encoded.length;
        inner.spilled += encoded.length;
        inner.copies += encoded.length;
        inner.entries.insert(
            id,
            Slot::Spilled {
                encoded,
                digest,
                stamp,
            },
        );
        Ok(StoreId::new(id))
    }

    pub fn encoded(&self, id: u32) -> Option<Vec<u8>> {
        let mut inner = self.inner();
        inner.stamp += 1;
        let stamp = inner.stamp;
        enum Source {
            Bytes(Vec<u8>),
            Payload(Arc<dyn Payload>),
        }
        enum Held {
            Scratch(Encoded),
            Payload(Arc<dyn Payload>),
        }
        let (held, resident) = {
            let slot = inner.entries.get_mut(&id)?;
            slot.touch(stamp);
            let resident = matches!(slot, Slot::Resident { .. });
            let held = match slot {
                Slot::Resident {
                    encoded: Some(encoded),
                    ..
                } => Held::Scratch(*encoded),
                Slot::Resident { payload, .. } => Held::Payload(Arc::clone(payload)),
                Slot::Spilled { encoded, .. } => Held::Scratch(*encoded),
            };
            (held, resident)
        };
        let source = match held {
            Held::Scratch(encoded) => Source::Bytes(inner.bytes(encoded).ok()?.to_vec()),
            Held::Payload(payload) => Source::Payload(payload),
        };
        if resident {
            inner.lru.push(Reverse((stamp, id)));
        }
        drop(inner);
        match source {
            Source::Bytes(bytes) => Some(bytes),
            Source::Payload(payload) => Some(payload.encode()),
        }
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
        let Some(Slot::Spilled {
            encoded, digest, ..
        }) = inner.entries.get(&raw)
        else {
            return Err(Error::Unknown);
        };
        let encoded = *encoded;
        let digest = *digest;
        let bytes = inner.bytes(encoded)?.to_vec();
        let path = inner.path();
        drop(inner);
        let payload = Arc::new(T::decode(&bytes).ok_or(Error::Format { path })?);
        let mut inner = self.inner();
        if let Some(slot) = inner.entries.get_mut(&raw)
            && matches!(slot, Slot::Spilled { .. })
        {
            let bytes = payload.stored_bytes();
            *slot = Slot::Resident {
                payload: Arc::clone(&payload) as Arc<dyn Payload>,
                bytes,
                encoded: Some(encoded),
                digest: Some(digest),
                stamp,
            };
            inner.resident += bytes;
            inner.spilled = inner.spilled.saturating_sub(encoded.length);
            inner.lru.push(Reverse((stamp, raw)));
            inner.compact();
        }
        drop(inner);
        self.settle()?;
        Ok(payload)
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
        let mut inner = self.inner();
        self.reclaim(&mut inner)?;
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
        let mut inner = self.inner();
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
            let Some(Slot::Resident { bytes, .. }) = inner.entries.get(&id) else {
                continue;
            };
            let bytes = *bytes;
            let encoded = Encoded {
                offset: inner.length,
                length: payload.len() as u64,
            };
            if let Err(error) = inner.write(encoded, &payload) {
                failure.get_or_insert(error);
                inner.record(id);
                continue;
            }
            inner.length += encoded.length;
            inner.copies += encoded.length;
            inner.reseat(id, encoded, digest);
            inner.resident = inner.resident.saturating_sub(bytes);
            inner.spilled += encoded.length;
        }
        inner.compact();
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn reclaim(&self, inner: &mut Inner) -> Result<(), Error> {
        if inner.scratch.is_none() {
            return Ok(());
        }
        if inner.length <= self.budget.saturating_mul(RECLAIM_FACTOR)
            || inner.copies.saturating_mul(2) >= inner.length
        {
            return Ok(());
        }
        let mut plan = inner
            .entries
            .iter()
            .filter_map(|(id, slot)| slot.encoded().map(|encoded| (*id, encoded)))
            .collect::<Vec<_>>();
        plan.sort_unstable_by_key(|(_, encoded)| encoded.offset);
        let mut cursor = 0u64;
        let mut moved = Vec::with_capacity(plan.len());
        for (id, encoded) in plan {
            if encoded.offset != cursor {
                let start = usize::try_from(encoded.offset).map_err(|_| inner.format())?;
                let end =
                    usize::try_from(encoded.offset + encoded.length).map_err(|_| inner.format())?;
                let target = usize::try_from(cursor).map_err(|_| inner.format())?;
                let scratch = inner.scratch()?;
                scratch.bytes_mut()?.copy_within(start..end, target);
            }
            moved.push((id, encoded.offset, cursor));
            cursor += encoded.length;
        }
        inner.scratch()?.shrink(cursor)?;
        inner.length = cursor;
        for (id, was, now) in moved {
            if let Some(slot) = inner.entries.get_mut(&id) {
                slot.shift(was, now);
            }
        }
        Ok(())
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|error| error.into_inner())
    }
}
