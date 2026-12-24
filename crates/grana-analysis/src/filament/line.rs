use std::collections::HashMap;

use grana_core::Intensity;

use super::Grid;
use super::skeleton;
use super::volume::{self, Gate};

const ANGLES: usize = 12;
const ALONG_SIGMA: f32 = 3.5;
const ALONG_REACH: f32 = 7.0;
const TAP_STEP: f32 = 0.25;
const PRE_SIGMA: f32 = 0.7;
const BACKGROUND_SIGMA: f32 = 8.0;
const THRESHOLD_GAIN: f32 = 0.64;
const LOW_RATIO: f32 = 0.6;
const NOISE_FLOOR: f32 = 4.0;
const SUPPORT_LENGTH: f32 = 16.0;
const RADIUS: i32 = 2;

pub(super) struct Request<'a> {
    pub(super) raw: &'a [f32],
    pub(super) response: &'a mut [f32],
    pub(super) grid: &'a Grid,
    pub(super) gate: &'a Gate<'a>,
    pub(super) fraction: f32,
    pub(super) min_length: f32,
    pub(super) intensity: Intensity,
    pub(super) mask: &'a mut [u8],
}

struct Tap {
    dx: isize,
    dy: isize,
    weight: f32,
}

pub(super) fn detect(request: Request<'_>) {
    let Request {
        raw,
        response,
        grid,
        gate,
        fraction,
        min_length,
        intensity,
        mask,
    } = request;
    let width = grid.dims[0] as usize;
    let height = grid.dims[1] as usize;
    let row = grid.stride[1];
    let base = grid.stride[2] + row + 1;
    let mut pre = vec![0.0f32; raw.len()];
    for y in 0..height {
        let start = base + y * row;
        pre[start..start + width].copy_from_slice(&raw[start..start + width]);
    }
    let mut background = pre.clone();
    blur(&mut pre, grid, PRE_SIGMA);
    blur(&mut background, grid, BACKGROUND_SIGMA);
    let taps = taps();
    response.fill(f32::NEG_INFINITY);
    let mut samples = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let index = base + y * row + x;
            if !gate.admits(volume::position(grid, index)) {
                continue;
            }
            let local = background[index];
            let mut best = f32::NEG_INFINITY;
            let inside = x >= along_reach()
                && x + along_reach() < width
                && y >= along_reach()
                && y + along_reach() < height;
            for direction in &taps {
                let mut sum = 0.0f32;
                if inside {
                    for tap in direction {
                        let target = (index as isize + tap.dx + tap.dy * row as isize) as usize;
                        sum += pre[target] * tap.weight;
                    }
                } else {
                    for tap in direction {
                        let tx = (x as isize + tap.dx).clamp(0, width as isize - 1) as usize;
                        let ty = (y as isize + tap.dy).clamp(0, height as isize - 1) as usize;
                        sum += pre[base + ty * row + tx] * tap.weight;
                    }
                }
                best = best.max(local - sum);
            }
            response[index] = best;
            samples.push(best);
        }
    }
    if samples.is_empty() {
        mask.fill(0);
        return;
    }
    let middle = samples.len() / 2;
    let mut sorted = samples.clone();
    sorted.select_nth_unstable_by(middle, f32::total_cmp);
    let median = sorted[middle];
    let mut deviations = samples
        .iter()
        .map(|value| (value - median).abs())
        .collect::<Vec<_>>();
    deviations.select_nth_unstable_by(middle, f32::total_cmp);
    let mad = deviations[middle] * 1.4826;
    let high = (intensity.span() * fraction * THRESHOLD_GAIN)
        .max(median + NOISE_FLOOR * mad)
        .max(f32::MIN_POSITIVE);
    let low = high * LOW_RATIO;
    mask.fill(0);
    for y in 0..height {
        for x in 0..width {
            let index = base + y * row + x;
            let value = response[index];
            if value > high {
                mask[index] = 2;
            } else if value > low {
                mask[index] = 1;
            }
        }
    }
    let mut stack = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let index = base + y * row + x;
            if mask[index] == 2 {
                stack.push(index);
            }
        }
    }
    while let Some(index) = stack.pop() {
        for (dx, dy) in neighbour() {
            let target = (index as isize + dx + dy * row as isize) as usize;
            if mask[target] == 1 {
                mask[target] = 2;
                stack.push(target);
            }
        }
    }
    for y in 0..height {
        let start = base + y * row;
        for value in &mut mask[start..start + width] {
            *value = u8::from(*value == 2);
        }
    }
    skeleton::thin(mask, grid);
    let required = ((min_length / grid.unit()).ceil() as usize).max(SUPPORT_LENGTH as usize);
    let mut visited = vec![false; mask.len()];
    let mut members = Vec::new();
    let mut kept = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let index = base + y * row + x;
            if mask[index] == 0 || visited[index] {
                continue;
            }
            visited[index] = true;
            stack.push(index);
            members.clear();
            while let Some(at) = stack.pop() {
                members.push(at);
                for (dx, dy) in neighbour() {
                    let target = (at as isize + dx + dy * row as isize) as usize;
                    if mask[target] != 0 && !visited[target] {
                        visited[target] = true;
                        stack.push(target);
                    }
                }
            }
            if members.len() >= required {
                kept.extend_from_slice(&members);
            }
        }
    }
    mask.fill(0);
    for index in kept {
        let relative = index - base;
        let y = (relative / row) as isize;
        let x = (relative % row) as isize;
        for dy in -RADIUS..=RADIUS {
            for dx in -RADIUS..=RADIUS {
                if dx * dx + dy * dy > RADIUS * RADIUS {
                    continue;
                }
                let tx = x + dx as isize;
                let ty = y + dy as isize;
                if tx < 0 || ty < 0 || tx >= width as isize || ty >= height as isize {
                    continue;
                }
                mask[base + ty as usize * row + tx as usize] = 1;
            }
        }
    }
    for y in 0..height {
        for x in 0..width {
            let index = base + y * row + x;
            if mask[index] != 0 && !gate.admits(volume::position(grid, index)) {
                mask[index] = 0;
            }
        }
    }
}

fn along_reach() -> usize {
    ALONG_REACH.ceil() as usize
}

fn taps() -> Vec<Vec<Tap>> {
    let reach = along_reach() as isize;
    (0..ANGLES)
        .map(|index| {
            let theta = std::f32::consts::PI * index as f32 / ANGLES as f32;
            let (dx, dy) = (theta.cos(), theta.sin());
            let mut merged = HashMap::<(isize, isize), f32>::new();
            let mut total = 0.0f32;
            let steps = ((2.0 * ALONG_REACH) / TAP_STEP).round() as i32;
            for step in 0..=steps {
                let t = -ALONG_REACH + step as f32 * TAP_STEP;
                let offset_x = (ALONG_REACH + t * dx).round() as isize - reach;
                let offset_y = (ALONG_REACH + t * dy).round() as isize - reach;
                let weight = (-0.5 * (t / ALONG_SIGMA).powi(2)).exp();
                *merged.entry((offset_x, offset_y)).or_insert(0.0) += weight;
                total += weight;
            }
            merged
                .into_iter()
                .map(|((dx, dy), weight)| Tap {
                    dx,
                    dy,
                    weight: weight / total,
                })
                .collect()
        })
        .collect()
}

fn neighbour() -> [(isize, isize); 8] {
    [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ]
}

fn blur(values: &mut [f32], grid: &Grid, sigma: f32) {
    let width = grid.dims[0] as usize;
    let height = grid.dims[1] as usize;
    let row = grid.stride[1];
    let base = grid.stride[2] + row + 1;
    let kernel = volume::kernel(sigma);
    let radius = kernel.len() / 2;
    let mut line = vec![0.0f32; width.max(height)];
    let mut filtered = vec![0.0f32; width.max(height)];
    for y in 0..height {
        let start = base + y * row;
        line[..width].copy_from_slice(&values[start..start + width]);
        for (x, slot) in filtered.iter_mut().enumerate().take(width) {
            let mut sum = 0.0f32;
            for (tap, weight) in kernel.iter().enumerate() {
                let offset = tap as isize - radius as isize;
                let source = (x as isize + offset).clamp(0, width as isize - 1) as usize;
                sum += line[source] * weight;
            }
            *slot = sum;
        }
        values[start..start + width].copy_from_slice(&filtered[..width]);
    }
    for x in 0..width {
        for y in 0..height {
            line[y] = values[base + y * row + x];
        }
        for (y, slot) in filtered.iter_mut().enumerate().take(height) {
            let mut sum = 0.0f32;
            for (tap, weight) in kernel.iter().enumerate() {
                let offset = tap as isize - radius as isize;
                let source = (y as isize + offset).clamp(0, height as isize - 1) as usize;
                sum += line[source] * weight;
            }
            *slot = sum;
        }
        for (y, value) in filtered.iter().enumerate().take(height) {
            values[base + y * row + x] = *value;
        }
    }
}
