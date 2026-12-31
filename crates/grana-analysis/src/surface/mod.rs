use grana_base::sync::Cancel;
mod assemble;
mod band;
mod bits;
mod cap;
mod cut;
mod detection;
mod distance;
mod edit;
mod emit;
mod label;
mod mask;
mod prepare;
mod seeded;
mod tile;

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use grana_base::fault::Fault;
use grana_core::{Intensity, Level, Pyramid, Region, VoxelData};
use grana_object::{SurfaceSet, TopologyGeometry};
use grana_store::SpillStore;

use crate::morphology::Element;
use grana_object::Mask;
use grana_object::Polarity;
use grana_object::SurfaceCut;
use grana_object::SurfaceParams;
use grana_object::Threshold;

use assemble::Assembler;
use detection::DetectionSource;
use distance::Distance;
pub use edit::{apply, merge, split};
use mask::SolidMask;
use seeded::FixedLabels;
use tile::{Tile, TileResult};

use crate::budget::Budget;
use crate::channel::ChannelSet;
use crate::detection::{Build as DetectionBuild, FieldMode, Plan as DetectionPlan};
use crate::schedule::Delivery;
use crate::work;

const TILE_SIDE: u32 = 96;
const TILE_Z_FLOOR: u32 = 8;
const DISTANCE_LIMIT: u32 = 12;
pub(super) const METRIC_SCALE: u32 = 64;

const DISTANCE_LIMIT_MAX: u32 = 48 * METRIC_SCALE;
const GRAIN_SUPPORT: f32 = 3.0;
const ANISOTROPY_LIMIT: u32 = 16;
const PAD_ALIGN: u32 = 8;
const FIELD_REACH: u32 = 2;
const SEED_SNAP: i64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeedPolicy {
    Unseeded,
    Strict,
    Sourced,
}

pub enum SurfaceScan {
    Cancelled,
    Empty,
    Set(Box<SurfaceSet>),
}

static INFLIGHT: AtomicUsize = AtomicUsize::new(0);

struct Inflight;

impl Inflight {
    fn enter() -> Self {
        INFLIGHT.fetch_add(1, Ordering::Relaxed);
        Self
    }

    fn count() -> usize {
        INFLIGHT.load(Ordering::Relaxed)
    }
}

impl Drop for Inflight {
    fn drop(&mut self) {
        INFLIGHT.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) const EMPTY: u32 = u32::MAX;
pub(crate) const REMOVED: f32 = 1.0e-3;

pub(crate) use crate::detection::Read;
pub(crate) type Measure<'a> =
    dyn Fn(usize, &[Range<u32>; 3]) -> Result<VoxelData, Fault> + Sync + 'a;

pub struct Sources<'a> {
    read: &'a Read<'a>,
    measure: &'a Measure<'a>,
    store: &'a Arc<SpillStore>,
}

impl<'a> Sources<'a> {
    pub fn new(read: &'a Read<'a>, measure: &'a Measure<'a>, store: &'a Arc<SpillStore>) -> Self {
        Self {
            read,
            measure,
            store,
        }
    }
}

#[derive(Default)]
pub struct SurfaceWorker {
    tiles: Vec<tile::TileScratch>,
    morph: Vec<mask::MorphScratch>,
}

impl SurfaceWorker {
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Node {
    pub(crate) parent: u32,
    pub(crate) reach: u32,
    pub(crate) voxels: u64,
    pub(crate) sum: [f64; 3],
    pub(crate) low: [u32; 3],
    pub(crate) high: [u32; 3],
    pub(crate) contact: u32,
    pub(crate) seed: u32,
    pub(crate) truncated: bool,
}

impl Node {
    fn new(reach: u32) -> Self {
        Self {
            parent: 0,
            reach,
            voxels: 0,
            sum: [0.0; 3],
            low: [u32::MAX; 3],
            high: [0; 3],
            contact: EMPTY,
            seed: EMPTY,
            truncated: false,
        }
    }
}

pub(super) struct Face {
    pub(super) origin: [u32; 2],
    pub(super) dims: [u32; 2],
    pub(super) labels: Vec<u32>,
    pub(super) reach: Vec<u32>,
}

impl Face {
    fn rebase(&mut self, base: u32) {
        for label in &mut self.labels {
            if *label != EMPTY {
                *label += base;
            }
        }
    }
}

pub(super) struct Gate<'a> {
    pub(super) region: [u32; 3],
    pub(super) limit: [u32; 3],
    pub(super) placement: Level,
    pub(super) roi: Option<&'a Mask>,
}

impl Gate<'_> {
    pub(super) fn admits(&self, voxel: [i64; 3]) -> bool {
        let inside = (0..3).all(|axis| {
            voxel[axis] >= i64::from(self.region[axis]) && voxel[axis] < i64::from(self.limit[axis])
        });
        if !inside {
            return false;
        }
        match self.roi {
            Some(roi) => roi.contains(self.placement.voxel_center(voxel.map(|value| value as f32))),
            None => true,
        }
    }
}

pub struct SurfaceBuilder {
    level_index: usize,
    channels: ChannelSet,
    extent: [u32; 3],
    placement: Level,
    intensity: Intensity,
    params: SurfaceParams,
    polarity: Polarity,
    threshold: f32,
    absolute: bool,
    region: [Range<u32>; 3],
    anchor: [i64; 3],
    tile: [u32; 3],
    tiles: [u32; 3],
    tile_count: usize,
    metric: [u32; 3],
    kernels: [Vec<f32>; 3],
    opening: Option<Element>,
    closing: Option<Element>,
    morph_reach: [u32; 3],
    seeds: Vec<[f32; 3]>,
    seed_policy: SeedPolicy,
}

impl SurfaceBuilder {
    pub fn new(
        level_index: usize,
        level: Level,
        params: SurfaceParams,
        channels: ChannelSet,
        region: Region,
        intensity: Intensity,
    ) -> Self {
        let extent = level.extent();
        let extent = [extent.x(), extent.y(), extent.z()];
        let spacing = level.spacing();
        let spacing = [spacing.x(), spacing.y(), spacing.z()];
        let region = region.voxel_range(level);
        let region = region.unwrap_or([0..0, 0..0, 0..0]);
        let narrowest = spacing.iter().copied().fold(f32::INFINITY, f32::min);
        let grain = crate::applied::grain(level.spacing(), params.grain());
        let metric = spacing.map(|value| {
            ((value / narrowest) * METRIC_SCALE as f32).round().clamp(
                METRIC_SCALE as f32,
                (ANISOTROPY_LIMIT * METRIC_SCALE) as f32,
            ) as u32
        });
        let kernels = grain.voxels().map(|sigma| match sigma > 0.0 {
            true => grana_core::gaussian(sigma, (GRAIN_SUPPORT * sigma).ceil() as usize),
            false => vec![1.0],
        });
        let opening = crate::applied::radius(level.spacing(), params.opening())
            .map(|radius| Element::new(level, radius));
        let closing = crate::applied::radius(level.spacing(), params.closing())
            .map(|radius| Element::new(level, radius));
        let morph_reach = [opening.as_ref(), closing.as_ref()]
            .into_iter()
            .flatten()
            .map(Element::reach)
            .fold([0; 3], |held, reach| {
                [0, 1, 2].map(|axis| held[axis].max(reach[axis]))
            });
        let anchor = [
            region[0].start as i64,
            region[1].start as i64,
            region[2].start as i64,
        ];
        let polarity = params.polarity();
        let threshold = match (params.threshold(), polarity) {
            (Threshold::Absolute(value), Polarity::Dark) => {
                intensity.min() + intensity.max() - value
            }
            (threshold, _) => threshold.value(),
        };
        Self {
            level_index,
            channels,
            extent,
            placement: level,
            intensity,
            params,
            polarity,
            threshold,
            absolute: params.threshold().is_absolute(),
            region,
            anchor,
            tile: [0; 3],
            tiles: [0; 3],
            tile_count: 0,
            metric,
            kernels,
            opening,
            closing,
            morph_reach,
            seeds: Vec::new(),
            seed_policy: SeedPolicy::Unseeded,
        }
    }

    pub(super) fn outside_value(&self) -> f32 {
        (-1.0f32).min(self.threshold - REMOVED * self.threshold.abs().max(1.0))
    }

    fn plan_tiles(&mut self, budget: Budget) {
        let plane = (self.region[0].end - self.region[0].start) as u64
            * (self.region[1].end - self.region[1].start) as u64;
        let slab = (budget.tile_bytes() / (work::SURFACE_TILE_BYTES_PER_VOXEL * plane.max(1)))
            .max(1) as u32;
        let tile_z = slab.clamp(TILE_Z_FLOOR, TILE_SIDE).div_ceil(TILE_Z_FLOOR) * TILE_Z_FLOOR;
        self.tile = [TILE_SIDE, TILE_SIDE, tile_z];
        self.recount();
    }

    fn recount(&mut self) {
        assert!(
            self.tile.iter().all(|side| *side > 0),
            "the surface tiles are planned before they are counted"
        );
        self.tiles = [0, 1, 2].map(|axis| {
            let count = self.region[axis].end - self.region[axis].start;
            count.div_ceil(self.tile[axis])
        });
        self.tile_count = self.tiles[0] as usize * self.tiles[1] as usize * self.tiles[2] as usize;
    }

    pub fn level(&self) -> usize {
        self.level_index
    }

    pub(super) fn tile_count(&self) -> usize {
        self.tile_count
    }

    pub(super) fn placement(&self) -> Level {
        self.placement
    }

    pub(super) fn dims(&self) -> [usize; 3] {
        [
            (self.region[0].end - self.region[0].start) as usize,
            (self.region[1].end - self.region[1].start) as usize,
            (self.region[2].end - self.region[2].start) as usize,
        ]
    }

    pub(super) fn metric(&self, axis: usize) -> u32 {
        self.metric[axis]
    }

    fn widest(&self) -> u32 {
        self.metric.iter().copied().max().expect("three axes exist")
    }

    pub(super) fn blocks(&self) -> [usize; 3] {
        let dims = self.dims();
        dims.map(|value| value.div_ceil(crate::local::BLOCK as usize))
    }

    pub(super) fn tile_position(&self, index: usize) -> [u32; 3] {
        let tiles = self.tiles;
        let x = index % tiles[0] as usize;
        let y = (index / tiles[0] as usize) % tiles[1] as usize;
        let z = index / (tiles[0] as usize * tiles[1] as usize);
        [x as u32, y as u32, z as u32]
    }

    pub(super) fn core_range(&self, index: usize) -> [Range<u32>; 3] {
        assert!(index < self.tile_count, "the tile index is in bounds");
        let position = self.tile_position(index);
        [0, 1, 2].map(|axis| {
            let first = u64::from(self.region[axis].start)
                + u64::from(position[axis]) * u64::from(self.tile[axis]);
            let start = u32::try_from(first).expect("a surface tile starts inside its region");
            let end =
                (first + u64::from(self.tile[axis])).min(u64::from(self.region[axis].end)) as u32;
            start..end
        })
    }

    pub(super) fn array_range(&self, index: usize, pad: [u32; 3]) -> [Range<u32>; 3] {
        let core = self.core_range(index);
        [0, 1, 2].map(|axis| {
            let start = core[axis].start.saturating_sub(pad[axis]);
            start
                ..core[axis]
                    .end
                    .saturating_add(pad[axis])
                    .min(self.extent[axis])
        })
    }

    pub(super) fn pad_morph(&self) -> [u32; 3] {
        self.morph_reach.map(|reach| align(reach + 1))
    }

    fn restrict(&mut self, roi: Option<&Mask>) -> bool {
        let Some(roi) = roi else {
            return true;
        };
        if roi.is_empty() {
            return false;
        }
        let bounds = roi.bounds();
        let mut region = self.region.clone();
        for axis in 0..3 {
            let limit = i64::from(self.extent[axis]);
            let start = bounds[axis]
                .start
                .clamp(0, limit)
                .max(i64::from(self.region[axis].start));
            let end = bounds[axis]
                .end
                .clamp(0, limit)
                .min(i64::from(self.region[axis].end));
            if end <= start {
                return false;
            }
            region[axis] = start as u32..end as u32;
        }
        self.region = region;
        self.anchor = [
            self.region[0].start as i64,
            self.region[1].start as i64,
            self.region[2].start as i64,
        ];
        true
    }

    pub(super) fn coverage(&self) -> [Range<u32>; 3] {
        [0, 1, 2].map(|axis| {
            let reach = radius(self, axis);
            self.region[axis].start.saturating_sub(reach)
                ..self.region[axis]
                    .end
                    .saturating_add(reach)
                    .min(self.extent[axis])
        })
    }

    pub(super) fn field_range(&self, core: &[Range<u32>; 3]) -> [Range<u32>; 3] {
        [0, 1, 2].map(|axis| {
            let start = core[axis].start.saturating_sub(FIELD_REACH);
            let end = core[axis]
                .end
                .saturating_add(FIELD_REACH)
                .min(self.extent[axis]);
            start..end
        })
    }

    pub(super) fn gate<'a>(&'a self, roi: Option<&'a Mask>) -> Gate<'a> {
        Gate {
            region: [
                self.region[0].start,
                self.region[1].start,
                self.region[2].start,
            ],
            limit: [self.region[0].end, self.region[1].end, self.region[2].end],
            placement: self.placement,
            roi,
        }
    }

    pub fn with_seeds(mut self, seeds: &[[f32; 3]], policy: SeedPolicy) -> Self {
        assert!(
            seeds
                .iter()
                .all(|seed| seed.iter().all(|value| value.is_finite())),
            "a surface seed point is finite"
        );
        self.seeds = seeds.to_vec();
        self.seed_policy = policy;
        self
    }

    fn landing(&self, solid: &SolidMask, seed: [f32; 3]) -> Option<[i64; 3]> {
        let centre = self
            .placement
            .voxel_of(seed)
            .map(|value| (value - 0.5).round() as i64);
        let step = [0, 1, 2].map(|axis| i64::from(self.metric(axis)));
        let mut nearest: Option<(i64, [i64; 3])> = None;
        for dz in -SEED_SNAP..=SEED_SNAP {
            for dy in -SEED_SNAP..=SEED_SNAP {
                for dx in -SEED_SNAP..=SEED_SNAP {
                    let voxel = [centre[0] + dx, centre[1] + dy, centre[2] + dz];
                    if !solid.get(voxel, self.anchor) {
                        continue;
                    }
                    let distance =
                        (dx * step[0]).pow(2) + (dy * step[1]).pow(2) + (dz * step[2]).pow(2);
                    if nearest.is_none_or(|(current, _)| distance < current) {
                        nearest = Some((distance, voxel));
                    }
                }
            }
        }
        nearest.map(|(_, voxel)| voxel)
    }

    fn seeds(&self, solid: &SolidMask) -> Result<Option<Vec<[i64; 3]>>, Fault> {
        if self.seed_policy == SeedPolicy::Unseeded || self.seeds.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let strict = self.seed_policy == SeedPolicy::Strict;
        let mut landed = Vec::with_capacity(self.seeds.len());
        let mut seen = std::collections::HashSet::new();
        for (index, seed) in self.seeds.iter().enumerate() {
            let Some(voxel) = self.landing(solid, *seed) else {
                if strict {
                    return Err(Fault::SeedMiss { seed: index + 1 });
                }
                continue;
            };
            if !seen.insert(voxel) {
                if strict {
                    return Err(Fault::SeedShared { seed: index + 1 });
                }
                continue;
            }
            landed.push(voxel);
        }
        Ok(Some(landed))
    }

    pub fn scan(
        mut self,
        budget: Budget,
        cancel: &Cancel,
        roi: Option<&Mask>,
        progress: &mut dyn FnMut(usize, usize),
        sources: Sources<'_>,
        worker: &mut SurfaceWorker,
    ) -> Result<SurfaceScan, Fault> {
        let _inflight = Inflight::enter();
        if !self.restrict(roi) {
            return Ok(SurfaceScan::Empty);
        }
        let mark = grana_base::log::memory::meter();
        grana_base::log::memory::reset_peak();
        let voxels = self
            .dims()
            .iter()
            .map(|value| *value as u64)
            .product::<u64>();
        let volume = budget.surface_volume(voxels);
        let Some(frame) = budget.surface_frame(volume) else {
            return Err(Fault::SurfaceMemory {
                volume,
                working: work::SURFACE_FRAME_FLOOR_BYTES,
                budget: budget.bytes(),
            });
        };
        self.plan_tiles(frame);
        let desired = frame.workers();
        let store = sources.store;
        let total = self.tile_count;
        let step = total * 2 + 1;
        let cover = self.coverage();
        let build = {
            let mut report = band(progress, step, 0, 35);
            DetectionPlan {
                cover: cover.clone(),
                kernels: &self.kernels,
                anchor: self.anchor,
                region: self.region.clone(),
                intensity: self.intensity,
                floor: 0.0,
                no_data: self.channels.no_data(self.channels.detection()),
                image_bytes: volume,
                field: if self.absolute {
                    FieldMode::Raw
                } else {
                    FieldMode::Auto
                },
                polarity: self.polarity,
                budget,
                cancel,
                read: sources.read,
            }
            .build(&mut report)?
        };
        let Some(DetectionBuild {
            image,
            field,
            threshold,
        }) = build
        else {
            return Ok(if cancel.cancelled() {
                SurfaceScan::Cancelled
            } else {
                SurfaceScan::Empty
            });
        };
        if let Some(threshold) = threshold {
            self.threshold = threshold.resolve(self.threshold);
        }
        let source = DetectionSource::new(&self, &cover, desired, cancel, &image);
        let Some(mask) = mask::build(&source, roi, progress, step, &field, &mut worker.morph)?
        else {
            return Ok(SurfaceScan::Cancelled);
        };
        let Some(seeds) = self.seeds(&mask.solid)? else {
            return Ok(SurfaceScan::Empty);
        };
        let fixed = if self.seed_policy != SeedPolicy::Unseeded && !seeds.is_empty() {
            match seeded::watershed(
                &image,
                &mask.solid,
                self.anchor,
                &cover,
                &seeds,
                cancel,
                self.intensity.min(),
            )? {
                Some(fixed) => Some(fixed),
                None => return Ok(SurfaceScan::Cancelled),
            }
        } else {
            None
        };
        let seeds = &seeds[..];
        let base = (DISTANCE_LIMIT * self.widest()).min(DISTANCE_LIMIT_MAX);
        let distance = Distance::build(&self, &mask.solid, desired);
        let ceiling = base * 4;
        let margin = distance.margin().ceil() as u32 + 1;
        let limit = (distance.reach().ceil() as u32)
            .saturating_add(margin)
            .clamp(base, ceiling);
        let pass = Pass::new(&self, limit, seeds, &distance, frame, fixed.as_ref());
        let window = frame.window(frame.worker_bytes() + work::SURFACE_FRAGMENT_BYTES);
        let workers = desired.min(pass.total().max(1));
        grana_base::info!(
            target: "grana::analysis",
            level = self.level_index,
            voxels,
            volume,
            working = frame.bytes(),
            tiles = total,
            window,
            "the surface detection plans its memory"
        );
        let topology = {
            let mut report = band(progress, step, 78, 100);
            let mut inputs = Inputs {
                cancel,
                progress: &mut report,
                measure: sources.measure,
                source: &source,
                solid: &mask.solid,
                field: mask.field,
                roi,
            };
            match run_pass(&pass, workers, window, &mut inputs, &mut worker.tiles)? {
                PassOutcome::Cancelled => return Ok(SurfaceScan::Cancelled),
                PassOutcome::Done(topology) => *topology,
            }
        };
        let measured = grana_base::log::memory::meter().since(mark);
        grana_base::info!(
            target: "grana::analysis",
            level = self.level_index,
            tiles = total,
            window,
            concurrent = Inflight::count(),
            allocations = measured.allocations,
            allocated = measured.allocated,
            live = measured.bytes,
            peak = measured.peak,
            "the surface detection reports its allocation"
        );
        let bytes = topology.encoded_bytes();
        let limit = grana_object::TOPOLOGY_BYTES_LIMIT;
        if bytes > limit {
            grana_base::warn!(
                target: "grana::analysis",
                bytes,
                limit,
                "the surface topology exceeds its storage budget and is not kept"
            );
            let Some(set) = cut::cut(
                &topology,
                self.params.cut(),
                &[],
                desired,
                Some(store),
                Some(cancel),
                self.seed_policy == SeedPolicy::Strict,
            )?
            else {
                return Ok(SurfaceScan::Empty);
            };
            progress(step, step);
            return Ok(SurfaceScan::Set(Box::new(set.without_topology())));
        }
        let topology = TopologyGeometry::paged(store, topology)
            .map_err(|error| Fault::external(error.to_string()))?;
        let loaded = topology
            .load()
            .map_err(|error| Fault::external(error.to_string()))?;
        let Some(set) = cut::cut(
            &loaded,
            self.params.cut(),
            &[],
            desired,
            Some(store),
            Some(cancel),
            self.seed_policy == SeedPolicy::Strict,
        )?
        else {
            return Ok(SurfaceScan::Empty);
        };
        progress(step, step);
        Ok(SurfaceScan::Set(Box::new(set.with_topology(topology))))
    }
}

pub fn surface_level(pyramid: &Pyramid, region: Region, budget: Budget) -> Result<usize, Fault> {
    pyramid
        .fit_level(region, budget.surface_voxels())
        .ok_or(Fault::SurfaceTooLarge)
}

pub fn recut(
    set: &SurfaceSet,
    spec: SurfaceCut,
    workers: usize,
    store: Option<&Arc<SpillStore>>,
) -> Result<Option<SurfaceSet>, Fault> {
    let Some(topology) = set.topology() else {
        return Ok(None);
    };
    let workers = crate::schedule::workers(workers);
    let loaded = topology
        .load()
        .map_err(|error| Fault::external(error.to_string()))?;
    let Some(cut) = cut::cut(&loaded, spec, set.removed(), workers, store, None, false)? else {
        return Ok(None);
    };
    let cut = cut.with_topology(topology.clone());
    Ok(Some(cut))
}

struct Pass<'a> {
    plan: &'a SurfaceBuilder,
    seeds: &'a [[i64; 3]],
    limit: u32,
    distance: &'a Distance,
    budget: Budget,
    fixed: Option<&'a FixedLabels>,
}

impl<'a> Pass<'a> {
    fn new(
        plan: &'a SurfaceBuilder,
        limit: u32,
        seeds: &'a [[i64; 3]],
        distance: &'a Distance,
        budget: Budget,
        fixed: Option<&'a FixedLabels>,
    ) -> Self {
        Self {
            plan,
            seeds,
            limit,
            distance,
            budget,
            fixed,
        }
    }

    fn total(&self) -> usize {
        self.plan.tile_count
    }

    fn pad(&self, index: usize) -> Result<[u32; 3], Fault> {
        let plan = self.plan;
        let bound = self
            .distance
            .bound(&plan.core_range(index))
            .min(self.limit / METRIC_SCALE);
        let mut reach = bound;
        loop {
            let pad = [0, 1, 2].map(|axis| align(reach + radius(plan, axis) + 1));
            let bytes = array_bytes(plan, index, pad);
            if bytes <= self.budget.worker_bytes() {
                return Ok(pad);
            }
            if reach == 0 {
                return Err(Fault::SurfaceTileMemory {
                    tile: index,
                    bytes,
                    budget: self.budget.worker_bytes(),
                });
            }
            reach = reach.saturating_sub(PAD_ALIGN);
        }
    }
}

fn radius(plan: &SurfaceBuilder, axis: usize) -> u32 {
    (plan.kernels[axis].len() / 2) as u32
}

fn array_bytes(plan: &SurfaceBuilder, index: usize, pad: [u32; 3]) -> u64 {
    let core = plan.core_range(index);
    let array = [0, 1, 2].map(|axis| {
        let size = (plan.region[axis].end - plan.region[axis].start) as u64;
        let span = u64::from(plan.tile[axis] + 2 * pad[axis]);
        size.min(span)
    });
    let field = plan
        .field_range(&core)
        .map(|range| u64::from(range.end - range.start));
    array.iter().product::<u64>() * work::SURFACE_TILE_BYTES_PER_VOXEL
        + field.iter().product::<u64>() * work::SURFACE_FIELD_BYTES_PER_VOXEL
}

enum PassOutcome {
    Done(Box<grana_object::SurfaceTopology>),
    Cancelled,
}

struct Inputs<'a> {
    cancel: &'a Cancel,
    progress: &'a mut dyn FnMut(usize, usize),
    measure: &'a Measure<'a>,
    source: &'a DetectionSource<'a>,
    solid: &'a SolidMask,
    field: &'a crate::local::Field,
    roi: Option<&'a Mask>,
}

fn run_pass(
    pass: &Pass<'_>,
    workers: usize,
    window: usize,
    inputs: &mut Inputs<'_>,
    states: &mut Vec<tile::TileScratch>,
) -> Result<PassOutcome, Fault> {
    let total = pass.total();
    let per_row = pass.plan.tiles[0] as usize * pass.plan.tiles[1] as usize;
    let stop = Cancel::new();
    let cancel = inputs.cancel;
    let measure = inputs.measure;
    let solid = inputs.solid;
    let field = inputs.field;
    let gate = pass.plan.gate(inputs.roi);
    let mut assembler = Assembler::new(pass);
    let mut assembled = 0usize;
    for row in 0..pass.plan.tiles[2] as usize {
        let row_start = row * per_row;
        let row_end = (row_start + per_row).min(total);
        let core = pass.plan.core_range(row_start)[2].clone();
        let cover = inputs.source.cover();
        let z = [
            core.start.saturating_sub(FIELD_REACH).max(cover[2].start),
            core.end.saturating_add(FIELD_REACH).min(cover[2].end),
        ];
        let detection = inputs
            .source
            .slab(z[0]..z[1])
            .expect("a surface pass reads the detection rows of its tiles");
        let count = row_end - row_start;
        let mut refused = false;
        let completed = crate::schedule::ordered_into(
            crate::schedule::Run {
                total: count,
                workers,
                cancel,
            },
            window,
            states,
            tile::TileScratch::default,
            |scratch, local, _| {
                let mut tile = Tile::new(pass, solid, field, &detection, &gate, scratch);
                Ok::<TileResult, Fault>(tile.run(row_start + local, cancel, &stop, measure))
            },
            |delivery| match delivery {
                Delivery::Progress { .. } => Ok(()),
                Delivery::Unit { index, value } => match value {
                    TileResult::Cancelled => {
                        stop.trigger();
                        refused = true;
                        Ok(())
                    }
                    TileResult::Failed(detail) => Err(detail),
                    TileResult::Finished(output) => {
                        if refused {
                            return Ok(());
                        }
                        assembler.push(row_start + index, *output)?;
                        assembled += 1;
                        if (assembled - 1).is_multiple_of(4) || assembled == total {
                            (inputs.progress)(total + assembled, total * 2 + 1);
                        }
                        Ok(())
                    }
                },
            },
        )?;
        if !completed || refused {
            return Ok(PassOutcome::Cancelled);
        }
    }
    Ok(PassOutcome::Done(Box::new(assembler.topology())))
}

fn halted(cancel: &Cancel, stop: &Cancel) -> bool {
    cancel.cancelled() || stop.cancelled()
}

pub(crate) fn find(nodes: &mut [Node], node: u32) -> u32 {
    let mut root = node;
    while nodes[root as usize].parent != root {
        root = nodes[root as usize].parent;
    }
    let mut current = node;
    while nodes[current as usize].parent != root {
        let next = nodes[current as usize].parent;
        nodes[current as usize].parent = root;
        current = next;
    }
    root
}

pub(super) fn band<'a>(
    report: &'a mut dyn FnMut(usize, usize),
    step: usize,
    from: usize,
    to: usize,
) -> impl FnMut(usize, usize) + 'a {
    let first = step * from / 100;
    let span = (step * to / 100).saturating_sub(first);
    move |done, units| {
        if let Some(share) = (done * span).checked_div(units.max(1)) {
            report(first + share, step);
        }
    }
}

pub(crate) struct Envelope {
    locations: Vec<usize>,
    boundaries: Vec<f64>,
}
impl Envelope {
    pub(crate) fn new() -> Self {
        Self {
            locations: Vec::new(),
            boundaries: Vec::new(),
        }
    }
}

fn parabola(line: &mut [f64], weight: f64, envelope: &mut Envelope) {
    let length = line.len();
    if length < 3 {
        return;
    }
    let Envelope {
        locations,
        boundaries,
    } = envelope;
    locations.clear();
    locations.resize(length, 0);
    boundaries.clear();
    boundaries.resize(length + 1, 0.0);
    let mut size = 0usize;
    boundaries[0] = f64::NEG_INFINITY;
    boundaries[1] = f64::INFINITY;
    for position in 1..length {
        let mut boundary = crossing(line, locations, size, position, weight);
        while size > 0 && boundary <= boundaries[size] {
            size -= 1;
            boundary = crossing(line, locations, size, position, weight);
        }
        size += 1;
        locations[size] = position;
        boundaries[size] = boundary;
        boundaries[size + 1] = f64::INFINITY;
    }
    let mut slot = 0usize;
    for position in 0..length {
        while boundaries[slot + 1] < position as f64 {
            slot += 1;
        }
        let distance = position as f64 - locations[slot] as f64;
        line[position] = weight * distance * distance + line[locations[slot]];
    }
}

fn crossing(
    line: &[f64],
    locations: &[usize],
    envelope: usize,
    position: usize,
    weight: f64,
) -> f64 {
    let anchor = locations[envelope];
    ((line[position] + weight * (position * position) as f64)
        - (line[anchor] + weight * (anchor * anchor) as f64))
        / (2.0 * weight * (position as f64 - anchor as f64))
}

fn align(value: u32) -> u32 {
    value.div_ceil(PAD_ALIGN) * PAD_ALIGN
}

pub(crate) use crate::detection::{dims_of, strides_of};
