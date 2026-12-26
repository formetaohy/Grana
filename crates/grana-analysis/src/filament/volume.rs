use glam::Vec3;
use grana_core::{Intensity, NoData, Region, VoxelData};
use grana_object::{Mask, Polarity, Threshold};

use super::Grid;
use super::neighbour;

const SCALE: f32 = 16.0;
const MINIMUM_RADIUS: f32 = 0.5;
const HYSTERESIS: f32 = 0.35;
const NOISE_MARGIN: f32 = 1.0;
const BACKGROUND_SIGMA: f32 = 4.5;
const HISTOGRAM_BINS: usize = 2048;
const NOISY_CONTRAST: f32 = 0.04;
const SMOOTH_SIGMA: f32 = 1.0;

type Chamfer = ([isize; 3], u16);

pub(super) fn radius(distance: u16, unit: f32) -> f32 {
    ((f32::from(distance) / SCALE) - 0.5).max(MINIMUM_RADIUS) * unit
}

pub(super) struct Gate<'a> {
    pub(super) region: Region,
    pub(super) roi: Option<&'a Mask>,
}

impl Gate<'_> {
    pub(super) fn admits(&self, point: [f32; 3]) -> bool {
        self.region.contains(Vec3::from(point)) && self.roi.is_none_or(|roi| roi.contains(point))
    }
}

pub(super) struct MaskRequest<'a> {
    pub(super) data: &'a VoxelData,
    pub(super) grid: &'a Grid,
    pub(super) threshold: Threshold,
    pub(super) min_length: f32,
    pub(super) polarity: Polarity,
    pub(super) intensity: Intensity,
    pub(super) no_data: Option<NoData>,
    pub(super) gate: Gate<'a>,
    pub(super) mask: &'a mut [u8],
    pub(super) raw: &'a mut [f32],
    pub(super) background: &'a mut [f32],
}

pub(super) fn mask(request: MaskRequest<'_>) {
    let MaskRequest {
        data,
        grid,
        threshold,
        min_length,
        polarity,
        intensity,
        no_data,
        gate,
        mask,
        raw,
        background,
    } = request;
    let dark = polarity.dark();
    fill_max(data, grid, no_data, raw);
    if let Threshold::Local(fraction) = threshold {
        if dark && grid.dims[2] == 1 {
            super::line::detect(super::line::Request {
                raw,
                response: background,
                grid,
                gate: &gate,
                fraction,
                min_length,
                intensity,
                mask,
            });
            return;
        }
        if !dark && grid.dims[2] == 1 {
            super::ridge::detect(super::ridge::Request {
                raw,
                response: background,
                grid,
                gate: &gate,
                fraction,
                mask,
            });
            return;
        }
    }
    let Threshold::Local(high) = threshold else {
        let value = threshold.value();
        core(grid, |index| {
            let admitted = match dark {
                true => raw[index] <= value,
                false => raw[index] >= value,
            };
            mask[index] = u8::from(gate.admits(position(grid, index)) && admitted);
        });
        return;
    };
    blur(raw, background, grid);
    let mut maximum = 0.0f32;
    let mut spread = 0.0f32;
    core(grid, |index| {
        let difference = match dark {
            true => background[index] - raw[index],
            false => raw[index] - background[index],
        };
        raw[index] = difference;
        maximum = maximum.max(difference.max(0.0));
        spread = spread.max(difference.abs());
    });
    if maximum <= 0.0 {
        mask.fill(0);
        return;
    }
    let span = intensity.span();
    let mut total = 0u64;
    core(grid, |_| total += 1);
    let absolute_noise = |values: &[f32], spread: f32| {
        let mut absolute = vec![0u64; HISTOGRAM_BINS];
        let scale = (HISTOGRAM_BINS - 1) as f32 / spread.max(f32::MIN_POSITIVE);
        core(grid, |index| {
            let bin = ((values[index].abs() * scale) as usize).min(HISTOGRAM_BINS - 1);
            absolute[bin] += 1;
        });
        rank(&absolute, total / 2, spread, HISTOGRAM_BINS) * 1.4826
    };
    if absolute_noise(raw, spread) > NOISY_CONTRAST * span {
        smooth(raw, grid);
        maximum = 0.0;
        spread = 0.0;
        core(grid, |index| {
            maximum = maximum.max(raw[index].max(0.0));
            spread = spread.max(raw[index].abs());
        });
        if maximum <= 0.0 {
            mask.fill(0);
            return;
        }
    }
    let mut histogram = vec![0u64; HISTOGRAM_BINS];
    let mut absolute = vec![0u64; HISTOGRAM_BINS];
    let positive_scale = (HISTOGRAM_BINS - 1) as f32 / maximum;
    let spread_scale = (HISTOGRAM_BINS - 1) as f32 / spread.max(f32::MIN_POSITIVE);
    core(grid, |index| {
        let difference = raw[index];
        raw[index] = difference.max(0.0);
        let positive_bin =
            ((difference.max(0.0) * positive_scale) as usize).min(HISTOGRAM_BINS - 1);
        histogram[positive_bin] += 1;
        let abs = ((difference.abs()) * spread_scale) as usize;
        absolute[abs.min(HISTOGRAM_BINS - 1)] += 1;
    });
    let noise = rank(&absolute, total / 2, spread, HISTOGRAM_BINS) * 1.4826;
    let signal = rank(
        &histogram,
        (total as f64 * 0.999) as u64,
        maximum,
        HISTOGRAM_BINS,
    );
    let absolute_floor = intensity.span() * 0.001;
    let floor = (signal * 0.02)
        .max(noise * 0.5)
        .max(absolute_floor)
        .max(f32::MIN_POSITIVE);
    let baseline = (NOISE_MARGIN * noise)
        .max(signal * 0.02)
        .max(absolute_floor);
    let denominator = (signal - baseline).max(floor);
    let low = high * HYSTERESIS;
    core(grid, |index| {
        let score = (raw[index] - baseline) / denominator;
        mask[index] = if !gate.admits(position(grid, index)) {
            0
        } else if score >= high {
            2
        } else if score >= low {
            1
        } else {
            0
        };
    });
    expand(mask, grid);
    despeckle(mask, grid);
    close(mask, grid);
}

fn despeckle(mask: &mut [u8], grid: &Grid) {
    const MINIMUM_CELLS: usize = 8;
    let dims = grid.dims;
    let stride = grid.stride;
    let depth = if dims[2] == 1 { 0i32..=0 } else { -1i32..=1 };
    let offsets = depth
        .flat_map(|dz| (-1i32..=1).flat_map(move |dy| (-1i32..=1).map(move |dx| [dx, dy, dz])))
        .filter(|offset| offset != &[0, 0, 0])
        .collect::<Vec<_>>();
    let mut visited = vec![false; mask.len()];
    let mut component = Vec::new();
    for z in 0..dims[2] as usize {
        for y in 0..dims[1] as usize {
            for x in 0..dims[0] as usize {
                let index = stride[2] * (z + 1) + stride[1] * (y + 1) + x + 1;
                if mask[index] == 0 || visited[index] {
                    continue;
                }
                component.clear();
                component.push([x as i32, y as i32, z as i32]);
                visited[index] = true;
                let mut cursor = 0;
                while cursor < component.len() {
                    let [cx, cy, cz] = component[cursor];
                    cursor += 1;
                    for offset in &offsets {
                        let reached = [cx + offset[0], cy + offset[1], cz + offset[2]];
                        if (0..3)
                            .any(|axis| reached[axis] < 0 || reached[axis] >= dims[axis] as i32)
                        {
                            continue;
                        }
                        let target = stride[2] * (reached[2] as usize + 1)
                            + stride[1] * (reached[1] as usize + 1)
                            + reached[0] as usize
                            + 1;
                        if mask[target] != 0 && !visited[target] {
                            visited[target] = true;
                            component.push(reached);
                        }
                    }
                }
                if component.len() < MINIMUM_CELLS {
                    for [cx, cy, cz] in &component {
                        let target = stride[2] * (*cz as usize + 1)
                            + stride[1] * (*cy as usize + 1)
                            + *cx as usize
                            + 1;
                        mask[target] = 0;
                    }
                }
            }
        }
    }
}

fn close(mask: &mut [u8], grid: &Grid) {
    const RADIUS: i32 = 1;
    let dims = grid.dims;
    let stride = grid.stride;
    let depth = if dims[2] == 1 {
        0i32..=0
    } else {
        -RADIUS..=RADIUS
    };
    let offsets = depth
        .flat_map(|dz| {
            (-RADIUS..=RADIUS).flat_map(move |dy| {
                (-RADIUS..=RADIUS)
                    .map(move |dx| [dx, dy, dz])
                    .filter(move |offset| {
                        offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2]
                            <= RADIUS * RADIUS
                    })
            })
        })
        .collect::<Vec<_>>();
    let mut dilated = vec![0u8; mask.len()];
    for z in 0..dims[2] as usize {
        for y in 0..dims[1] as usize {
            for x in 0..dims[0] as usize {
                let index = stride[2] * (z + 1) + stride[1] * (y + 1) + x + 1;
                if mask[index] == 0 {
                    continue;
                }
                dilated[index] = 1;
                for offset in &offsets {
                    let reached = [
                        x as i32 + offset[0],
                        y as i32 + offset[1],
                        z as i32 + offset[2],
                    ];
                    if (0..3).any(|axis| reached[axis] < 0 || reached[axis] >= dims[axis] as i32) {
                        continue;
                    }
                    let target = stride[2] * (reached[2] as usize + 1)
                        + stride[1] * (reached[1] as usize + 1)
                        + reached[0] as usize
                        + 1;
                    dilated[target] = 1;
                }
            }
        }
    }
    for z in 0..dims[2] as usize {
        for y in 0..dims[1] as usize {
            for x in 0..dims[0] as usize {
                let index = stride[2] * (z + 1) + stride[1] * (y + 1) + x + 1;
                if dilated[index] == 0 {
                    mask[index] = 0;
                    continue;
                }
                let mut kept = 1;
                for offset in &offsets {
                    let reached = [
                        x as i32 + offset[0],
                        y as i32 + offset[1],
                        z as i32 + offset[2],
                    ];
                    let target = if (0..3)
                        .any(|axis| reached[axis] < 0 || reached[axis] >= dims[axis] as i32)
                    {
                        None
                    } else {
                        Some(
                            stride[2] * (reached[2] as usize + 1)
                                + stride[1] * (reached[1] as usize + 1)
                                + reached[0] as usize
                                + 1,
                        )
                    };
                    if target.is_none_or(|target| dilated[target] == 0) {
                        kept = 0;
                        break;
                    }
                }
                mask[index] = kept;
            }
        }
    }
}

pub(super) fn position(grid: &Grid, index: usize) -> [f32; 3] {
    let stride = grid.stride;
    let z = index / stride[2] - 1;
    let y = (index % stride[2]) / stride[1] - 1;
    let x = (index % stride[2]) % stride[1] - 1;
    grid.position([x as f32, y as f32, z as f32])
}

fn core(grid: &Grid, mut visit: impl FnMut(usize)) {
    let dims = grid.dims;
    let stride = grid.stride;
    for z in 0..dims[2] as usize {
        for y in 0..dims[1] as usize {
            let base = stride[2] * (z + 1) + stride[1] * (y + 1) + 1;
            for x in base..base + dims[0] as usize {
                visit(x);
            }
        }
    }
}

fn expand(mask: &mut [u8], grid: &Grid) {
    let dims = grid.dims;
    let stride = grid.stride;
    let depth = if dims[2] == 1 { 0i32..=0 } else { -1i32..=1 };
    let offsets = depth
        .flat_map(|dz| (-1i32..=1).flat_map(move |dy| (-1i32..=1).map(move |dx| [dx, dy, dz])))
        .filter(|offset| offset != &[0, 0, 0])
        .collect::<Vec<_>>();
    let mut queue = std::collections::VecDeque::new();
    for z in 0..dims[2] as usize {
        for y in 0..dims[1] as usize {
            for x in 0..dims[0] as usize {
                let index = stride[2] * (z + 1) + stride[1] * (y + 1) + x + 1;
                if mask[index] == 2 {
                    queue.push_back([x as i32, y as i32, z as i32]);
                }
            }
        }
    }
    while let Some([x, y, z]) = queue.pop_front() {
        for offset in &offsets {
            let reached = [x + offset[0], y + offset[1], z + offset[2]];
            if (0..3).any(|axis| reached[axis] < 0 || reached[axis] >= dims[axis] as i32) {
                continue;
            }
            let index = stride[2] * (reached[2] as usize + 1)
                + stride[1] * (reached[1] as usize + 1)
                + reached[0] as usize
                + 1;
            if mask[index] == 1 {
                mask[index] = 2;
                queue.push_back(reached);
            }
        }
    }
    for value in mask.iter_mut() {
        *value = u8::from(*value >= 2);
    }
}

fn rank(histogram: &[u64], target: u64, maximum: f32, bins: usize) -> f32 {
    let mut seen = 0u64;
    for (index, hits) in histogram.iter().copied().enumerate() {
        seen += hits;
        if seen > target {
            return (index as f32 + 0.5) * maximum / bins as f32;
        }
    }
    maximum
}

fn smooth(values: &mut [f32], grid: &Grid) {
    let dims = grid.dims;
    let stride = grid.stride;
    let kernel = kernel(SMOOTH_SIGMA);
    let radius = kernel.len() / 2;
    let mut line = vec![
        0.0f32;
        [dims[0], dims[1], dims[2]]
            .iter()
            .map(|v| *v as usize)
            .max()
            .unwrap_or(0)
            + 2 * radius
    ];
    for axis in 0..3 {
        if axis == 2 && dims[2] == 1 {
            continue;
        }
        let length = dims[axis] as usize;
        let (first, second) = match axis {
            0 => (dims[1] as usize, dims[2] as usize),
            1 => (dims[0] as usize, dims[2] as usize),
            _ => (dims[0] as usize, dims[1] as usize),
        };
        for a in 0..first {
            for b in 0..second {
                let index = |step: usize| -> usize {
                    let (x, y, z) = match axis {
                        0 => (step, a, b),
                        1 => (a, step, b),
                        _ => (a, b, step),
                    };
                    stride[2] * (z + 1) + stride[1] * (y + 1) + x + 1
                };
                for (step, slot) in line.iter_mut().enumerate().take(length + 2 * radius) {
                    *slot = values[index(step.saturating_sub(radius).min(length - 1))];
                }
                for step in 0..length {
                    let mut sum = 0.0f32;
                    for (tap, weight) in kernel.iter().enumerate() {
                        sum += line[step + tap] * weight;
                    }
                    values[index(step)] = sum;
                }
            }
        }
    }
}

fn blur(source: &[f32], target: &mut [f32], grid: &Grid) {
    let dims = grid.dims;
    let stride = grid.stride;
    for z in 0..dims[2] as usize {
        for y in 0..dims[1] as usize {
            let base = stride[2] * (z + 1) + stride[1] * (y + 1) + 1;
            target[base..base + dims[0] as usize]
                .copy_from_slice(&source[base..base + dims[0] as usize]);
        }
    }
    let sigma = [0, 1, 2].map(|axis| {
        if axis == 2 && dims[2] == 1 {
            0.0
        } else {
            (BACKGROUND_SIGMA / grid.spacing[axis]).clamp(1.5, 12.0)
        }
    });
    for (axis, sigma) in sigma.into_iter().enumerate() {
        if sigma <= 0.0 {
            continue;
        }
        let kernel = kernel(sigma);
        let radius = kernel.len() / 2;
        let (outer, middle, inner) = match axis {
            0 => (dims[2] as usize, dims[1] as usize, dims[0] as usize),
            1 => (dims[2] as usize, dims[0] as usize, dims[1] as usize),
            _ => (dims[1] as usize, dims[0] as usize, dims[2] as usize),
        };
        let mut line = vec![0.0f32; inner];
        let mut filtered = vec![0.0f32; inner];
        for o in 0..outer {
            for m in 0..middle {
                for (i, value) in line.iter_mut().enumerate() {
                    let coordinate = [0, 0, 0].map(|_| 0usize);
                    let _ = coordinate;
                    let (x, y, z) = match axis {
                        0 => (i, m, o),
                        1 => (m, i, o),
                        _ => (m, o, i),
                    };
                    *value = target[stride[2] * (z + 1) + stride[1] * (y + 1) + x + 1];
                }
                for (i, value) in filtered.iter_mut().enumerate() {
                    let mut sum = 0.0f32;
                    for (tap, weight) in kernel.iter().enumerate() {
                        let offset = tap as isize - radius as isize;
                        let source_index =
                            (i as isize + offset).clamp(0, inner as isize - 1) as usize;
                        sum += line[source_index] * weight;
                    }
                    *value = sum;
                }
                for (i, value) in filtered.iter().enumerate() {
                    let (x, y, z) = match axis {
                        0 => (i, m, o),
                        1 => (m, i, o),
                        _ => (m, o, i),
                    };
                    target[stride[2] * (z + 1) + stride[1] * (y + 1) + x + 1] = *value;
                }
            }
        }
    }
}

pub(super) fn kernel(sigma: f32) -> Vec<f32> {
    let radius = (3.0 * sigma).ceil() as usize;
    let mut values = (-(radius as isize)..=radius as isize)
        .map(|offset| (-0.5 * (offset as f32 / sigma).powi(2)).exp())
        .collect::<Vec<_>>();
    let total = values.iter().sum::<f32>();
    for value in &mut values {
        *value /= total;
    }
    values
}

pub(super) fn distance(mask: &[u8], grid: &Grid, distance: &mut [u16]) {
    for (index, value) in mask.iter().enumerate() {
        distance[index] = if *value != 0 { u16::MAX } else { 0 };
    }
    let (weights, forward) = weights(grid);
    sweep(mask, grid, distance, &forward, false);
    sweep(mask, grid, distance, &weights, true);
}

fn weights(grid: &Grid) -> (Vec<Chamfer>, Vec<Chamfer>) {
    let unit = grid.unit();
    let planar = grid.dims[2] == 1;
    let mut weights = Vec::with_capacity(if planar { 4 } else { 13 });
    for position in neighbour::HALF {
        let offset = neighbour::OFFSET[position];
        if planar && offset[2] != 0 {
            continue;
        }
        let length = (0..3)
            .map(|axis| (offset[axis] as f32 * grid.spacing[axis]).powi(2))
            .sum::<f32>()
            .sqrt();
        weights.push((offset, (SCALE * length / unit).round() as u16));
    }
    let forward = weights
        .iter()
        .map(|(offset, weight)| (offset.map(|value| -value), *weight))
        .collect();
    (weights, forward)
}

pub(super) fn nearest(tube: &[u8], grid: &Grid, owner: &mut [u32], reach: &mut [u32]) {
    let (weights, forward) = weights(grid);
    sweep_owner(tube, grid, owner, reach, &forward, false);
    sweep_owner(tube, grid, owner, reach, &weights, true);
}

fn sweep_owner(
    tube: &[u8],
    grid: &Grid,
    owner: &mut [u32],
    reach: &mut [u32],
    offsets: &[Chamfer],
    reverse: bool,
) {
    let dims = grid.dims;
    let stride = grid.stride;
    for step_z in 0..dims[2] {
        let z = if reverse {
            dims[2] - 1 - step_z
        } else {
            step_z
        };
        for step_y in 0..dims[1] {
            let y = if reverse {
                dims[1] - 1 - step_y
            } else {
                step_y
            };
            for step_x in 0..dims[0] {
                let x = if reverse {
                    dims[0] - 1 - step_x
                } else {
                    step_x
                };
                let index =
                    stride[2] * (z as usize + 1) + stride[1] * (y as usize + 1) + x as usize + 1;
                if tube[index] == 0 {
                    continue;
                }
                let mut best = reach[index];
                let mut label = owner[index];
                for (offset, weight) in offsets {
                    let target = (index as isize
                        + offset[0] * stride[0] as isize
                        + offset[1] * stride[1] as isize
                        + offset[2] * stride[2] as isize) as usize;
                    if tube[target] == 0 {
                        continue;
                    }
                    let candidate = reach[target].saturating_add(u32::from(*weight));
                    if candidate < best {
                        best = candidate;
                        label = owner[target];
                    }
                }
                reach[index] = best;
                owner[index] = label;
            }
        }
    }
}

fn fill_max(data: &VoxelData, grid: &Grid, no_data: Option<NoData>, target: &mut [f32]) {
    match data {
        VoxelData::U8(values) => fill_values(values, data, grid, no_data, target),
        VoxelData::U16(values) => fill_values(values, data, grid, no_data, target),
        VoxelData::U32(values) => fill_values(values, data, grid, no_data, target),
        VoxelData::U64(values) => fill_values(values, data, grid, no_data, target),
        VoxelData::I8(values) => fill_values(values, data, grid, no_data, target),
        VoxelData::I16(values) => fill_values(values, data, grid, no_data, target),
        VoxelData::I32(values) => fill_values(values, data, grid, no_data, target),
        VoxelData::I64(values) => fill_values(values, data, grid, no_data, target),
        VoxelData::F32(values) => fill_values(values, data, grid, no_data, target),
        VoxelData::F64(values) => fill_values(values, data, grid, no_data, target),
    }
}

fn fill_values<T: Sample>(
    values: &[T],
    data: &VoxelData,
    grid: &Grid,
    no_data: Option<NoData>,
    target: &mut [f32],
) {
    let extent = grid.extent;
    let step = grid.step;
    let width = extent[0] as usize;
    let height = extent[1] as usize;
    let depth = extent[2] as usize;
    let stride = grid.stride;
    for z in 0..grid.dims[2] as usize {
        let low_z = z * step[2] as usize;
        let high_z = (low_z + step[2] as usize).min(depth);
        for y in 0..grid.dims[1] as usize {
            let low_y = y * step[1] as usize;
            let high_y = (low_y + step[1] as usize).min(height);
            for x in 0..grid.dims[0] as usize {
                let cell = stride[2] * (z + 1) + stride[1] * (y + 1) + x + 1;
                let low_x = x * step[0] as usize;
                let high_x = (low_x + step[0] as usize).min(width);
                let mut best = f32::NEG_INFINITY;
                for voxel_z in low_z..high_z {
                    let base = width * height * voxel_z;
                    for voxel_y in low_y..high_y {
                        let offset = base + width * voxel_y;
                        for (index, value) in
                            values[offset + low_x..offset + high_x].iter().enumerate()
                        {
                            if no_data
                                .is_some_and(|missing| missing.holds(data, offset + low_x + index))
                            {
                                continue;
                            }
                            best = best.max(value.value());
                        }
                    }
                }
                target[cell] = if best.is_finite() { best } else { 0.0 };
            }
        }
    }
}

fn sweep(mask: &[u8], grid: &Grid, distance: &mut [u16], offsets: &[Chamfer], reverse: bool) {
    let dims = grid.dims.map(|value| value as usize);
    let base = grid.stride[1] + grid.stride[2] + 1;
    let signed = offsets
        .iter()
        .map(|(offset, weight)| (*offset, u32::from(*weight)))
        .collect::<Vec<_>>();
    crate::chamfer::sweep(
        crate::chamfer::Sweep {
            dims,
            strides: grid.stride,
            base,
            margin: 1,
            offsets: &signed,
            reverse,
            distance,
        },
        |index| mask[index] != 0,
        |value: u16, weight| value.saturating_add(weight as u16),
    );
}

trait Sample: Copy {
    fn value(self) -> f32;
}

macro_rules! sample {
    ($($format:ty),*) => {
        $(
            impl Sample for $format {
                fn value(self) -> f32 {
                    self as f32
                }
            }
        )*
    };
}

sample!(u8, u16, u32, u64, i8, i16, i32, i64, f32, f64);
