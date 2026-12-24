use grana_base::sync::Cancel;
use std::ops::Range;
use std::sync::Arc;

use crate::channels::Channels;
use grana_analysis::local::field_bytes;
use grana_analysis::{
    Budget, ChannelSet, ColocScan, ColocScanConfig, FilamentScan, ObjectColocScan, ObjectShape,
    RelationRun, SeedPolicy, Sources, SpotScanner, SurfaceBuilder, SurfaceScan, SurfaceWorker,
    coloc_sampling, filament_level, relate_frames, spot_level, surface_level,
};
use grana_core::VoxelData;
use grana_measure::{ColocPair, ColocSettings, ObjectColoc, ObjectColocValue};
use grana_object::{LabelRaster, ObjectIdSource, Roi, SurfaceSet};
use grana_scene::{Drift, Drifts, ObjectFrame, ObjectParams, ObjectSource};
use grana_store::SpillStore;
use grana_warp::Warp;

use crate::event::Event;
use grana_base::fault::Fault;

mod calibration;
mod domain;
mod edit;
mod fiducial;
mod frames;
mod grow;
mod import;
mod interop;
mod label_file;
mod labelled;
mod level;
mod localization;
mod localization_cluster;
mod localization_detect;
mod localization_drift;
mod localization_export;
mod localization_image;
mod localization_report;
mod localization_window;
mod mask;
mod segment;
mod trace;

pub use self::calibration::calibrate;
use self::domain::Domain;
pub use self::edit::{edit, filament_edit, spine_edit, spot_edit};
pub use self::fiducial::{FiducialChannel, FiducialRequest, fiducial};
use self::frames::Notice;
use self::frames::frames as pipeline;
pub use self::grow::{GrowRequest, grow};
pub use self::import::{ImportRequest, import};
pub use self::interop::{InteropRequest, interop};
pub use self::localization::{
    ClusterPlan, LocalizationRequest, RenderPlan, cluster_plan, localization, render_plan,
};
pub use self::localization_cluster::{LocalizationClusterRequest, localization_cluster};
pub use self::localization_detect::{DetectLocalizationRequest, detect_localization};
pub use self::localization_drift::{LocalizationDriftRequest, localization_drift};
pub use self::localization_export::localization_table;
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

const FILAMENT_VOXEL_BYTES: u64 = 32;

fn voxel_count(level: grana_core::Level, region: grana_core::Region) -> u64 {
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
    region: grana_core::Region,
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
        region: grana_core::Region,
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
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    match request.params {
        ObjectParams::Spots(params) => spots(reader, params, request, cancel, sink),
        ObjectParams::Surfaces(params) => surfaces(reader, params, request, cancel, sink),
        ObjectParams::Filaments(params) => filaments(reader, params, request, cancel, sink),
        ObjectParams::Cells(_) => Err(Fault::CellNucleus),
        ObjectParams::Spines(_) => Err(Fault::SpineSourceOnly),
    }
}

pub fn tracks(
    frames: Vec<Vec<grana_object::TrackDetection>>,
    params: grana_object::TrackParams,
    spacing: grana_core::Spacing,
    frame_interval: f32,
    cancel: &Cancel,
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
    pub gate: grana_core::Reach,
    pub workers: usize,
}

pub fn relation(
    source: &ObjectSource,
    target: &ObjectSource,
    request: RelationRequest,
    cancel: &Cancel,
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
        |time| source.frame(time as u32).and_then(object_shape),
        |time| target.frame(time as u32).and_then(object_shape),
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

fn object_shape(frame: Option<Arc<ObjectFrame>>) -> Result<Option<ObjectShape>, Fault> {
    let Some(frame) = frame else {
        return Ok(None);
    };
    let shape = frame
        .shape()
        .map_err(|error| Fault::external(error.to_string()))?;
    Ok(Some(ObjectShape::new(shape, frame.ids().clone())))
}

pub struct ColocRequest {
    pair: ColocPair,
    region: grana_core::Region,
    roi: Option<Roi>,
    mask: Option<u64>,
    settings: ColocSettings,
    drifts: Drifts,
    workers: usize,
}

impl ColocRequest {
    pub fn new(
        pair: ColocPair,
        region: grana_core::Region,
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
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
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
        return Err(Fault::PairChannels {
            channels,
            first: pair.a(),
            second: pair.b(),
        });
    }
    let intensities = [pair.a(), pair.b()].map(|channel| pyramid.channels()[channel].intensity());
    if intensities.iter().any(|intensity| intensity.span() <= 0.0) {
        return Err(Fault::ColocIntensity);
    }
    if region.enabled() && region.voxel_range(pyramid.level(0)).is_none() {
        return Err(Fault::NoOverlap);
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
    let warps = frame_warps(&drifts, channels, frames);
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
                    &warps[time as usize],
                    cancel,
                )
                .map_err(Fault::from)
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
        return Err(Fault::MaskNoVoxel);
    }
    let significance = scan.test(settings.permutations(), workers, cancel, &mut |done, _| {
        sink(Event::Progress {
            time: 0,
            done: scan_units + done,
            total,
        });
    });
    if cancel.cancelled() {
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
    region: grana_core::Region,
    source: ObjectSource,
    drifts: Drifts,
    workers: usize,
    memory: Option<u64>,
}

impl ObjectColocRequest {
    pub fn new(
        pair: ColocPair,
        region: grana_core::Region,
        source: ObjectSource,
        drifts: Drifts,
        workers: usize,
        memory: Option<u64>,
    ) -> Self {
        Self {
            pair,
            region,
            source,
            drifts,
            workers,
            memory,
        }
    }
}

pub fn object_coloc(
    reader: &Channels,
    request: ObjectColocRequest,
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let ObjectColocRequest {
        pair,
        region,
        source,
        drifts,
        workers,
        memory,
    } = request;
    let pyramid = reader.pyramid();
    let channels = pyramid.channel_count();
    if pair.a() >= channels || pair.b() >= channels {
        return Err(Fault::PairChannels {
            channels,
            first: pair.a(),
            second: pair.b(),
        });
    }
    let intensities = [pair.a(), pair.b()].map(|channel| pyramid.channels()[channel].intensity());
    if intensities.iter().any(|intensity| intensity.span() <= 0.0) {
        return Err(Fault::ColocIntensity);
    }
    if region.enabled() && region.voxel_range(pyramid.level(0)).is_none() {
        return Err(Fault::NoOverlap);
    }
    let totals = pyramid.frame_count();
    if source.frames() != totals {
        return Err(Fault::MaskFrames {
            masked: source.frames(),
            frames: totals,
        });
    }
    let level_index = grana_analysis::object_coloc_level(pyramid, totals, region, &|time| {
        source
            .frame(time)
            .ok()
            .flatten()
            .map_or_else(Vec::new, |frame| frame.anchors())
    });
    let info = pyramid.level(level_index);
    let budget = Budget::with_limit(workers, memory);
    let window = budget.workers();
    let share = budget.split(window, totals).workers();
    let mut collected: Vec<Option<Vec<ObjectColocValue>>> = vec![None; totals as usize];
    let warps = frame_warps(&drifts, channels, totals);
    let completed = pipeline(
        totals,
        budget.workers(),
        window,
        cancel,
        || (),
        |(), time, report| {
            let Some(frame) = source.frame(time)? else {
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
            let shape = frame
                .shape()
                .map_err(|error| Fault::external(error.to_string()))?;
            let raster = LabelRaster::new(&shape, info);
            let labels = |ranges: &[std::ops::Range<u32>; 3]| -> Result<Vec<u32>, Fault> {
                Ok(raster.render(ranges[0].clone(), ranges[1].clone(), ranges[2].clone()))
            };
            let read = |time: u32, channel: usize, ranges: &[std::ops::Range<u32>; 3]| {
                reader
                    .read_region(
                        time,
                        level_index,
                        channel,
                        ranges,
                        &warps[time as usize],
                        cancel,
                    )
                    .map_err(Fault::from)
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
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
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
        return Err(Fault::ChannelRequested {
            channels: pyramid.channel_count(),
            channel,
        });
    }
    let intensity = pyramid.channels()[channel].intensity();
    if intensity.span() <= 0.0 {
        return Err(Fault::DetectIntensity);
    }
    let level_index = spot_level(pyramid, region, params, budget);
    let level = pyramid.level(level_index);
    grana_analysis::applied::spot(level.spacing(), params.diameter()).report("spot diameter");
    let domain = Domain::new(region, level);
    let totals = pyramid.frame_count();
    let window = budget.window(field_bytes(level, region, budget));
    let share = budget.split(window, totals);
    let no_data = reader.no_data();
    let channel_info = &pyramid.channels()[channel];
    let sparse = channel_info
        .histogram()
        .and_then(|histogram| histogram.otsu().map(|otsu| histogram.above(otsu) <= 0.35))
        .unwrap_or(true);
    let noise = sparse.then(|| channel_info.statistics().noise());
    let scanner = SpotScanner::new(
        grana_analysis::SpotSetup {
            level_index,
            level,
            intensity,
            noise,
            channels: ChannelSet::selected(channel, &no_data, reader.measured()),
            budget: share,
        },
        params,
        region,
    );
    let warps = frame_warps(&drifts, pyramid.channel_count(), totals);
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
                        &warps[time as usize],
                        cancel,
                    )
                    .map_err(Fault::from)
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
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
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
        return Err(Fault::ChannelRequested {
            channels: pyramid.channel_count(),
            channel,
        });
    }
    let span = pyramid.channels()[channel].intensity().span();
    if span <= 0.0 {
        return Err(Fault::DetectIntensity);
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
    let window = budget.surface_frames(voxel_count(level, region));
    let share = budget.split(window, totals);
    let no_data = reader.no_data();
    let warps = frame_warps(&drifts, pyramid.channel_count(), totals);
    let completed = pipeline(
        totals,
        budget.workers(),
        window,
        cancel,
        SurfaceWorker::new,
        |worker, time, report| {
            let frame_seeds = seeds.get(time as usize).map_or(&[][..], Vec::as_slice);
            let policy = match seed_policy {
                SeedPolicy::Strict if frame_seeds.is_empty() => SeedPolicy::Unseeded,
                policy => policy,
            };
            let builder = SurfaceBuilder::new(
                level_index,
                level,
                params,
                ChannelSet::selected(channel, &no_data, reader.measured()),
                region,
                pyramid.channels()[channel].intensity(),
                Some(pyramid.channels()[channel].statistics().noise()),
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
                                &warps[time as usize],
                                cancel,
                            )
                            .map_err(Fault::from)
                    },
                    &|measured, core| {
                        reader
                            .read_region(
                                time,
                                level_index,
                                measured,
                                core,
                                &warps[time as usize],
                                cancel,
                            )
                            .map_err(Fault::from)
                    },
                    &store,
                ),
                worker,
            )?;
            let set = match set {
                SurfaceScan::Cancelled => return Ok(None),
                SurfaceScan::Empty => SurfaceSet::empty(level_index, pyramid.channel_count()),
                SurfaceScan::Set(set) => *set,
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
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let DetectRequest {
        channel,
        ids,
        region,
        roi,
        seeds,
        seed_policy,
        drifts,
        store,
        budget,
        ..
    } = request;
    let pyramid = reader.pyramid();
    if channel >= pyramid.channel_count() {
        return Err(Fault::ChannelRequested {
            channels: pyramid.channel_count(),
            channel,
        });
    }
    if pyramid.channels()[channel].intensity().span() <= 0.0 {
        return Err(Fault::DetectIntensity);
    }
    let level = filament_level(pyramid, budget).ok_or(Fault::FilamentTooLarge)?;
    let info = pyramid.level(level);
    if !grana_analysis::filament_fits(info, budget) {
        return Err(Fault::FilamentTooSmall);
    }
    let domain = Domain::new(region, info);
    let extent = info.extent();
    let voxels = u64::from(extent.x()) * u64::from(extent.y()) * u64::from(extent.z());
    let totals = pyramid.frame_count();
    let window = budget.window(voxels * FILAMENT_VOXEL_BYTES);
    let intensity = pyramid.channels()[channel].intensity();
    let no_data = reader.no_data();
    let warps = frame_warps(&drifts, pyramid.channel_count(), totals);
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
                ChannelSet::selected(channel, &no_data, reader.measured()),
                region,
                intensity,
                budget,
            )
        },
        |scan, time, _report| {
            let warps = &warps[time as usize];
            let detection = full_region(reader, pyramid, time, level, channel, warps, cancel)?;
            let mask = domain.mask(roi.as_ref(), time)?;
            let frame_seeds = seeds.get(time as usize).map_or(&[][..], Vec::as_slice);
            let policy = match seed_policy {
                SeedPolicy::Strict if frame_seeds.is_empty() => SeedPolicy::Unseeded,
                policy => policy,
            };
            let set = scan.frame(
                &detection,
                mask.as_ref(),
                frame_seeds,
                policy,
                &store,
                |measured| full_region(reader, pyramid, time, level, measured, warps, cancel),
            )?;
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
    pyramid: &grana_core::Pyramid,
    time: u32,
    level: usize,
    channel: usize,
    warps: &grana_warp::Warps,
    cancel: &Cancel,
) -> Result<VoxelData, Fault> {
    let extent = pyramid.level(level).extent();
    reader
        .read_region(
            time,
            level,
            channel,
            &[0..extent.x(), 0..extent.y(), 0..extent.z()],
            warps,
            cancel,
        )
        .map_err(Fault::from)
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
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let DriftRequest { channel, reference } = request;
    let pyramid = reader.pyramid();
    let frames = pyramid.frame_count();
    if frames < 2 {
        return Err(Fault::OneFrameAlign);
    }
    if reference >= frames {
        return Err(Fault::ReferenceFrame { frames, reference });
    }
    if channel >= pyramid.channel_count() {
        return Err(Fault::ChannelRequested {
            channels: pyramid.channel_count(),
            channel,
        });
    }
    if pyramid.channels()[channel].intensity().span() <= 0.0 {
        return Err(Fault::AlignIntensity);
    }
    let level = grana_analysis::drift_level(pyramid).ok_or(Fault::TooSmallAlign)?;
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
    let anchor = drift_window(
        reader,
        reference,
        level,
        channel,
        &ranges,
        &Warp::IDENTITY,
        cancel,
    )?;
    let fine = if level > 0 {
        let ranges = grana_analysis::drift_spans(pyramid, 0);
        let dims = window_dims(&ranges);
        let window = drift_window(
            reader,
            reference,
            0,
            channel,
            &ranges,
            &Warp::IDENTITY,
            cancel,
        )?;
        Some((ranges, grana_analysis::Anchor::new(&window, dims)))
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
            cancel,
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
    let coarse = grana_analysis::Anchor::new(&anchor, dims);
    let mut globals = vec![[0.0f32; 3]; total];
    let mut placements = vec![Warp::IDENTITY; total];
    let mut turned = vec![false; total];
    for time in 0..frames {
        if cancel.cancelled() {
            return Ok(());
        }
        if time == reference {
            continue;
        }
        let moving = drift_window(
            reader,
            time,
            level,
            channel,
            &ranges,
            &Warp::IDENTITY,
            cancel,
        )?;
        if let Some(rigid) =
            grana_analysis::rigid_estimate(&anchor, &moving, dims, pyramid.level(level), &ranges)
        {
            let seed = rigid.warp();
            let warp = match &fine {
                Some((fine_ranges, fine_anchor)) => {
                    let placed =
                        drift_window(reader, time, 0, channel, fine_ranges, &seed, cancel)?;
                    seed.translated(base.basis().transform(fine_anchor.shift(&placed)))
                }
                None => {
                    let placed =
                        drift_window(reader, time, level, channel, &ranges, &seed, cancel)?;
                    let residual = coarse.shift(&placed);
                    seed.translated(pyramid.level(level).basis().transform(residual))
                }
            };
            placements[time as usize] = warp;
            turned[time as usize] = true;
            continue;
        }
        let shift = match &fine {
            None => coarse.shift(&moving).map(|value| value * ratio),
            Some((fine_ranges, fine_anchor)) => {
                let whole = coarse.shift(&moving).map(|value| (value * ratio).round());
                let warp = Warp::shift(base.basis().transform(whole));
                let placed = drift_window(reader, time, 0, channel, fine_ranges, &warp, cancel)?;
                let residual = fine_anchor.shift(&placed);
                [0, 1, 2].map(|axis| whole[axis] + residual[axis])
            }
        };
        let global = base.basis().transform(shift);
        globals[time as usize] = global;
        placements[time as usize] = Warp::shift(global);
    }
    let mut samples: Vec<Vec<grana_analysis::Sample>> = (0..total)
        .map(|_| Vec::with_capacity(plan.ranges.len()))
        .collect();
    if plan.ranges.len() >= 4 {
        for ((ranges, window), point) in plan.ranges.iter().zip(&anchors).zip(&centres) {
            let anchor = grana_analysis::Anchor::new(window, window_dims(ranges));
            for time in 0..frames {
                if time == reference || turned[time as usize] {
                    continue;
                }
                if cancel.cancelled() {
                    return Ok(());
                }
                let global = globals[time as usize];
                let placement = Warp::shift(global);
                let moving = drift_window(reader, time, 0, channel, ranges, &placement, cancel)?;
                let residual = anchor.shift(&moving);
                let local = base.basis().transform(residual);
                let shift = [0, 1, 2].map(|axis| global[axis] + local[axis]);
                let weight = (anchor.correlation(&moving) - 0.2).max(0.0);
                samples[time as usize].push(grana_analysis::Sample {
                    point: *point,
                    shift,
                    weight,
                });
            }
        }
    }
    for time in 0..frames {
        let global = globals[time as usize];
        let warp = if time == reference {
            Warp::IDENTITY
        } else if turned[time as usize] {
            placements[time as usize].clone()
        } else if plan.ranges.len() < 4 {
            Warp::shift(global)
        } else {
            grana_analysis::drift_deform(
                &samples[time as usize],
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
    if cancel.cancelled() {
        return Ok(());
    }
    sink(Event::Drift(Drift::new(channel, reference, warps)));
    sink(Event::Done);
    Ok(())
}

fn window_dims(ranges: &[Range<u32>; 3]) -> [usize; 3] {
    [0, 1, 2].map(|axis| (ranges[axis].end - ranges[axis].start) as usize)
}

fn frame_warps(drifts: &Drifts, channels: usize, frames: u32) -> Vec<grana_warp::Warps> {
    (0..frames)
        .map(|time| drifts.warps(time, channels))
        .collect()
}

fn drift_window(
    reader: &Channels,
    time: u32,
    level: usize,
    channel: usize,
    ranges: &[Range<u32>; 3],
    warp: &Warp,
    cancel: &Cancel,
) -> Result<Vec<f32>, Fault> {
    let warps = grana_warp::Warps::pinned(channel, warp.clone());
    let data = reader
        .read_region(time, level, channel, ranges, &warps, cancel)
        .map_err(Fault::from)?;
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
) -> Result<Vec<f32>, Fault> {
    let data = reader
        .stored_region(time, level, channel, ranges, warp)
        .map_err(Fault::from)?;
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
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let RegisterRequest { reference, time } = request;
    let pyramid = reader.pyramid();
    let channels = pyramid.channel_count();
    if channels < 2 {
        return Err(Fault::OneChannelAlign);
    }
    if reference >= channels {
        return Err(Fault::ReferenceChannel {
            channels,
            reference,
        });
    }
    if time >= pyramid.frame_count() {
        return Err(Fault::FrameOutside {
            frames: pyramid.frame_count(),
            frame: time,
        });
    }
    let level = grana_analysis::drift_level(pyramid).ok_or(Fault::TooSmallAlign)?;
    let ratio = (1u64 << level) as f32;
    let base = pyramid.level(0);
    let ranges = grana_analysis::drift_spans(pyramid, level);
    let dims = window_dims(&ranges);
    let anchor = stored_window(reader, time, level, reference, &ranges, &Warp::IDENTITY)?;
    let fine = if level > 0 {
        let ranges = grana_analysis::drift_spans(pyramid, 0);
        let dims = window_dims(&ranges);
        let window = stored_window(reader, time, 0, reference, &ranges, &Warp::IDENTITY)?;
        Some((ranges, grana_analysis::Anchor::new(&window, dims)))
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
    let coarse = grana_analysis::Anchor::new(&anchor, dims);
    let mut globals = vec![[0.0f32; 3]; channels];
    let mut placements = vec![Warp::IDENTITY; channels];
    let mut turned = vec![false; channels];
    for (channel, slot) in globals.iter_mut().enumerate() {
        if cancel.cancelled() {
            return Ok(());
        }
        if channel == reference {
            continue;
        }
        if pyramid.channels()[channel].intensity().span() <= 0.0 {
            return Err(Fault::ChannelAlignIntensity {
                channel: pyramid.channels()[channel].name().to_string(),
            });
        }
        let moving = stored_window(reader, time, level, channel, &ranges, &Warp::IDENTITY)?;
        let rigid =
            grana_analysis::rigid_estimate(&anchor, &moving, dims, pyramid.level(level), &ranges);
        let (placed, global) = match rigid {
            Some(rigid) => {
                let seed = rigid.warp();
                let warp = match &fine {
                    Some((fine_ranges, fine_anchor)) => {
                        let moving = stored_window(reader, time, 0, channel, fine_ranges, &seed)?;
                        seed.translated(base.basis().transform(fine_anchor.shift(&moving)))
                    }
                    None => {
                        let moving = stored_window(reader, time, level, channel, &ranges, &seed)?;
                        let residual = coarse.shift(&moving);
                        let step = pyramid.level(level).basis().transform(residual);
                        seed.translated(step)
                    }
                };
                turned[channel] = true;
                placements[channel] = warp.clone();
                (warp, [0.0f32; 3])
            }
            None => {
                let shift = match &fine {
                    None => coarse.shift(&moving).map(|value| value * ratio),
                    Some((fine_ranges, fine_anchor)) => {
                        let whole = coarse.shift(&moving).map(|value| (value * ratio).round());
                        let warp = Warp::shift(base.basis().transform(whole));
                        let moving = stored_window(reader, time, 0, channel, fine_ranges, &warp)?;
                        let residual = fine_anchor.shift(&moving);
                        [0, 1, 2].map(|axis| whole[axis] + residual[axis])
                    }
                };
                let global = base.basis().transform(shift);
                let placed = Warp::shift(global);
                placements[channel] = placed.clone();
                (placed, global)
            }
        };
        let (probe, matched, matched_level) = match &fine {
            None => (&coarse, &ranges, level),
            Some((fine_ranges, fine_anchor)) => (fine_anchor, fine_ranges, 0),
        };
        let moving = stored_window(reader, time, matched_level, channel, matched, &placed)?;
        let agreement = probe.correlation(&moving);
        if !(agreement.is_finite() && agreement >= MINIMUM_AGREEMENT) {
            return Err(Fault::AlignStructure {
                first: pyramid.channels()[channel].name().to_string(),
                second: pyramid.channels()[reference].name().to_string(),
            });
        }
        *slot = global;
    }
    let mut samples_by_channel: Vec<Vec<grana_analysis::Sample>> = (0..channels)
        .map(|_| Vec::with_capacity(plan.ranges.len()))
        .collect();
    if plan.ranges.len() >= 4 {
        for ((ranges, window), point) in plan.ranges.iter().zip(&anchors).zip(&centres) {
            let anchor = grana_analysis::Anchor::new(window, window_dims(ranges));
            for channel in 0..channels {
                if channel == reference || turned[channel] {
                    continue;
                }
                if cancel.cancelled() {
                    return Ok(());
                }
                let global = globals[channel];
                let placement = Warp::shift(global);
                let moving = stored_window(reader, time, 0, channel, ranges, &placement)?;
                let residual = anchor.shift(&moving);
                let local = base.basis().transform(residual);
                let shift = [0, 1, 2].map(|axis| global[axis] + local[axis]);
                let weight = (anchor.correlation(&moving) - 0.2).max(0.0);
                samples_by_channel[channel].push(grana_analysis::Sample {
                    point: *point,
                    shift,
                    weight,
                });
            }
        }
    }
    for channel in 0..channels {
        if channel == reference {
            warps.push(Warp::IDENTITY);
        } else {
            let global = globals[channel];
            let warp = if turned[channel] {
                placements[channel].clone()
            } else if plan.ranges.len() < 4 {
                Warp::shift(global)
            } else {
                grana_analysis::drift_deform(
                    &samples_by_channel[channel],
                    lattice,
                    scale,
                    grana_analysis::Smoothing::SMOOTH,
                )
                .unwrap_or_else(|| Warp::shift(global))
            };
            warps.push(warp);
        }
        sink(Event::Progress {
            time: 0,
            done: channel + 1,
            total: channels,
        });
    }
    if cancel.cancelled() {
        return Ok(());
    }
    sink(Event::Registration(grana_scene::Registration::new(
        reference, warps,
    )));
    sink(Event::Done);
    Ok(())
}
