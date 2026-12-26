use std::collections::VecDeque;

use rayon::prelude::*;

const INTEGRATION_STEPS: usize = 200;
const FLOW_DIVISOR: f32 = 5.0;
const PADDING: usize = 20;
const SEED_RADIUS: usize = 2;
const SEED_SUPPORT: f32 = 2.0;
const BASIN_RADIUS: usize = 5;
const BASIN_EXTEND: usize = 5;
const MAX_SIZE_FRACTION: f32 = 0.4;

pub(crate) struct Prediction {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) channels: [Vec<f32>; 3],
}

pub(crate) fn labels(
    prediction: &Prediction,
    foreground_threshold: f32,
    density_threshold: f32,
    flow_threshold: f32,
) -> Vec<u32> {
    let width = prediction.width;
    let height = prediction.height;
    let area = width * height;
    let probability = &prediction.channels[0];
    let raw_flow_y = &prediction.channels[1];
    let raw_flow_x = &prediction.channels[2];
    let threshold = logit(foreground_threshold);
    let foreground = probability
        .iter()
        .enumerate()
        .filter(|(_, value)| **value > threshold)
        .map(|(index, _)| index as u32)
        .collect::<Vec<_>>();
    if foreground.is_empty() {
        return vec![0; area];
    }
    let mut flow_y = raw_flow_y.clone();
    let mut flow_x = raw_flow_x.clone();
    for index in 0..area {
        if probability[index] <= threshold {
            flow_y[index] = 0.0;
            flow_x[index] = 0.0;
        }
    }
    let padded_width = width + 2 * PADDING;
    let padded_height = height + 2 * PADDING;
    let padded_area = padded_width * padded_height;
    let mut histogram = vec![0f32; padded_area];
    let mut target = vec![0u32; foreground.len()];
    let ends = foreground
        .par_iter()
        .map(|index| trace(*index as usize, width, height, &flow_x, &flow_y))
        .collect::<Vec<_>>();
    for (slot, [x, y]) in ends.iter().enumerate() {
        let column = (x.floor() as usize + PADDING).min(padded_width - 1);
        let row = (y.floor() as usize + PADDING).min(padded_height - 1);
        let index = row * padded_width + column;
        histogram[index] += 1.0;
        target[slot] = index as u32;
    }
    let horizontal = maximum(&histogram, padded_width, padded_height, true);
    let peak = maximum(&horizontal, padded_width, padded_height, false);
    let mut seeds = (0..padded_area)
        .filter(|index| {
            histogram[*index] > density_threshold && histogram[*index] >= peak[*index] - 1.0e-6
        })
        .collect::<Vec<_>>();
    seeds.sort_by(|left, right| histogram[*left].total_cmp(&histogram[*right]));
    drop(peak);
    drop(horizontal);
    let mut basin = vec![0u32; padded_area];
    let side = 2 * BASIN_RADIUS + 1;
    let mut region = vec![0u8; side * side];
    for (slot, seed) in seeds.iter().enumerate() {
        let seed_row = *seed / padded_width;
        let seed_column = *seed % padded_width;
        region.fill(0);
        region[BASIN_RADIUS * side + BASIN_RADIUS] = 1;
        for _ in 0..BASIN_EXTEND {
            expand(&mut region, side);
            for row in 0..side {
                let global_row = seed_row as isize + row as isize - BASIN_RADIUS as isize;
                for column in 0..side {
                    let cell = row * side + column;
                    if region[cell] == 0 {
                        continue;
                    }
                    let global_column =
                        seed_column as isize + column as isize - BASIN_RADIUS as isize;
                    let supported = global_row >= 0
                        && global_row < padded_height as isize
                        && global_column >= 0
                        && global_column < padded_width as isize
                        && histogram[global_row as usize * padded_width + global_column as usize]
                            > SEED_SUPPORT;
                    if !supported {
                        region[cell] = 0;
                    }
                }
            }
        }
        let claim = (slot + 1) as u32;
        for row in 0..side {
            let global_row = seed_row as isize + row as isize - BASIN_RADIUS as isize;
            if global_row < 0 || global_row >= padded_height as isize {
                continue;
            }
            for column in 0..side {
                if region[row * side + column] == 0 {
                    continue;
                }
                let global_column = seed_column as isize + column as isize - BASIN_RADIUS as isize;
                if global_column < 0 || global_column >= padded_width as isize {
                    continue;
                }
                let index = global_row as usize * padded_width + global_column as usize;
                if basin[index] < claim {
                    basin[index] = claim;
                }
            }
        }
    }
    drop(histogram);
    drop(seeds);
    let mut labels = vec![0u32; area];
    for (slot, index) in foreground.iter().enumerate() {
        labels[*index as usize] = basin[target[slot] as usize];
    }
    drop(basin);
    drop(target);
    let mut counts = vec![0u32; 1];
    for label in &labels {
        if *label as usize >= counts.len() {
            counts.resize(*label as usize + 1, 0);
        }
        counts[*label as usize] += 1;
    }
    let limit = (area as f32 * MAX_SIZE_FRACTION) as u32;
    for label in labels.iter_mut() {
        if counts[*label as usize] > limit {
            *label = 0;
        }
    }
    renumber(&mut labels);
    remove_bad_flow_masks(&mut labels, width, raw_flow_x, raw_flow_y, flow_threshold);
    renumber(&mut labels);
    fill_holes(&mut labels, width, height);
    labels
}

const CLEAN_AREA_FRACTION: f32 = 0.25;
const CLEAN_FLOW: f64 = 5.5;
const CLEAN_LOGIT: f64 = 2.0;
const FOCUS_RATIO: f32 = 0.7;
pub(crate) const FOCUS_DEPTH_FLOOR: usize = 8;

pub(crate) struct IntensityProfile {
    count: Vec<u32>,
    sum: Vec<f64>,
}

impl IntensityProfile {
    pub(crate) fn measure(labels: &[u32], values: &[f32]) -> Self {
        let maximum = labels.iter().copied().max().unwrap_or(0) as usize;
        let mut count = vec![0u32; maximum + 1];
        let mut sum = vec![0.0f64; maximum + 1];
        for (label, value) in labels.iter().zip(values) {
            if *label == 0 {
                continue;
            }
            let slot = *label as usize;
            count[slot] += 1;
            sum[slot] += f64::from(*value);
        }
        Self { count, sum }
    }
}

pub(crate) fn trim_out_of_focus(
    labels: &mut [u32],
    width: usize,
    height: usize,
    depth: usize,
    maps: &[Vec<u32>],
    remap: &[u32],
    intensity: &[IntensityProfile],
) {
    if depth < FOCUS_DEPTH_FLOOR {
        return;
    }
    let maximum = labels.iter().copied().max().unwrap_or(0) as usize;
    if maximum == 0 {
        return;
    }
    let area = width * height;
    assert_eq!(labels.len(), area * depth, "labels cover the volume");
    let mut profiles = vec![Vec::<(u32, f32)>::new(); maximum + 1];
    for z in 0..depth {
        let stats = &intensity[z];
        let map = &maps[z];
        for local in 1..stats.count.len() {
            let held = stats.count[local];
            if held == 0 {
                continue;
            }
            let Some(&pre) = map.get(local) else {
                continue;
            };
            let Some(&target) = remap.get(pre as usize) else {
                continue;
            };
            if target == 0 || target as usize > maximum {
                continue;
            }
            let mean = (stats.sum[local] / f64::from(held)) as f32;
            profiles[target as usize].push((z as u32, mean));
        }
    }
    let mut low = vec![u32::MAX; maximum + 1];
    let mut high = vec![0u32; maximum + 1];
    let mut changed = false;
    for (slot, profile) in profiles.iter().enumerate().skip(1) {
        if profile.len() < 2 {
            continue;
        }
        let mut peak = f32::MIN;
        for &(_, mean) in profile {
            peak = peak.max(mean);
        }
        if peak <= 0.0 {
            continue;
        }
        let cutoff = peak * FOCUS_RATIO;
        let Some(&(first, _)) = profile.iter().find(|(_, mean)| *mean >= cutoff) else {
            continue;
        };
        let Some(&(last, _)) = profile.iter().rev().find(|(_, mean)| *mean >= cutoff) else {
            continue;
        };
        let start = profile[0].0;
        let end = profile[profile.len() - 1].0;
        if first > start || last < end {
            low[slot] = first;
            high[slot] = last;
            changed = true;
        }
    }
    if !changed {
        return;
    }
    for z in 0..depth {
        let zz = z as u32;
        for label in &mut labels[z * area..(z + 1) * area] {
            if *label == 0 {
                continue;
            }
            let slot = *label as usize;
            if low[slot] != u32::MAX && (zz < low[slot] || zz > high[slot]) {
                *label = 0;
            }
        }
    }
}

pub(crate) struct Labels {
    count: Vec<u32>,
    logit: Vec<f64>,
    flow: Vec<f64>,
}

impl Labels {
    pub(crate) fn measure(labels: &[u32], logit: &[f32], flow_x: &[f32], flow_y: &[f32]) -> Self {
        let maximum = labels.iter().copied().max().unwrap_or(0) as usize;
        let mut count = vec![0u32; maximum + 1];
        let mut sum_logit = vec![0f64; maximum + 1];
        let mut sum_flow = vec![0f64; maximum + 1];
        for (index, label) in labels.iter().enumerate() {
            if *label == 0 {
                continue;
            }
            let l = *label as usize;
            count[l] += 1;
            sum_logit[l] += f64::from(logit[index]);
            sum_flow[l] += f64::from(flow_x[index].abs() + flow_y[index].abs());
        }
        Self {
            count,
            logit: sum_logit,
            flow: sum_flow,
        }
    }
}

pub(crate) fn clean_shared(labels: &mut [u32], maps: &[Vec<u32>], planes: &[Labels]) -> Vec<u32> {
    let maximum = labels.iter().copied().max().unwrap_or(0) as usize;
    if maximum == 0 {
        return vec![0];
    }
    let mut count = vec![0u64; maximum + 1];
    let mut sum_logit = vec![0f64; maximum + 1];
    let mut sum_flow = vec![0f64; maximum + 1];
    for (plane, stats) in planes.iter().enumerate() {
        let Some(map) = maps.get(plane) else {
            continue;
        };
        for local in 1..stats.count.len() {
            let held = stats.count[local];
            if held == 0 {
                continue;
            }
            let Some(&target) = map.get(local) else {
                continue;
            };
            let target = target as usize;
            if target == 0 || target > maximum {
                continue;
            }
            count[target] += u64::from(held);
            sum_logit[target] += stats.logit[local];
            sum_flow[target] += stats.flow[local];
        }
    }
    let mut volumes = (1..=maximum)
        .filter(|l| count[*l] > 0)
        .map(|l| count[l])
        .collect::<Vec<_>>();
    if volumes.is_empty() {
        return (0..=maximum as u32).collect();
    }
    volumes.sort_unstable();
    let middle = volumes.len() / 2;
    let median = if volumes.len().is_multiple_of(2) {
        (volumes[middle - 1] as f64 + volumes[middle] as f64) / 2.0
    } else {
        volumes[middle] as f64
    };
    let minimum = f64::from(CLEAN_AREA_FRACTION) * median;
    let mut drop = vec![false; maximum + 1];
    for l in 1..=maximum {
        if count[l] == 0 {
            continue;
        }
        let c = count[l] as f64;
        let flow = sum_flow[l] / c;
        let logit = sum_logit[l] / c;
        drop[l] = (count[l] as f64) < minimum && (flow < CLEAN_FLOW || logit < CLEAN_LOGIT);
    }
    for label in labels.iter_mut() {
        if *label > 0 && drop[*label as usize] {
            *label = 0;
        }
    }
    renumber_map(labels)
}

pub(crate) fn clean(labels: &mut [u32], logit: &[f32], flow_x: &[f32], flow_y: &[f32]) {
    let mut maximum = 0u32;
    for label in labels.iter() {
        maximum = maximum.max(*label);
    }
    if maximum == 0 {
        return;
    }
    let n = maximum as usize + 1;
    let mut count = vec![0u32; n];
    let mut sum_logit = vec![0f64; n];
    let mut sum_flow = vec![0f64; n];
    for (index, label) in labels.iter().enumerate() {
        if *label == 0 {
            continue;
        }
        let l = *label as usize;
        count[l] += 1;
        sum_logit[l] += f64::from(logit[index]);
        sum_flow[l] += f64::from(flow_x[index].abs() + flow_y[index].abs());
    }
    let mut areas = (1..n)
        .filter(|l| count[*l] > 0)
        .map(|l| count[l])
        .collect::<Vec<_>>();
    if areas.is_empty() {
        return;
    }
    areas.sort_unstable();
    let middle = areas.len() / 2;
    let median = if areas.len().is_multiple_of(2) {
        (areas[middle - 1] as f32 + areas[middle] as f32) / 2.0
    } else {
        areas[middle] as f32
    };
    let minimum = CLEAN_AREA_FRACTION * median;
    let mut drop = vec![false; n];
    for l in 1..n {
        if count[l] == 0 {
            continue;
        }
        let c = f64::from(count[l]);
        let flow = sum_flow[l] / c;
        let logit = sum_logit[l] / c;
        drop[l] = (count[l] as f32) < minimum && (flow < CLEAN_FLOW || logit < CLEAN_LOGIT);
    }
    for label in labels.iter_mut() {
        if *label > 0 && drop[*label as usize] {
            *label = 0;
        }
    }
    renumber(labels);
}

fn remove_bad_flow_masks(
    labels: &mut [u32],
    width: usize,
    flow_x: &[f32],
    flow_y: &[f32],
    threshold: f32,
) {
    if threshold <= 0.0 {
        return;
    }
    let maximum = labels.iter().copied().max().unwrap_or(0) as usize;
    if maximum == 0 {
        return;
    }
    let mut pixels = vec![Vec::<usize>::new(); maximum + 1];
    let mut bounds = vec![(usize::MAX, usize::MAX, 0usize, 0usize); maximum + 1];
    for (index, label) in labels.iter().enumerate() {
        if *label == 0 {
            continue;
        }
        pixels[*label as usize].push(index);
        let x = index % width;
        let y = index / width;
        let entry = &mut bounds[*label as usize];
        entry.0 = entry.0.min(x);
        entry.1 = entry.1.min(y);
        entry.2 = entry.2.max(x);
        entry.3 = entry.3.max(y);
    }
    let bad: Vec<bool> = (0..=maximum)
        .into_par_iter()
        .map(|label| {
            if label == 0 || pixels[label].is_empty() {
                return false;
            }
            let (left, top, right, bottom) = bounds[label];
            flow_mismatch(
                &pixels[label],
                [left, top, right, bottom],
                width,
                flow_x,
                flow_y,
            ) > f64::from(threshold)
        })
        .collect();
    for label in labels.iter_mut() {
        if *label > 0 && bad[*label as usize] {
            *label = 0;
        }
    }
}

fn flow_mismatch(
    pixels: &[usize],
    bounds: [usize; 4],
    width: usize,
    flow_x: &[f32],
    flow_y: &[f32],
) -> f64 {
    let [left, top, right, bottom] = bounds;
    let pw = right - left + 3;
    let ph = bottom - top + 3;
    let mut occupied = vec![false; pw * ph];
    let mut local = Vec::with_capacity(pixels.len());
    let mut sum_x = 0.0f64;
    let mut sum_y = 0.0f64;
    for index in pixels {
        let px = index % width - left + 1;
        let py = index / width - top + 1;
        occupied[py * pw + px] = true;
        sum_x += px as f64;
        sum_y += py as f64;
        local.push((px, py));
    }
    let count = pixels.len();
    let mx = (sum_x / count as f64).round() as usize;
    let my = (sum_y / count as f64).round() as usize;
    let med = if occupied[my * pw + mx] {
        my * pw + mx
    } else {
        local
            .iter()
            .map(|(px, py)| {
                let dx = *px as isize - mx as isize;
                let dy = *py as isize - my as isize;
                (dx * dx + dy * dy, py * pw + px)
            })
            .min_by_key(|entry| entry.0)
            .map(|entry| entry.1)
            .expect("a label holds pixels")
    };
    let mut current = vec![0.0f64; pw * ph];
    let mut next = vec![0.0f64; pw * ph];
    let iterations = 2 * ((right - left + 1) + (bottom - top + 1) + 2);
    for _ in 0..iterations {
        current[med] += 1.0;
        for &(px, py) in &local {
            let mut sum = 0.0f64;
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    let ny = (py as isize + dy) as usize;
                    let nx = (px as isize + dx) as usize;
                    if occupied[ny * pw + nx] {
                        sum += current[ny * pw + nx];
                    }
                }
            }
            next[py * pw + px] = sum / 9.0;
        }
        std::mem::swap(&mut current, &mut next);
    }
    let mut error = 0.0f64;
    for &(px, py) in &local {
        let dy = current[(py + 1) * pw + px] - current[(py - 1) * pw + px];
        let dx = current[py * pw + px + 1] - current[py * pw + px - 1];
        let norm = (dy * dy + dx * dx).sqrt() + 1.0e-60;
        let index = (top + py - 1) * width + (left + px - 1);
        let fy = dy / norm - f64::from(flow_y[index]) / 5.0;
        let fx = dx / norm - f64::from(flow_x[index]) / 5.0;
        error += fy * fy + fx * fx;
    }
    error / count as f64
}

fn logit(probability: f32) -> f32 {
    if probability <= 0.0 {
        return f32::NEG_INFINITY;
    }
    if probability >= 1.0 {
        return f32::INFINITY;
    }
    (probability / (1.0 - probability)).ln()
}

fn trace(index: usize, width: usize, height: usize, flow_x: &[f32], flow_y: &[f32]) -> [f32; 2] {
    let mut x = (index % width) as f32;
    let mut y = (index / width) as f32;
    let limit_x = (width - 1) as f32;
    let limit_y = (height - 1) as f32;
    for _ in 0..INTEGRATION_STEPS {
        let [step_x, step_y] = sample(flow_x, flow_y, width, height, x, y);
        x = (x + step_x / FLOW_DIVISOR).clamp(0.0, limit_x);
        y = (y + step_y / FLOW_DIVISOR).clamp(0.0, limit_y);
    }
    [x, y]
}

fn sample(flow_x: &[f32], flow_y: &[f32], width: usize, height: usize, x: f32, y: f32) -> [f32; 2] {
    if width == 1 || height == 1 {
        return [0.0, 0.0];
    }
    let position_x = x * width as f32 / (width - 1) as f32 - 0.5;
    let position_y = y * height as f32 / (height - 1) as f32 - 0.5;
    let left = position_x.floor() as isize;
    let top = position_y.floor() as isize;
    let fraction_x = position_x - left as f32;
    let fraction_y = position_y - top as f32;
    let mut result = [0f32; 2];
    let weights = [
        (1.0 - fraction_x) * (1.0 - fraction_y),
        fraction_x * (1.0 - fraction_y),
        (1.0 - fraction_x) * fraction_y,
        fraction_x * fraction_y,
    ];
    let corners = [
        (left, top),
        (left + 1, top),
        (left, top + 1),
        (left + 1, top + 1),
    ];
    for ((column, row), weight) in corners.into_iter().zip(weights) {
        if column < 0 || column >= width as isize || row < 0 || row >= height as isize {
            continue;
        }
        let index = row as usize * width + column as usize;
        result[0] += flow_x[index] * weight;
        result[1] += flow_y[index] * weight;
    }
    result
}

fn maximum(values: &[f32], width: usize, height: usize, horizontal: bool) -> Vec<f32> {
    let mut output = vec![0f32; values.len()];
    if horizontal {
        output
            .par_chunks_mut(width)
            .enumerate()
            .for_each(|(row, out)| {
                let source = &values[row * width..(row + 1) * width];
                for (column, out) in out.iter_mut().enumerate() {
                    let start = column.saturating_sub(SEED_RADIUS);
                    let end = (column + SEED_RADIUS + 1).min(width);
                    let mut peak = f32::NEG_INFINITY;
                    for value in &source[start..end] {
                        peak = peak.max(*value);
                    }
                    *out = peak;
                }
            });
        return output;
    }
    output
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(row, out)| {
            let first = row.saturating_sub(SEED_RADIUS);
            let last = (row + SEED_RADIUS).min(height - 1);
            for (column, out) in out.iter_mut().enumerate() {
                let mut peak = f32::NEG_INFINITY;
                for near in first..=last {
                    peak = peak.max(values[near * width + column]);
                }
                *out = peak;
            }
        });
    output
}

fn expand(region: &mut [u8], side: usize) {
    let source = region.to_vec();
    for row in 0..side {
        for column in 0..side {
            if source[row * side + column] == 0 {
                continue;
            }
            let top = row.saturating_sub(1);
            let bottom = (row + 1).min(side - 1);
            let left = column.saturating_sub(1);
            let right = (column + 1).min(side - 1);
            for near_row in top..=bottom {
                for near_column in left..=right {
                    region[near_row * side + near_column] = 1;
                }
            }
        }
    }
}

fn renumber(labels: &mut [u32]) {
    let _ = renumber_map(labels);
}

fn renumber_map(labels: &mut [u32]) -> Vec<u32> {
    let mut maximum = 0u32;
    for label in labels.iter() {
        maximum = maximum.max(*label);
    }
    if maximum == 0 {
        return vec![0];
    }
    let mut mapping = vec![0u32; maximum as usize + 1];
    let mut next = 0u32;
    for label in labels.iter_mut() {
        if *label == 0 {
            continue;
        }
        let slot = &mut mapping[*label as usize];
        if *slot == 0 {
            next += 1;
            *slot = next;
        }
        *label = *slot;
    }
    mapping
}

fn fill_holes(labels: &mut [u32], width: usize, height: usize) {
    let mut maximum = 0u32;
    for label in labels.iter() {
        maximum = maximum.max(*label);
    }
    if maximum == 0 {
        return;
    }
    let mut bounds = vec![(usize::MAX, usize::MAX, 0usize, 0usize); maximum as usize + 1];
    for row in 0..height {
        for column in 0..width {
            let label = labels[row * width + column];
            if label == 0 {
                continue;
            }
            let entry = &mut bounds[label as usize];
            entry.0 = entry.0.min(column);
            entry.1 = entry.1.min(row);
            entry.2 = entry.2.max(column);
            entry.3 = entry.3.max(row);
        }
    }
    for (index, bound) in bounds.iter().enumerate().skip(1) {
        let (left, top, right, bottom) = *bound;
        if left > right {
            continue;
        }
        let span = right - left + 1;
        let rows = bottom - top + 1;
        let label = index as u32;
        let patch = (0..rows)
            .flat_map(|row| {
                let start = (top + row) * width + left;
                labels[start..start + span].iter().copied()
            })
            .collect::<Vec<_>>();
        let filler = Filler {
            patch: &patch,
            span,
            label,
        };
        let mut reachable = vec![0u8; span * rows];
        let mut queue = VecDeque::new();
        for column in 0..span {
            filler.seed(&mut reachable, &mut queue, column, 0);
            filler.seed(&mut reachable, &mut queue, column, rows - 1);
        }
        for row in 0..rows {
            filler.seed(&mut reachable, &mut queue, 0, row);
            filler.seed(&mut reachable, &mut queue, span - 1, row);
        }
        while let Some(cell) = queue.pop_front() {
            let column = cell % span;
            let row = cell / span;
            let near = [
                (column.wrapping_sub(1), row),
                (column + 1, row),
                (column, row.wrapping_sub(1)),
                (column, row + 1),
            ];
            for (near_column, near_row) in near {
                if near_column >= span || near_row >= rows {
                    continue;
                }
                filler.seed(&mut reachable, &mut queue, near_column, near_row);
            }
        }
        for row in 0..rows {
            for column in 0..span {
                let cell = row * span + column;
                if reachable[cell] == 0 && patch[cell] != label {
                    labels[(top + row) * width + left + column] = label;
                }
            }
        }
    }
}

struct Filler<'a> {
    patch: &'a [u32],
    span: usize,
    label: u32,
}

impl Filler<'_> {
    fn seed(&self, reachable: &mut [u8], queue: &mut VecDeque<usize>, column: usize, row: usize) {
        let cell = row * self.span + column;
        if reachable[cell] != 0 {
            return;
        }
        if self.patch[cell] == self.label {
            return;
        }
        reachable[cell] = 1;
        queue.push_back(cell);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_qc_removes_masks_whose_flow_points_away_from_center() {
        let width = 30;
        let height = 30;
        let area = width * height;
        let mut flow_x = vec![0.0f32; area];
        let mut flow_y = vec![0.0f32; area];
        for y in 0..height {
            for x in 0..width {
                flow_x[y * width + x] = (x as f32 - 14.5) * 5.0;
                flow_y[y * width + x] = (y as f32 - 14.5) * 5.0;
            }
        }
        let mut labels = vec![0u32; area];
        for y in 10..20 {
            for x in 10..20 {
                labels[y * width + x] = 1;
            }
        }
        let before = labels.iter().filter(|value| **value == 1).count();
        assert_eq!(before, 100);
        remove_bad_flow_masks(&mut labels, width, &flow_x, &flow_y, 0.4);
        assert_eq!(labels.iter().filter(|value| **value == 1).count(), 0);
    }
}
