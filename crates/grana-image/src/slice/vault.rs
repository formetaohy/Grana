use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use grana_store::Pages;
use grana_volume::{BrickGrid, Extent, Pyramid, VoxelData};
use rayon::prelude::*;

use crate::Error;
use crate::read::Read;
use crate::reader::Reader;
use crate::region;
use crate::slice::sparse::Sparse;
use crate::slice::store::{Shape, Store};
use crate::slice::{Key, Plane, mip, mix};

enum Control {
    Interrupted,
    Failed(Error),
}

enum Storage {
    Sparse(Sparse),
    Paged(Option<Store>),
}

impl Storage {
    fn disk(&self) -> Option<&Store> {
        match self {
            Self::Sparse(_) => None,
            Self::Paged(store) => store.as_ref(),
        }
    }
}

pub(crate) struct Vault {
    reader: Reader,
    storage: Storage,
    identity: Arc<crate::identity::IdentityCell>,
    stamps: StampMemo,
    reuse: Reuse,
}

impl Vault {
    pub(crate) fn new(
        reader: Reader,
        identity: Arc<crate::identity::IdentityCell>,
        cache: Option<&Path>,
        pyramid: &Pyramid,
    ) -> Result<Self, Error> {
        let storage = match Sparse::open(&reader, pyramid)? {
            Some(sparse) => Storage::Sparse(sparse),
            None => Storage::Paged(cache.map(Store::open).transpose()?),
        };
        Ok(Self {
            reader,
            storage,
            identity,
            stamps: StampMemo::default(),
            reuse: Reuse::default(),
        })
    }

    pub(crate) fn mask(&self, level: usize) -> Option<&[u64]> {
        match &self.storage {
            Storage::Sparse(sparse) => Some(sparse.hollow(level)),
            Storage::Paged(_) => None,
        }
    }

    pub(crate) fn reader(&self) -> &Reader {
        &self.reader
    }

    pub(crate) fn window(&self, pyramid: &Pyramid, read: Read<'_>) -> Result<VoxelData, Error> {
        let Read {
            time,
            level,
            channel,
            ranges,
            fill,
        } = read;
        let info = pyramid.levels().get(level).ok_or_else(|| Error::Resolved {
            detail: "the requested resolution level does not exist".to_string(),
        })?;
        let extent = info.extent();
        let clipped = clip(ranges, extent);
        if clipped.iter().any(|range| range.start >= range.end) {
            return region::allocate(fill, ranges);
        }
        if let Storage::Sparse(sparse) = &self.storage {
            return sparse.read(read, &clipped);
        }
        if level < pyramid.stored() {
            let held = self.reader.read_region(level, time, channel, &clipped)?;
            if [0, 1, 2].iter().all(|axis| clipped[*axis] == ranges[*axis]) {
                return Ok(held);
            }
            let mut out = region::allocate(fill, ranges)?;
            place_box(&mut out, ranges, &clipped, &held);
            return Ok(out);
        }
        let mut out = region::allocate(fill, ranges)?;
        let rows = clipped[2].clone();
        let namespace = self.identity.namespace();
        if rows.len() == 1 {
            let plane = self.plane(pyramid, key(namespace, time, level, channel, rows.start))?;
            region::copy_plane(
                &mut out,
                ranges,
                plane.data(),
                [plane.width(), plane.height()],
                [clipped[0].clone(), clipped[1].clone()],
                rows.start,
            );
            return Ok(out);
        }
        let planes = rows
            .clone()
            .into_par_iter()
            .map(|z| self.plane(pyramid, key(namespace, time, level, channel, z)))
            .collect::<Result<Vec<_>, Error>>()?;
        place(
            &mut out,
            ranges,
            &planes,
            [clipped[0].clone(), clipped[1].clone()],
        );
        Ok(out)
    }

    fn plane(&self, pyramid: &Pyramid, key: Key) -> Result<Arc<Plane>, Error> {
        if let Some(held) = planes().fetch(&key) {
            self.reuse.reused();
            return Ok(held);
        }
        let built = self.derive(pyramid, key)?;
        self.reuse.built();
        Ok(planes().publish(key, built))
    }

    pub(crate) fn reuse(&self) -> PlaneReuse {
        self.reuse.snapshot()
    }

    pub(crate) fn materialize(
        &self,
        pyramid: &Pyramid,
        mut time: u32,
        target: &(dyn Fn() -> u32 + Send + Sync),
        stop: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<bool, Error> {
        if matches!(self.storage, Storage::Sparse(_)) {
            return Ok(true);
        }
        let namespace = self.identity.namespace();
        let count = pyramid.channel_count();
        loop {
            let mut fresh = false;
            'pass: for level in pyramid.stored()..pyramid.level_count() {
                let depth = pyramid.level(level).extent().z();
                for channel in 0..count {
                    if stop() {
                        return Ok(false);
                    }
                    let outcome = (0..depth).into_par_iter().try_for_each(|z| {
                        if stop() || target() != time {
                            return Err(Control::Interrupted);
                        }
                        self.plane(pyramid, key(namespace, time, level, channel, z))
                            .map(|_| ())
                            .map_err(Control::Failed)
                    });
                    match outcome {
                        Ok(()) => {}
                        Err(Control::Interrupted) => {
                            if stop() {
                                return Ok(false);
                            }
                            time = target();
                            fresh = true;
                            break 'pass;
                        }
                        Err(Control::Failed(error)) => return Err(error),
                    }
                }
            }
            if fresh {
                continue;
            }
            let desired = target();
            if desired == time {
                return Ok(true);
            }
            time = desired;
        }
    }

    fn derive(&self, pyramid: &Pyramid, key: Key) -> Result<Plane, Error> {
        let level = key.level as usize;
        let channel = pyramid
            .channels()
            .get(key.channel as usize)
            .ok_or_else(|| Error::Resolved {
                detail: "the requested channel does not exist".to_string(),
            })?;
        let extent = pyramid
            .levels()
            .get(level)
            .ok_or_else(|| Error::Resolved {
                detail: "the requested resolution level does not exist".to_string(),
            })?
            .extent();
        if level < pyramid.stored() {
            let data = self
                .reader
                .read_plane(level, key.time, key.channel as usize, key.z)?;
            return Ok(Plane::new(extent.x(), extent.y(), data));
        }
        let shape = Shape {
            width: extent.x(),
            height: extent.y(),
            format: channel.format(),
        };
        let stamp = self.stamp(pyramid, key)?;
        if let (Some(store), Some(stamp)) = (self.storage.disk(), stamp)
            && let Some(data) = store.load(key, shape, stamp)
        {
            self.reuse.disk(data.bytes());
            return Ok(Plane::new(extent.x(), extent.y(), data));
        }
        let child = pyramid.level(level - 1).extent();
        let halved_z = extent.z() < child.z();
        let lowered =
            key.with_level(key.level - 1)
                .with_z(if halved_z { 2 * key.z } else { key.z });
        let (lower, upper) = if halved_z {
            let uppered = key
                .with_level(key.level - 1)
                .with_z((2 * key.z + 1).min(child.z() - 1));
            let (lower, upper) = rayon::join(
                || self.plane(pyramid, lowered),
                || self.plane(pyramid, uppered),
            );
            (lower?, Some(upper?))
        } else {
            (self.plane(pyramid, lowered)?, None)
        };
        let held = mip::reduce(
            &lower,
            upper.as_deref(),
            extent.x(),
            extent.y(),
            channel.semantics().reduction(),
            channel.fill(),
        );
        self.reuse.computed(held.data().bytes());
        if let (Some(store), Some(stamp)) = (self.storage.disk(), stamp) {
            store.save(key, shape, stamp, held.data());
        }
        Ok(held)
    }

    fn stamp(&self, pyramid: &Pyramid, key: Key) -> Result<Option<u64>, Error> {
        self.stamp_range(
            pyramid,
            key.time,
            key.level as usize,
            key.channel as usize,
            key.z..key.z.saturating_add(1),
        )
    }

    pub(crate) fn stamp_range(
        &self,
        pyramid: &Pyramid,
        time: u32,
        level: usize,
        channel: usize,
        z: Range<u32>,
    ) -> Result<Option<u64>, Error> {
        if level >= pyramid.level_count() {
            return Err(Error::Resolved {
                detail: "the requested resolution level does not exist".to_string(),
            });
        }
        let source = level.min(pyramid.stored().saturating_sub(1));
        let mut factor = 1u32;
        for step in source..level {
            if pyramid.level(step + 1).extent().z() < pyramid.level(step).extent().z() {
                factor = factor.saturating_mul(2);
            }
        }
        let extent = pyramid.level(source).extent();
        let start = z.start.saturating_mul(factor);
        let end = z.end.saturating_mul(factor).min(extent.z());
        let mut fold = None;
        for plane in start..end {
            let key = (
                u32::try_from(source).expect("a pyramid holds fewer than 4G levels"),
                time,
                u32::try_from(channel).expect("a pyramid holds fewer than 4G channels"),
                plane,
            );
            let stamp = self.stamps.plane(key, || {
                self.reader.stamp(source, time, channel, plane..plane + 1)
            })?;
            let Some(stamp) = stamp else {
                return Ok(None);
            };
            fold = Some(match fold {
                None => stamp,
                Some(held) => mix(held, &stamp.to_le_bytes()),
            });
        }
        Ok(fold)
    }

    pub(crate) fn load_hollow(
        &self,
        pyramid: &Pyramid,
        level: usize,
        time: u32,
    ) -> Result<Option<Vec<u64>>, Error> {
        if let Some(mask) = self.mask(level) {
            return Ok((time == 0).then(|| mask.to_vec()));
        }
        let Some(store) = self.storage.disk() else {
            return Ok(None);
        };
        let namespace = self.identity.namespace();
        let level_key = level_key(level);
        if !store.has_hollow(namespace, level_key, time) {
            return Ok(None);
        }
        let Some(stamp) = self.hollow_stamp(pyramid, level, time)? else {
            return Ok(None);
        };
        let expected = BrickGrid::new(pyramid.level(level).extent())
            .count()
            .div_ceil(64);
        Ok(store.load_hollow(namespace, level_key, time, stamp, expected))
    }

    pub(crate) fn save_hollow(
        &self,
        pyramid: &Pyramid,
        level: usize,
        time: u32,
        words: &[u64],
    ) -> Result<(), Error> {
        let Some(store) = self.storage.disk() else {
            return Ok(());
        };
        let Some(stamp) = self.hollow_stamp(pyramid, level, time)? else {
            return Ok(());
        };
        let grid = BrickGrid::new(pyramid.level(level).extent());
        let expected = grid.count().div_ceil(64);
        assert!(
            words.len() <= expected,
            "a hollow grid for level {level} holds at most {expected} words, got {}",
            words.len()
        );
        let mut padded = vec![0u64; expected];
        padded[..words.len()].copy_from_slice(words);
        let excess = expected * 64 - grid.count();
        if excess > 0
            && let Some(last) = padded.last_mut()
        {
            *last &= (1u64 << (64 - excess)) - 1;
        }
        store.save_hollow(
            self.identity.namespace(),
            level_key(level),
            time,
            stamp,
            grid.count() as u64,
            &padded,
        );
        Ok(())
    }

    fn hollow_stamp(
        &self,
        pyramid: &Pyramid,
        level: usize,
        time: u32,
    ) -> Result<Option<u64>, Error> {
        let mut value = mix(0xcbf2_9ce4_8422_2325, b"grana-hollow");
        value = mix(value, &pyramid.digest().to_le_bytes());
        let depth = pyramid.level(level).extent().z();
        for channel in 0..pyramid.channel_count() {
            let Some(stamp) = self.stamp_range(pyramid, time, level, channel, 0..depth)? else {
                return Ok(None);
            };
            value = mix(value, &stamp.to_le_bytes());
        }
        Ok(Some(value ^ (value >> 31)))
    }
}

fn level_key(level: usize) -> u32 {
    u32::try_from(level).expect("a pyramid holds fewer than 4G levels")
}

#[derive(Default)]
struct StampMemo {
    held: Mutex<HashMap<(u32, u32, u32, u32), u64>>,
}

impl StampMemo {
    fn plane(
        &self,
        key: (u32, u32, u32, u32),
        probe: impl FnOnce() -> Result<Option<u64>, Error>,
    ) -> Result<Option<u64>, Error> {
        let held = {
            let memo = self
                .held
                .lock()
                .expect("the stamp memo lock was poisoned by a panicked holder");
            memo.get(&key).copied()
        };
        if let Some(stamp) = held {
            return Ok(Some(stamp));
        }
        let stamp = probe()?;
        if let Some(stamp) = stamp {
            self.held
                .lock()
                .expect("the stamp memo lock was poisoned by a panicked holder")
                .insert(key, stamp);
        }
        Ok(stamp)
    }
}

#[derive(Default)]
pub(crate) struct Reuse {
    hits: AtomicU64,
    built: AtomicU64,
    disk: AtomicU64,
    computed: AtomicU64,
}

impl Reuse {
    fn reused(&self) {
        self.hits.fetch_add(1, Ordering::Relaxed);
    }

    fn built(&self) {
        self.built.fetch_add(1, Ordering::Relaxed);
    }

    fn disk(&self, bytes: u64) {
        self.disk.fetch_add(bytes, Ordering::Relaxed);
    }

    fn computed(&self, bytes: u64) {
        self.computed.fetch_add(bytes, Ordering::Relaxed);
    }

    fn snapshot(&self) -> PlaneReuse {
        PlaneReuse {
            hits: self.hits.load(Ordering::Relaxed),
            built: self.built.load(Ordering::Relaxed),
            disk_bytes: self.disk.load(Ordering::Relaxed),
            computed_bytes: self.computed.load(Ordering::Relaxed),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaneReuse {
    pub hits: u64,
    pub built: u64,
    pub disk_bytes: u64,
    pub computed_bytes: u64,
}

impl PlaneReuse {
    pub fn served(self) -> u64 {
        self.hits + self.built
    }

    pub fn reuse_rate(self) -> f64 {
        let served = self.served();
        if served == 0 {
            0.0
        } else {
            self.hits as f64 / served as f64
        }
    }

    pub fn delta(self, before: Self) -> Self {
        Self {
            hits: self.hits.saturating_sub(before.hits),
            built: self.built.saturating_sub(before.built),
            disk_bytes: self.disk_bytes.saturating_sub(before.disk_bytes),
            computed_bytes: self.computed_bytes.saturating_sub(before.computed_bytes),
        }
    }
}

pub(crate) const PLANE_CACHE: u64 = 1 << 30;

fn planes() -> &'static Pages<Key, Plane, Error> {
    static PLANES: OnceLock<Pages<Key, Plane, Error>> = OnceLock::new();
    PLANES.get_or_init(|| Pages::new(PLANE_CACHE, Plane::bytes))
}

fn key(namespace: u64, time: u32, level: usize, channel: usize, z: u32) -> Key {
    Key {
        namespace,
        level: u32::try_from(level).expect("a pyramid holds fewer than 4G levels"),
        time,
        channel: u32::try_from(channel).expect("a pyramid holds fewer than 4G channels"),
        z,
    }
}

fn place_box(
    out: &mut VoxelData,
    ranges: &[Range<u32>; 3],
    clipped: &[Range<u32>; 3],
    source: &VoxelData,
) {
    let source_dims = [
        clipped[0].end - clipped[0].start,
        clipped[1].end - clipped[1].start,
        clipped[2].end - clipped[2].start,
    ];
    let origin = [clipped[0].start, clipped[1].start, clipped[2].start];
    region::copy_region(out, ranges, source, source_dims, origin);
}

fn place(
    out: &mut VoxelData,
    ranges: &[Range<u32>; 3],
    planes: &[Arc<Plane>],
    columns: [Range<u32>; 2],
) {
    let dims = [
        ranges[0].end - ranges[0].start,
        ranges[1].end - ranges[1].start,
    ];
    let x = ranges[0].start.max(columns[0].start)..ranges[0].end.min(columns[0].end);
    let y = ranges[1].start.max(columns[1].start)..ranges[1].end.min(columns[1].end);
    if x.start >= x.end || y.start >= y.end {
        return;
    }
    let first = ranges[2].start;
    macro_rules! place {
        ($($variant:ident),*) => {
            match out {
                $(
                    VoxelData::$variant(target) => target
                        .par_chunks_mut(dims[0] as usize * dims[1] as usize)
                        .zip(planes)
                        .enumerate()
                        .for_each(|(offset, (slab, plane))| {
                            let z = first + offset as u32;
                            let VoxelData::$variant(source) = plane.data() else {
                                panic!("a plane carries the format of the volume it serves");
                            };
                            region::plane_rows(region::PlaneRows {
                                out: slab,
                                out_dims: [dims[0], dims[1], 1],
                                out_origin: [ranges[0].start, ranges[1].start, z],
                                source,
                                source_dims: [plane.width(), plane.height()],
                                x: &x,
                                y: &y,
                                z,
                            });
                        }),
                )*
            }
        };
    }
    place!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64);
}

fn clip(ranges: &[Range<u32>; 3], extent: Extent) -> [Range<u32>; 3] {
    let limits = [extent.x(), extent.y(), extent.z()];
    [0, 1, 2].map(|axis| {
        let start = ranges[axis].start.min(limits[axis]);
        let end = ranges[axis].end.min(limits[axis]);
        start..end
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::StampMemo;
    use crate::Error;

    #[test]
    fn a_probed_plane_stamp_is_reused_within_the_session() {
        let probes = AtomicUsize::new(0);
        let memo = StampMemo::default();
        let key = (0, 0, 0, 7);
        for _ in 0..3 {
            let stamp = memo
                .plane(key, || {
                    probes.fetch_add(1, Ordering::Relaxed);
                    Ok(Some(41))
                })
                .expect("a present plane carries a stamp");
            assert_eq!(stamp, Some(41));
        }
        assert_eq!(
            probes.load(Ordering::Relaxed),
            1,
            "one probe serves every derived level over the plane"
        );
    }

    #[test]
    fn an_unstampable_plane_is_probed_again() {
        let probes = AtomicUsize::new(0);
        let memo = StampMemo::default();
        for _ in 0..2 {
            let stamp = memo
                .plane((0, 0, 0, 3), || {
                    probes.fetch_add(1, Ordering::Relaxed);
                    Ok(None)
                })
                .expect("an unstampable plane carries no stamp");
            assert_eq!(stamp, None);
        }
        assert_eq!(
            probes.load(Ordering::Relaxed),
            2,
            "an absent stamp is never memoized"
        );
    }

    #[test]
    fn reuse_counters_accumulate_and_delta() {
        let reuse = super::Reuse::default();
        assert_eq!(reuse.snapshot(), super::PlaneReuse::default());
        assert_eq!(reuse.snapshot().reuse_rate(), 0.0);
        reuse.reused();
        reuse.reused();
        reuse.built();
        reuse.disk(100);
        reuse.computed(40);
        let held = reuse.snapshot();
        assert_eq!(
            held.served(),
            3,
            "two hits and one build serve three fetches"
        );
        assert!(
            (held.reuse_rate() - 2.0 / 3.0).abs() < 1.0e-9,
            "two of three fetches reuse a resident plane"
        );
        assert_eq!(held.disk_bytes, 100);
        assert_eq!(held.computed_bytes, 40);
        assert_eq!(
            held.delta(held),
            super::PlaneReuse::default(),
            "a snapshot holds no reuse against itself"
        );
        reuse.built();
        let later = reuse.snapshot();
        assert_eq!(later.delta(held).built, 1);
    }

    #[test]
    fn a_failed_probe_is_not_memoized() {
        let memo = StampMemo::default();
        let key = (0, 0, 0, 5);
        let failed = memo.plane(key, || {
            Err(Error::Resolved {
                detail: "the probe failed".to_string(),
            })
        });
        assert!(failed.is_err(), "a probe failure surfaces at the probe");
        let stamp = memo
            .plane(key, || Ok(Some(9)))
            .expect("a retry probes again");
        assert_eq!(stamp, Some(9));
    }
}
