use std::ops::Range;
use std::path::Path;

use grana_archive::{Block, Channel as WriteChannel, Fill, ImageSpec};
use grana_exec::Cancel;
use grana_image::{Image, Source};
use grana_optics::{Kernel, Psf};
use grana_restore::{JointGrid, JointView, Restorer};
use grana_volume::{Calibration, ChannelInfo, Extent, Intensity, Level, Spacing, VoxelData};
use grana_warp::Warp;

use crate::fusion::{self, Sampler};
use crate::{Error, Summary};

#[cfg(test)]
const CANCELLED: &str = "the multi-view deconvolution was cancelled";
#[cfg(test)]
const FLOOR: f32 = 1.0e-6;
const LEVEL_LIMIT: usize = 6;
const LEVEL_FLOOR: u32 = 32;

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

#[derive(Clone)]
struct Prepared {
    values: Vec<f32>,
    extent: Extent,
    spacing: Spacing,
    warp: Warp,
    inverse: Warp,
    kernel: Kernel,
}

impl Sampler for Prepared {
    fn extent(&self) -> Extent {
        self.extent
    }

    fn spacing(&self) -> Spacing {
        self.spacing
    }

    fn read(&self, ranges: &[Range<u32>; 3]) -> Result<Vec<f32>, Error> {
        let dims = dims_of(self.extent);
        let mut values = Vec::new();
        for z in ranges[2].clone() {
            for y in ranges[1].clone() {
                for x in ranges[0].clone() {
                    values.push(
                        self.values[x as usize + dims[0] * (y as usize + dims[1] * z as usize)],
                    );
                }
            }
        }
        Ok(values)
    }
}

struct Meta {
    info: ChannelInfo,
    calibration: Calibration,
    interval: f32,
}

pub fn deconvolve(
    dataset: &Dataset,
    time: u32,
    channel: usize,
    settings: &Settings,
    cancel: &Cancel,
) -> Result<Reconstruction, Error> {
    let prepared = prepare_all(dataset, time, channel)?;
    let values = restore(
        &prepared,
        dataset.extent,
        dataset.spacing,
        dataset.origin,
        settings,
        cancel,
    )?;
    Ok(Reconstruction {
        extent: dataset.extent,
        spacing: dataset.spacing,
        origin: dataset.origin,
        values,
    })
}

pub fn deconvolve_to(
    dataset: &Dataset,
    output: &Path,
    time: u32,
    channel: usize,
    settings: &Settings,
    cancel: &Cancel,
) -> Result<Summary, Error> {
    let mut prepared = Vec::with_capacity(dataset.views.len());
    let mut meta = None;
    for view in &dataset.views {
        let (view_prepared, view_meta) = prepare(view, time, channel)?;
        if meta.is_none() {
            meta = Some(view_meta);
        }
        prepared.push(view_prepared);
    }
    let meta = meta.expect("a multi-view dataset holds a view");
    let values = restore(
        &prepared,
        dataset.extent,
        dataset.spacing,
        dataset.origin,
        settings,
        cancel,
    )?;
    let extent = dataset.extent;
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
    let mut progress = |_: usize, _: usize| {};
    let mut image = ImageSpec {
        name: &name,
        channels: &channels,
        levels: &levels,
        placement: dataset.origin,
        frames: 1,
        interval: Some(meta.interval),
        sample: grana_volume::VoxelFormat::F32,
        calibration: meta.calibration,
        fill: Fill::FinestLevel(&fill),
        cancel,
        progress: &mut progress,
        sidecar: None,
    };
    let written = grana_format::zarr::write_image(output, &mut image)
        .map_err(|error| Error::new(error.to_string()))?;
    Ok(Summary::from_parts(crate::run::SummaryParts {
        width: extent.x(),
        height: extent.y(),
        depth: extent.z(),
        channels: 1,
        frames: 1,
        series: dataset.views[0].series(),
        levels: levels.len(),
        bytes: written.bytes(),
        offsets: Vec::new(),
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
    let image = Image::open_with_cache(&source, None)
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
    let ranges = [0..extent.x(), 0..extent.y(), 0..extent.z()];
    let data = image
        .read_region(time, 0, channel, &ranges, &Warp::IDENTITY)
        .map_err(|error| Error::new(error.to_string()))?;
    let count = extent.voxel_count() as usize;
    let values: Vec<f32> = (0..count).map(|index| data.value(index)).collect();
    if values
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0)
    {
        return Err(Error::new(format!(
            "{} holds a negative or non-finite intensity, which deconvolution cannot read",
            source.label()
        )));
    }
    let inverse = view
        .warp
        .inverted()
        .ok_or_else(|| Error::new("a multi-view view carries an invertible registration warp"))?;
    let meta = Meta {
        info,
        calibration: pyramid.calibration(),
        interval: pyramid.frame_interval(),
    };
    Ok((
        Prepared {
            values,
            extent,
            spacing,
            warp: view.warp.clone(),
            inverse,
            kernel: kernel_of(&view.psf, spacing),
        },
        meta,
    ))
}

fn kernel_of(psf: &Psf, spacing: Spacing) -> Kernel {
    match psf {
        Psf::Theoretical(params) => Kernel::new(*params, spacing),
        Psf::Measured(measured) => {
            let middle = &measured.kernels()[measured.kernels().len() / 2];
            if measured.spacing() == spacing {
                middle.clone()
            } else {
                middle.resample(measured.spacing(), spacing)
            }
        }
    }
}

fn restore(
    views: &[Prepared],
    extent: Extent,
    spacing: Spacing,
    origin: [f32; 3],
    settings: &Settings,
    cancel: &Cancel,
) -> Result<Vec<f32>, Error> {
    for view in views {
        if view
            .values
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
        {
            return Err(Error::new(
                "a multi-view view holds a negative or non-finite intensity, which deconvolution cannot read",
            ));
        }
    }
    let shared = dims_of(extent);
    let count = shared[0] * shared[1] * shared[2];
    let grid = fusion::Grid::new(origin, spacing);
    let region = fusion::Region::new([0; 3], [extent.x(), extent.y(), extent.z()]);
    let fused_views = views
        .iter()
        .map(|view| fusion::View::new(view, [0.0; 3], view.warp.clone(), 0.0))
        .collect::<Vec<_>>();
    let mut estimate = vec![0.0f32; count];
    fusion::blend(&grid, region, &fused_views, &mut estimate)?;
    let joint_views = views
        .iter()
        .map(|view| {
            let (forward, forward_offset) = affine_of(&view.warp);
            let (inverse, inverse_offset) = affine_of(&view.inverse);
            JointView {
                dims: dims32(view.extent),
                spacing: view.spacing.axes(),
                measured: &view.values,
                kernel_dims: view.kernel.dims(),
                kernel: view.kernel.values(),
                forward,
                forward_offset,
                inverse,
                inverse_offset,
            }
        })
        .collect::<Vec<_>>();
    let shared_grid = JointGrid {
        dims: dims32(extent),
        spacing: spacing.axes(),
        origin,
    };
    Restorer::shared()
        .map_err(Error::new)?
        .joint_restore(
            &shared_grid,
            &estimate,
            &joint_views,
            settings.iterations,
            settings.tikhonov,
            cancel,
        )
        .map_err(Error::new)
}

fn dims32(extent: Extent) -> [u32; 3] {
    [extent.x(), extent.y(), extent.z()]
}

fn affine_of(warp: &Warp) -> ([[f32; 3]; 3], [f32; 3]) {
    match warp {
        Warp::Shift(offset) => ([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], *offset),
        Warp::Affine(matrix, offset) => (*matrix, *offset),
        Warp::Field(_) => panic!("a multi-view view carries an affine registration warp"),
    }
}

#[cfg(test)]
fn restore_cpu(
    views: &[Prepared],
    extent: Extent,
    spacing: Spacing,
    origin: [f32; 3],
    settings: &Settings,
    cancel: &Cancel,
) -> Result<Vec<f32>, Error> {
    let shared = dims_of(extent);
    let count = shared[0] * shared[1] * shared[2];
    let grid = fusion::Grid::new(origin, spacing);
    let region = fusion::Region::new([0; 3], [extent.x(), extent.y(), extent.z()]);
    let fused_views = views
        .iter()
        .map(|view| fusion::View::new(view, [0.0; 3], view.warp.clone(), 0.0))
        .collect::<Vec<_>>();
    let mut estimate = vec![0.0f32; count];
    fusion::blend(&grid, region, &fused_views, &mut estimate)?;
    let origin = origin.map(f64::from);
    let step = spacing.axes().map(f64::from);
    for _ in 0..settings.iterations {
        if cancel.cancelled() {
            return Err(Error::new(CANCELLED));
        }
        let mut numerator = vec![0.0f32; count];
        let mut denominator = vec![0.0f32; count];
        for view in views {
            let own = dims_of(view.extent);
            let projected = to_view(&estimate, view, origin, step, shared);
            let blurred = blur(&projected, own, &view.kernel, false);
            let ratio = view
                .values
                .iter()
                .zip(&blurred)
                .map(|(measured, blurred)| measured / blurred.max(FLOOR))
                .collect::<Vec<_>>();
            let corrected = blur(&ratio, own, &view.kernel, true);
            let back = to_shared(&corrected, view, origin, step, shared);
            let ones = vec![1.0f32; view.values.len()];
            let cover = to_shared(&ones, view, origin, step, shared);
            for ((num, den), (back, cover)) in numerator
                .iter_mut()
                .zip(&mut denominator)
                .zip(back.iter().zip(&cover))
            {
                *num += back;
                *den += cover;
            }
        }
        for (value, (num, den)) in estimate.iter_mut().zip(numerator.iter().zip(&denominator)) {
            if *den > 0.0 {
                *value *= num / (den + settings.tikhonov * *value);
            }
            if !value.is_finite() || *value < 0.0 {
                return Err(Error::new("the multi-view deconvolution diverged"));
            }
        }
    }
    Ok(estimate)
}

#[cfg(test)]
fn to_view(
    shared_values: &[f32],
    view: &Prepared,
    origin: [f64; 3],
    step: [f64; 3],
    shared_dims: [usize; 3],
) -> Vec<f32> {
    let own = dims_of(view.extent);
    let mut out = vec![0.0f32; own[0] * own[1] * own[2]];
    for z in 0..own[2] {
        for y in 0..own[1] {
            for x in 0..own[0] {
                let world = [
                    (x as f32 + 0.5) * view.spacing.axes()[0],
                    (y as f32 + 0.5) * view.spacing.axes()[1],
                    (z as f32 + 0.5) * view.spacing.axes()[2],
                ];
                let placed = view.inverse.placed(world);
                let point = [0, 1, 2]
                    .map(|axis| (f64::from(placed[axis]) - origin[axis]) / step[axis] - 0.5);
                out[x + own[0] * (y + own[1] * z)] =
                    gather(shared_values, shared_dims, point).unwrap_or(0.0);
            }
        }
    }
    out
}

#[cfg(test)]
fn to_shared(
    view_values: &[f32],
    view: &Prepared,
    origin: [f64; 3],
    step: [f64; 3],
    shared_dims: [usize; 3],
) -> Vec<f32> {
    let own = dims_of(view.extent);
    let own_step = view.spacing.axes().map(f64::from);
    let mut out = vec![0.0f32; shared_dims[0] * shared_dims[1] * shared_dims[2]];
    for z in 0..shared_dims[2] {
        for y in 0..shared_dims[1] {
            for x in 0..shared_dims[0] {
                let world = [0, 1, 2].map(|axis| {
                    (origin[axis] + ([x, y, z][axis] as f64 + 0.5) * step[axis]) as f32
                });
                let placed = view.warp.placed(world);
                let point = [0, 1, 2].map(|axis| f64::from(placed[axis]) / own_step[axis] - 0.5);
                out[x + shared_dims[0] * (y + shared_dims[1] * z)] =
                    gather(view_values, own, point).unwrap_or(0.0);
            }
        }
    }
    out
}

#[cfg(test)]
fn gather(values: &[f32], dims: [usize; 3], point: [f64; 3]) -> Option<f32> {
    if (0..3).any(|axis| point[axis] < 0.0 || point[axis] > (dims[axis] - 1) as f64) {
        return None;
    }
    let mut base = [0usize; 3];
    let mut fraction = [0.0f64; 3];
    for axis in 0..3 {
        let room = dims[axis].saturating_sub(2);
        let floor = point[axis].floor() as i64;
        let held = floor.clamp(0, room as i64) as usize;
        base[axis] = held;
        fraction[axis] = (point[axis] - held as f64).clamp(0.0, 1.0);
    }
    let mut total = 0.0f64;
    for corner in 0..8usize {
        let mut weight = 1.0f64;
        let mut index = [0usize; 3];
        for axis in 0..3 {
            let high = (corner >> axis) & 1 == 1;
            weight *= if high {
                fraction[axis]
            } else {
                1.0 - fraction[axis]
            };
            index[axis] = (base[axis] + usize::from(high)).min(dims[axis] - 1);
        }
        total += weight * f64::from(values[index[0] + dims[0] * (index[1] + dims[1] * index[2])]);
    }
    Some(total as f32)
}

#[cfg(test)]
fn blur(values: &[f32], dims: [usize; 3], kernel: &Kernel, flipped: bool) -> Vec<f32> {
    let kernel_dims = kernel.dims();
    let taps = kernel.values();
    let half = kernel_dims.map(|extent| (extent / 2) as i64);
    let mut out = vec![0.0f32; values.len()];
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                let mut total = 0.0f32;
                for tz in 0..kernel_dims[2] as i64 {
                    let source_z = mirror(z as i64 + tz - half[2], dims[2]);
                    for ty in 0..kernel_dims[1] as i64 {
                        let source_y = mirror(y as i64 + ty - half[1], dims[1]);
                        for tx in 0..kernel_dims[0] as i64 {
                            let source_x = mirror(x as i64 + tx - half[0], dims[0]);
                            let tap = if flipped {
                                (kernel_dims[0] as i64 - 1 - tx)
                                    + kernel_dims[0] as i64
                                        * ((kernel_dims[1] as i64 - 1 - ty)
                                            + kernel_dims[1] as i64
                                                * (kernel_dims[2] as i64 - 1 - tz))
                            } else {
                                tx + kernel_dims[0] as i64 * (ty + kernel_dims[1] as i64 * tz)
                            };
                            total += taps[tap as usize]
                                * values[source_x + dims[0] * (source_y + dims[1] * source_z)];
                        }
                    }
                }
                out[x + dims[0] * (y + dims[1] * z)] = total;
            }
        }
    }
    out
}

#[cfg(test)]
fn mirror(value: i64, limit: usize) -> usize {
    if limit <= 1 {
        return 0;
    }
    let span = limit as i64;
    let mut mirrored = value;
    if mirrored < 0 {
        mirrored = -mirrored;
    } else if mirrored >= span {
        mirrored = 2 * (span - 1) - mirrored;
    }
    mirrored.clamp(0, span - 1) as usize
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

#[cfg(test)]
mod tests {
    use super::*;

    const SIDE: usize = 24;

    fn extent() -> Extent {
        Extent::new(SIDE as u32, SIDE as u32, SIDE as u32)
    }

    fn spacing() -> Spacing {
        Spacing::new(1.0, 1.0, 1.0)
    }

    fn truth() -> Vec<f32> {
        let blobs = [
            ([7.0, 8.0, 7.0], 1.1f32, 1.0f32),
            ([16.0, 15.0, 9.0], 1.1, 1.0),
            ([9.0, 16.0, 17.0], 1.1, 1.0),
            ([17.0, 8.0, 18.0], 1.1, 1.0),
            ([12.0, 12.0, 12.0], 0.8, 1.2),
        ];
        let mut values = vec![0.02f32; SIDE * SIDE * SIDE];
        for z in 0..SIDE {
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let point = [x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5];
                    let mut total = 0.02f32;
                    for (center, sigma, amplitude) in blobs {
                        let distance = [0, 1, 2]
                            .map(|axis| point[axis] - center[axis])
                            .iter()
                            .map(|value| value * value)
                            .sum::<f32>();
                        total += amplitude * (-distance / (2.0 * sigma * sigma)).exp();
                    }
                    values[x + SIDE * (y + SIDE * z)] = total;
                }
            }
        }
        values
    }

    fn kernel(sigma: [f64; 3], half: [u32; 3]) -> Kernel {
        let dims = half.map(|value| 2 * value + 1);
        let mut values = vec![0.0f32; (dims[0] * dims[1] * dims[2]) as usize];
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let offset = [
                        x as f64 - half[0] as f64,
                        y as f64 - half[1] as f64,
                        z as f64 - half[2] as f64,
                    ];
                    let distance = (offset[0] / sigma[0]).powi(2)
                        + (offset[1] / sigma[1]).powi(2)
                        + (offset[2] / sigma[2]).powi(2);
                    values[(x + dims[0] * (y + dims[1] * z)) as usize] =
                        (-0.5 * distance).exp() as f32;
                }
            }
        }
        Kernel::from_values(dims, values)
    }

    fn centered(axis: [f32; 3], degrees: f32) -> Warp {
        let center = [(SIDE / 2) as f32; 3];
        let base = Warp::rotated(axis, degrees, [0.0; 3]);
        let placed = base.placed(center);
        let translation = [0, 1, 2].map(|axis| center[axis] - placed[axis]);
        Warp::rotated(axis, degrees, translation)
    }

    fn prepared(values: Vec<f32>, warp: Warp, kernel: Kernel) -> Prepared {
        Prepared {
            values,
            extent: extent(),
            spacing: spacing(),
            inverse: warp.inverted().expect("the test warp inverts"),
            warp,
            kernel,
        }
    }

    fn error(values: &[f32], truth: &[f32]) -> f64 {
        let margin = 3i64;
        let side = SIDE as i64;
        let mut total = 0.0f64;
        let mut count = 0.0f64;
        for z in margin..side - margin {
            for y in margin..side - margin {
                for x in margin..side - margin {
                    let index = (x + side * (y + side * z)) as usize;
                    let delta = f64::from(values[index] - truth[index]);
                    total += delta * delta;
                    count += 1.0;
                }
            }
        }
        (total / count).sqrt()
    }

    fn scene() -> (Prepared, Prepared, Vec<f32>) {
        let truth = truth();
        let kernel_z = kernel([0.8, 0.8, 2.2], [2, 2, 5]);
        let plain = prepared(
            blur(&truth, [SIDE; 3], &kernel_z, false),
            Warp::IDENTITY,
            kernel_z,
        );
        let turned_warp = centered([1.0, 0.0, 0.0], 90.0);
        let kernel_t = kernel([0.8, 0.8, 2.2], [2, 2, 5]);
        let turned = {
            let mut probe = prepared(
                vec![0.0; SIDE * SIDE * SIDE],
                turned_warp.clone(),
                kernel_t.clone(),
            );
            let projected = to_view(&truth, &probe, [0.0; 3], [1.0; 3], [SIDE; 3]);
            probe.values = blur(&projected, [SIDE; 3], &kernel_t, false);
            probe
        };
        (plain, turned, truth)
    }

    fn fused(views: &[Prepared]) -> Vec<f32> {
        let grid = fusion::Grid::new([0.0; 3], spacing());
        let region = fusion::Region::new([0; 3], [SIDE as u32; 3]);
        let views = views
            .iter()
            .map(|view| fusion::View::new(view, [0.0; 3], view.warp.clone(), 0.0))
            .collect::<Vec<_>>();
        let mut out = vec![0.0f32; SIDE * SIDE * SIDE];
        fusion::blend(&grid, region, &views, &mut out).expect("the scene fuses");
        out
    }

    #[test]
    fn two_views_restore_what_neither_sees_sharp_alone() {
        let (plain, turned, truth) = scene();
        let both = fused(&[plain.clone(), turned.clone()]);
        let settings = Settings::new(25, 0.0);
        let multi = restore_cpu(
            &[plain.clone(), turned.clone()],
            extent(),
            spacing(),
            [0.0; 3],
            &settings,
            &Cancel::default(),
        )
        .expect("the joint restoration runs");
        let single = restore_cpu(
            std::slice::from_ref(&plain),
            extent(),
            spacing(),
            [0.0; 3],
            &settings,
            &Cancel::default(),
        )
        .expect("the single restoration runs");
        let fused_error = error(&both, &truth);
        let single_error = error(&single, &truth);
        let multi_error = error(&multi, &truth);
        assert!(
            multi_error < fused_error * 0.75,
            "the joint restoration beats the fused input: {multi_error} against {fused_error}"
        );
        assert!(
            multi_error < single_error,
            "the second view carries the resolution the first one lacks: {multi_error} against {single_error}"
        );
    }

    #[test]
    fn tikhonov_damping_keeps_the_restoration_finite_and_tamer() {
        let (plain, turned, truth) = scene();
        let plain_run = restore_cpu(
            &[plain.clone(), turned.clone()],
            extent(),
            spacing(),
            [0.0; 3],
            &Settings::new(25, 0.0),
            &Cancel::default(),
        )
        .expect("the plain restoration runs");
        let damped = restore_cpu(
            &[plain.clone(), turned.clone()],
            extent(),
            spacing(),
            [0.0; 3],
            &Settings::new(25, 0.1),
            &Cancel::default(),
        )
        .expect("the damped restoration runs");
        let peak = |values: &[f32]| values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(
            damped
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0),
            "the damped restoration stays physical"
        );
        assert!(
            peak(&damped) <= peak(&plain_run) + 1.0e-6,
            "damping lowers the peak: {} against {}",
            peak(&damped),
            peak(&plain_run)
        );
        assert!(
            error(&damped, &truth) < error(&fused(&[plain.clone(), turned.clone()]), &truth),
            "the damped restoration still beats the fused input"
        );
    }

    #[test]
    fn a_single_view_restoration_beats_its_blurred_measurement() {
        let (plain, _turned, truth) = scene();
        let restored = restore_cpu(
            std::slice::from_ref(&plain),
            extent(),
            spacing(),
            [0.0; 3],
            &Settings::new(25, 0.0),
            &Cancel::default(),
        )
        .expect("the single restoration runs");
        assert!(
            error(&restored, &truth) < error(&plain.values, &truth),
            "restoration removes part of the blur: {} against {}",
            error(&restored, &truth),
            error(&plain.values, &truth)
        );
    }

    #[test]
    fn the_device_restoration_tracks_the_reference_restoration() {
        if Restorer::shared().is_err() {
            return;
        }
        let (plain, turned, truth) = scene();
        let views = [plain.clone(), turned.clone()];
        for tikhonov in [0.0f32, 0.1] {
            let settings = Settings::new(25, tikhonov);
            let reference = restore_cpu(
                &views,
                extent(),
                spacing(),
                [0.0; 3],
                &settings,
                &Cancel::default(),
            )
            .expect("the reference restoration runs");
            let device = restore(
                &views,
                extent(),
                spacing(),
                [0.0; 3],
                &settings,
                &Cancel::default(),
            )
            .expect("the device restoration runs");
            let delta = error(&device, &reference);
            let scale = error(&reference, &truth);
            assert!(
                delta < scale * 0.25,
                "the device restoration tracks the reference restoration at tikhonov {tikhonov}: {delta} against {scale}"
            );
            assert!(
                error(&device, &truth) < error(&fused(&views), &truth) * 0.8,
                "the device restoration still beats the fused input at tikhonov {tikhonov}"
            );
        }
    }

    #[test]
    fn a_negative_measurement_is_rejected() {
        let (mut plain, _turned, _truth) = scene();
        plain.values[100] = -1.0;
        let result = restore(
            &[plain],
            extent(),
            spacing(),
            [0.0; 3],
            &Settings::new(5, 0.0),
            &Cancel::default(),
        );
        assert!(result.is_err(), "a negative intensity cannot deconvolve");
    }

    #[test]
    #[should_panic(expected = "invertible")]
    fn a_field_warp_view_is_rejected_at_construction() {
        let grid = grana_warp::Grid::new([2, 1, 1], [0.0; 3], [1.0; 3], vec![[0.0; 3], [0.0; 3]]);
        let _ = View::new(
            Source::file(std::path::PathBuf::from("view.zarr")),
            0,
            Warp::field(grid),
            Psf::theoretical(grana_optics::PsfParams::new(1.2, 0.52, 1.33, 1.33, 0.0)),
        );
    }
}
