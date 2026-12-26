use std::collections::VecDeque;
use std::ops::Range;

use rayon::prelude::*;

use grana_core::{ChannelInfo, Extent, Level, Spacing, VoxelData, VoxelFormat};
use grana_scene::{
    BooleanOperator, BooleanSpec, DerivedSpec, EnhanceKind, EnhanceSpec, GAUSSIAN_REACH,
    LinearSpec, MorphologyKind, Operation, PixelClassifierSpec, StainKind, enhancement_halo,
    median_halo, morphology_halo,
};

use super::ChannelsError;
use grana_base::fault::Fault;

const HALO_LIMIT: u32 = 256;
const TUBENESS_CUTOFF: f64 = 0.05;
const DOG_RATIO: f32 = 1.6;

pub(super) trait RegionSource {
    fn read(&self, channel: usize, ranges: &[Range<u32>; 3]) -> Result<VoxelData, ChannelsError>;
}

pub(super) fn halo(spec: &DerivedSpec, info: Level) -> Result<[u32; 3], ChannelsError> {
    let extent = info.extent();
    let limits = [extent.x(), extent.y(), extent.z()];
    let spacing = info.spacing();
    let result = match spec.operation() {
        Operation::Smooth(smooth) => smooth_halo(spacing, smooth.sigma(), extent),
        Operation::Median(median) => {
            median_halo(median.radius(), spacing, extent).ok_or_else(|| {
                ChannelsError::derived(Fault::MedianRadius {
                    name: spec.name().to_string(),
                })
            })?
        }
        Operation::Morphology(morphology) => {
            morphology_halo(morphology.kind(), morphology.radius(), spacing, extent).ok_or_else(
                || {
                    ChannelsError::derived(Fault::MorphologyRadius {
                        name: spec.name().to_string(),
                    })
                },
            )?
        }
        Operation::Enhance(enhancement) => enhancement_halo(enhancement.sigma(), spacing, extent)
            .ok_or_else(|| {
            ChannelsError::derived(Fault::EnhanceSigma {
                name: spec.name().to_string(),
            })
        })?,
        Operation::Background(background) => {
            let radius = background.radius();
            let steps = [spacing.x(), spacing.y(), spacing.z()];
            let mut halo = [0u32; 3];
            for axis in 0..3 {
                if limits[axis] <= 1 {
                    continue;
                }
                halo[axis] = (radius / steps[axis]).round().max(1.0) as u32;
            }
            halo
        }
        Operation::PixelClassifier(classifier) => match classifier.sigma() {
            Some(sigma) => smooth_halo(spacing, sigma, extent),
            None => [0; 3],
        },
        Operation::Threshold(_)
        | Operation::Ratio(_)
        | Operation::Mask { .. }
        | Operation::Restore(_)
        | Operation::Bleach
        | Operation::Linear(_)
        | Operation::Stain(_)
        | Operation::Boolean(_)
        | Operation::Plugin(_)
        | Operation::Distance(_) => [0; 3],
    };
    check_halo(spec.name(), result, &limits)?;
    Ok(result)
}

fn smooth_halo(spacing: Spacing, sigma: f32, extent: Extent) -> [u32; 3] {
    let limits = [extent.x(), extent.y(), extent.z()];
    let steps = [spacing.x(), spacing.y(), spacing.z()];
    let mut halo = [0u32; 3];
    for axis in 0..3 {
        if limits[axis] <= 1 {
            continue;
        }
        halo[axis] = (GAUSSIAN_REACH * sigma / steps[axis]).ceil() as u32;
    }
    halo
}

fn check_halo(name: &str, halo: [u32; 3], limits: &[u32; 3]) -> Result<(), ChannelsError> {
    for axis in 0..3 {
        if halo[axis] > HALO_LIMIT || halo[axis] >= limits[axis] {
            return Err(ChannelsError::derived(Fault::OperatorHalo {
                name: name.to_string(),
            }));
        }
    }
    Ok(())
}

pub(super) fn read(
    spec: &DerivedSpec,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    info: Level,
    channels: &[ChannelInfo],
) -> Result<VoxelData, ChannelsError> {
    match spec.operation() {
        Operation::Smooth(smooth) => {
            smooth_channel(spec, reader, ranges, info, smooth.sigma(), channels)
        }
        Operation::Threshold(threshold) => {
            threshold_channel(spec, reader, ranges, channels, threshold.threshold())
        }
        Operation::Median(_) => median_channel(spec, reader, ranges, info, channels),
        Operation::Morphology(morphology) => {
            morphology_channel(spec, morphology.kind(), reader, ranges, info, channels)
        }
        Operation::Enhance(enhancement) => {
            enhancement_channel(spec, *enhancement, reader, ranges, info, channels)
        }
        Operation::Background(_) => background_channel(spec, reader, ranges, info, channels),
        Operation::Ratio(ratio) => {
            ratio_channel(spec, reader, ranges, channels, ratio.denominator())
        }
        Operation::Linear(linear) => linear_channel(spec, reader, ranges, channels, linear),
        Operation::Stain(stain) => stain_channel(
            spec,
            reader,
            ranges,
            channels,
            stain.kind(),
            stain.channels(),
        ),
        Operation::Boolean(boolean) => boolean_channel(spec, reader, ranges, channels, boolean),
        Operation::PixelClassifier(classifier) => {
            pixel_classifier_channel(spec, reader, ranges, info, channels, classifier)
        }
        Operation::Mask { .. }
        | Operation::Restore(_)
        | Operation::Bleach
        | Operation::Plugin(_)
        | Operation::Distance(_) => Err(ChannelsError::derived(Fault::NotOperator {
            name: spec.name().to_string(),
        })),
    }
}

fn channel_info<'a>(
    channels: &'a [ChannelInfo],
    spec: &DerivedSpec,
    channel: usize,
) -> Result<&'a ChannelInfo, ChannelsError> {
    channels.get(channel).ok_or_else(|| {
        ChannelsError::derived(Fault::OperatorReadsDataset {
            name: spec.name().to_string(),
        })
    })
}

fn smooth_channel(
    spec: &DerivedSpec,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    info: Level,
    sigma: f32,
    channels: &[ChannelInfo],
) -> Result<VoxelData, ChannelsError> {
    let source = channel_info(channels, spec, spec.source())?;
    smooth_field(
        spec.name(),
        reader,
        ranges,
        info,
        spec.source(),
        sigma,
        source,
    )
}

pub(super) fn smooth_field(
    name: &str,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    info: Level,
    channel: usize,
    sigma: f32,
    source: &ChannelInfo,
) -> Result<VoxelData, ChannelsError> {
    let extent = info.extent();
    let limits = [extent.x(), extent.y(), extent.z()];
    let halo = smooth_halo(info.spacing(), sigma, extent);
    check_halo(name, halo, &limits)?;
    let expanded = expand(ranges, &halo, &limits);
    let data = reader.read(channel, &expanded)?;
    let dims = dims(&expanded);
    let sigmas = sigma.map_axis(info.spacing(), |sigma, step| sigma / step);
    let kernels = [0, 1, 2].map(|axis| gaussian(sigmas[axis]));
    let mut values = vec![0.0f32; dims[0] * dims[1] * dims[2]];
    data.write_values_absent_as_nan(source.no_data(), &mut values);
    let present = values
        .iter()
        .map(|value| value.is_finite())
        .collect::<Vec<bool>>();
    let mut mass = present
        .iter()
        .map(|present| if *present { 1.0f32 } else { 0.0 })
        .collect::<Vec<f32>>();
    for (axis, kernel) in kernels.iter().enumerate() {
        if dims[axis] <= 1 {
            continue;
        }
        let (sums, weights) = gaussian_axis(&values, &mass, dims, axis, kernel);
        values = sums;
        mass = weights;
    }
    for (value, present) in values.iter_mut().zip(&present) {
        if !present {
            *value = f32::NAN;
        }
    }
    Ok(crop(&values, &expanded, ranges))
}

fn threshold_channel(
    spec: &DerivedSpec,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    channels: &[ChannelInfo],
    threshold: f32,
) -> Result<VoxelData, ChannelsError> {
    let source = channel_info(channels, spec, spec.source())?;
    let data = reader.read(spec.source(), ranges)?;
    let mut values = vec![0.0f32; data.voxel_count()];
    data.write_values_absent_as_nan(source.no_data(), &mut values);
    let values = values
        .into_iter()
        .map(|value| {
            if value.is_finite() && value >= threshold {
                1.0
            } else {
                0.0
            }
        })
        .collect();
    Ok(VoxelData::F32(values))
}

fn median_channel(
    spec: &DerivedSpec,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    info: Level,
    channels: &[ChannelInfo],
) -> Result<VoxelData, ChannelsError> {
    let halo = halo(spec, info)?;
    let extent = info.extent();
    let limits = [extent.x(), extent.y(), extent.z()];
    let expanded = expand(ranges, &halo, &limits);
    let data = reader.read(spec.source(), &expanded)?;
    let source = channel_info(channels, spec, spec.source())?;
    let expanded_dims = dims(&expanded);
    let mut values = vec![0.0f32; expanded_dims[0] * expanded_dims[1] * expanded_dims[2]];
    data.write_values_absent_as_nan(source.no_data(), &mut values);
    let output_dims = dims(ranges);
    let mut output = vec![f32::NAN; output_dims[0] * output_dims[1] * output_dims[2]];
    let [rx, ry, rz] = halo.map(|radius| radius as usize);
    output
        .par_chunks_mut(output_dims[0])
        .enumerate()
        .for_each(|(row, output)| {
            let y = ranges[1].start as usize + row % output_dims[1];
            let z = ranges[2].start as usize + row / output_dims[1];
            let ey = y - expanded[1].start as usize;
            let ez = z - expanded[2].start as usize;
            let y0 = ey.saturating_sub(ry);
            let y1 = (ey + ry + 1).min(expanded_dims[1]);
            let z0 = ez.saturating_sub(rz);
            let z1 = (ez + rz + 1).min(expanded_dims[2]);
            let mut window = Vec::new();
            for (offset, slot) in output.iter_mut().enumerate() {
                let x = ranges[0].start as usize + offset;
                let ex = x - expanded[0].start as usize;
                let x0 = ex.saturating_sub(rx);
                let x1 = (ex + rx + 1).min(expanded_dims[0]);
                window.clear();
                for zz in z0..z1 {
                    let plane = zz * expanded_dims[0] * expanded_dims[1];
                    for yy in y0..y1 {
                        let base = plane + yy * expanded_dims[0];
                        for xx in x0..x1 {
                            let value = values[base + xx];
                            if value.is_finite() {
                                window.push(value);
                            }
                        }
                    }
                }
                *slot = median_of(&mut window);
            }
        });
    Ok(VoxelData::F32(output))
}

fn median_of(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return f32::NAN;
    }
    let middle = values.len() / 2;
    let (_, upper, _) = values.select_nth_unstable_by(middle, f32::total_cmp);
    let upper = *upper;
    if values.len() % 2 == 1 {
        return upper;
    }
    let lower = values[..middle]
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    0.5 * lower + 0.5 * upper
}

fn morphology_channel(
    spec: &DerivedSpec,
    kind: MorphologyKind,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    info: Level,
    channels: &[ChannelInfo],
) -> Result<VoxelData, ChannelsError> {
    let halo = halo(spec, info)?;
    let extent = info.extent();
    let limits = [extent.x(), extent.y(), extent.z()];
    let expanded = expand(ranges, &halo, &limits);
    let data = reader.read(spec.source(), &expanded)?;
    let source = channel_info(channels, spec, spec.source())?;
    let dims = dims(&expanded);
    let mut values = vec![0.0f32; dims[0] * dims[1] * dims[2]];
    data.write_values_absent_as_nan(source.no_data(), &mut values);
    let original = kind.subtracts().then(|| values.clone());
    let reach = halo.map(|total| total / kind.passes());
    let passes: &[bool] = match kind {
        MorphologyKind::Dilate => &[true],
        MorphologyKind::Erode => &[false],
        MorphologyKind::Open | MorphologyKind::TopHat => &[false, true],
        MorphologyKind::Close | MorphologyKind::BlackHat => &[true, false],
    };
    for maximize in passes {
        for (axis, reach) in reach.iter().enumerate() {
            if *reach > 0 {
                values = morphology_axis(&values, dims, axis, *reach as usize, *maximize);
            }
        }
    }
    if let Some(original) = original {
        values = original
            .into_iter()
            .zip(values)
            .map(|(input, filtered)| {
                if input.is_finite() && filtered.is_finite() {
                    match kind {
                        MorphologyKind::TopHat => (input - filtered).max(0.0),
                        MorphologyKind::BlackHat => (filtered - input).max(0.0),
                        _ => unreachable!("only residual morphology subtracts fields"),
                    }
                } else {
                    f32::NAN
                }
            })
            .collect();
    }
    Ok(crop(&values, &expanded, ranges))
}

fn morphology_axis(
    values: &[f32],
    dims: [usize; 3],
    axis: usize,
    reach: usize,
    maximize: bool,
) -> Vec<f32> {
    let line = dims[axis];
    if line == 0 || values.is_empty() {
        return Vec::new();
    }
    let stride = [1usize, dims[0], dims[0] * dims[1]][axis];
    let outer = [dims[1] * dims[2], dims[0] * dims[2], dims[0] * dims[1]][axis];
    let lines = (0..outer)
        .into_par_iter()
        .map(|index| {
            let base = line_base(index, axis, dims[0], dims[1]);
            let mut result = vec![f32::NAN; line];
            let mut window: VecDeque<(usize, f32)> = VecDeque::new();
            let mut next = 0usize;
            for (position, slot) in result.iter_mut().enumerate() {
                let high = (position + reach).min(line - 1);
                while next <= high {
                    let value = values[base + next * stride];
                    if value.is_finite() {
                        while window.back().is_some_and(|(_, held)| {
                            if maximize {
                                *held <= value
                            } else {
                                *held >= value
                            }
                        }) {
                            window.pop_back();
                        }
                        window.push_back((next, value));
                    }
                    next += 1;
                }
                let low = position.saturating_sub(reach);
                while window.front().is_some_and(|(at, _)| *at < low) {
                    window.pop_front();
                }
                if let Some((_, value)) = window.front() {
                    *slot = *value;
                }
            }
            (base, result)
        })
        .collect::<Vec<_>>();
    let mut output = vec![f32::NAN; values.len()];
    for (base, line) in lines {
        if stride == 1 {
            output[base..base + line.len()].copy_from_slice(&line);
        } else {
            for (position, value) in line.into_iter().enumerate() {
                output[base + position * stride] = value;
            }
        }
    }
    output
}

fn enhancement_channel(
    spec: &DerivedSpec,
    enhancement: EnhanceSpec,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    info: Level,
    channels: &[ChannelInfo],
) -> Result<VoxelData, ChannelsError> {
    let halo =
        enhancement_halo(enhancement.sigma(), info.spacing(), info.extent()).ok_or_else(|| {
            ChannelsError::derived(Fault::EnhanceSigma {
                name: spec.name().to_string(),
            })
        })?;
    let extent = info.extent();
    let limits = [extent.x(), extent.y(), extent.z()];
    let expanded = expand(ranges, &halo, &limits);
    let data = reader.read(spec.source(), &expanded)?;
    let source = channel_info(channels, spec, spec.source())?;
    let shape = dims(&expanded);
    let total = shape[0] * shape[1] * shape[2];
    let mut values = vec![0.0f32; total];
    data.write_values_absent_as_nan(source.no_data(), &mut values);
    let present = values
        .iter()
        .map(|value| value.is_finite())
        .collect::<Vec<bool>>();
    for (value, present) in values.iter_mut().zip(&present) {
        if !present {
            *value = 0.0;
        }
    }
    let mass = present
        .iter()
        .map(|present| if *present { 1.0f32 } else { 0.0 })
        .collect::<Vec<f32>>();
    let spacing = info.spacing();
    let steps = [spacing.x(), spacing.y(), spacing.z()];
    let sigma = enhancement.sigma();
    let core = dims(ranges);
    let offset = [0, 1, 2].map(|axis| (ranges[axis].start - expanded[axis].start) as usize);
    let active = [0, 1, 2].map(|axis| limits[axis] > 1 && shape[axis] > 1);
    let stencil = Stencil { steps, active };
    let (values, inner) = match enhancement.kind() {
        EnhanceKind::Dog => {
            let outer = blur_axes(values.clone(), mass.clone(), shape, steps, sigma);
            let inner = blur_axes(values, mass, shape, steps, sigma / DOG_RATIO);
            (outer, Some(inner))
        }
        EnhanceKind::Gradient | EnhanceKind::Tubeness => {
            (blur_axes(values, mass, shape, steps, sigma), None)
        }
    };
    let tubeness = Tubeness {
        two_dimensional: !active[2],
        sigma_squared: f64::from(sigma) * f64::from(sigma),
        cutoff: TUBENESS_CUTOFF * f64::from(source.intensity().span()),
    };
    let mut output = vec![f32::NAN; core[0] * core[1] * core[2]];
    output
        .par_chunks_mut(core[0])
        .enumerate()
        .for_each(|(row, line)| {
            let ey = row % core[1] + offset[1];
            let ez = row / core[1] + offset[2];
            for (x, slot) in line.iter_mut().enumerate() {
                let ex = x + offset[0];
                let index = ex + shape[0] * (ey + shape[1] * ez);
                if !present[index] {
                    continue;
                }
                let at = [ex as isize, ey as isize, ez as isize];
                *slot = match enhancement.kind() {
                    EnhanceKind::Gradient => gradient_at(&values, shape, at, stencil),
                    EnhanceKind::Tubeness => tubeness_at(&values, shape, at, stencil, tubeness),
                    EnhanceKind::Dog => {
                        let inner = inner
                            .as_ref()
                            .expect("a difference of gaussians blurs twice");
                        (inner[index] - values[index]).max(0.0)
                    }
                };
            }
        });
    Ok(VoxelData::F32(output))
}

fn blur_axes(
    mut values: Vec<f32>,
    mut mass: Vec<f32>,
    shape: [usize; 3],
    steps: [f32; 3],
    sigma: f32,
) -> Vec<f32> {
    for axis in 0..3 {
        if shape[axis] <= 1 {
            continue;
        }
        let kernel = gaussian(sigma / steps[axis]);
        let (next, weights) = gaussian_axis(&values, &mass, shape, axis, &kernel);
        values = next;
        mass = weights;
    }
    values
}

#[derive(Clone, Copy)]
struct Stencil {
    steps: [f32; 3],
    active: [bool; 3],
}

#[derive(Clone, Copy)]
struct Tubeness {
    two_dimensional: bool,
    sigma_squared: f64,
    cutoff: f64,
}

fn sample(values: &[f32], dims: [usize; 3], at: [isize; 3]) -> f32 {
    let x = at[0].clamp(0, dims[0] as isize - 1) as usize;
    let y = at[1].clamp(0, dims[1] as isize - 1) as usize;
    let z = at[2].clamp(0, dims[2] as isize - 1) as usize;
    values[x + dims[0] * (y + dims[1] * z)]
}

fn gradient_at(values: &[f32], dims: [usize; 3], at: [isize; 3], stencil: Stencil) -> f32 {
    let mut sum = 0.0f64;
    for axis in 0..3 {
        if !stencil.active[axis] {
            continue;
        }
        let mut low = at;
        low[axis] -= 1;
        let mut high = at;
        high[axis] += 1;
        let slope = (f64::from(sample(values, dims, high)) - f64::from(sample(values, dims, low)))
            / (2.0 * f64::from(stencil.steps[axis]));
        sum += slope * slope;
    }
    if sum.is_finite() {
        sum.sqrt() as f32
    } else {
        f32::NAN
    }
}

fn tubeness_at(
    values: &[f32],
    dims: [usize; 3],
    at: [isize; 3],
    stencil: Stencil,
    tubeness: Tubeness,
) -> f32 {
    let center = f64::from(sample(values, dims, at));
    let second = |first: usize, second: usize| -> f64 {
        if first == second {
            if !stencil.active[first] {
                return 0.0;
            }
            let mut high = at;
            high[first] += 1;
            let mut low = at;
            low[first] -= 1;
            let step = f64::from(stencil.steps[first]);
            (f64::from(sample(values, dims, high)) - 2.0 * center
                + f64::from(sample(values, dims, low)))
                / (step * step)
        } else {
            if !stencil.active[first] || !stencil.active[second] {
                return 0.0;
            }
            let mut high_high = at;
            high_high[first] += 1;
            high_high[second] += 1;
            let mut high_low = at;
            high_low[first] += 1;
            high_low[second] -= 1;
            let mut low_high = at;
            low_high[first] -= 1;
            low_high[second] += 1;
            let mut low_low = at;
            low_low[first] -= 1;
            low_low[second] -= 1;
            (f64::from(sample(values, dims, high_high))
                - f64::from(sample(values, dims, high_low))
                - f64::from(sample(values, dims, low_high))
                + f64::from(sample(values, dims, low_low)))
                / (4.0 * f64::from(stencil.steps[first]) * f64::from(stencil.steps[second]))
        }
    };
    let value = if tubeness.two_dimensional {
        let eigen = eigen_2(second(0, 0), second(0, 1), second(1, 1));
        vesselness_2d(eigen, tubeness.sigma_squared, tubeness.cutoff)
    } else {
        let matrix = [
            [second(0, 0), second(0, 1), second(0, 2)],
            [0.0, second(1, 1), second(1, 2)],
            [0.0, 0.0, second(2, 2)],
        ];
        vesselness_3d(eigen_3(matrix), tubeness.sigma_squared, tubeness.cutoff)
    };
    if value.is_finite() {
        value.clamp(0.0, 1.0) as f32
    } else {
        f32::NAN
    }
}

fn eigen_2(a: f64, b: f64, c: f64) -> [f64; 2] {
    let middle = 0.5 * (a + c);
    let radius = (0.5 * (a - c)).hypot(b);
    let first = middle + radius;
    let second = middle - radius;
    if first.abs() <= second.abs() {
        [first, second]
    } else {
        [second, first]
    }
}

fn eigen_3(rows: [[f64; 3]; 3]) -> [f64; 3] {
    let a00 = rows[0][0];
    let a11 = rows[1][1];
    let a22 = rows[2][2];
    let a01 = rows[0][1];
    let a02 = rows[0][2];
    let a12 = rows[1][2];
    let p1 = a01 * a01 + a02 * a02 + a12 * a12;
    let q = (a00 + a11 + a22) / 3.0;
    let d0 = a00 - q;
    let d1 = a11 - q;
    let d2 = a22 - q;
    let p2 = d0 * d0 + d1 * d1 + d2 * d2 + 2.0 * p1;
    let mut values = if p2 <= 0.0 {
        [a00, a11, a22]
    } else {
        let p = (p2 / 6.0).sqrt();
        let b00 = d0 / p;
        let b11 = d1 / p;
        let b22 = d2 / p;
        let b01 = a01 / p;
        let b02 = a02 / p;
        let b12 = a12 / p;
        let determinant = b00 * (b11 * b22 - b12 * b12) - b01 * (b01 * b22 - b12 * b02)
            + b02 * (b01 * b12 - b11 * b02);
        let angle = (determinant * 0.5).clamp(-1.0, 1.0).acos() / 3.0;
        let first = q + 2.0 * p * angle.cos();
        let third = q + 2.0 * p * (angle + 2.0 * std::f64::consts::PI / 3.0).cos();
        let second = 3.0 * q - first - third;
        [first, second, third]
    };
    values.sort_by(|left, right| left.abs().total_cmp(&right.abs()));
    values
}

const VESSEL_ALPHA: f64 = 0.5;
const VESSEL_BETA: f64 = 0.5;

fn vesselness_3d([first, second, third]: [f64; 3], sigma_squared: f64, cutoff: f64) -> f64 {
    if !(first.is_finite() && second.is_finite() && third.is_finite()) {
        return f64::NAN;
    }
    if second >= 0.0 || third >= 0.0 {
        return 0.0;
    }
    let planar = second.abs() / third.abs();
    let blob = first.abs() / (second * third).abs().sqrt();
    if !blob.is_finite() {
        return 0.0;
    }
    let line = 1.0 - (-(planar * planar) / (2.0 * VESSEL_ALPHA * VESSEL_ALPHA)).exp();
    let ball = (-(blob * blob) / (2.0 * VESSEL_BETA * VESSEL_BETA)).exp();
    let strength = (first * first + second * second + third * third).sqrt() * sigma_squared;
    let structure = if cutoff.is_finite() && cutoff > 0.0 {
        1.0 - (-(strength * strength) / (2.0 * cutoff * cutoff)).exp()
    } else {
        0.0
    };
    (line * ball * structure).clamp(0.0, 1.0)
}

fn vesselness_2d([first, second]: [f64; 2], sigma_squared: f64, cutoff: f64) -> f64 {
    if !(first.is_finite() && second.is_finite()) {
        return f64::NAN;
    }
    if second >= 0.0 {
        return 0.0;
    }
    let blob = first.abs() / second.abs();
    let line = (-(blob * blob) / (2.0 * VESSEL_BETA * VESSEL_BETA)).exp();
    let strength = (first * first + second * second).sqrt() * sigma_squared;
    let structure = if cutoff.is_finite() && cutoff > 0.0 {
        1.0 - (-(strength * strength) / (2.0 * cutoff * cutoff)).exp()
    } else {
        0.0
    };
    (line * structure).clamp(0.0, 1.0)
}

fn pixel_classifier_channel(
    spec: &DerivedSpec,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    info: Level,
    channels: &[ChannelInfo],
    classifier: &PixelClassifierSpec,
) -> Result<VoxelData, ChannelsError> {
    let dims = dims(ranges);
    let count = dims[0] * dims[1] * dims[2];
    let Some(model) = classifier.model() else {
        return Ok(VoxelData::F32(vec![f32::NAN; count]));
    };
    let classes = model.weights().len();
    let target = classifier.target();
    let mut logits = vec![0.0f64; count * classes];
    for (class, bias) in model.bias().iter().enumerate() {
        for index in 0..count {
            logits[index * classes + class] = *bias;
        }
    }
    let mut valid = vec![true; count];
    let mut scratch = vec![0.0f32; count];
    for (slot, (channel, smooth)) in classifier.features().enumerate() {
        let source = channel_info(channels, spec, channel)?;
        let data = match smooth {
            None => reader.read(channel, ranges)?,
            Some(sigma) => smooth_field(spec.name(), reader, ranges, info, channel, sigma, source)?,
        };
        data.write_values_absent_as_nan(source.no_data(), &mut scratch);
        let mean = model.mean()[slot];
        let scale = model.scale()[slot];
        let weights = model
            .weights()
            .iter()
            .map(|row| row[slot])
            .collect::<Vec<_>>();
        for index in 0..count {
            if !valid[index] || !scratch[index].is_finite() {
                valid[index] = false;
                continue;
            }
            let value = (f64::from(scratch[index]) - mean) / scale;
            let base = index * classes;
            for (class, weight) in weights.iter().enumerate() {
                logits[base + class] += weight * value;
            }
        }
    }
    let values = (0..count)
        .map(|index| {
            if !valid[index] {
                return f32::NAN;
            }
            let row = &logits[index * classes..(index + 1) * classes];
            let maximum = row.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let total = row
                .iter()
                .map(|logit| (*logit - maximum).exp())
                .sum::<f64>();
            match classifier.output() {
                grana_scene::PixelOutput::Target => ((row[target] - maximum).exp() / total) as f32,
                grana_scene::PixelOutput::Uncertainty => (1.0 - 1.0 / total) as f32,
            }
        })
        .collect();
    Ok(VoxelData::F32(values))
}

fn background_channel(
    spec: &DerivedSpec,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    info: Level,
    channels: &[ChannelInfo],
) -> Result<VoxelData, ChannelsError> {
    let halo = halo(spec, info)?;
    let extent = info.extent();
    let limits = [extent.x(), extent.y(), extent.z()];
    let expanded = expand(ranges, &halo, &limits);
    let data = reader.read(spec.source(), &expanded)?;
    let dims = dims(&expanded);
    let source = channel_info(channels, spec, spec.source())?;
    let mut values = vec![0.0f32; dims[0] * dims[1] * dims[2]];
    data.write_values_absent_as_nan(source.no_data(), &mut values);
    let present = values
        .iter()
        .map(|value| value.is_finite())
        .collect::<Vec<bool>>();
    let mut mass = present
        .iter()
        .map(|present| if *present { 1.0f32 } else { 0.0 })
        .collect::<Vec<f32>>();
    let mut sums = values.clone();
    for (axis, radius) in halo.iter().enumerate() {
        let (next_sums, next_mass) = box_axis(&sums, &mass, dims, axis, *radius);
        sums = next_sums;
        mass = next_mass;
    }
    for (value, mean) in values.iter_mut().zip(&sums) {
        *value = match value.is_finite() {
            true => (*value - *mean).max(0.0),
            false => f32::NAN,
        };
    }
    Ok(crop(&values, &expanded, ranges))
}

fn ratio_channel(
    spec: &DerivedSpec,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    channels: &[ChannelInfo],
    denominator: usize,
) -> Result<VoxelData, ChannelsError> {
    let dims = dims(ranges);
    let numerator = reader.read(spec.source(), ranges)?;
    let divisor = reader.read(denominator, ranges)?;
    let up = channel_info(channels, spec, spec.source())?;
    let down = channel_info(channels, spec, denominator)?;
    let mut values = vec![0.0f32; dims[0] * dims[1] * dims[2]];
    let mut divisors = vec![0.0f32; values.len()];
    numerator.write_values_absent_as_nan(up.no_data(), &mut values);
    divisor.write_values_absent_as_nan(down.no_data(), &mut divisors);
    for (value, divisor) in values.iter_mut().zip(&divisors) {
        *value = if value.is_finite() && divisor.is_finite() && *divisor != 0.0 {
            *value / *divisor
        } else {
            f32::NAN
        };
    }
    Ok(VoxelData::F32(values))
}

fn linear_channel(
    spec: &DerivedSpec,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    channels: &[ChannelInfo],
    linear: &LinearSpec,
) -> Result<VoxelData, ChannelsError> {
    let dims = dims(ranges);
    let mut values = vec![linear.offset(); dims[0] * dims[1] * dims[2]];
    let mut operand = vec![0.0f32; values.len()];
    for term in linear.terms() {
        let info = channel_info(channels, spec, term.channel())?;
        let data = reader.read(term.channel(), ranges)?;
        data.write_values_absent_as_nan(info.no_data(), &mut operand);
        for (value, operand) in values.iter_mut().zip(&operand) {
            *value = match operand.is_finite() {
                true => *value + term.coefficient() * operand,
                false => f32::NAN,
            };
        }
    }
    Ok(VoxelData::F32(values))
}

fn stain_channel(
    spec: &DerivedSpec,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    channels: &[ChannelInfo],
    kind: StainKind,
    inputs: [usize; 3],
) -> Result<VoxelData, ChannelsError> {
    const INVERSE: [[f64; 3]; 3] = [
        [
            1.8800025934987228,
            -0.07359820427011482,
            -0.5952187095666136,
        ],
        [
            -1.0153665530277993,
            1.1331677653926262,
            -0.48168478100817863,
        ],
        [-0.5549697873085468, -0.1264159742068192, 1.5724727538187278],
    ];
    let reference = match kind {
        StainKind::Hematoxylin => &INVERSE[0],
        StainKind::Eosin => &INVERSE[1],
        StainKind::Residual => &INVERSE[2],
    };
    let dims = dims(ranges);
    let count = dims[0] * dims[1] * dims[2];
    let mut output = vec![0.0f32; count];
    let mut present = vec![true; count];
    let mut values = vec![0.0f32; count];
    for (slot, input) in inputs.into_iter().enumerate() {
        let info = channel_info(channels, spec, input)?;
        let data = reader.read(input, ranges)?;
        data.write_values_absent_as_nan(info.no_data(), &mut values);
        let (scale, floor) = match info.format() {
            VoxelFormat::F32 | VoxelFormat::F64 => {
                let scale = info.intensity().max();
                let scale = if scale.is_finite() && scale > 0.0 {
                    scale
                } else {
                    1.0
                };
                (scale, f32::EPSILON)
            }
            format => {
                let scale = format.display_maximum().max(1.0);
                (scale, 1.0 / (scale + 1.0))
            }
        };
        let coefficient = reference[slot];
        for ((output, present), value) in output.iter_mut().zip(&mut present).zip(&values) {
            if value.is_finite() && *present {
                let transmission = (*value / scale).clamp(floor, 1.0);
                let density = -f64::from(transmission).log10();
                *output += (coefficient * density) as f32;
            } else {
                *present = false;
            }
        }
    }
    for (output, present) in output.iter_mut().zip(&present) {
        if !present {
            *output = f32::NAN;
        }
    }
    Ok(VoxelData::F32(output))
}

fn boolean_channel(
    spec: &DerivedSpec,
    reader: &dyn RegionSource,
    ranges: &[Range<u32>; 3],
    channels: &[ChannelInfo],
    boolean: &BooleanSpec,
) -> Result<VoxelData, ChannelsError> {
    let dims = dims(ranges);
    let operator = boolean.operator();
    let mut present = vec![operator == BooleanOperator::And; dims[0] * dims[1] * dims[2]];
    let mut operand = vec![0.0f32; present.len()];
    for channel in boolean.channels() {
        let info = channel_info(channels, spec, *channel)?;
        let data = reader.read(*channel, ranges)?;
        data.write_values_absent_as_nan(info.no_data(), &mut operand);
        let fill = info.fill().value() as f32;
        for (present, value) in present.iter_mut().zip(&operand) {
            let holds = value.is_finite() && *value != fill;
            *present = match operator {
                BooleanOperator::And => *present && holds,
                BooleanOperator::Or => *present || holds,
            };
        }
    }
    let values = present
        .iter()
        .map(|present| if *present { 1.0 } else { 0.0 })
        .collect();
    Ok(VoxelData::F32(values))
}

trait AxisValue {
    fn map_axis(self, spacing: Spacing, map: impl Fn(f32, f32) -> f32) -> [f32; 3];
}

impl AxisValue for f32 {
    fn map_axis(self, spacing: Spacing, map: impl Fn(f32, f32) -> f32) -> [f32; 3] {
        [spacing.x(), spacing.y(), spacing.z()].map(|step| map(self, step))
    }
}

fn expand(ranges: &[Range<u32>; 3], by: &[u32; 3], limits: &[u32; 3]) -> [Range<u32>; 3] {
    [0, 1, 2].map(|axis| {
        ranges[axis].start.saturating_sub(by[axis])
            ..ranges[axis].end.saturating_add(by[axis]).min(limits[axis])
    })
}

fn dims(ranges: &[Range<u32>; 3]) -> [usize; 3] {
    [
        (ranges[0].end - ranges[0].start) as usize,
        (ranges[1].end - ranges[1].start) as usize,
        (ranges[2].end - ranges[2].start) as usize,
    ]
}

fn crop(values: &[f32], from: &[Range<u32>; 3], to: &[Range<u32>; 3]) -> VoxelData {
    let src = dims(from);
    let dst = dims(to);
    let mut output = Vec::with_capacity(dst[0] * dst[1] * dst[2]);
    for z in to[2].clone() {
        for y in to[1].clone() {
            let row = (z - from[2].start) as usize * src[0] * src[1]
                + (y - from[1].start) as usize * src[0];
            let start = row + (to[0].start - from[0].start) as usize;
            output.extend_from_slice(&values[start..start + dst[0]]);
        }
    }
    VoxelData::F32(output)
}

fn gaussian(sigma: f32) -> Vec<f32> {
    if sigma <= 0.0 {
        return vec![1.0];
    }
    let radius = (GAUSSIAN_REACH * sigma).ceil().max(1.0) as usize;
    grana_core::gaussian(sigma, radius)
}

fn gaussian_axis(
    values: &[f32],
    mass: &[f32],
    dims: [usize; 3],
    axis: usize,
    kernel: &[f32],
) -> (Vec<f32>, Vec<f32>) {
    let line = dims[axis];
    if line == 0 || values.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let stride = [1usize, dims[0], dims[0] * dims[1]][axis];
    let radius = kernel.len() / 2;
    let slab = (dims[0] * dims[1]).max(1);
    let mut sums = vec![0.0f32; values.len()];
    let mut weights = vec![0.0f32; values.len()];
    sums.par_chunks_mut(slab)
        .zip(weights.par_chunks_mut(slab))
        .enumerate()
        .for_each(|(chunk, (out_sums, out_weights))| {
            for (offset, (sum_out, weight_out)) in
                out_sums.iter_mut().zip(out_weights.iter_mut()).enumerate()
            {
                let at = chunk * slab + offset;
                let position = (at / stride) % line;
                let base = at - position * stride;
                let mut sum = 0.0f32;
                let mut weight = 0.0f32;
                for (tap, kernel_weight) in kernel.iter().enumerate() {
                    let sample = (position as i64 + tap as i64 - radius as i64)
                        .clamp(0, line as i64 - 1) as usize;
                    let source = base + sample * stride;
                    if mass[source] > 0.0 {
                        sum += kernel_weight * values[source];
                        weight += kernel_weight;
                    }
                }
                *sum_out = if weight > 0.0 { sum / weight } else { f32::NAN };
                *weight_out = weight;
            }
        });
    (sums, weights)
}

fn box_axis(
    sums: &[f32],
    mass: &[f32],
    dims: [usize; 3],
    axis: usize,
    radius: u32,
) -> (Vec<f32>, Vec<f32>) {
    let line = dims[axis];
    if line == 0 || sums.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let stride = [1usize, dims[0], dims[0] * dims[1]][axis];
    let outer = [dims[1] * dims[2], dims[0] * dims[2], dims[0] * dims[1]][axis];
    let reach = (radius as usize).min(line - 1);
    let mut means = vec![0.0f32; sums.len()];
    let mut weights = vec![0.0f32; mass.len()];
    let block_lines = ((1 << 16) / line).max(1).min(outer.max(1));
    let scatter =
        |means: &mut [f32], weights: &mut [f32], first: usize, block: (Vec<f32>, Vec<f32>)| {
            let (block_means, block_weights) = block;
            for (slot, index) in (first..first + block_lines.min(outer - first)).enumerate() {
                let base = line_base(index, axis, dims[0], dims[1]);
                let from = slot * line;
                if stride == 1 {
                    means[base..base + line].copy_from_slice(&block_means[from..from + line]);
                    weights[base..base + line].copy_from_slice(&block_weights[from..from + line]);
                } else {
                    for position in 0..line {
                        means[base + position * stride] = block_means[from + position];
                        weights[base + position * stride] = block_weights[from + position];
                    }
                }
            }
        };
    let compute = |first: usize| {
        let count = block_lines.min(outer - first);
        let mut block_means = vec![0.0f32; count * line];
        let mut block_weights = vec![0.0f32; count * line];
        let mut value_prefix = vec![0.0f64; line + 1];
        let mut mass_prefix = vec![0.0f64; line + 1];
        for (slot, index) in (first..first + count).enumerate() {
            let base = line_base(index, axis, dims[0], dims[1]);
            box_line(
                BoxLine {
                    sums,
                    mass,
                    base,
                    stride,
                    line,
                    reach,
                },
                &mut value_prefix,
                &mut mass_prefix,
                &mut block_means[slot * line..(slot + 1) * line],
                &mut block_weights[slot * line..(slot + 1) * line],
            );
        }
        (block_means, block_weights)
    };
    let blocks = outer.div_ceil(block_lines);
    if outer.saturating_mul(line) < 1 << 16 {
        for block in 0..blocks {
            let first = block * block_lines;
            scatter(&mut means, &mut weights, first, compute(first));
        }
    } else {
        let blocks = (0..blocks)
            .into_par_iter()
            .map(|block| {
                let first = block * block_lines;
                (first, compute(first))
            })
            .collect::<Vec<_>>();
        for (first, block) in blocks {
            scatter(&mut means, &mut weights, first, block);
        }
    }
    (means, weights)
}

struct BoxLine<'a> {
    sums: &'a [f32],
    mass: &'a [f32],
    base: usize,
    stride: usize,
    line: usize,
    reach: usize,
}

fn box_line(
    span: BoxLine<'_>,
    value_prefix: &mut [f64],
    mass_prefix: &mut [f64],
    means: &mut [f32],
    weights: &mut [f32],
) {
    let BoxLine {
        sums,
        mass,
        base,
        stride,
        line,
        reach,
    } = span;
    value_prefix[0] = 0.0;
    mass_prefix[0] = 0.0;
    for position in 0..line {
        let at = base + position * stride;
        let held = match mass[at] > 0.0 {
            true => sums[at],
            false => 0.0,
        };
        value_prefix[position + 1] = value_prefix[position] + f64::from(held);
        mass_prefix[position + 1] = mass_prefix[position] + f64::from(mass[at]);
    }
    for position in 0..line {
        let low = position.saturating_sub(reach);
        let high = (position + reach + 1).min(line);
        let weight = mass_prefix[high] - mass_prefix[low];
        means[position] = if weight > 0.0 {
            ((value_prefix[high] - value_prefix[low]) / weight) as f32
        } else {
            f32::NAN
        };
        weights[position] = weight as f32;
    }
}

fn line_base(index: usize, axis: usize, width: usize, height: usize) -> usize {
    match axis {
        0 => {
            let y = index % height;
            let z = index / height;
            y * width + z * width * height
        }
        1 => {
            let x = index % width;
            let z = index / width;
            x + z * width * height
        }
        _ => index,
    }
}
