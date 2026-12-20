use std::cell::RefCell;
use std::ops::Range;
use std::path::Path;

use grana_archive::{Block, Channel as WriteChannel, Fill, ImageSpec};
use grana_exec::Cancel;
use grana_image::{Image, Source};
use grana_optics::{Kernel, Psf};
use grana_restore::{DEFAULT_JOINT_BUDGET, JointGrid, JointParams, JointView, Restorer};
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
    warp: Warp,
    psf: Psf,
}

impl View {
    pub fn new(source: Source, series: usize, warp: Warp, psf: Psf) -> Self {
        assert!(
            warp.inverted().is_some(),
            "a multi-view view carries an invertible registration warp"
        );
        Self {
            source,
            series,
            warp,
            psf,
        }
    }

    pub fn rotated(
        source: Source,
        series: usize,
        axis: [f32; 3],
        degrees: f32,
        translation: [f32; 3],
        psf: Psf,
    ) -> Self {
        Self::new(
            source,
            series,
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
}

impl Dataset {
    pub fn new(views: Vec<View>, extent: Extent, spacing: Spacing, origin: [f32; 3]) -> Self {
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
        budget_bytes: u64,
    },
}

pub fn deconvolve(
    dataset: &Dataset,
    time: u32,
    channel: usize,
    settings: &Settings,
    cancel: &Cancel,
) -> Result<Reconstruction, Error> {
    let prepared = prepare_all(dataset, time, channel)?;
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
        values: restored.values,
    })
}

pub struct DeconvolveRequest<'a> {
    pub dataset: &'a Dataset,
    pub output: &'a Path,
    pub time: u32,
    pub channel: usize,
    pub settings: &'a Settings,
    pub resume: Option<grana_format::zarr::Resume<'a>>,
    pub gpu_budget: u64,
    pub memory_budget: Option<u64>,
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
        channel,
        settings,
        resume: checkpoint,
        gpu_budget,
        memory_budget,
    } = *request;
    let notify = RefCell::new(notify);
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
        if cancel.cancelled() {
            return Err(Error::new(CANCELLED));
        }
        (*notify.borrow_mut())(DeconvolveUpdate::Progress(Stage::Prepare, index, total));
        let (view_prepared, view_meta) = prepare(view, time, channel)?;
        if meta.is_none() {
            meta = Some(view_meta);
        }
        prepared.push(view_prepared);
    }
    (*notify.borrow_mut())(DeconvolveUpdate::Progress(Stage::Prepare, total, total));
    let meta = meta.expect("a multi-view dataset holds a view");
    let restored = restore(
        &prepared,
        dataset,
        settings,
        cancel,
        &notify,
        iterations.as_mut(),
        RestoreBudget {
            gpu: gpu_budget,
            memory: memory_budget,
        },
    )?;
    let values = restored.values;
    let resumed_iterations = restored.resumed;
    let peak_gpu_bytes = restored.peak_gpu_bytes;
    let retries = restored.retries;
    let extent = dataset.extent;
    let axes = [extent.x(), extent.y(), extent.z()];
    let spacing = dataset.spacing.axes();
    let placement =
        [0, 1, 2].map(|axis| dataset.origin[axis] + 0.5 * axes[axis] as f32 * spacing[axis]);
    let low = values.iter().copied().fold(f32::INFINITY, f32::min);
    let high = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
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
    let dims = dims_of(extent);
    let fill = |block: Block| -> Result<VoxelData, String> {
        assert_eq!(
            block.level, 0,
            "a deconvolved volume fills its finest level"
        );
        let mut out = vec![0.0f32; block.voxels()];
        for z in 0..block.extent[2] as usize {
            for y in 0..block.extent[1] as usize {
                for x in 0..block.extent[0] as usize {
                    let source = (block.origin[0] as usize + x)
                        + dims[0]
                            * ((block.origin[1] as usize + y)
                                + dims[1] * (block.origin[2] as usize + z));
                    out[x + block.extent[0] as usize * (y + block.extent[1] as usize * z)] =
                        values[source];
                }
            }
        }
        Ok(VoxelData::F32(out))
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
        cancel,
        progress: &mut write,
        sidecar: None,
        metadata: &[],
    };
    let written = match checkpoint {
        Some(resume) => grana_format::zarr::write_image_resumable(output, &mut image, resume),
        None => grana_format::zarr::write_image(output, &mut image),
    }
    .map_err(|error| Error::new(error.to_string()))?;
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
        bytes: written.bytes(),
        decoded_bytes: 0,
        decode_requested_bytes: 0,
        plane_hits: 0,
        plane_built: 0,
        offsets: Vec::new(),
        resumed: written.resumed() + resumed_iterations,
        peak_gpu_bytes,
        retries,
    }))
}

fn prepare_all(dataset: &Dataset, time: u32, channel: usize) -> Result<Vec<Prepared>, Error> {
    dataset
        .views
        .iter()
        .map(|view| prepare(view, time, channel).map(|(prepared, _)| prepared))
        .collect()
}

fn prepare(view: &View, time: u32, channel: usize) -> Result<(Prepared, Meta), Error> {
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
    values: Vec<f32>,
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
    let shared = dims_of(extent);
    let count = shared[0] * shared[1] * shared[2];
    if let Some(budget) = memory_budget {
        let fixed = count as u64 * 12;
        if budget <= fixed {
            return Err(Error::new(format!(
                "the deconvolution needs at least {:.1} MiB of host memory for its full volume buffers, above the {:.1} MiB --memory-budget; raise --memory-budget, lower --jobs or process a smaller timepoint/extent, then rerun with --resume",
                fixed as f64 / (1u64 << 20) as f64,
                budget as f64 / (1u64 << 20) as f64,
            )));
        }
    }
    let blend_edge = 32u32;
    let planes = extent.z().div_ceil(blend_edge) as usize;
    let total = planes + settings.iterations as usize;
    let base = planes;
    let mut start = 0u32;
    let mut resumed = 0u64;
    let mut saved = None;
    if let Some(checkpoint) = checkpoint.as_deref() {
        saved = checkpoint.load(count)?;
    }
    let estimate = match saved {
        Some((iteration, values)) => {
            if iteration > settings.iterations {
                return Err(Error::new(format!(
                    "the deconvolution checkpoint holds iteration {iteration} and the run stops at {}",
                    settings.iterations
                )));
            }
            start = iteration;
            resumed = u64::from(iteration.max(1));
            values
        }
        None => {
            let grid = fusion::Grid::new(origin, spacing);
            let fused_views = views
                .iter()
                .map(|view| fusion::View::new(view, [0.0; 3], view.warp.clone(), 0.0))
                .collect::<Vec<_>>();
            let mut estimate = vec![0.0f32; count];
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
                        for dz in 0..depth as usize {
                            for dy in 0..height as usize {
                                let global = (x as usize)
                                    + shared[0]
                                        * ((y as usize + dy) + shared[1] * (z as usize + dz));
                                let local = width as usize * (dy + height as usize * dz);
                                estimate[global..global + width as usize]
                                    .copy_from_slice(&values[local..local + width as usize]);
                            }
                        }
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
            estimate
        }
    };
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
    let mut save = |iteration: u32, values: &[f32]| -> Result<(), String> {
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
    let mut planned = |edge: u32, bytes: u64| {
        (*notify.borrow_mut())(DeconvolveUpdate::Plan {
            edge,
            bytes,
            budget_bytes: gpu_budget,
        });
    };
    let outcome = {
        let sink = grana_restore::JointSink::new(&mut iterations, &mut save)
            .with_retry(&mut retry)
            .with_planned(&mut planned);
        Restorer::shared()
            .map_err(Error::new)?
            .joint_restore(
                &shared_grid,
                estimate,
                &joint_views,
                JointParams {
                    iterations: settings.iterations,
                    tikhonov: settings.tikhonov,
                    start,
                    budget: gpu_budget,
                    memory: memory_budget,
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
        values: outcome.into_values(),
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

fn dims_of(extent: Extent) -> [usize; 3] {
    [
        extent.x() as usize,
        extent.y() as usize,
        extent.z() as usize,
    ]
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
