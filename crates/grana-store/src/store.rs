use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

use grana_sync::{Condvar, Mutex, MutexGuard};
use rayon::prelude::*;

use crate::digest::{Digest, Digester};
use crate::error::Error;
use crate::page::{Decode, Payload, StoreId};
use crate::scratch::Scratch;

pub const SPILL_BUDGET: u64 = 768 << 20;

pub type Source = Result<Option<(u64, Box<dyn Read + Send>)>, Error>;

const RECLAIM_FACTOR: u64 = 4;

const LRU_SLACK: usize = 1024;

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
    scratch: Mutex<Option<Scratch>>,
    changed: Condvar,
    signal: Arc<WriterSignal>,
    pending: AtomicUsize,
    pins: AtomicUsize,
}

struct WriterSignal {
    state: Mutex<WriterState>,
    ready: Condvar,
}

struct WriterState {
    requested: bool,
    started: bool,
    closed: bool,
}

impl WriterSignal {
    fn new() -> Self {
        Self {
            state: Mutex::new(WriterState {
                requested: false,
                started: false,
                closed: false,
            }),
            ready: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, WriterState> {
        self.state.lock_or_reset(|state| {
            grana_log::alert!(
                "the spill writer lock was poisoned by a panicked holder; the spill writer is released"
            );
            *state = WriterState {
                requested: false,
                started: false,
                closed: true,
            };
        })
    }
}

fn serve_writer(store: Weak<SpillStore>, signal: Arc<WriterSignal>) {
    loop {
        {
            let mut state = match signal.state.lock() {
                Ok(guard) => guard,
                Err(error) => {
                    grana_log::alert!("the spill writer cannot wait for work: {error}");
                    return;
                }
            };
            while !state.requested && !state.closed {
                state = match signal.ready.wait(state) {
                    Ok(guard) => guard,
                    Err(error) => {
                        grana_log::alert!("the spill writer cannot wait for work: {error}");
                        return;
                    }
                };
            }
            if state.closed {
                return;
            }
            state.requested = false;
        }
        let Some(store) = store.upgrade() else {
            continue;
        };
        if let Err(error) = store.drain() {
            grana_log::alert!("the spill writer could not spill the resident entries: {error}");
        }
    }
}

impl Drop for SpillStore {
    fn drop(&mut self) {
        self.signal.lock().closed = true;
        self.signal.ready.notify_all();
    }
}

struct Inner {
    length: u64,
    resident: u64,
    spilled: u64,
    copies: u64,
    stamp: u64,
    next: u32,
    entries: HashMap<u32, Slot>,
    lru: BinaryHeap<Reverse<(u64, u32)>>,
    spilling: HashMap<u32, u64>,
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
            length: 0,
            resident: 0,
            spilled: 0,
            copies: 0,
            stamp: 0,
            next: 0,
            entries: HashMap::new(),
            lru: BinaryHeap::new(),
            spilling: HashMap::new(),
            reclaiming: false,
        }
    }

    fn record(&mut self, id: u32) {
        let stamp = self.entries.get(&id).map(|slot| slot.stamp());
        if let Some(stamp) = stamp {
            self.lru.push(Reverse((stamp, id)));
        }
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

    fn vacate(&mut self, encoded: Encoded) {
        self.copies = self.copies.saturating_sub(encoded.length);
        if encoded.offset + encoded.length == self.length {
            self.length = encoded.offset;
        }
    }
}

enum Captured {
    Payload(Arc<dyn Payload>, Option<Encoded>, PathBuf),
    Stored(Encoded, Digest, Arc<File>, PathBuf),
}

struct Reserved {
    id: u32,
    payload: Arc<dyn Payload>,
    encoded: Encoded,
}

struct SpillSink {
    file: Arc<File>,
    offset: u64,
    written: u64,
    digester: Digester,
}

impl SpillSink {
    fn new(file: Arc<File>, offset: u64) -> Self {
        Self {
            file,
            offset,
            written: 0,
            digester: Digester::new(),
        }
    }

    fn finish(self) -> (Digest, u64) {
        (self.digester.finish(), self.written)
    }
}

impl Write for SpillSink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        Scratch::pwrite(&self.file, self.offset + self.written, bytes)?;
        self.digester.update(bytes);
        self.written += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct PendingBatch<'a> {
    store: &'a SpillStore,
    remaining: usize,
    span: Encoded,
}

impl Drop for PendingBatch<'_> {
    fn drop(&mut self) {
        if self.remaining == 0 {
            return;
        }
        self.release();
    }
}

impl PendingBatch<'_> {
    fn release(&mut self) {
        let remaining = std::mem::take(&mut self.remaining);
        if remaining == 0 {
            return;
        }
        self.store.pending.fetch_sub(remaining, Ordering::Release);
        let notify = match self.store.inner() {
            Ok(mut inner) => {
                inner.vacate(self.span);
                true
            }
            Err(error) => {
                grana_log::alert!(
                    "the abandoned spill batch could not release its reserved space: {error}"
                );
                false
            }
        };
        if notify {
            self.store.changed.notify_all();
        }
    }
}

impl SpillStore {
    pub fn temporary(budget: u64) -> Result<Arc<Self>, Error> {
        assert!(budget > 0, "a spill store holds at least one byte");
        Ok(Arc::new(Self {
            budget,
            inner: Mutex::new(Inner::empty()),
            scratch: Mutex::new(None),
            changed: Condvar::new(),
            signal: Arc::new(WriterSignal::new()),
            pending: AtomicUsize::new(0),
            pins: AtomicUsize::new(0),
        }))
    }

    pub fn memory() -> Arc<Self> {
        Arc::new(Self {
            budget: u64::MAX,
            inner: Mutex::new(Inner::empty()),
            scratch: Mutex::new(None),
            changed: Condvar::new(),
            signal: Arc::new(WriterSignal::new()),
            pending: AtomicUsize::new(0),
            pins: AtomicUsize::new(0),
        })
    }

    pub fn insert<T: Decode>(self: &Arc<Self>, payload: T) -> Result<StoreId<T>, Error> {
        let bytes = payload.stored_bytes();
        let (id, over) = {
            let mut inner = self.inner()?;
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
            (id, inner.resident > self.budget)
        };
        if over {
            self.request_spill();
        }
        Ok(StoreId::new(id))
    }

    fn request_spill(self: &Arc<Self>) {
        {
            let mut state = self.signal.lock();
            if state.closed {
                return;
            }
            state.requested = true;
            if state.started {
                drop(state);
                self.signal.ready.notify_all();
                return;
            }
            state.started = true;
        }
        let weak = Arc::downgrade(self);
        let signal = Arc::clone(&self.signal);
        if let Err(error) = std::thread::Builder::new()
            .name("grana-spill".to_string())
            .spawn(move || serve_writer(weak, signal))
        {
            let mut state = self.signal.lock();
            state.started = false;
            state.requested = false;
            grana_log::alert!("the spill writer could not start: {error}");
        }
    }

    pub fn spill_writer(self: &Arc<Self>, length: u64) -> Result<SpilledWriter, Error> {
        let (id, encoded, handle, path, stamp) = {
            let mut inner = self.inner()?;
            let reserved = loop {
                while inner.reclaiming {
                    inner = self.wait(inner)?;
                }
                let offset = inner.length;
                drop(inner);
                let handle = self.ensure_scratch(offset.saturating_add(length))?;
                inner = self.inner()?;
                if inner.length == offset && !inner.reclaiming {
                    break handle;
                }
            };
            let id = inner.next;
            inner.next += 1;
            inner.stamp += 1;
            let stamp = inner.stamp;
            let encoded = Encoded {
                offset: inner.length,
                length,
            };
            inner.length += encoded.length;
            inner.copies += encoded.length;
            self.pending.fetch_add(1, Ordering::Relaxed);
            (id, encoded, reserved, self.path(), stamp)
        };
        Ok(SpilledWriter {
            store: Arc::clone(self),
            id,
            encoded,
            handle,
            path,
            stamp,
            written: 0,
            digester: Some(Digester::new()),
            done: false,
        })
    }

    fn capture(&self, id: u32) -> Result<Option<Captured>, Error> {
        let mut inner = self.inner()?;
        inner.stamp += 1;
        let mut stamp = inner.stamp;
        loop {
            let Some(slot) = inner.entries.get_mut(&id) else {
                return Ok(None);
            };
            slot.touch(stamp);
            enum Held {
                Payload(Arc<dyn Payload>, Option<Encoded>),
                Stored(Encoded, Digest),
            }
            let held = match slot {
                Slot::Resident {
                    payload, encoded, ..
                } => Held::Payload(Arc::clone(payload), *encoded),
                Slot::Spilled {
                    encoded, digest, ..
                } => Held::Stored(*encoded, *digest),
            };
            match held {
                Held::Payload(payload, encoded) => {
                    inner.lru.push(Reverse((stamp, id)));
                    inner.compact();
                    let path = self.path();
                    return Ok(Some(Captured::Payload(payload, encoded, path)));
                }
                Held::Stored(encoded, digest) => {
                    if inner.reclaiming {
                        inner = self.wait(inner)?;
                        inner.stamp += 1;
                        stamp = inner.stamp;
                        continue;
                    }
                    let Some(handle) = self.handle() else {
                        return Err(Error::Corrupt);
                    };
                    self.pins.fetch_add(1, Ordering::Relaxed);
                    let path = self.path();
                    return Ok(Some(Captured::Stored(encoded, digest, handle, path)));
                }
            }
        }
    }

    pub fn source(self: &Arc<Self>, id: u32) -> Source {
        match self.seekable_source(id)? {
            Some((length, reader)) => Ok(Some((length, Box::new(reader)))),
            None => Ok(None),
        }
    }

    pub fn seekable_source(self: &Arc<Self>, id: u32) -> Result<Option<(u64, RangeReader)>, Error> {
        match self.capture(id)? {
            None => Ok(None),
            Some(Captured::Payload(payload, held_encoded, path)) => {
                if let Some(wanted) = held_encoded
                    && let Some((encoded, handle)) = self.pin_encoded(id, wanted)?
                {
                    return Ok(Some((
                        encoded.length,
                        RangeReader {
                            store: Arc::clone(self),
                            handle,
                            encoded,
                            at: 0,
                            pinned: true,
                            transient: None,
                        },
                    )));
                }
                let mut writer = self.spill_writer(payload.stored_bytes())?;
                payload
                    .encode_to(&mut writer)
                    .map_err(|error| Error::Spill {
                        path: path.clone(),
                        detail: error.to_string(),
                    })?;
                writer.publish()?;
                let raw = writer.id;
                let (encoded, digest, handle) = match self.capture(raw)? {
                    Some(Captured::Stored(encoded, digest, handle, _)) => (encoded, digest, handle),
                    _ => {
                        self.release(raw);
                        return Err(Error::Corrupt);
                    }
                };
                if self.promote(raw, id, &payload, encoded, digest) {
                    Ok(Some((
                        encoded.length,
                        RangeReader {
                            store: Arc::clone(self),
                            handle,
                            encoded,
                            at: 0,
                            pinned: true,
                            transient: None,
                        },
                    )))
                } else {
                    Ok(Some((
                        encoded.length,
                        RangeReader {
                            store: Arc::clone(self),
                            handle,
                            encoded,
                            at: 0,
                            pinned: true,
                            transient: Some(raw),
                        },
                    )))
                }
            }
            Some(Captured::Stored(encoded, _, handle, _)) => Ok(Some((
                encoded.length,
                RangeReader {
                    store: Arc::clone(self),
                    handle,
                    encoded,
                    at: 0,
                    pinned: true,
                    transient: None,
                },
            ))),
        }
    }

    fn pin_encoded(&self, id: u32, wanted: Encoded) -> Result<Option<(Encoded, Arc<File>)>, Error> {
        let mut inner = self.inner()?;
        loop {
            if inner.entries.get(&id).and_then(|slot| slot.encoded()) != Some(wanted) {
                return Ok(None);
            }
            if inner.reclaiming {
                inner = self.wait(inner)?;
                continue;
            }
            let Some(handle) = self.handle() else {
                return Err(Error::Corrupt);
            };
            self.pins.fetch_add(1, Ordering::Relaxed);
            return Ok(Some((wanted, handle)));
        }
    }

    fn promote(
        &self,
        raw: u32,
        id: u32,
        payload: &Arc<dyn Payload>,
        encoded: Encoded,
        digest: Digest,
    ) -> bool {
        let mut inner = match self.inner() {
            Ok(inner) => inner,
            Err(error) => {
                grana_log::alert!("the spill store cannot promote entry {id}: {error}");
                return false;
            }
        };
        let current = matches!(
            inner.entries.get(&id),
            Some(Slot::Resident {
                payload: held,
                encoded: None,
                ..
            }) if Arc::ptr_eq(held, payload)
        );
        if !current {
            return false;
        }
        inner.stamp += 1;
        let stamp = inner.stamp;
        let replaces = inner.entries.insert(
            id,
            Slot::Spilled {
                encoded,
                digest,
                stamp,
            },
        );
        if let Some(Slot::Resident { bytes, .. }) = replaces {
            inner.resident = inner.resident.saturating_sub(bytes);
        }
        inner.entries.remove(&raw);
        inner.record(id);
        true
    }

    pub fn load<T: Decode>(self: &Arc<Self>, id: StoreId<T>) -> Result<Arc<T>, Error> {
        let raw = id.raw();
        match self.capture(raw)? {
            None => Err(Error::Unknown),
            Some(Captured::Payload(payload, _, path)) => payload
                .into_any()
                .downcast::<T>()
                .map_err(|_| Error::Format { path }),
            Some(Captured::Stored(encoded, digest, handle, path)) => {
                let payload = {
                    let length = usize::try_from(encoded.length)
                        .map_err(|_| Error::Format { path: path.clone() })?;
                    let range = RangeReader {
                        store: Arc::clone(self),
                        handle,
                        encoded,
                        at: 0,
                        pinned: true,
                        transient: None,
                    };
                    let mut tee = Digesting {
                        inner: range,
                        digester: Digester::new(),
                    };
                    let decoded = T::decode_reader(&mut tee, length);
                    let authentic = decoded.is_some() && tee.digester.finish() == digest;
                    match decoded {
                        Some(payload) if authentic => payload,
                        _ => return Err(Error::Format { path }),
                    }
                };
                let payload = Arc::new(payload);
                let mut inner = self.inner()?;
                let current = matches!(
                    inner.entries.get(&raw),
                    Some(Slot::Spilled {
                        encoded: held,
                        digest: held_digest,
                        ..
                    }) if *held == encoded && *held_digest == digest
                );
                if !current {
                    return Ok(payload);
                }
                let bytes = payload.stored_bytes();
                inner.stamp += 1;
                let stamp = inner.stamp;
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
                let over = inner.resident > self.budget;
                drop(inner);
                if over {
                    self.request_spill();
                }
                Ok(payload)
            }
        }
    }

    pub fn bytes(&self, id: u32) -> Result<Option<u64>, Error> {
        let mut inner = self.inner()?;
        inner.stamp += 1;
        let stamp = inner.stamp;
        let Some(slot) = inner.entries.get_mut(&id) else {
            return Ok(None);
        };
        slot.touch(stamp);
        let bytes = slot.bytes();
        if matches!(slot, Slot::Resident { .. }) {
            inner.lru.push(Reverse((stamp, id)));
        }
        Ok(Some(bytes))
    }

    pub fn digest(&self, id: u32) -> Result<Option<Digest>, Error> {
        let mut inner = self.inner()?;
        inner.stamp += 1;
        let stamp = inner.stamp;
        enum Outcome {
            Digest(Digest),
            Pending(Arc<dyn Payload>),
        }
        let (outcome, resident) = {
            let Some(slot) = inner.entries.get_mut(&id) else {
                return Ok(None);
            };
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
            Outcome::Digest(digest) => return Ok(Some(digest)),
            Outcome::Pending(payload) => payload,
        };
        let path = self.path();
        drop(inner);
        let mut sink = crate::digest::DigestWriter::new();
        pending.encode_to(&mut sink).map_err(|error| Error::Spill {
            path: path.clone(),
            detail: error.to_string(),
        })?;
        let digest = sink.finish();
        let mut inner = self.inner()?;
        if let Some(Slot::Resident {
            payload,
            digest: held,
            ..
        }) = inner.entries.get_mut(&id)
            && Arc::ptr_eq(payload, &pending)
            && held.is_none()
        {
            *held = Some(digest);
        }
        Ok(Some(digest))
    }

    pub fn release(&self, id: u32) {
        let mut inner = match self.inner() {
            Ok(inner) => inner,
            Err(error) => {
                grana_log::alert!("the spill store cannot release entry {id}: {error}");
                return;
            }
        };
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
        match self.inner() {
            Ok(inner) => StoreStats {
                resident: inner.resident,
                spilled: inner.spilled,
                entries: inner.entries.len(),
            },
            Err(error) => {
                grana_log::alert!("the spill store cannot report its stats: {error}");
                StoreStats::default()
            }
        }
    }

    fn drain(&self) -> Result<(), Error> {
        self.reclaim()?;
        let mut inner = self.inner()?;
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
            if let (Some(encoded), Some(digest)) = (held, digested) {
                inner.reseat(id, encoded, digest);
                inner.resident = inner.resident.saturating_sub(bytes);
                inner.spilled += encoded.length;
                continue;
            }
            inner.spilling.insert(id, bytes);
            pending += bytes;
            victims.push((id, payload));
        }
        drop(inner);
        let mut candidates: Vec<(u32, Arc<dyn Payload>, u64)> = Vec::new();
        {
            let mut inner = self.inner()?;
            while inner.reclaiming {
                inner = self.wait(inner)?;
            }
            for (id, payload) in victims {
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
                let bytes = payload.stored_bytes();
                candidates.push((id, payload, bytes));
            }
        }
        let total: u64 = candidates.iter().map(|(_, _, bytes)| *bytes).sum();
        let mut failure: Option<Error> = None;
        loop {
            let needed = {
                let inner = self.inner()?;
                inner.length.saturating_add(total)
            };
            if needed <= self.scratch_capacity() {
                break;
            }
            match self.ensure_scratch(needed) {
                Ok(_) => {}
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        if let Some(error) = failure {
            let mut inner = self.inner()?;
            for (id, _, _) in &candidates {
                if inner.entries.contains_key(id) {
                    inner.record(*id);
                }
            }
            return Err(error);
        }
        if candidates.is_empty() {
            return Ok(());
        }
        let Some(handle) = self.handle() else {
            let mut inner = self.inner()?;
            for (id, _, _) in &candidates {
                if inner.entries.contains_key(id) {
                    inner.record(*id);
                }
            }
            return Err(Error::Corrupt);
        };
        let path = self.path();
        let mut reserved: Vec<Reserved> = Vec::new();
        let end = {
            let mut inner = self.inner()?;
            while inner.reclaiming {
                inner = self.wait(inner)?;
            }
            for (id, payload, bytes) in candidates {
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
                    length: bytes,
                };
                inner.length += encoded.length;
                inner.copies += encoded.length;
                self.pending.fetch_add(1, Ordering::Relaxed);
                reserved.push(Reserved {
                    id,
                    payload,
                    encoded,
                });
            }
            inner.length
        };
        if let Err(error) = self.ensure_scratch(end) {
            let mut inner = self.inner()?;
            self.pending.fetch_sub(reserved.len(), Ordering::Relaxed);
            for item in reserved.iter().rev() {
                inner.vacate(item.encoded);
                if inner.entries.contains_key(&item.id) {
                    inner.record(item.id);
                }
            }
            return Err(error);
        }
        let mut batch = PendingBatch {
            store: self,
            remaining: reserved.len(),
            span: Encoded {
                offset: reserved.first().map_or(end, |item| item.encoded.offset),
                length: end
                    .saturating_sub(reserved.first().map_or(end, |item| item.encoded.offset)),
            },
        };
        let outcomes: Vec<std::io::Result<(Digest, u64)>> = reserved
            .par_iter()
            .map(|item| {
                let mut sink = SpillSink::new(Arc::clone(&handle), item.encoded.offset);
                match item.payload.encode_to(&mut sink) {
                    Ok(()) => Ok(sink.finish()),
                    Err(error) => Err(error),
                }
            })
            .collect();
        let mut inner = self.inner()?;
        let mut failure: Option<Error> = None;
        let mut orphaned: Vec<usize> = Vec::new();
        for (item, outcome, position) in reserved
            .iter()
            .zip(outcomes)
            .enumerate()
            .map(|(position, (item, outcome))| (item, outcome, position))
        {
            batch.remaining -= 1;
            self.pending.fetch_sub(1, Ordering::Relaxed);
            let digest = match outcome {
                Ok((digest, written)) if written == item.encoded.length => Some(digest),
                Ok((_, written)) => {
                    failure.get_or_insert(Error::Spill {
                        path: path.clone(),
                        detail: format!(
                            "the payload encoded {written} bytes but the store reserved {}",
                            item.encoded.length
                        ),
                    });
                    None
                }
                Err(error) => {
                    failure.get_or_insert(Error::Spill {
                        path: path.clone(),
                        detail: error.to_string(),
                    });
                    None
                }
            };
            let verified = matches!(
                inner.entries.get(&item.id),
                Some(Slot::Resident { encoded: None, .. })
            );
            let Some(digest) = digest.filter(|_| verified) else {
                orphaned.push(position);
                if inner.entries.contains_key(&item.id) {
                    inner.record(item.id);
                }
                continue;
            };
            let Some(Slot::Resident { bytes, .. }) = inner.entries.get(&item.id) else {
                continue;
            };
            let bytes = *bytes;
            inner.reseat(item.id, item.encoded, digest);
            inner.resident = inner.resident.saturating_sub(bytes);
            inner.spilled += item.encoded.length;
        }
        orphaned.sort_unstable();
        for index in orphaned.iter().rev() {
            inner.vacate(reserved[*index].encoded);
        }
        inner.compact();
        drop(inner);
        drop(batch);
        self.changed.notify_all();
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn reclaim(&self) -> Result<(), Error> {
        let mut inner = self.inner()?;
        if inner.reclaiming || self.pins.load(Ordering::Acquire) > 0 || self.handle().is_none() {
            return Ok(());
        }
        if inner.length <= self.budget.saturating_mul(RECLAIM_FACTOR)
            || inner.copies.saturating_mul(2) >= inner.length
        {
            return Ok(());
        }
        inner.reclaiming = true;
        while self.pending.load(Ordering::Acquire) > 0 {
            inner = self.wait(inner)?;
        }
        if self.pins.load(Ordering::Acquire) > 0 {
            inner.reclaiming = false;
            drop(inner);
            self.changed.notify_all();
            return Ok(());
        }
        let mut plan = inner
            .entries
            .iter()
            .filter_map(|(id, slot)| slot.encoded().map(|encoded| (*id, encoded)))
            .collect::<Vec<_>>();
        plan.sort_unstable_by_key(|(_, encoded)| encoded.offset);
        let handle = self.handle();
        let path = self.path();
        drop(inner);
        let mut cursor = 0u64;
        let mut outcome = Ok(());
        for (id, encoded) in plan {
            if encoded.offset != cursor {
                match &handle {
                    Some(handle) => {
                        if let Err(error) =
                            copy_range(handle, encoded.offset, cursor, encoded.length)
                        {
                            outcome = Err(Error::Spill {
                                path: path.clone(),
                                detail: error.to_string(),
                            });
                            break;
                        }
                    }
                    None => {
                        outcome = Err(Error::Corrupt);
                        break;
                    }
                }
            }
            match self.inner() {
                Ok(mut inner) => {
                    if let Some(slot) = inner.entries.get_mut(&id)
                        && slot.encoded() == Some(encoded)
                    {
                        slot.shift(encoded.offset, cursor);
                    }
                }
                Err(error) => {
                    outcome = Err(error);
                    break;
                }
            }
            cursor += encoded.length;
        }
        if outcome.is_ok() {
            outcome = self.scratch_shrink(cursor);
        }
        match self.inner() {
            Ok(mut inner) => {
                if outcome.is_ok() {
                    inner.length = cursor;
                }
                inner.reclaiming = false;
            }
            Err(error) => {
                outcome = Err(error);
            }
        }
        self.changed.notify_all();
        outcome
    }

    fn inner(&self) -> Result<MutexGuard<'_, Inner>, Error> {
        Ok(self.inner.lock()?)
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, Inner>) -> Result<MutexGuard<'a, Inner>, Error> {
        Ok(self.changed.wait(guard)?)
    }

    fn scratch(&self) -> MutexGuard<'_, Option<Scratch>> {
        self.scratch.lock_or_reset(|slot| {
            if slot.is_some() {
                grana_log::alert!(
                    "the spill scratch lock was poisoned by a panicked holder; the spill file is released"
                );
            }
            *slot = None;
        })
    }

    fn handle(&self) -> Option<Arc<File>> {
        self.scratch().as_ref().map(Scratch::handle)
    }

    fn path(&self) -> PathBuf {
        self.scratch()
            .as_ref()
            .map_or_else(PathBuf::new, |scratch| scratch.path().to_path_buf())
    }

    fn ensure_scratch(&self, bytes: u64) -> Result<Arc<File>, Error> {
        let mut guard = self.scratch();
        if guard.is_none() {
            *guard = Some(Scratch::acquire(bytes)?);
        } else if let Some(scratch) = guard.as_mut() {
            scratch.reserve(bytes)?;
        }
        match guard.as_ref() {
            Some(scratch) => Ok(scratch.handle()),
            None => Err(Error::Corrupt),
        }
    }

    fn scratch_capacity(&self) -> u64 {
        self.scratch().as_ref().map_or(0, Scratch::capacity)
    }

    fn scratch_shrink(&self, bytes: u64) -> Result<(), Error> {
        let mut guard = self.scratch();
        match guard.as_mut() {
            Some(scratch) => scratch.shrink(bytes),
            None => Ok(()),
        }
    }
}

pub struct SpilledWriter {
    store: Arc<SpillStore>,
    id: u32,
    encoded: Encoded,
    handle: Arc<File>,
    path: PathBuf,
    stamp: u64,
    written: u64,
    digester: Option<Digester>,
    done: bool,
}

impl SpilledWriter {
    pub fn store(&self) -> Arc<SpillStore> {
        Arc::clone(&self.store)
    }

    pub fn reader(&self) -> RangeReader {
        self.store.pins.fetch_add(1, Ordering::Relaxed);
        RangeReader {
            store: Arc::clone(&self.store),
            handle: Arc::clone(&self.handle),
            encoded: self.encoded,
            at: 0,
            pinned: true,
            transient: None,
        }
    }

    pub fn commit<T: Decode>(mut self) -> Result<StoreId<T>, Error> {
        self.publish()?;
        Ok(StoreId::new(self.id))
    }

    pub fn finish<T: Decode>(mut self) -> Result<StoreId<T>, Error> {
        if self.written != self.encoded.length {
            self.abort();
            return Err(Error::Corrupt);
        }
        let valid = {
            let mut source = self.reader();
            T::validate(&mut source)
        };
        if !valid {
            self.abort();
            return Err(Error::Corrupt);
        }
        self.publish()?;
        Ok(StoreId::new(self.id))
    }

    fn publish(&mut self) -> Result<(), Error> {
        if self.done || self.written != self.encoded.length {
            self.abort();
            return Err(Error::Corrupt);
        }
        let Some(digester) = self.digester.take() else {
            self.abort();
            return Err(Error::Corrupt);
        };
        let digest = digester.finish();
        {
            let mut inner = self.store.inner()?;
            inner.spilled += self.encoded.length;
            inner.entries.insert(
                self.id,
                Slot::Spilled {
                    encoded: self.encoded,
                    digest,
                    stamp: self.stamp,
                },
            );
        }
        self.store.pending.fetch_sub(1, Ordering::Release);
        self.done = true;
        self.store.changed.notify_all();
        Ok(())
    }

    fn abort(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        self.store.pending.fetch_sub(1, Ordering::Release);
        match self.store.inner() {
            Ok(mut inner) => {
                inner.vacate(self.encoded);
            }
            Err(error) => {
                grana_log::alert!("the spill writer cannot abort its reservation: {error}");
            }
        }
        self.store.changed.notify_all();
    }
}

impl Write for SpilledWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.done || self.written + bytes.len() as u64 > self.encoded.length {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "a spill writer holds exactly its reserved length",
            ));
        }
        Scratch::pwrite(&self.handle, self.encoded.offset + self.written, bytes).map_err(
            |error| {
                std::io::Error::new(
                    std::io::ErrorKind::StorageFull,
                    format!("{}: {error}", self.path.display()),
                )
            },
        )?;
        if let Some(digester) = self.digester.as_mut() {
            digester.update(bytes);
        }
        self.written += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for SpilledWriter {
    fn drop(&mut self) {
        self.abort();
    }
}

struct Digesting {
    inner: RangeReader,
    digester: Digester,
}

impl Read for Digesting {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.digester.update(&buffer[..read]);
        Ok(read)
    }
}

pub struct RangeReader {
    store: Arc<SpillStore>,
    handle: Arc<File>,
    encoded: Encoded,
    at: u64,
    pinned: bool,
    transient: Option<u32>,
}

impl Read for RangeReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.encoded.length.saturating_sub(self.at);
        let want = (buffer.len() as u64).min(remaining) as usize;
        if want == 0 {
            return Ok(0);
        }
        Scratch::pread(
            &self.handle,
            self.encoded.offset + self.at,
            &mut buffer[..want],
        )?;
        self.at += want as u64;
        Ok(want)
    }
}

impl Seek for RangeReader {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(offset) => self.at as i64 + offset,
            SeekFrom::End(offset) => self.encoded.length as i64 + offset,
        };
        if target < 0 || target as u64 > self.encoded.length {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "a range reader stays inside its entry",
            ));
        }
        self.at = target as u64;
        Ok(self.at)
    }
}

impl Drop for RangeReader {
    fn drop(&mut self) {
        if self.pinned {
            self.pinned = false;
            self.store.pins.fetch_sub(1, Ordering::Release);
            self.store.changed.notify_all();
        }
        if let Some(id) = self.transient {
            self.store.release(id);
        }
    }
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

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::io::Write;

    use super::*;

    struct Strict(u8);

    impl Payload for Strict {
        fn encode(&self) -> Vec<u8> {
            vec![self.0; 16]
        }

        fn encode_to(&self, sink: &mut dyn Write) -> std::io::Result<()> {
            sink.write_all(&self.encode())
        }

        fn stored_bytes(&self) -> u64 {
            16
        }

        fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
            self
        }
    }

    impl Decode for Strict {
        fn decode(bytes: &[u8]) -> Option<Self> {
            if bytes.len() == 16 && bytes.iter().all(|&byte| byte == 0x5a) {
                Some(Strict(0x5a))
            } else {
                None
            }
        }
    }

    #[test]
    fn dropping_an_unfinished_writer_releases_its_reservation() {
        let store = SpillStore::temporary(1 << 20).expect("the spill store is created");
        {
            let writer = store
                .spill_writer(16)
                .expect("the writer reserves its span");
            drop(writer);
        }
        assert_eq!(
            store.pending.load(Ordering::Relaxed),
            0,
            "the dropped writer releases its pending reservation"
        );
    }

    #[test]
    fn a_writer_that_fails_validation_releases_its_reservation() {
        let store = SpillStore::temporary(1 << 20).expect("the spill store is created");
        let mut writer = store
            .spill_writer(16)
            .expect("the writer reserves its span");
        writer
            .write_all(&[7; 16])
            .expect("the writer accepts its payload");
        let rejected = writer.finish::<Strict>();
        assert!(rejected.is_err(), "the invalid payload is rejected");
        assert_eq!(
            store.pending.load(Ordering::Relaxed),
            0,
            "the rejected writer releases its pending reservation"
        );
    }

    #[test]
    fn a_poisoned_inner_lock_cannot_strand_a_pending_reservation() {
        let store = SpillStore::temporary(1 << 20).expect("the spill store is created");
        let writer = store
            .spill_writer(16)
            .expect("the writer reserves its span");
        assert_eq!(store.pending.load(Ordering::Relaxed), 1);
        let poison = Arc::clone(&store);
        let panicked = std::thread::spawn(move || {
            let _guard = poison
                .inner
                .lock()
                .expect("the inner lock is available before poisoning");
            panic!("the holder poisons the lock on purpose");
        })
        .join();
        assert!(panicked.is_err(), "the poisoning thread panicked");
        drop(writer);
        assert_eq!(
            store.pending.load(Ordering::Relaxed),
            0,
            "the reservation is released even when the inner lock is poisoned"
        );
    }
}
