use std::cell::RefCell;
use std::ops::Range;
use std::path::Path;

use grana_archive::{Block, Channel as WriteChannel, Fill, ImageSpec};
use grana_exec::Cancel;
use grana_image::{Image, Source};
use grana_optics::{Kernel, Psf};
use grana_restore::{DEFAULT_JOINT_BUDGET, JointGrid, JointParams, JointView, Restorer, Spill};
use grana_volume::{
    Calibration, ChannelInfo, Extent, Intensity, Level, NoData, Spacing, VoxelData, VoxelFormat,
    VoxelSemantics,
};
use grana_warp::Warp;

use crate::compute::IterationCheckpoint;
use crate::fusion::{self, Sampler};
use crate::{Error, Stage, Summary};

const LEVEL_LIMIT: usize = 6;
const LEVEL_FLOOR: u32 = 32;
const CANCELLED: &str = "the multi-view deconvolution was cancelled";

pub struct View {
    source: Source,
    series: usize,
    channel: usize,
    warp: Warp,
    psf: Psf,
}

impl View {
    pub fn new(source: Source, series: usize, channel: usize, warp: Warp, psf: Psf) -> Self {
        assert!(
            warp.inverted().is_some(),
            "a multi-view view carries an invertible registration warp"
        );
        Self {
            source,
            series,
            channel,
            warp,
            psf,
        }
    }

    pub fn rotated(
        source: Source,
        series: usize,
        channel: usize,
        axis: [f32; 3],
        degrees: f32,
        translation: [f32; 3],
        psf: Psf,
    ) -> Self {
        Self::new(
            source,
            series,
            channel,
            Warp::rotated(axis, degrees, translation),
            psf,
        )
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    pub fn series(&self) -> usize {
        self.series
    }

    pub fn channel(&self) -> usize {
        self.channel
    }

    pub fn warp(&self) -> &Warp {
        &self.warp
    }

    pub fn psf(&self) -> &Psf {
        &self.psf
    }
}

pub struct Dataset {
    views: Vec<View>,
    extent: Extent,
    spacing: Spacing,
    origin: [f32; 3],
    channel: u32,
}

impl Dataset {
    pub fn new(
        views: Vec<View>,
        extent: Extent,
        spacing: Spacing,
        origin: [f32; 3],
        channel: u32,
    ) -> Self {
        assert!(
            !views.is_empty(),
            "a multi-view dataset holds at least one view"
        );
        assert!(
            origin.iter().all(|value| value.is_finite()),
            "a multi-view dataset holds a finite origin"
        );
        Self {
            views,
            extent,
            spacing,
            origin,
            channel,
        }
    }

    pub fn views(&self) -> &[View] {
        &self.views
    }

    pub fn extent(&self) -> Extent {
        self.extent
    }

    pub fn spacing(&self) -> Spacing {
        self.spacing
    }

    pub fn origin(&self) -> [f32; 3] {
        self.origin
    }

    pub fn channel(&self) -> u32 {
        self.channel
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    iterations: u32,
    tikhonov: f32,
}

impl Settings {
    pub fn new(iterations: u32, tikhonov: f32) -> Self {
        assert!(
            (1..=1000).contains(&iterations),
            "a multi-view deconvolution runs a bounded number of iterations"
        );
        assert!(
            tikhonov.is_finite() && tikhonov >= 0.0,
            "a multi-view deconvolution regularizes by a finite non-negative amount"
        );
        Self {
            iterations,
            tikhonov,
        }
    }

    pub fn iterations(&self) -> u32 {
        self.iterations
    }

    pub fn tikhonov(&self) -> f32 {
        self.tikhonov
    }
}

pub struct Reconstruction {
    extent: Extent,
    spacing: Spacing,
    origin: [f32; 3],
    values: Vec<f32>,
}

impl Reconstruction {
    pub fn extent(&self) -> Extent {
        self.extent
    }

    pub fn spacing(&self) -> Spacing {
        self.spacing
    }

    pub fn origin(&self) -> [f32; 3] {
        self.origin
    }

    pub fn values(&self) -> &[f32] {
        &self.values
    }
}

struct Prepared {
    image: Image,
    label: String,
    time: u32,
    channel: usize,
    extent: Extent,
    spacing: Spacing,
    warp: Warp,
    inverse: Warp,
    kernel: Kernel,
}

impl Prepared {
    fn values(&self, ranges: &[Range<u32>; 3]) -> Result<Vec<f32>, Error> {
        let data = self
            .image
            .read_region(self.time, 0, self.channel, ranges, &Warp::IDENTITY)
            .map_err(|error| Error::new(error.to_string()))?;
        let count = ranges.iter().map(Range::len).product::<usize>();
        let values = (0..count).map(|index| data.value(index)).collect();
        checked_intensities(&self.label, values)
    }
}

fn checked_intensities(label: &str, values: Vec<f32>) -> Result<Vec<f32>, Error> {
    if values
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0)
    {
        return Err(Error::new(format!(
            "{label} holds a negative or non-finite intensity, which deconvolution cannot read"
        )));
    }
    Ok(values)
}

impl Sampler for Prepared {
    fn extent(&self) -> Extent {
        self.extent
    }

    fn spacing(&self) -> Spacing {
        self.spacing
    }

    fn read(&self, ranges: &[Range<u32>; 3]) -> Result<Vec<f32>, Error> {
        self.values(ranges)
    }
}

impl grana_restore::JointSource for Prepared {
    fn read(&self, origin: [u32; 3], dims: [u32; 3]) -> Result<Vec<f32>, String> {
        let ranges = [
            origin[0]..origin[0] + dims[0],
            origin[1]..origin[1] + dims[1],
            origin[2]..origin[2] + dims[2],
        ];
        self.values(&ranges).map_err(|error| error.to_string())
    }
}

struct Meta {
    info: ChannelInfo,
    calibration: Calibration,
    interval: f32,
}

pub enum DeconvolveUpdate {
    Progress(Stage, usize, usize),
    Retry {
        attempt: u32,
        detail: String,
    },
    Plan {
        edge: u32,
        bytes: u64,
        total_bytes: u64,
        budget_bytes: u64,
    },
    Gpu {
        bytes: u64,
    },
}

pub fn deconvolve(
    dataset: &Dataset,
    time: u32,
    settings: &Settings,
    cancel: &Cancel,
) -> Result<Reconstruction, Error> {
    let prepared = prepare_all(dataset, time)?;
    let mut sink = |_: DeconvolveUpdate| {};
    let notify = RefCell::new(&mut sink as &mut dyn FnMut(DeconvolveUpdate));
    let restored = restore(
        &prepared,
        dataset,
        settings,
        cancel,
        &notify,
        None,
        RestoreBudget {
            gpu: DEFAULT_JOINT_BUDGET,
            memory: None,
        },
    )?;
    Ok(Reconstruction {
        extent: dataset.extent,
        spacing: dataset.spacing,
        origin: dataset.origin,
        values: restored.state.read_all().map_err(Error::new)?,
    })
}

pub struct DeconvolveRequest<'a> {
    pub dataset: &'a Dataset,
    pub output: &'a Path,
    pub time: u32,
    pub settings: &'a Settings,
    pub resume: Option<grana_format::zarr::Resume<'a>>,
    pub gpu_budget: u64,
    pub memory_budget: Option<u64>,
    pub scene: bool,
}

fn memory_detail(peak: u64, budget: u64) -> String {
    format!(
        "the deconvolution exceeded the memory budget: peak_memory_bytes={peak} budget_bytes={budget}; lower --jobs, raise --memory-budget or process a smaller timepoint/extent, then rerun with --resume"
    )
}

fn memory_failure(budget: u64) -> Option<String> {
    let peak = grana_log::memory::meter().peak;
    (peak > budget).then(|| memory_detail(peak, budget))
}

fn check_memory(
    memory_budget: Option<u64>,
    cancel: &Cancel,
    failure: &grana_sync::Mutex<Option<String>>,
) {
    let Some(budget) = memory_budget else {
        return;
    };
    if failure.lock_or_reset(|slot| *slot = None).is_some() {
        return;
    }
    if let Some(detail) = memory_failure(budget) {
        let mut held = failure.lock_or_reset(|slot| *slot = None);
        if held.is_none() {
            *held = Some(detail);
            drop(held);
            grana_format::zarr::clear_decode_cache();
            cancel.trigger();
        }
    }
}

fn pending_failure(
    failure: &grana_sync::Mutex<Option<String>>,
    cancel: &Cancel,
    local: &Cancel,
) -> Option<Error> {
    if let Some(detail) = failure.lock_or_reset(|slot| *slot = None).take() {
        return Some(Error::new(detail));
    }
    if cancel.cancelled() || local.cancelled() {
        return Some(Error::new(CANCELLED));
    }
    None
}

pub fn deconvolve_to(
    request: &DeconvolveRequest<'_>,
    cancel: &Cancel,
    notify: &mut dyn FnMut(DeconvolveUpdate),
) -> Result<Summary, Error> {
    let DeconvolveRequest {
        dataset,
        output,
        time,
        settings,
        resume: checkpoint,
        gpu_budget,
        memory_budget,
        scene,
    } = *request;
    if let Some(budget) = memory_budget
        && let Some(detail) = memory_failure(budget)
    {
        return Err(Error::new(detail));
    }
    let local = Cancel::new();
    let failure = grana_sync::Mutex::new(None::<String>);
    let mut forward = |update: DeconvolveUpdate| {
        if cancel.cancelled() {
            local.trigger();
        }
        check_memory(memory_budget, &local, &failure);
        (*notify)(update);
    };
    let notify = RefCell::new(&mut forward as &mut dyn FnMut(DeconvolveUpdate));
    let mut iterations = match checkpoint {
        Some(resume) => Some(IterationCheckpoint::open(
            output,
            resume.fingerprint(),
            resume.enabled(),
        )?),
        None => None,
    };
    let total = dataset.views.len();
    let mut prepared = Vec::with_capacity(total);
    let mut meta = None;
    for (index, view) in dataset.views.iter().enumerate() {
        if let Some(error) = pending_failure(&failure, cancel, &local) {
            return Err(error);
        }
        (*notify.borrow_mut())(DeconvolveUpdate::Progress(Stage::Prepare, index, total));
        let (view_prepared, view_meta) = prepare(view, time)?;
        if meta.is_none() {
            meta = Some(view_meta);
        }
        prepared.push(view_prepared);
    }
    (*notify.borrow_mut())(DeconvolveUpdate::Progress(Stage::Prepare, total, total));
    if let Some(error) = pending_failure(&failure, cancel, &local) {
        return Err(error);
    }
    let meta = meta.expect("a multi-view dataset holds a view");
    let restored = match restore(
        &prepared,
        dataset,
        settings,
        &local,
        &notify,
        iterations.as_mut(),
        RestoreBudget {
            gpu: gpu_budget,
            memory: memory_budget,
        },
    ) {
        Ok(restored) => restored,
        Err(error) => {
            let detail = error.to_string();
            if let Some(budget) = memory_budget
                && (detail.contains("host") || detail.contains("memory budget"))
            {
                grana_log::memory::observe_peak(budget.saturating_add(1));
            }
            return Err(pending_failure(&failure, cancel, &local).unwrap_or(error));
        }
    };
    if let Some(error) = pending_failure(&failure, cancel, &local) {
        return Err(error);
    }
    let state = restored.state;
    let resumed_iterations = restored.resumed;
    let peak_gpu_bytes = restored.peak_gpu_bytes;
    let retries = restored.retries;
    let extent = dataset.extent;
    let axes = [extent.x(), extent.y(), extent.z()];
    let spacing = dataset.spacing.axes();
    let placement =
        [0, 1, 2].map(|axis| dataset.origin[axis] + 0.5 * axes[axis] as f32 * spacing[axis]);
    let (low, high) = state.min_max().map_err(Error::new)?;
    let source = meta.info.intensity();
    let data = Intensity::new(low.min(source.min()), high.max(source.max()));
    let channels = [WriteChannel {
        name: meta.info.name(),
        tint: meta.info.tint(),
        data,
        window: meta.info.display(),
        background: meta
            .info
            .statistics()
            .background()
            .clamp(data.min(), data.max()),
        color_table: meta.info.color_table(),
        illumination: meta.info.illumination(),
        appearance: meta.info.appearance(),
        no_data: NoData::zero(VoxelFormat::F32),
        semantics: VoxelSemantics::Scalar,
    }];
    let levels = levels_of(extent, dataset.spacing);
    let baseline = grana_log::memory::meter().bytes;
    if let Some(budget) = memory_budget {
        if let Some(detail) = memory_failure(budget) {
            return Err(Error::new(detail));
        }
        if baseline > budget {
            return Err(Error::new(memory_detail(baseline, budget)));
        }
    }
    let (bytes, resumed_chunks) = if scene {
        write_scene(
            request, &prepared, &meta, &state, &channels, &levels, placement, checkpoint, &local,
            &failure, &notify,
        )?
    } else {
        let fill = |block: Block| -> Result<VoxelData, String> {
            assert_eq!(
                block.level, 0,
                "a deconvolved volume fills its finest level"
            );
            check_memory(memory_budget, &local, &failure);
            if local.cancelled() {
                return Err(CANCELLED.to_string());
            }
            state
                .read_region(block.origin, block.extent)
                .map(VoxelData::F32)
        };
        let name = output.file_stem().map_or_else(
            || "deconvolved".to_string(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        let mut write = |done: usize, total: usize| {
            (*notify.borrow_mut())(DeconvolveUpdate::Progress(Stage::Write, done, total));
        };
        let mut image = ImageSpec {
            name: &name,
            channels: &channels,
            levels: &levels,
            placement,
            frames: 1,
            interval: Some(meta.interval),
            sample: grana_volume::VoxelFormat::F32,
            calibration: meta.calibration,
            orientations: [None; 3],
            fill: Fill::FinestLevel(&fill),
            cancel: &local,
            progress: &mut write,
            sidecar: None,
            metadata: &[],
        };
        let writer_budget = memory_budget.map(|budget| budget.saturating_sub(baseline));
        let written = match checkpoint {
            Some(resume) => grana_format::zarr::write_image_resumable_budgeted(
                output,
                &mut image,
                resume,
                writer_budget,
            ),
            None => grana_format::zarr::write_image_budgeted(output, &mut image, writer_budget),
        };
        let written = match written {
            Ok(written) => written,
            Err(error) => {
                let detail = error.to_string();
                if let Some(budget) = memory_budget
                    && (detail.contains("memory budget") || detail.contains("host memory"))
                {
                    grana_log::memory::observe_peak(budget.saturating_add(1));
                }
                return Err(
                    pending_failure(&failure, cancel, &local).unwrap_or_else(|| Error::new(detail))
                );
            }
        };
        (written.bytes(), written.resumed())
    };
    if let Some(error) = pending_failure(&failure, cancel, &local) {
        return Err(error);
    }
    if let Some(budget) = memory_budget
        && let Some(detail) = memory_failure(budget)
    {
        return Err(Error::new(detail));
    }
    if peak_gpu_bytes > gpu_budget {
        (*notify.borrow_mut())(DeconvolveUpdate::Plan {
            edge: 0,
            bytes: 0,
            total_bytes: peak_gpu_bytes,
            budget_bytes: gpu_budget,
        });
        return Err(Error::new(format!(
            "the multi-view deconvolution peak graphics memory of {peak_gpu_bytes} bytes exceeds the {gpu_budget} byte budget; raise --gpu-budget, lower --jobs or process a smaller timepoint/extent, then rerun with --resume"
        )));
    }
    if let Some(iterations) = iterations {
        iterations.complete()?;
    }
    Ok(Summary::from_parts(crate::run::SummaryParts {
        width: extent.x(),
        height: extent.y(),
        depth: extent.z(),
        channels: 1,
        frames: 1,
        series: dataset.views[0].series(),
        levels: levels.len(),
        bytes,
        decoded_bytes: 0,
        decode_requested_bytes: 0,
        plane_hits: 0,
        plane_built: 0,
        offsets: Vec::new(),
        resumed: resumed_chunks + resumed_iterations,
        peak_gpu_bytes,
        retries,
    }))
}

#[allow(clippy::too_many_arguments)]
fn write_scene(
    request: &DeconvolveRequest<'_>,
    prepared: &[Prepared],
    meta: &Meta,
    state: &Spill,
    channels: &[WriteChannel<'_>],
    levels: &[Level],
    placement: [f32; 3],
    checkpoint: Option<grana_format::zarr::Resume<'_>>,
    cancel: &Cancel,
    failure: &grana_sync::Mutex<Option<String>>,
    notify: &RefCell<&mut dyn FnMut(DeconvolveUpdate)>,
) -> Result<(u64, u64), Error> {
    let memory_budget = request.memory_budget;
    let baseline = grana_log::memory::meter().bytes;
    if let Some(budget) = memory_budget {
        if let Some(detail) = memory_failure(budget) {
            return Err(Error::new(detail));
        }
        if baseline > budget {
            return Err(Error::new(memory_detail(baseline, budget)));
        }
    }
    let writer_budget = memory_budget.map(|budget| budget.saturating_sub(baseline));
    let mut writer = match checkpoint {
        Some(resume) => {
            grana_format::zarr::SceneWriter::resumable(request.output, resume, writer_budget)
        }
        None => grana_format::zarr::SceneWriter::create_budgeted(request.output, writer_budget),
    }
    .map_err(|error| Error::new(error.to_string()))?;
    let total = prepared.len() + 1;
    for (index, view) in prepared.iter().enumerate() {
        writer.set_memory(
            memory_budget.map(|budget| budget.saturating_sub(grana_log::memory::meter().bytes)),
        );
        (*notify.borrow_mut())(DeconvolveUpdate::Progress(Stage::Write, index, total));
        let extent = view.extent;
        let spacing = view.spacing.axes();
        let view_placement = [
            0.5 * extent.x() as f32 * spacing[0],
            0.5 * extent.y() as f32 * spacing[1],
            0.5 * extent.z() as f32 * spacing[2],
        ];
        let (linear, offset) = affine_of(&view.inverse)?;
        let scene_placement = grana_format::zarr::ScenePlacement::physical(
            linear.map(|row| row.map(f64::from)),
            offset.map(f64::from),
        );
        let view_levels = levels_of(view.extent, view.spacing);
        let fill = |block: Block| -> Result<VoxelData, String> {
            assert_eq!(block.level, 0, "a deconvolved view fills its finest level");
            check_memory(memory_budget, cancel, failure);
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            let ranges = [
                block.origin[0]..block.origin[0] + block.extent[0],
                block.origin[1]..block.origin[1] + block.extent[1],
                block.origin[2]..block.origin[2] + block.extent[2],
            ];
            let data = view
                .image
                .read_region(view.time, 0, view.channel, &ranges, &Warp::IDENTITY)
                .map_err(|error| error.to_string())?;
            let values = (0..block.voxels())
                .map(|voxel| data.value(voxel))
                .collect::<Vec<f32>>();
            Ok(VoxelData::F32(values))
        };
        let mut report = |_: usize, _: usize| {};
        let channel = request.dataset.channel();
        let group = format!("view-{index}-channel-{channel}");
        let mut spec = ImageSpec {
            name: &group,
            channels,
            levels: &view_levels,
            placement: view_placement,
            frames: 1,
            interval: Some(meta.interval),
            sample: VoxelFormat::F32,
            calibration: meta.calibration,
            orientations: [None; 3],
            fill: Fill::FinestLevel(&fill),
            cancel,
            progress: &mut report,
            sidecar: None,
            metadata: &[],
        };
        writer
            .placed_image(&group, &mut spec, scene_placement)
            .map_err(|error| Error::new(error.to_string()))?;
        (*notify.borrow_mut())(DeconvolveUpdate::Progress(Stage::Write, index + 1, total));
    }
    (*notify.borrow_mut())(DeconvolveUpdate::Progress(Stage::Write, total - 1, total));
    writer.set_memory(
        memory_budget.map(|budget| budget.saturating_sub(grana_log::memory::meter().bytes)),
    );
    let fill = |block: Block| -> Result<VoxelData, String> {
        assert_eq!(
            block.level, 0,
            "a deconvolved volume fills its finest level"
        );
        check_memory(memory_budget, cancel, failure);
        if cancel.cancelled() {
            return Err(CANCELLED.to_string());
        }
        state
            .read_region(block.origin, block.extent)
            .map(VoxelData::F32)
    };
    let mut report = |_: usize, _: usize| {};
    let restored = format!("restored-channel-{}", request.dataset.channel());
    let mut spec = ImageSpec {
        name: &restored,
        channels,
        levels,
        placement,
        frames: 1,
        interval: Some(meta.interval),
        sample: VoxelFormat::F32,
        calibration: meta.calibration,
        orientations: [None; 3],
        fill: Fill::FinestLevel(&fill),
        cancel,
        progress: &mut report,
        sidecar: None,
        metadata: &[],
    };
    writer
        .image(&restored, &mut spec)
        .map_err(|error| Error::new(error.to_string()))?;
    (*notify.borrow_mut())(DeconvolveUpdate::Progress(Stage::Write, total, total));
    let resumed = writer.resumed();
    let bytes = writer
        .commit()
        .map_err(|error| Error::new(error.to_string()))?;
    Ok((bytes, resumed))
}

fn prepare_all(dataset: &Dataset, time: u32) -> Result<Vec<Prepared>, Error> {
    dataset
        .views
        .iter()
        .map(|view| prepare(view, time).map(|(prepared, _)| prepared))
        .collect()
}

fn prepare(view: &View, time: u32) -> Result<(Prepared, Meta), Error> {
    let channel = view.channel;
    let source = crate::run::at_series(&view.source, view.series);
    let stored = source.path().is_some_and(grana_format::bdv::is_bdv);
    let image = if stored {
        Image::open_stored_with_cache(&source, None)
    } else {
        Image::open_with_cache(&source, None)
    }
    .map_err(|error| Error::new(format!("failed to open {}: {error}", source.label())))?;
    if !image.warp().identity() {
        return Err(Error::new(format!(
            "{} carries a warp of its own, which multi-view deconvolution cannot compose",
            source.label()
        )));
    }
    if image.selected() != view.series {
        return Err(Error::new(format!(
            "{} holds {} series and series {} was chosen",
            source.label(),
            image.series().len(),
            view.series
        )));
    }
    let pyramid = image.pyramid();
    let level = pyramid.level(0);
    let extent = level.extent();
    let spacing = level.spacing();
    if time >= pyramid.frame_count() {
        return Err(Error::new(format!(
            "{} holds {} frames and frame {} was chosen",
            source.label(),
            pyramid.frame_count(),
            time + 1
        )));
    }
    if channel >= pyramid.channel_count() {
        return Err(Error::new(format!(
            "{} holds {} channels and channel {} was chosen",
            source.label(),
            pyramid.channel_count(),
            channel + 1
        )));
    }
    let info = pyramid.channels()[channel].clone();
    if info.indexed() {
        return Err(Error::new(format!(
            "{} names channel {} as labels, which carry indices rather than intensities to deconvolve",
            source.label(),
            channel + 1
        )));
    }
    let inverse = view
        .warp
        .inverted()
        .ok_or_else(|| Error::new("a multi-view view carries an invertible registration warp"))?;
    let label = source.label();
    let meta = Meta {
        info,
        calibration: pyramid.calibration(),
        interval: pyramid.frame_interval(),
    };
    let kernel = kernel_of(&view.psf, spacing, &source)?;
    Ok((
        Prepared {
            image,
            label,
            time,
            channel,
            extent,
            spacing,
            warp: view.warp.clone(),
            inverse,
            kernel,
        },
        meta,
    ))
}

fn kernel_of(psf: &Psf, spacing: Spacing, source: &Source) -> Result<Kernel, Error> {
    match psf {
        Psf::Theoretical(params) => Ok(Kernel::new(*params, spacing)),
        Psf::Measured(measured) => {
            let kernels = measured.kernels();
            if kernels.len() != 1 {
                return Err(Error::new(format!(
                    "{} carries a measured point spread function with {} depth bands; multi-view deconvolution requires a single depth kernel",
                    source.label(),
                    kernels.len()
                )));
            }
            let kernel = &kernels[0];
            if measured.spacing() == spacing {
                Ok(kernel.clone())
            } else {
                Ok(kernel.resample(measured.spacing(), spacing))
            }
        }
    }
}

struct Restored {
    state: Spill,
    resumed: u64,
    peak_gpu_bytes: u64,
    retries: u32,
}

#[derive(Clone, Copy)]
struct RestoreBudget {
    gpu: u64,
    memory: Option<u64>,
}

fn restore(
    views: &[Prepared],
    dataset: &Dataset,
    settings: &Settings,
    cancel: &Cancel,
    notify: &RefCell<&mut dyn FnMut(DeconvolveUpdate)>,
    mut checkpoint: Option<&mut IterationCheckpoint>,
    budget: RestoreBudget,
) -> Result<Restored, Error> {
    let RestoreBudget {
        gpu: gpu_budget,
        memory: memory_budget,
    } = budget;
    let extent = dataset.extent;
    let spacing = dataset.spacing;
    let origin = dataset.origin;
    let shared = dims32(extent);
    let blend_edge = 32u32;
    let planes = extent.z().div_ceil(blend_edge) as usize;
    let total = planes + settings.iterations as usize;
    let base = planes;
    let mut start = 0u32;
    let mut resumed = 0u64;
    let mut estimate = Spill::create(shared).map_err(Error::new)?;
    let saved = match checkpoint.as_deref() {
        Some(checkpoint) => checkpoint.load(&mut estimate)?,
        None => None,
    };
    if let Some(iteration) = saved {
        if iteration > settings.iterations {
            return Err(Error::new(format!(
                "the deconvolution checkpoint holds iteration {iteration} and the run stops at {}",
                settings.iterations
            )));
        }
        start = iteration;
        resumed = u64::from(iteration.max(1));
    } else {
        let grid = fusion::Grid::new(origin, spacing);
        let fused_views = views
            .iter()
            .map(|view| fusion::View::new(view, [0.0; 3], view.warp.clone(), 0.0))
            .collect::<Vec<_>>();
        let mut blended = 0usize;
        for z in (0..extent.z()).step_by(blend_edge as usize) {
            if cancel.cancelled() {
                return Err(Error::new(CANCELLED));
            }
            let depth = blend_edge.min(extent.z() - z);
            for y in (0..extent.y()).step_by(blend_edge as usize) {
                let height = blend_edge.min(extent.y() - y);
                for x in (0..extent.x()).step_by(blend_edge as usize) {
                    let width = blend_edge.min(extent.x() - x);
                    let block = fusion::Region::new([x, y, z], [width, height, depth]);
                    let mut values = vec![0.0f32; block.voxels()];
                    fusion::blend(&grid, block, &fused_views, &mut values)?;
                    estimate
                        .write_region([x, y, z], [width, height, depth], &values)
                        .map_err(Error::new)?;
                }
            }
            blended += 1;
            (*notify.borrow_mut())(DeconvolveUpdate::Progress(
                Stage::Restore,
                blended.min(planes),
                total,
            ));
        }
        if let Some(checkpoint) = checkpoint.as_deref_mut() {
            checkpoint.record(0, &estimate)?;
        }
    }
    (*notify.borrow_mut())(DeconvolveUpdate::Progress(
        Stage::Restore,
        base + start as usize,
        total,
    ));
    let mut joint_views = Vec::with_capacity(views.len());
    for view in views {
        let (forward, forward_offset) = affine_of(&view.warp)?;
        let (inverse, inverse_offset) = affine_of(&view.inverse)?;
        joint_views.push(JointView::new(
            dims32(view.extent),
            view.spacing.axes(),
            grana_restore::JointPixels::Source(view),
            view.kernel.dims(),
            view.kernel.values(),
            forward,
            forward_offset,
            inverse,
            inverse_offset,
        ));
    }
    let shared_grid = JointGrid::new(dims32(extent), spacing.axes(), origin);
    let mut iterations = |done: u32, total_iterations: u32| {
        (*notify.borrow_mut())(DeconvolveUpdate::Progress(
            Stage::Restore,
            base + done as usize,
            base + total_iterations as usize,
        ));
    };
    let mut save = |iteration: u32, values: &Spill| -> Result<(), String> {
        if let Some(checkpoint) = checkpoint.as_deref_mut() {
            checkpoint
                .record(iteration, values)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    };
    let mut retry = |attempt: u32, detail: &str| {
        (*notify.borrow_mut())(DeconvolveUpdate::Retry {
            attempt,
            detail: detail.to_string(),
        });
    };
    let mut planned = |edge: u32, bytes: u64, total_bytes: u64| {
        (*notify.borrow_mut())(DeconvolveUpdate::Plan {
            edge,
            bytes,
            total_bytes,
            budget_bytes: gpu_budget,
        });
    };
    let restorer = Restorer::shared().map_err(Error::new)?;
    (*notify.borrow_mut())(DeconvolveUpdate::Gpu {
        bytes: restorer.allocated_gpu_bytes(),
    });
    let baseline = grana_log::memory::meter().bytes;
    if let Some(budget) = memory_budget {
        if let Some(detail) = memory_failure(budget) {
            return Err(Error::new(detail));
        }
        if baseline > budget {
            return Err(Error::new(memory_detail(baseline, budget)));
        }
    }
    let host_memory = memory_budget.map(|budget| budget.saturating_sub(baseline));
    let outcome = {
        let sink = grana_restore::JointSink::new(&mut iterations, &mut save)
            .with_retry(&mut retry)
            .with_planned(&mut planned);
        restorer
            .joint_restore(
                &shared_grid,
                estimate,
                &joint_views,
                JointParams {
                    iterations: settings.iterations,
                    tikhonov: settings.tikhonov,
                    start,
                    budget: gpu_budget,
                    memory: host_memory,
                },
                sink,
                cancel,
            )
            .map_err(Error::new)?
    };
    (*notify.borrow_mut())(DeconvolveUpdate::Progress(Stage::Restore, total, total));
    let peak_gpu_bytes = outcome.peak_gpu_bytes();
    let retries = outcome.retries();
    Ok(Restored {
        state: outcome.into_state(),
        resumed,
        peak_gpu_bytes,
        retries,
    })
}

fn dims32(extent: Extent) -> [u32; 3] {
    [extent.x(), extent.y(), extent.z()]
}

fn affine_of(warp: &Warp) -> Result<([[f32; 3]; 3], [f32; 3]), Error> {
    match warp {
        Warp::Shift(offset) => Ok(([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], *offset)),
        Warp::Affine(matrix, offset) => Ok((*matrix, *offset)),
        Warp::Field(_) => Err(Error::new(
            "a multi-view view carries an affine registration warp",
        )),
    }
}

fn levels_of(extent: Extent, spacing: Spacing) -> Vec<Level> {
    let mut levels = vec![Level::new(extent, spacing)];
    while levels.len() < LEVEL_LIMIT {
        let coarser = levels[levels.len() - 1].coarser();
        let coarse = coarser.extent();
        if coarse.max_dimension() < LEVEL_FLOOR || coarse == levels[levels.len() - 1].extent() {
            break;
        }
        levels.push(coarser);
    }
    levels
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use grana_optics::PsfParams;
    use hdf5_pure::FileBuilder;

    fn fixture(root: &std::path::Path, dims: [u32; 3], shift: f64) -> PathBuf {
        let hdf5 = root.join("data.h5");
        let xml = root.join("dataset.xml");
        let [x, y, z] = dims;
        let mut builder = FileBuilder::new();
        let mut time = builder.create_group("t00000");
        for setup in 0..2u32 {
            let mut group = time.create_group(&format!("s{setup:02}"));
            let mut level = group.create_group("0");
            let mut values = Vec::with_capacity((x * y * z) as usize);
            for zi in 0..z {
                for yi in 0..y {
                    for xi in 0..x {
                        let value = 100 + (xi + 2 * yi + 3 * zi + setup) % 50;
                        values.push(value as u16);
                    }
                }
            }
            level
                .create_dataset("cells")
                .with_u16_data(&values)
                .with_shape(&[u64::from(z), u64::from(y), u64::from(x)]);
            group.add_group(level.finish());
            time.add_group(group.finish());
        }
        builder.add_group(time.finish());
        builder.write(&hdf5).unwrap();
        let setups = (0..2)
            .map(|setup| {
                format!(
                    "<ViewSetup><id>{setup}</id><name>view {setup}</name><size>{x} {y} {z}</size><voxelSize><size>1.0 1.0 1.0</size><unit>micrometer</unit></voxelSize><attributes><channel>0</channel></attributes></ViewSetup>"
                )
            })
            .collect::<String>();
        let registrations = (0..2)
            .map(|setup| {
                let offset = if setup == 1 { shift } else { 0.0 };
                format!(
                    "<ViewRegistration timepoint=\"0\" setup=\"{setup}\"><ViewTransform type=\"affine\"><affine>1 0 0 {offset} 0 1 0 0 0 0 1 0</affine></ViewTransform></ViewRegistration>"
                )
            })
            .collect::<String>();
        let text = format!(
            "<SpimData><BasePath>.</BasePath><SequenceDescription><ImageLoader format=\"bdv.hdf5\"><hdf5>data.h5</hdf5></ImageLoader><ViewSetups>{setups}</ViewSetups><Timepoints type=\"range\"><first>0</first><last>0</last></Timepoints></SequenceDescription><ViewRegistrations>{registrations}</ViewRegistrations></SpimData>"
        );
        std::fs::write(&xml, text).unwrap();
        xml
    }

    fn workspace(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("grana-deconvolve-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn multi_channel_fixture(root: &std::path::Path, dims: [u32; 3]) -> PathBuf {
        let hdf5 = root.join("channels.h5");
        let xml = root.join("channels.xml");
        let [x, y, z] = dims;
        let layouts = [(0u32, 0u32, 0.0f64), (1, 0, 1.0), (2, 1, 0.0), (3, 1, 1.0)];
        let mut builder = FileBuilder::new();
        let mut time = builder.create_group("t00000");
        for &(setup, channel, _) in &layouts {
            let mut group = time.create_group(&format!("s{setup:02}"));
            let mut level = group.create_group("0");
            let mut values = Vec::with_capacity((x * y * z) as usize);
            for zi in 0..z {
                for yi in 0..y {
                    for xi in 0..x {
                        let value = 100 + channel * 50 + (xi + 2 * yi + 3 * zi + setup) % 50;
                        values.push(value as u16);
                    }
                }
            }
            level
                .create_dataset("cells")
                .with_u16_data(&values)
                .with_shape(&[u64::from(z), u64::from(y), u64::from(x)]);
            group.add_group(level.finish());
            time.add_group(group.finish());
        }
        builder.add_group(time.finish());
        builder.write(&hdf5).unwrap();
        let channels = "<Attributes name=\"channel\"><Channel><id>0</id><name>DAPI</name></Channel><Channel><id>1</id><name>GFP</name></Channel></Attributes>";
        let setups = layouts
            .iter()
            .map(|&(setup, channel, _)| {
                format!(
                    "<ViewSetup><id>{setup}</id><name>view {setup}</name><size>{x} {y} {z}</size><voxelSize><size>1.0 1.0 1.0</size><unit>micrometer</unit></voxelSize><attributes><channel>{channel}</channel></attributes></ViewSetup>"
                )
            })
            .collect::<String>();
        let registrations = layouts
            .iter()
            .map(|&(setup, _, shift)| {
                format!(
                    "<ViewRegistration timepoint=\"0\" setup=\"{setup}\"><ViewTransform type=\"affine\"><affine>1 0 0 {shift} 0 1 0 0 0 0 1 0</affine></ViewTransform></ViewRegistration>"
                )
            })
            .collect::<String>();
        let text = format!(
            "<SpimData><BasePath>.</BasePath><SequenceDescription><ImageLoader format=\"bdv.hdf5\"><hdf5>channels.h5</hdf5></ImageLoader><ViewSetups>{channels}{setups}</ViewSetups><Timepoints type=\"range\"><first>0</first><last>0</last></Timepoints></SequenceDescription><ViewRegistrations>{registrations}</ViewRegistrations></SpimData>"
        );
        std::fs::write(&xml, text).unwrap();
        xml
    }

    fn psf() -> Psf {
        Psf::theoretical(PsfParams::checked(1.4, 0.52, 1.33, 1.33, 0.0).unwrap())
    }

    #[test]
    fn deconvolve_scene_round_trips_real_bdv_views_and_restored() {
        grana_log::memory::reset_peak();
        let root = workspace("scene");
        let xml = fixture(&root, [32, 8, 4], 1.0);
        let dataset = crate::load_bdv(&xml, 0, 0, &|_| psf()).unwrap();
        let settings = Settings::new(2, 0.0);
        let output = root.join("scene.ome.zarr");
        let request = DeconvolveRequest {
            dataset: &dataset,
            output: &output,
            time: 0,
            settings: &settings,
            resume: None,
            gpu_budget: 1 << 30,
            memory_budget: None,
            scene: true,
        };
        let summary = deconvolve_to(&request, &Cancel::new(), &mut |_| {}).unwrap();
        assert_eq!(summary.width(), 33);
        let report = grana_format::zarr::validate_store(&output).unwrap();
        let scene = report.scene().expect("the scene output reports its graph");
        assert_eq!(scene.systems().len(), 1);
        assert_eq!(scene.transforms().len(), 3);
        assert_eq!(scene.members().len(), 3);
        assert!(scene.members().iter().all(|member| member.connected()));
        let lines = scene.lines();
        assert!(
            lines.iter().any(|line| line
                .contains("scene member view-0-channel-0 system=physical connected=true")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|line| line
                .contains("scene member restored-channel-0 system=physical connected=true")),
            "{lines:?}"
        );
        let image = grana_format::zarr::Image::open(&output).unwrap();
        assert_eq!(image.pyramid().level(0).extent(), Extent::new(33, 8, 4));
        let data = image.read_region(0, 0, 0, 0..33, 0..8, 0..4).unwrap();
        assert!(data.value(0).is_finite());
        assert!(data.value(data.voxel_count() / 2) > 0.0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deconvolve_scene_resumes_member_chunks_after_interruption() {
        grana_log::memory::reset_peak();
        let root = workspace("scene-resume");
        let xml = fixture(&root, [320, 12, 8], 0.0);
        let dataset = crate::load_bdv(&xml, 0, 0, &|_| psf()).unwrap();
        let settings = Settings::new(2, 0.0);
        let output = root.join("scene-resumed.ome.zarr");
        let fingerprint = "bdv-scene-resume";
        let stop = Cancel::new();
        let trigger = stop.clone();
        let first = DeconvolveRequest {
            dataset: &dataset,
            output: &output,
            time: 0,
            settings: &settings,
            resume: Some(grana_format::zarr::Resume::new(fingerprint, false)),
            gpu_budget: 1 << 30,
            memory_budget: None,
            scene: true,
        };
        let interrupted = deconvolve_to(&first, &stop, &mut |update| {
            if let DeconvolveUpdate::Progress(Stage::Write, done, _) = update
                && done >= 1
            {
                trigger.trigger();
            }
        });
        assert!(interrupted.is_err());
        assert!(!output.exists());
        assert!(
            grana_format::zarr::resume_chunks(&output, fingerprint) >= 1,
            "the interrupted scene write recorded verified member chunks"
        );
        assert_eq!(crate::saved_iterations(&output, fingerprint), Some(2));
        let second = DeconvolveRequest {
            resume: Some(grana_format::zarr::Resume::new(fingerprint, true)),
            ..first
        };
        let summary = deconvolve_to(&second, &Cancel::new(), &mut |_| {}).unwrap();
        assert!(summary.resumed() >= 3, "resumed {}", summary.resumed());
        assert_eq!(grana_format::zarr::resume_chunks(&output, fingerprint), 0);
        assert_eq!(crate::saved_iterations(&output, fingerprint), None);
        let report = grana_format::zarr::validate_store(&output).unwrap();
        let scene = report.scene().expect("the scene output reports its graph");
        assert_eq!(scene.members().len(), 3);
        assert!(scene.members().iter().all(|member| member.connected()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deconvolve_scene_rejects_a_tiny_memory_budget_without_output() {
        grana_log::memory::reset_peak();
        let root = workspace("scene-budget");
        let xml = fixture(&root, [32, 8, 4], 0.0);
        let dataset = crate::load_bdv(&xml, 0, 0, &|_| psf()).unwrap();
        let settings = Settings::new(1, 0.0);
        let output = root.join("scene-budget.ome.zarr");
        let request = DeconvolveRequest {
            dataset: &dataset,
            output: &output,
            time: 0,
            settings: &settings,
            resume: Some(grana_format::zarr::Resume::new("scene-budget", false)),
            gpu_budget: 1 << 30,
            memory_budget: Some(1),
            scene: true,
        };
        let error = deconvolve_to(&request, &Cancel::new(), &mut |_| {})
            .err()
            .expect("the low memory budget fails")
            .to_string();
        assert!(error.contains("memory budget"), "{error}");
        assert!(!output.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deconvolve_resumes_multichunk_bdv_after_interruption() {
        grana_log::memory::reset_peak();
        let root = workspace("resume");
        let xml = fixture(&root, [320, 12, 8], 0.0);
        let dataset = crate::load_bdv(&xml, 0, 0, &|_| psf()).unwrap();
        let settings = Settings::new(2, 0.0);
        let output = root.join("resumed.ome.zarr");
        let fingerprint = "bdv-multichunk-resume";
        let stop = Cancel::new();
        let trigger = stop.clone();
        let first = DeconvolveRequest {
            dataset: &dataset,
            output: &output,
            time: 0,
            settings: &settings,
            resume: Some(grana_format::zarr::Resume::new(fingerprint, false)),
            gpu_budget: 1 << 30,
            memory_budget: None,
            scene: false,
        };
        let interrupted = deconvolve_to(&first, &stop, &mut |update| {
            if let DeconvolveUpdate::Progress(Stage::Write, done, _) = update
                && done >= 1
            {
                trigger.trigger();
            }
        });
        assert!(interrupted.is_err());
        assert!(
            grana_format::zarr::resume_chunks(&output, fingerprint) >= 1,
            "the interrupted write recorded verified output chunks"
        );
        assert_eq!(crate::saved_iterations(&output, fingerprint), Some(2));
        let second = DeconvolveRequest {
            resume: Some(grana_format::zarr::Resume::new(fingerprint, true)),
            ..first
        };
        let summary = deconvolve_to(&second, &Cancel::new(), &mut |_| {}).unwrap();
        assert!(summary.resumed() >= 3, "resumed {}", summary.resumed());
        assert_eq!(grana_format::zarr::resume_chunks(&output, fingerprint), 0);
        assert_eq!(crate::saved_iterations(&output, fingerprint), None);
        grana_format::zarr::validate_store(&output).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deconvolve_low_budgets_fail_with_over_budget_peaks() {
        grana_log::memory::reset_peak();
        let root = workspace("budget");
        let xml = fixture(&root, [32, 8, 4], 0.0);
        let dataset = crate::load_bdv(&xml, 0, 0, &|_| psf()).unwrap();
        let settings = Settings::new(1, 0.0);
        let output = root.join("memory.ome.zarr");
        let memory_request = DeconvolveRequest {
            dataset: &dataset,
            output: &output,
            time: 0,
            settings: &settings,
            resume: None,
            gpu_budget: 1 << 30,
            memory_budget: Some(1),
            scene: false,
        };
        let error = deconvolve_to(&memory_request, &Cancel::new(), &mut |_| {})
            .err()
            .expect("the low memory budget fails")
            .to_string();
        assert!(error.contains("memory budget"), "{error}");
        assert!(!output.exists());
        let gpu_output = root.join("gpu.ome.zarr");
        let gpu_request = DeconvolveRequest {
            output: &gpu_output,
            memory_budget: None,
            gpu_budget: 1,
            ..memory_request
        };
        let mut observed = 0u64;
        let mut notify = |update: DeconvolveUpdate| match update {
            DeconvolveUpdate::Gpu { bytes } => observed = observed.max(bytes),
            DeconvolveUpdate::Plan { total_bytes, .. } => observed = observed.max(total_bytes),
            _ => {}
        };
        let error = deconvolve_to(&gpu_request, &Cancel::new(), &mut notify)
            .err()
            .expect("the low graphics budget fails")
            .to_string();
        assert!(error.contains("graphics"), "{error}");
        assert!(
            observed > 1,
            "the reported peak {observed} exceeds the one byte budget"
        );
        assert!(!gpu_output.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deconvolve_filters_bdv_channel_selects_psf_and_round_trips_scene() {
        grana_log::memory::reset_peak();
        let root = workspace("channels");
        let xml = multi_channel_fixture(&root, [32, 8, 4]);
        let psf0 = psf();
        let psf1 = Psf::theoretical(PsfParams::checked(1.4, 0.64, 1.33, 1.33, 0.0).unwrap());
        assert_ne!(psf0.digest(), psf1.digest());
        let calls = std::cell::RefCell::new(Vec::new());
        let dataset = crate::load_bdv(&xml, 0, 1, &|channel| {
            calls.borrow_mut().push(channel);
            match channel {
                1 => psf1.clone(),
                _ => psf0.clone(),
            }
        })
        .unwrap();
        assert_eq!(calls.borrow().as_slice(), &[1, 1]);
        assert_eq!(dataset.channel(), 1);
        assert_eq!(dataset.views().len(), 2);
        assert!(dataset.views().iter().all(|view| view.series() >= 2));
        assert!(dataset.views().iter().all(|view| view.channel() == 0));
        assert!(
            dataset
                .views()
                .iter()
                .all(|view| view.psf().digest() == psf1.digest())
        );
        let error = crate::load_bdv(&xml, 0, 7, &|_| psf0.clone())
            .err()
            .expect("a missing channel fails")
            .to_string();
        assert!(error.contains("channels 0, 1"), "{error}");
        assert!(error.contains("channel 7"), "{error}");
        let settings = Settings::new(2, 0.0);
        let output = root.join("channels.ome.zarr");
        let request = DeconvolveRequest {
            dataset: &dataset,
            output: &output,
            time: 0,
            settings: &settings,
            resume: None,
            gpu_budget: 1 << 30,
            memory_budget: None,
            scene: true,
        };
        let summary = deconvolve_to(&request, &Cancel::new(), &mut |_| {}).unwrap();
        assert_eq!(summary.width(), 33);
        assert_eq!(summary.channels(), 1);
        let report = grana_format::zarr::validate_store(&output).unwrap();
        let scene = report.scene().expect("the scene output reports its graph");
        assert_eq!(scene.members().len(), 3);
        assert!(scene.members().iter().all(|member| member.connected()));
        let lines = scene.lines();
        for member in ["view-0-channel-1", "view-1-channel-1", "restored-channel-1"] {
            assert!(
                lines
                    .iter()
                    .any(|line| line.contains(&format!("scene member {member} "))),
                "{lines:?}"
            );
        }
        let image = grana_format::zarr::Image::open(&output).unwrap();
        assert_eq!(image.pyramid().level(0).extent(), Extent::new(33, 8, 4));
        assert_eq!(image.pyramid().channels()[0].name(), "GFP");
        let data = image.read_region(0, 0, 0, 0..33, 0..8, 0..4).unwrap();
        assert!(data.value(0).is_finite());
        assert!(data.value(data.voxel_count() / 2) > 0.0);
        let low_output = root.join("channels-budget.ome.zarr");
        let low = DeconvolveRequest {
            dataset: &dataset,
            output: &low_output,
            time: 0,
            settings: &settings,
            resume: Some(grana_format::zarr::Resume::new("channels-budget", false)),
            gpu_budget: 1 << 30,
            memory_budget: Some(1),
            scene: true,
        };
        let error = deconvolve_to(&low, &Cancel::new(), &mut |_| {})
            .err()
            .expect("the low memory budget fails")
            .to_string();
        assert!(error.contains("memory budget"), "{error}");
        assert!(!low_output.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
