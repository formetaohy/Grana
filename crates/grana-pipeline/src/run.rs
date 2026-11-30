use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::channels::Channels;
use grana_analysis::local::field_bytes;
use grana_analysis::{
    Budget, ChannelSet, ColocScan, ColocScanConfig, FilamentScan, ObjectColocScan, ObjectShape,
    RelationRun, SeedPolicy, Sources, SpotScanner, SurfaceBuilder, SurfaceScan, coloc_sampling,
    filament_level, relate_frames, spot_level, surface_level,
};
use grana_measure::{ColocPair, ColocSettings, ObjectColoc, ObjectColocValue};
use grana_object::{LabelRaster, ObjectIdSource, Roi, SurfaceSet};
use grana_scene::{Drift, Drifts, ObjectFrame, ObjectParams, ObjectSource};
use grana_store::SpillStore;
use grana_volume::VoxelData;
use grana_warp::Warp;

use crate::event::Event;

mod calibration;
mod domain;
mod edit;
mod fiducial;
mod frames;
mod grow;
mod import;
mod interop;
mod labelled;
mod level;
mod localization;
mod localization_cluster;
mod localization_drift;
mod localization_image;
mod localization_report;
mod localization_window;
mod mask;
mod segment;
mod trace;

pub use self::calibration::calibrate;
use self::domain::Domain;
pub use self::edit::edit;
pub use self::fiducial::{FiducialChannel, FiducialRequest, fiducial};
use self::frames::Notice;
use self::frames::frames as pipeline;
pub use self::grow::{GrowRequest, grow};
pub use self::import::{ImportRequest, import};
pub use self::interop::{InteropRequest, interop};
pub use self::localization::{LocalizationRequest, localization};
pub use self::localization_cluster::{LocalizationClusterRequest, localization_cluster};
pub use self::localization_drift::{LocalizationDriftRequest, localization_drift};
pub use self::localization_image::{
    CompositionSource, LocalizationCompositionRequest, LocalizationImageRequest,
    localization_composition, localization_image, localization_overlay,
};
pub use self::localization_report::{LocalizationReportRequest, localization_report};
pub use self::localization_window::LocalizationWindow;
pub use self::mask::{MaskRequest, mask};
pub use self::segment::{SegmentRequest, segment};
pub use self::trace::{SurfaceEvent, TraceRequest, trace};

pub type EditedFrame = (u32, Option<Arc<ObjectFrame>>);

const MINIMUM_AGREEMENT: f32 = 0.1;

const FILAMENT_VOXEL_BYTES: u64 = 12;

fn voxel_count(level: grana_volume::Level, region: grana_volume::Region) -> u64 {
    region.voxel_range(level).map_or(0, |ranges| {
        ranges
            .iter()
            .map(|range| u64::from(range.end - range.start))
            .product()
    })
}

fn install<'a>(
    ids: &'a ObjectIdSource,
    sink: &'a mut dyn FnMut(Event),
) -> impl FnMut(Notice<ObjectFrame>) + 'a {
    move |notice| match notice {
        Notice::Progress { frame, done, total } => sink(Event::Progress {
            time: frame,
            done,
            total,
        }),
        Notice::Frame { frame, value } => sink(Event::Frame {
            time: frame,
            frame: value.committed(ids),
        }),
    }
}

pub struct DetectSources {
    pub roi: Option<Roi>,
    pub drifts: Drifts,
    pub budget: Budget,
    pub store: Arc<SpillStore>,
    pub ids: ObjectIdSource,
}

pub struct DetectRequest {
    channel: usize,
    ids: ObjectIdSource,
    params: ObjectParams,
    region: grana_volume::Region,
    roi: Option<Roi>,
    seeds: Vec<Vec<[f32; 3]>>,
    seed_policy: SeedPolicy,
    drifts: Drifts,
    budget: Budget,
    store: Arc<SpillStore>,
}

impl DetectRequest {
    pub fn new(
        channel: usize,
        params: ObjectParams,
        region: grana_volume::Region,
        sources: DetectSources,
    ) -> Self {
        Self {
            channel,
            ids: sources.ids,
            params,
            region,
            roi: sources.roi,
            seeds: Vec::new(),
            seed_policy: SeedPolicy::Unseeded,
            drifts: sources.drifts,
            budget: sources.budget,
            store: sources.store,
        }
    }

    pub fn ids(&self) -> &ObjectIdSource {
        &self.ids
    }

    pub fn with_seeds(mut self, seeds: Vec<Vec<[f32; 3]>>, policy: SeedPolicy) -> Self {
        self.seeds = seeds;
        self.seed_policy = policy;
        self
    }
}

pub fn detect(
    reader: &Channels,
    request: DetectRequest,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) -> Result<(), String> {
    match request.params {
        ObjectParams::Spots(params) => spots(reader, params, request, cancel, sink),
        ObjectParams::Surfaces(params) => surfaces(reader, params, request, cancel, sink),
        ObjectParams::Filaments(params) => filaments(reader, params, request, cancel, sink),
        ObjectParams::Cells(_) => Err("cells grow from a nucleus object set".to_string()),
    }
}

pub fn tracks(
    frames: Vec<Vec<grana_object::TrackDetection>>,
    params: grana_object::TrackParams,
    spacing: grana_volume::Spacing,
    frame_interval: f32,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) {
    let total = frames.len();
    sink(Event::Progress {
        time: 0,
        done: 0,
        total,
    });
    let slices = frames.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let linker = grana_analysis::TrackLinker::new(params, spacing);
    let mut progress = |done: usize, total: usize| {
        sink(Event::Progress {
            time: 0,
            done,
            total,
        });
    };
    let Some(set) = linker.link(&slices, frame_interval, cancel, &mut progress) else {
        return;
    };
    sink(Event::Tracks(set));
    sink(Event::Done);
}

#[derive(Clone, Copy, Debug)]
pub struct RelationRequest {
    pub shift: i32,
    pub same: bool,
    pub gate: grana_volume::Reach,
    pub workers: usize,
}

pub fn relation(
    source: &ObjectSource,
    target: &ObjectSource,
    request: RelationRequest,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) {
    let total = source.frames().min(target.frames()) as usize;
    sink(Event::Progress {
        time: 0,
        done: 0,
        total,
    });
    let frames = match relate_frames(
        total,
        |time| object_shape(source.frame(time as u32)),
        |time| object_shape(target.frame(time as u32)),
        RelationRun {
            shift: request.shift,
            gate: request.gate,
            same: request.same,
            workers: request.workers,
            cancel,
            progress: &mut |done, total| {
                sink(Event::Progress {
                    time: done as u32,
                    done,
                    total,
                });
            },
        },
    ) {
        Ok(Some(frames)) => frames,
        Ok(None) => return,
        Err(detail) => {
            sink(Event::Failed(detail));
            return;
        }
    };
    for (time, frame) in frames.into_iter().enumerate() {
        let Some(frame) = frame else {
            continue;
        };
        sink(Event::Relation {
            time: time as u32,
            frame,
        });
    }
    sink(Event::Done);
}

fn object_shape(frame: Option<Arc<ObjectFrame>>) -> Result<Option<ObjectShape>, String> {
    let Some(frame) = frame else {
        return Ok(None);
    };
    let shape = frame.shape().map_err(|error| error.to_string())?;
    Ok(Some(ObjectShape::new(shape, frame.ids().clone())))
}

pub struct ColocRequest {
    pair: ColocPair,
    region: grana_volume::Region,
    roi: Option<Roi>,
    mask: Option<u64>,
    settings: ColocSettings,
    drifts: Drifts,
    workers: usize,
}

impl ColocRequest {
    pub fn new(
        pair: ColocPair,
        region: grana_volume::Region,
        roi: Option<Roi>,
        mask: Option<u64>,
        settings: ColocSettings,
        drifts: Drifts,
        workers: usize,
    ) -> Self {
        Self {
            pair,
            region,
            roi,
            mask,
            settings,
            drifts,
            workers,
        }
    }
}

pub fn coloc(
    reader: &Channels,
    request: ColocRequest,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) -> Result<(), String> {
    let ColocRequest {
        pair,
        region,
        roi,
        mask: mask_id,
        settings,
        drifts,
        workers,
    } = request;
    let pyramid = reader.pyramid();
    let channels = pyramid.channel_count();
    if pair.a() >= channels || pair.b() >= channels {
        return Err(format!(
            "the dataset has {channels} channels but the pair names {} and {}",
            pair.a(),
            pair.b()
        ));
    }
    let intensities = [pair.a(), pair.b()].map(|channel| pyramid.channels()[channel].intensity());
    if intensities.iter().any(|intensity| intensity.span() <= 0.0) {
        return Err("the selected channels have no intensity range to colocalize".to_string());
    }
    if region.enabled() && region.voxel_range(pyramid.level(0)).is_none() {
        return Err("the region does not overlap the dataset".to_string());
    }
    let frames = pyramid.frame_count();
    let sampling = coloc_sampling(pyramid, region, settings.precision(), settings.block());
    let scan_level = sampling.level();
    let scan_info = pyramid.level(scan_level);
    let mut scan = ColocScan::new(
        scan_info,
        sampling,
        ColocScanConfig::new(
            pair,
            channels,
            intensities,
            [pair.a(), pair.b()].map(|channel| pyramid.channels()[channel].no_data()),
            mask_id,
        ),
        region,
    );
    let scan_units = scan.tile_count() * frames as usize;
    let randomization_units = settings.permutations() as usize;
    let total = scan_units + randomization_units;
    let scan_domain = Domain::new(region, scan_info);
    let scanned = scan.scan(
        workers,
        cancel,
        &|time, channel, ranges| {
            reader
                .read_region(
                    time,
                    scan_level,
                    channel,
                    ranges,
                    drifts.warp(channel, time),
                )
                .map_err(String::from)
        },
        &|time| scan_domain.mask(roi.as_ref(), time),
        &mut |done, _| {
            sink(Event::Progress {
                time: 0,
                done,
                total,
            });
        },
    )?;
    if !scanned {
        return Ok(());
    }
    if scan.voxels() == 0 {
        return Err("the analysis mask covers no voxels of the colocalization region".to_string());
    }
    let significance = scan.test(settings.permutations(), workers, cancel, &mut |done, _| {
        sink(Event::Progress {
            time: 0,
            done: scan_units + done,
            total,
        });
    });
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    let series = scan.finish(significance, settings.permutations());
    sink(Event::Coloc {
        series: Box::new(series),
        region,
    });
    sink(Event::Done);
    Ok(())
}

pub struct ObjectColocRequest {
    pair: ColocPair,
    region: grana_volume::Region,
    source: ObjectSource,
    drifts: Drifts,
    workers: usize,
}

impl ObjectColocRequest {
    pub fn new(
        pair: ColocPair,
        region: grana_volume::Region,
        source: ObjectSource,
        drifts: Drifts,
        workers: usize,
    ) -> Self {
        Self {
            pair,
            region,
            source,
            drifts,
            workers,
        }
    }
}

pub fn object_coloc(
    reader: &Channels,
    request: ObjectColocRequest,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) -> Result<(), String> {
    let ObjectColocRequest {
        pair,
        region,
        source,
        drifts,
        workers,
    } = request;
    let pyramid = reader.pyramid();
    let channels = pyramid.channel_count();
    if pair.a() >= channels || pair.b() >= channels {
        return Err(format!(
            "the dataset has {channels} channels but the pair names {} and {}",
            pair.a(),
            pair.b()
        ));
    }
    let intensities = [pair.a(), pair.b()].map(|channel| pyramid.channels()[channel].intensity());
    if intensities.iter().any(|intensity| intensity.span() <= 0.0) {
        return Err("the selected channels have no intensity range to colocalize".to_string());
    }
    if region.enabled() && region.voxel_range(pyramid.level(0)).is_none() {
        return Err("the region does not overlap the dataset".to_string());
    }
    let totals = pyramid.frame_count();
    if source.frames() != totals {
        return Err(format!(
            "the object masks cover {} frames and the dataset holds {totals}",
            source.frames()
        ));
    }
    let level_index = grana_analysis::object_coloc_level(pyramid, totals, region, &|time| {
        source
            .frame(time)
            .map_or_else(Vec::new, |frame| frame.anchors())
    });
    let info = pyramid.level(level_index);
    let budget = Budget::new(workers);
    let window = budget.workers();
    let share = budget.split(window, totals).workers();
    let mut collected: Vec<Option<Vec<ObjectColocValue>>> = vec![None; totals as usize];
    let completed = pipeline(
        totals,
        budget.workers(),
        window,
        cancel,
        || (),
        |(), time, report| {
            let Some(frame) = source.frame(time) else {
                return Ok(None);
            };
            let objects = frame.object_count();
            if objects == 0 {
                return Ok(None);
            }
            let anchors = frame.anchors();
            let scan = ObjectColocScan::new(
                pair,
                level_index,
                info,
                region,
                objects,
                [pair.a(), pair.b()].map(|channel| pyramid.channels()[channel].no_data()),
                &anchors,
            );
            let shape = frame.shape().map_err(|error| error.to_string())?;
            let raster = LabelRaster::new(&shape, info);
            let labels = |ranges: &[std::ops::Range<u32>; 3]| -> Result<Vec<u32>, String> {
                Ok(raster.render(ranges[0].clone(), ranges[1].clone(), ranges[2].clone()))
            };
            let read = |time: u32, channel: usize, ranges: &[std::ops::Range<u32>; 3]| {
                reader
                    .read_region(
                        time,
                        level_index,
                        channel,
                        ranges,
                        drifts.warp(channel, time),
                    )
                    .map_err(String::from)
            };
            let mut notify = |done: usize, blocks: usize| report(done, blocks);
            let values = scan.slice(share, cancel, &labels, &read, time, &mut notify)?;
            Ok(values)
        },
        &mut |notice| match notice {
            Notice::Progress { frame, done, total } => sink(Event::Progress {
                time: frame,
                done,
                total,
            }),
            Notice::Frame { frame, value } => collected[frame as usize] = Some(value),
        },
    )?;
    if !completed {
        return Ok(());
    }
    let frames = collected
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect::<Vec<_>>();
    sink(Event::ObjectColoc {
        coloc: Box::new(ObjectColoc::new(pair, level_index, frames)),
    });
    sink(Event::Done);
    Ok(())
}

fn spots(
    reader: &Channels,
    params: grana_object::SpotParams,
    request: DetectRequest,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) -> Result<(), String> {
    let DetectRequest {
        channel,
        ids,
        region,
        roi,
        budget,
        drifts,
        ..
    } = request;
    let pyramid = reader.pyramid();
    if channel >= pyramid.channel_count() {
        return Err(format!(
            "the dataset has {} channels but channel {channel} was requested",
            pyramid.channel_count()
        ));
    }
    let intensity = pyramid.channels()[channel].intensity();
    if intensity.span() <= 0.0 {
        return Err("the selected channel has no intensity range to detect".to_string());
    }
    let level_index = spot_level(pyramid, region, params, budget)?;
    let level = pyramid.level(level_index);
    grana_analysis::applied::spot(level.spacing(), params.diameter()).report("spot diameter");
    let domain = Domain::new(region, level);
    let totals = pyramid.frame_count();
    let window = budget.window(field_bytes(level, region, budget));
    let share = budget.split(window, totals);
    let no_data = reader.no_data();
    let scanner = SpotScanner::new(
        grana_analysis::SpotSetup {
            level_index,
            level,
            intensity,
            channels: ChannelSet::new(channel, &no_data),
            budget: share,
        },
        params,
        region,
    );
    let completed = pipeline(
        totals,
        budget.workers(),
        window,
        cancel,
        || (),
        |(), time, report| {
            let mask = domain.mask(roi.as_ref(), time)?;
            let read = |measured: usize, ranges: &[Range<u32>; 3]| {
                reader
                    .read_region(
                        time,
                        level_index,
                        measured,
                        ranges,
                        drifts.warp(measured, time),
                    )
                    .map_err(String::from)
            };
            let set = scanner.frame(cancel, mask.as_ref(), &read, &mut |done, total| {
                report(done, total)
            })?;
            Ok(set.map(|set| ObjectFrame::Spots(Arc::new(set))))
        },
        &mut install(&ids, sink),
    )?;
    if completed {
        sink(Event::Done);
    }
    Ok(())
}

fn surfaces(
    reader: &Channels,
    params: grana_object::SurfaceParams,
    request: DetectRequest,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) -> Result<(), String> {
    let DetectRequest {
        channel,
        ids,
        region,
        roi,
        seeds,
        seed_policy,
        drifts,
        budget,
        store,
        ..
    } = request;
    let pyramid = reader.pyramid();
    if channel >= pyramid.channel_count() {
        return Err(format!(
            "the dataset has {} channels but channel {channel} was requested",
            pyramid.channel_count()
        ));
    }
    let span = pyramid.channels()[channel].intensity().span();
    if span <= 0.0 {
        return Err("the selected channel has no intensity range to detect".to_string());
    }
    let level_index = surface_level(pyramid, region, budget)?;
    let level = pyramid.level(level_index);
    let spacing = level.spacing();
    grana_analysis::applied::grain(spacing, params.grain()).report("surface grain");
    for (parameter, radius) in [
        ("surface opening radius", params.opening()),
        ("surface closing radius", params.closing()),
    ] {
        if let Some(applied) = grana_analysis::applied::radius(spacing, radius) {
            applied.report(parameter);
        }
    }
    let domain = Domain::new(region, level);
    let totals = pyramid.frame_count();
    let window = budget.window(
        field_bytes(level, region, budget)
            .max(voxel_count(level, region) * std::mem::size_of::<f32>() as u64),
    );
    let share = budget.split(window, totals);
    let no_data = reader.no_data();
    let completed = pipeline(
        totals,
        budget.workers(),
        window,
        cancel,
        || (),
        |(), time, report| {
            let frame_seeds = seeds.get(time as usize).map_or(&[][..], Vec::as_slice);
            let policy = match seed_policy {
                SeedPolicy::Strict if frame_seeds.is_empty() => SeedPolicy::Unseeded,
                policy => policy,
            };
            let builder = SurfaceBuilder::new(
                level_index,
                level,
                params,
                ChannelSet::new(channel, &no_data),
                region,
                pyramid.channels()[channel].intensity(),
            )
            .with_seeds(frame_seeds, policy);
            let mask = domain.mask(roi.as_ref(), time)?;
            let set = builder.scan(
                share,
                cancel,
                mask.as_ref(),
                &mut |done, total| report(done, total),
                Sources::new(
                    &|ranges| {
                        reader
                            .read_region(
                                time,
                                level_index,
                                channel,
                                ranges,
                                drifts.warp(channel, time),
                            )
                            .map_err(String::from)
                    },
                    &|measured, core| {
                        reader
                            .read_region(
                                time,
                                level_index,
                                measured,
                                core,
                                drifts.warp(measured, time),
                            )
                            .map_err(String::from)
                    },
                    &store,
                ),
            )?;
            let set = match set {
                SurfaceScan::Cancelled => return Ok(None),
                SurfaceScan::Empty => SurfaceSet::empty(level_index, pyramid.channel_count()),
                SurfaceScan::Set(set) => set,
            };
            Ok(Some(ObjectFrame::Surfaces(set)))
        },
        &mut install(&ids, sink),
    )?;
    if completed {
        sink(Event::Done);
    }
    Ok(())
}

fn filaments(
    reader: &Channels,
    params: grana_object::FilamentParams,
    request: DetectRequest,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) -> Result<(), String> {
    let DetectRequest {
        channel,
        ids,
        region,
        roi,
        drifts,
        store,
        budget,
        ..
    } = request;
    let pyramid = reader.pyramid();
    if channel >= pyramid.channel_count() {
        return Err(format!(
            "the dataset has {} channels but channel {channel} was requested",
            pyramid.channel_count()
        ));
    }
    if pyramid.channels()[channel].intensity().span() <= 0.0 {
        return Err("the selected channel has no intensity range to detect".to_string());
    }
    let level = filament_level(pyramid, budget).ok_or_else(|| {
        "the dataset is too large to trace filaments at any resolution level".to_string()
    })?;
    let info = pyramid.level(level);
    if !grana_analysis::filament_fits(info, budget) {
        return Err("the dataset is too small to trace filaments".to_string());
    }
    let domain = Domain::new(region, info);
    let extent = info.extent();
    let voxels = u64::from(extent.x()) * u64::from(extent.y()) * u64::from(extent.z());
    let totals = pyramid.frame_count();
    let window = budget.window(voxels * FILAMENT_VOXEL_BYTES);
    let intensity = pyramid.channels()[channel].intensity();
    let no_data = reader.no_data();
    let completed = pipeline(
        totals,
        budget.workers(),
        window,
        cancel,
        || {
            FilamentScan::new(
                level,
                info,
                params,
                ChannelSet::new(channel, &no_data),
                region,
                intensity,
                budget,
            )
        },
        |scan, time, _report| {
            let detection = full_region(
                reader,
                pyramid,
                time,
                level,
                channel,
                drifts.warp(channel, time),
            )?;
            let mask = domain.mask(roi.as_ref(), time)?;
            let set = scan.frame(&detection, mask.as_ref(), &store, |measured| {
                full_region(
                    reader,
                    pyramid,
                    time,
                    level,
                    measured,
                    drifts.warp(measured, time),
                )
            })?;
            Ok(Some(ObjectFrame::Filaments(set)))
        },
        &mut |notice: Notice<ObjectFrame>| match notice {
            Notice::Progress { frame, done, total } => sink(Event::Progress {
                time: frame,
                done,
                total,
            }),
            Notice::Frame { frame, value } => {
                sink(Event::Progress {
                    time: frame,
                    done: frame as usize + 1,
                    total: totals as usize,
                });
                sink(Event::Frame {
                    time: frame,
                    frame: value.committed(&ids),
                });
            }
        },
    )?;
    if completed {
        sink(Event::Done);
    }
    Ok(())
}

fn full_region(
    reader: &Channels,
    pyramid: &grana_volume::Pyramid,
    time: u32,
    level: usize,
    channel: usize,
    warp: &grana_warp::Warp,
) -> Result<VoxelData, String> {
    let extent = pyramid.level(level).extent();
    reader
        .read_region(
            time,
            level,
            channel,
            &[0..extent.x(), 0..extent.y(), 0..extent.z()],
            warp,
        )
        .map_err(String::from)
}

pub struct DriftRequest {
    channel: usize,
    reference: u32,
}

impl DriftRequest {
    pub fn new(channel: usize, reference: u32) -> Self {
        Self { channel, reference }
    }
}

pub fn drift(
    reader: &Channels,
    request: DriftRequest,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) -> Result<(), String> {
    let DriftRequest { channel, reference } = request;
    let pyramid = reader.pyramid();
    let frames = pyramid.frame_count();
    if frames < 2 {
        return Err("the dataset holds one frame to align".to_string());
    }
    if reference >= frames {
        return Err(format!(
            "the dataset holds {frames} frames but frame {reference} was requested as the reference"
        ));
    }
    if channel >= pyramid.channel_count() {
        return Err(format!(
            "the dataset has {} channels but channel {channel} was requested",
            pyramid.channel_count()
        ));
    }
    if pyramid.channels()[channel].intensity().span() <= 0.0 {
        return Err("the selected channel has no intensity range to align".to_string());
    }
    let level = grana_analysis::drift_level(pyramid)
        .ok_or_else(|| "the dataset is too small to align".to_string())?;
    let ratio = (1u64 << level) as f32;
    let base = pyramid.level(0);
    let ranges = grana_analysis::drift_spans(pyramid, level);
    let dims = window_dims(&ranges);
    let total = frames as usize;
    sink(Event::Progress {
        time: 0,
        done: 0,
        total,
    });
    let anchor = drift_window(reader, reference, level, channel, &ranges, &Warp::IDENTITY)?;
    let fine = if level > 0 {
        let ranges = grana_analysis::drift_spans(pyramid, 0);
        let dims = window_dims(&ranges);
        let anchor = drift_window(reader, reference, 0, channel, &ranges, &Warp::IDENTITY)?;
        Some((ranges, dims, anchor))
    } else {
        None
    };
    let plan = grana_analysis::drift_blocks(base.extent(), grana_analysis::BLOCK);
    let mut anchors = Vec::with_capacity(plan.ranges.len());
    let mut centres = Vec::with_capacity(plan.ranges.len());
    for ranges in &plan.ranges {
        anchors.push(drift_window(
            reader,
            reference,
            0,
            channel,
            ranges,
            &Warp::IDENTITY,
        )?);
        centres.push(base.corner([
            (ranges[0].start + ranges[0].end) as f32 / 2.0,
            (ranges[1].start + ranges[1].end) as f32 / 2.0,
            (ranges[2].start + ranges[2].end) as f32 / 2.0,
        ]));
    }
    let scale = {
        let voxel = base.voxel();
        voxel[0].min(voxel[1]).min(voxel[2])
    };
    let lattice = grana_analysis::Lattice::covering(
        base.bounds(),
        plan.counts.map(|count| (count + 1).clamp(2, 5)),
    );
    let mut warps = Vec::with_capacity(total);
    for time in 0..frames {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let global = if time == reference {
            [0.0; 3]
        } else {
            let moving = drift_window(reader, time, level, channel, &ranges, &Warp::IDENTITY)?;
            let coarse = grana_analysis::drift_shift(&anchor, &moving, dims);
            let shift = match &fine {
                None => coarse.map(|value| value * ratio),
                Some((ranges, dims, fine_anchor)) => {
                    let whole = coarse.map(|value| (value * ratio).round());
                    let warp = Warp::shift(base.basis().transform(whole));
                    let moving = drift_window(reader, time, 0, channel, ranges, &warp)?;
                    let residual = grana_analysis::drift_shift(fine_anchor, &moving, *dims);
                    [0, 1, 2].map(|axis| whole[axis] + residual[axis])
                }
            };
            base.basis().transform(shift)
        };
        let warp = if time == reference || plan.ranges.len() < 4 {
            Warp::shift(global)
        } else {
            let placement = Warp::shift(global);
            let mut samples = Vec::with_capacity(plan.ranges.len());
            for ((ranges, anchor), point) in plan.ranges.iter().zip(&anchors).zip(&centres) {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let moving = drift_window(reader, time, 0, channel, ranges, &placement)?;
                let residual = grana_analysis::drift_shift(anchor, &moving, window_dims(ranges));
                let local = base.basis().transform(residual);
                let shift = [0, 1, 2].map(|axis| global[axis] + local[axis]);
                let weight = (grana_analysis::drift_correlation(anchor, &moving) - 0.2).max(0.0);
                samples.push(grana_analysis::Sample {
                    point: *point,
                    shift,
                    weight,
                });
            }
            grana_analysis::drift_deform(
                &samples,
                lattice,
                scale,
                grana_analysis::Smoothing::SMOOTH,
            )
            .unwrap_or_else(|| Warp::shift(global))
        };
        warps.push(warp);
        sink(Event::Progress {
            time,
            done: time as usize + 1,
            total,
        });
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    sink(Event::Drift(Drift::new(channel, reference, warps)));
    sink(Event::Done);
    Ok(())
}

fn window_dims(ranges: &[Range<u32>; 3]) -> [usize; 3] {
    [0, 1, 2].map(|axis| (ranges[axis].end - ranges[axis].start) as usize)
}

fn drift_window(
    reader: &Channels,
    time: u32,
    level: usize,
    channel: usize,
    ranges: &[Range<u32>; 3],
    warp: &Warp,
) -> Result<Vec<f32>, String> {
    let data = reader
        .read_region(time, level, channel, ranges, warp)
        .map_err(String::from)?;
    Ok(grana_analysis::drift_window(
        &data,
        ranges,
        reader.pyramid().channels()[channel].no_data(),
    ))
}

fn stored_window(
    reader: &Channels,
    time: u32,
    level: usize,
    channel: usize,
    ranges: &[Range<u32>; 3],
    warp: &Warp,
) -> Result<Vec<f32>, String> {
    let data = reader
        .stored_region(time, level, channel, ranges, warp)
        .map_err(String::from)?;
    Ok(grana_analysis::drift_window(
        &data,
        ranges,
        reader.pyramid().channels()[channel].no_data(),
    ))
}

pub struct RegisterRequest {
    reference: usize,
    time: u32,
}

impl RegisterRequest {
    pub fn new(reference: usize, time: u32) -> Self {
        Self { reference, time }
    }
}

pub fn register(
    reader: &Channels,
    request: RegisterRequest,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) -> Result<(), String> {
    let RegisterRequest { reference, time } = request;
    let pyramid = reader.pyramid();
    let channels = pyramid.channel_count();
    if channels < 2 {
        return Err("the dataset holds one channel to align".to_string());
    }
    if reference >= channels {
        return Err(format!(
            "the dataset has {channels} channels but channel {reference} was requested as the reference"
        ));
    }
    if time >= pyramid.frame_count() {
        return Err(format!(
            "the dataset holds {} frames but frame {time} was requested",
            pyramid.frame_count()
        ));
    }
    let level = grana_analysis::drift_level(pyramid)
        .ok_or_else(|| "the dataset is too small to align".to_string())?;
    let ratio = (1u64 << level) as f32;
    let base = pyramid.level(0);
    let ranges = grana_analysis::drift_spans(pyramid, level);
    let dims = window_dims(&ranges);
    let anchor = stored_window(reader, time, level, reference, &ranges, &Warp::IDENTITY)?;
    let fine = if level > 0 {
        let ranges = grana_analysis::drift_spans(pyramid, 0);
        let dims = window_dims(&ranges);
        let anchor = stored_window(reader, time, 0, reference, &ranges, &Warp::IDENTITY)?;
        Some((ranges, dims, anchor))
    } else {
        None
    };
    let plan = grana_analysis::drift_blocks(base.extent(), grana_analysis::BLOCK);
    let mut anchors = Vec::with_capacity(plan.ranges.len());
    let mut centres = Vec::with_capacity(plan.ranges.len());
    for ranges in &plan.ranges {
        anchors.push(stored_window(
            reader,
            time,
            0,
            reference,
            ranges,
            &Warp::IDENTITY,
        )?);
        centres.push(base.corner([
            (ranges[0].start + ranges[0].end) as f32 / 2.0,
            (ranges[1].start + ranges[1].end) as f32 / 2.0,
            (ranges[2].start + ranges[2].end) as f32 / 2.0,
        ]));
    }
    let scale = {
        let voxel = base.voxel();
        voxel[0].min(voxel[1]).min(voxel[2])
    };
    let lattice = grana_analysis::Lattice::covering(
        base.bounds(),
        plan.counts.map(|count| (count + 1).clamp(2, 5)),
    );
    let mut warps = Vec::with_capacity(channels);
    sink(Event::Progress {
        time: 0,
        done: 0,
        total: channels,
    });
    for channel in 0..channels {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        if channel == reference {
            warps.push(Warp::IDENTITY);
            sink(Event::Progress {
                time: 0,
                done: channel + 1,
                total: channels,
            });
            continue;
        }
        if pyramid.channels()[channel].intensity().span() <= 0.0 {
            return Err(format!(
                "the channel {} has no intensity range to align",
                pyramid.channels()[channel].name()
            ));
        }
        let moving = stored_window(reader, time, level, channel, &ranges, &Warp::IDENTITY)?;
        let coarse = grana_analysis::drift_shift(&anchor, &moving, dims);
        let shift = match &fine {
            None => coarse.map(|value| value * ratio),
            Some((ranges, dims, fine_anchor)) => {
                let whole = coarse.map(|value| (value * ratio).round());
                let warp = Warp::shift(base.basis().transform(whole));
                let moving = stored_window(reader, time, 0, channel, ranges, &warp)?;
                let residual = grana_analysis::drift_shift(fine_anchor, &moving, *dims);
                [0, 1, 2].map(|axis| whole[axis] + residual[axis])
            }
        };
        let placed = Warp::shift(base.basis().transform(shift));
        let (probe, matched, matched_level) = match &fine {
            None => (&anchor, &ranges, level),
            Some((ranges, _, anchor)) => (anchor, ranges, 0),
        };
        let moving = stored_window(reader, time, matched_level, channel, matched, &placed)?;
        let agreement = grana_analysis::drift_correlation(probe, &moving);
        if !(agreement.is_finite() && agreement >= MINIMUM_AGREEMENT) {
            return Err(format!(
                "the channel {} shares too little structure with {} to align",
                pyramid.channels()[channel].name(),
                pyramid.channels()[reference].name()
            ));
        }
        let global = base.basis().transform(shift);
        let warp = if plan.ranges.len() < 4 {
            Warp::shift(global)
        } else {
            let placement = Warp::shift(global);
            let mut samples = Vec::with_capacity(plan.ranges.len());
            for ((ranges, anchor), point) in plan.ranges.iter().zip(&anchors).zip(&centres) {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let moving = stored_window(reader, time, 0, channel, ranges, &placement)?;
                let residual = grana_analysis::drift_shift(anchor, &moving, window_dims(ranges));
                let local = base.basis().transform(residual);
                let shift = [0, 1, 2].map(|axis| global[axis] + local[axis]);
                let weight = (grana_analysis::drift_correlation(anchor, &moving) - 0.2).max(0.0);
                samples.push(grana_analysis::Sample {
                    point: *point,
                    shift,
                    weight,
                });
            }
            grana_analysis::drift_deform(
                &samples,
                lattice,
                scale,
                grana_analysis::Smoothing::SMOOTH,
            )
            .unwrap_or_else(|| Warp::shift(global))
        };
        warps.push(warp);
        sink(Event::Progress {
            time: 0,
            done: channel + 1,
            total: channels,
        });
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    sink(Event::Registration(grana_scene::Registration::new(
        reference, warps,
    )));
    sink(Event::Done);
    Ok(())
}
