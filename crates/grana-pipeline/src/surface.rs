mod disk;
pub(crate) mod occupancy;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use grana_geometry::{Digest, MeshGeometry, PackedMesh};
use grana_object::{IntensityTable, ObjectId, ObjectIds, SurfaceSet, SurfaceStatistics};
use grana_scene::{Drifts, Scene};
use grana_store::{SPILL_BUDGET, SpillStore};
use grana_volume::ChannelInfo;

use crate::channels::Channels;
use crate::run::{SurfaceEvent, TraceRequest, trace};
use grana_i18n::Fault;

const RETAINED: usize = 4;
const RETAINED_BYTES: u64 = 512 << 20;

#[derive(Clone)]
pub struct Surface {
    channel: usize,
    time: u32,
    set: SurfaceSet,
}

impl Surface {
    fn of(channel: usize, time: u32, set: SurfaceSet) -> Self {
        Self { channel, time, set }
    }

    pub fn channel(&self) -> usize {
        self.channel
    }

    pub fn time(&self) -> u32 {
        self.time
    }

    pub fn surface_set(&self) -> &SurfaceSet {
        &self.set
    }

    pub fn objects(&self) -> &[SurfaceStatistics] {
        self.set.objects()
    }

    fn bytes(&self) -> u64 {
        self.set.bytes()
    }
}

pub fn wanted(scene: &Scene, channel: usize) -> bool {
    scene
        .traced_object(channel)
        .and_then(|set| scene.objects.get(set))
        .is_some_and(|set| scene.shown(set))
}

pub fn stamp(scene: &Scene) -> u64 {
    let level = scene.dataset.pyramid().level(0);
    let extent = level.extent();
    let basis = level.basis().matrix();
    let mut digest = Digest::new();
    for column in 0..3 {
        for value in basis.col(column).to_array() {
            digest.real(value);
        }
    }
    for value in level.origin() {
        digest.real(value);
    }
    for value in [extent.x(), extent.y(), extent.z()] {
        digest.mix(u64::from(value));
    }
    digest.mix(scene.drifts().digest());
    for mask in scene.mask_stamps() {
        digest.mix(mask);
    }
    digest.finish()
}

pub enum Outcome {
    Traced(Box<Surface>),
    Empty,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    memory_hits: u64,
    disk_hits: u64,
    traced: u64,
    occupancy_hits: u64,
    skipped_planes: u64,
}

impl CacheStats {
    pub fn memory_hits(self) -> u64 {
        self.memory_hits
    }

    pub fn disk_hits(self) -> u64 {
        self.disk_hits
    }

    pub fn traced(self) -> u64 {
        self.traced
    }

    pub fn occupancy_hits(self) -> u64 {
        self.occupancy_hits
    }

    pub fn skipped_planes(self) -> u64 {
        self.skipped_planes
    }
}

pub struct Cache {
    channels: Arc<Channels>,
    drifts: Drifts,
    stamp: u64,
    memory_hits: AtomicU64,
    disk_hits: AtomicU64,
    traced: AtomicU64,
    occupancy_hits: AtomicU64,
    skipped_planes: AtomicU64,
    held: RwLock<Held>,
    tracing: Mutex<()>,
    store: Arc<SpillStore>,
    disk: Option<disk::Store>,
}

#[derive(Default)]
struct Held {
    surfaces: Vec<Surface>,
    empty: HashSet<(usize, u32)>,
}

impl Cache {
    pub fn new(channels: Arc<Channels>, scene: &Scene) -> Result<Self, Fault> {
        Self::with_disk_cache(channels, scene, disk::default_root())
    }

    pub fn with_disk_cache(
        channels: Arc<Channels>,
        scene: &Scene,
        root: Option<PathBuf>,
    ) -> Result<Self, Fault> {
        let stamp = stamp(scene);
        let disk = match (channels.identity(), root.as_deref()) {
            (Some(namespace), Some(root)) => Some(disk::Store::open(root, namespace, stamp)?),
            _ => None,
        };
        Ok(Self {
            channels,
            drifts: scene.drifts().clone(),
            stamp,
            memory_hits: AtomicU64::new(0),
            disk_hits: AtomicU64::new(0),
            traced: AtomicU64::new(0),
            occupancy_hits: AtomicU64::new(0),
            skipped_planes: AtomicU64::new(0),
            held: RwLock::new(Held::default()),
            tracing: Mutex::new(()),
            store: SpillStore::temporary(SPILL_BUDGET)
                .map_err(|error| Fault::external(error.to_string()))?,
            disk,
        })
    }

    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    pub fn holds(&self, channels: &Arc<Channels>) -> bool {
        Arc::ptr_eq(&self.channels, channels)
    }

    pub fn statistics(&self) -> CacheStats {
        CacheStats {
            memory_hits: self.memory_hits.load(Ordering::Relaxed),
            disk_hits: self.disk_hits.load(Ordering::Relaxed),
            traced: self.traced.load(Ordering::Relaxed),
            occupancy_hits: self.occupancy_hits.load(Ordering::Relaxed),
            skipped_planes: self.skipped_planes.load(Ordering::Relaxed),
        }
    }

    pub fn peek(&self, channel: usize, time: u32) -> Option<Surface> {
        self.read().find(channel, time).cloned()
    }

    pub fn get(
        &self,
        channel: usize,
        time: u32,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Outcome, Fault> {
        let _sole = self
            .tracing
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(held) = self.peek(channel, time) {
            self.memory_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Outcome::Traced(Box::new(held)));
        }
        if self.read().empty(channel, time) {
            self.memory_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Outcome::Empty);
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(Outcome::Cancelled);
        }
        let level = self.channels.pyramid().level(0);
        let depth = level.extent().z();
        let source = match self.disk.is_some() {
            true => self.source_stamp(time, depth)?,
            false => None,
        };
        let context = self.context(channel);
        let key = source.map(|source| disk::Key {
            context,
            channel,
            time,
            source,
        });
        if let (Some(store), Some(key)) = (&self.disk, key) {
            match store.load(key) {
                Some(disk::Record::Surface {
                    mesh,
                    labels,
                    objects,
                    intensities,
                }) => {
                    let set = restore_set(
                        mesh,
                        labels,
                        objects,
                        intensities,
                        self.channels.pyramid().channel_count(),
                        &self.store,
                    )?;
                    let surface = Surface::of(channel, time, set);
                    let mut held = self.held.write().unwrap_or_else(|error| error.into_inner());
                    held.insert(surface.clone(), time);
                    self.disk_hits.fetch_add(1, Ordering::Relaxed);
                    return Ok(Outcome::Traced(Box::new(surface)));
                }
                Some(disk::Record::Empty) => {
                    let mut held = self.held.write().unwrap_or_else(|error| error.into_inner());
                    held.insert_empty(channel, time);
                    self.disk_hits.fetch_add(1, Ordering::Relaxed);
                    return Ok(Outcome::Empty);
                }
                None => {}
            }
        }
        let occupancy = key.and_then(|key| self.disk.as_ref()?.load_occupancy(key, depth));
        if let Some(planes) = occupancy.as_ref() {
            self.occupancy_hits.fetch_add(1, Ordering::Relaxed);
            self.skipped_planes.fetch_add(
                planes
                    .iter()
                    .filter(|plane| occupancy::empty(**plane))
                    .count() as u64,
                Ordering::Relaxed,
            );
        }
        let request = TraceRequest::new(
            channel,
            time,
            level,
            self.drifts.clone(),
            Arc::clone(&self.store),
            occupancy.map(Arc::from),
        );
        let mut traced = None;
        trace(&self.channels, request, cancel, &mut |event| match event {
            SurfaceEvent::Progress { done, total } => progress(done, total),
            SurfaceEvent::Occupancy { planes } => {
                if let (Some(store), Some(key)) = (&self.disk, key) {
                    store.save_occupancy(key, depth, &planes);
                }
            }
            SurfaceEvent::Surface { set } => traced = Some(set),
        })?;
        if cancel.load(Ordering::Relaxed) {
            return Ok(Outcome::Cancelled);
        }
        self.traced.fetch_add(1, Ordering::Relaxed);
        let Some(set) = traced else {
            if let (Some(store), Some(key)) = (&self.disk, key) {
                store.save_empty(key);
            }
            self.held
                .write()
                .unwrap_or_else(|error| error.into_inner())
                .insert_empty(channel, time);
            return Ok(Outcome::Empty);
        };
        if let (Some(store), Some(key)) = (&self.disk, key) {
            let mesh = set
                .geometry()
                .map_err(|error| Fault::external(error.to_string()))?;
            let labels = set
                .ids()
                .as_slice()
                .iter()
                .map(|id| id.raw())
                .collect::<Vec<_>>();
            store.save_surface(key, &mesh, &labels, set.objects(), set.intensities());
        }
        let surface = Surface::of(channel, time, set);
        let mut held = self.held.write().unwrap_or_else(|error| error.into_inner());
        held.insert(surface.clone(), time);
        Ok(Outcome::Traced(Box::new(surface)))
    }

    fn source_stamp(&self, time: u32, depth: u32) -> Result<Option<u64>, Fault> {
        let mut digest = Digest::new();
        for channel in 0..self.channels.stored_channels() {
            let Some(stamp) = self
                .channels
                .source_stamp(time, channel, 0..depth)
                .map_err(|error| Fault::external(error.to_string()))?
            else {
                return Ok(None);
            };
            digest.mix(stamp);
        }
        Ok(Some(digest.finish()))
    }

    fn context(&self, channel: usize) -> u64 {
        let mut digest = Digest::new();
        digest.mix(self.channels.layout().digest());
        digest.mix(channel as u64);
        if let Some(info) = self.channels.pyramid().channels().get(channel) {
            channel_info(info, &mut digest);
        }
        digest.finish()
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Held> {
        self.held.read().unwrap_or_else(|error| error.into_inner())
    }
}

fn restore_set(
    mesh: PackedMesh,
    labels: Vec<u32>,
    objects: Vec<SurfaceStatistics>,
    intensities: IntensityTable,
    channels: usize,
    store: &Arc<SpillStore>,
) -> Result<SurfaceSet, Fault> {
    let ids = labels
        .iter()
        .map(|label| ObjectId::from_raw(*label))
        .collect::<Option<Vec<_>>>()
        .and_then(ObjectIds::checked)
        .ok_or(Fault::CacheLabels)?;
    if intensities.channels() != channels {
        return Err(Fault::CacheChannels);
    }
    let geometry =
        MeshGeometry::paged(store, mesh).map_err(|error| Fault::external(error.to_string()))?;
    SurfaceSet::from_geometry(0, ids, geometry, objects, intensities)
        .map_err(|error| Fault::external(error.to_string()))?
        .ok_or(Fault::CacheMeasure)
}

fn channel_info(info: &ChannelInfo, digest: &mut Digest) {
    digest.mix(info.name().len() as u64);
    for byte in info.name().as_bytes() {
        digest.mix(u64::from(*byte));
    }
    for component in info.tint() {
        digest.real(component);
    }
    let statistics = info.statistics();
    digest.real(statistics.intensity().min());
    digest.real(statistics.intensity().max());
    digest.mix(u64::from(statistics.distinct()));
    digest.mix(u64::from(statistics.semantics().code()));
    digest.real(statistics.background());
    digest.mix(u64::from(info.format().code()));
    digest.flag(info.color_table().is_some());
    if let Some(table) = info.color_table() {
        digest.mix(table.colors().len() as u64);
        for color in table.colors() {
            for component in color {
                digest.real(*component);
            }
        }
    }
    digest.flag(info.no_data().is_some());
    if let Some(no_data) = info.no_data() {
        digest.mix(no_data.value().to_bits());
    }
}

impl Held {
    fn find(&self, channel: usize, time: u32) -> Option<&Surface> {
        self.surfaces
            .iter()
            .find(|held| held.channel() == channel && held.time() == time)
    }

    fn empty(&self, channel: usize, time: u32) -> bool {
        self.empty.contains(&(channel, time))
    }

    fn insert_empty(&mut self, channel: usize, time: u32) {
        self.empty.insert((channel, time));
    }

    fn insert(&mut self, surface: Surface, time: u32) {
        self.empty.remove(&(surface.channel(), surface.time()));
        self.surfaces
            .retain(|held| !(held.channel() == surface.channel() && held.time() == surface.time()));
        self.surfaces.push(surface);
        self.retain(time);
    }

    fn retain(&mut self, time: u32) {
        let mut counts: HashMap<usize, usize> = HashMap::new();
        let mut bytes = 0u64;
        let mut kept = Vec::with_capacity(self.surfaces.len());
        for surface in self.surfaces.iter().rev() {
            let current = surface.time() == time;
            let count = counts.entry(surface.channel()).or_default();
            let size = surface.bytes();
            if current || (*count < RETAINED && bytes + size <= RETAINED_BYTES) || kept.is_empty() {
                *count += 1;
                bytes += size;
                kept.push(surface.clone());
            }
        }
        kept.reverse();
        self.surfaces = kept;
    }
}

pub fn cache_root() -> Option<PathBuf> {
    disk::default_root()
}

pub fn clear_cache() -> std::io::Result<u64> {
    cache_root().map_or(Ok(0), |root| disk::clear(&root))
}

pub fn clear_cache_at(root: &Path) -> std::io::Result<u64> {
    disk::clear(root)
}
