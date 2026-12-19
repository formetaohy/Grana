use std::collections::HashMap;
use std::f64::consts::PI;

use grana_object::{LocalizationParams, Spot};
use grana_volume::Level;
use rayon::prelude::*;

const SMOOTH_LIMIT: usize = 12;
const MINIMUM_SMOOTH_SIGMA: f32 = 0.5;
const REACH_FACTOR: f32 = 2.5;
const REACH_LIMIT: usize = 8;
const MINIMUM_SIGMA: f64 = 0.2;
const SIGMA_FACTOR: f64 = 4.0;
const MINIMUM_SIGMA_LIMIT: f64 = 4.0;
const CENTER_MOVE: f64 = 1.5;
const ITERATIONS: usize = 40;
const ATTEMPTS: usize = 8;
const SAMPLE_LIMIT: usize = 1 << 18;
const MERGE_FRACTION: f32 = 0.75;
const PARAMETER_LIMIT: f64 = 1.0e30;

#[derive(Clone, Copy)]
struct Candidate {
    value: f32,
    at: [usize; 3],
}

#[derive(Clone, Copy)]
struct Sample {
    x: f64,
    y: f64,
    z: f64,
    value: f64,
}

struct Spatial {
    reach: [usize; 3],
    kernel: [Vec<f32>; 3],
    sigma: [f64; 3],
    gain: f64,
    volume: bool,
}

pub fn detect_frame(level: Level, values: &[f32], params: LocalizationParams) -> Vec<Spot> {
    let extent = level.extent();
    let dims = [
        extent.x() as usize,
        extent.y() as usize,
        extent.z() as usize,
    ];
    assert_eq!(
        values.len(),
        dims[0] * dims[1] * dims[2],
        "a localization frame holds every voxel of its level"
    );
    if dims[0] < 3 || dims[1] < 3 {
        return Vec::new();
    }
    let spacing = level.voxel();
    let (background, noise) = statistics(values);
    let volume = dims[2] > 1;
    let spatial = Spatial::new(dims, spacing, params, volume);
    let smoothed = spatial.smooth(values, background as f32, dims);
    let threshold = background + f64::from(params.contrast()) * noise / spatial.gain;
    let candidates = spatial.candidates(&smoothed, dims, threshold);
    if candidates.is_empty() {
        return Vec::new();
    }
    let seeds = spatial.sigma;
    let fitted = candidates
        .par_iter()
        .map(|candidate| {
            let samples = spatial.samples(values, dims, *candidate);
            if samples.len() < if spatial.volume { 27 } else { 9 } {
                return None;
            }
            if spatial.volume {
                fit_volume(level, &samples, *candidate, seeds, spacing)
            } else {
                fit_plane(level, &samples, *candidate, seeds, spacing)
            }
        })
        .collect::<Vec<_>>();
    let mut spots = fitted.into_iter().flatten().collect::<Vec<_>>();
    spatial.merge(level, &mut spots);
    spots.sort_by(|left, right| {
        let a = left.center();
        let b = right.center();
        a[2].total_cmp(&b[2])
            .then(a[1].total_cmp(&b[1]))
            .then(a[0].total_cmp(&b[0]))
            .then(left.quality().total_cmp(&right.quality()))
    });
    spots
}

impl Spatial {
    fn new(dims: [usize; 3], spacing: [f32; 3], params: LocalizationParams, volume: bool) -> Self {
        let physical = f64::from(params.diameter()) * 0.000_5 / 1.177_410_1;
        let axes = [
            (physical / f64::from(spacing[0])).max(f64::from(MINIMUM_SMOOTH_SIGMA)) as f32,
            (physical / f64::from(spacing[1])).max(f64::from(MINIMUM_SMOOTH_SIGMA)) as f32,
            if volume {
                (physical / f64::from(spacing[2])).max(f64::from(MINIMUM_SMOOTH_SIGMA)) as f32
            } else {
                0.0
            },
        ];
        let kernel = [
            kernel_of(axes[0]),
            kernel_of(axes[1]),
            if volume {
                kernel_of(axes[2])
            } else {
                Vec::new()
            },
        ];
        let gain = (0..3)
            .map(|axis| {
                if axis < 2 || volume {
                    kernel[axis]
                        .iter()
                        .map(|value| f64::from(*value).powi(2))
                        .sum::<f64>()
                } else {
                    1.0
                }
            })
            .product::<f64>()
            .sqrt();
        let sigma = [
            f64::from(axes[0].max(1.0)),
            f64::from(axes[1].max(1.0)),
            if volume {
                f64::from(axes[2].max(1.0))
            } else {
                1.0
            },
        ];
        let mut reach = [0usize; 3];
        for axis in 0..3 {
            if axis == 2 && !volume {
                continue;
            }
            let wanted = (f64::from(REACH_FACTOR) * f64::from(axes[axis].max(1.0)))
                .ceil()
                .min(REACH_LIMIT as f64) as usize;
            reach[axis] = wanted.clamp(1, dims[axis] / 2);
        }
        Self {
            reach,
            kernel,
            sigma,
            gain,
            volume,
        }
    }

    fn smooth(&self, values: &[f32], background: f32, dims: [usize; 3]) -> Vec<f32> {
        let [nx, ny, nz] = dims;
        let clean = |value: f32| {
            if value.is_finite() { value } else { background }
        };
        let mut first = vec![0.0f32; values.len()];
        let radius = self.kernel[0].len() / 2;
        for z in 0..nz {
            for y in 0..ny {
                let base = nx * (y + ny * z);
                for x in 0..nx {
                    let mut sum = 0.0f64;
                    for (offset, weight) in self.kernel[0].iter().enumerate() {
                        let probe = x as i64 + offset as i64 - radius as i64;
                        let sample = probe.clamp(0, nx as i64 - 1) as usize;
                        sum += f64::from(*weight) * f64::from(clean(values[base + sample]));
                    }
                    first[base + x] = sum as f32;
                }
            }
        }
        let mut second = vec![0.0f32; values.len()];
        let radius = self.kernel[1].len() / 2;
        for z in 0..nz {
            for y in 0..ny {
                let base = nx * (y + ny * z);
                for x in 0..nx {
                    let mut sum = 0.0f64;
                    for (offset, weight) in self.kernel[1].iter().enumerate() {
                        let probe = y as i64 + offset as i64 - radius as i64;
                        let sample = probe.clamp(0, ny as i64 - 1);
                        let at = (base as i64 + nx as i64 * (sample - y as i64)) as usize + x;
                        sum += f64::from(*weight) * f64::from(first[at]);
                    }
                    second[base + x] = sum as f32;
                }
            }
        }
        if !self.volume {
            return second;
        }
        let mut third = vec![0.0f32; values.len()];
        let radius = self.kernel[2].len() / 2;
        let plane = nx * ny;
        for z in 0..nz {
            for offset in 0..plane {
                let mut sum = 0.0f64;
                for (slot, weight) in self.kernel[2].iter().enumerate() {
                    let probe = z as i64 + slot as i64 - radius as i64;
                    let sample = probe.clamp(0, nz as i64 - 1) as usize;
                    sum += f64::from(*weight) * f64::from(second[offset + plane * sample]);
                }
                third[offset + plane * z] = sum as f32;
            }
        }
        third
    }

    fn candidates(&self, smoothed: &[f32], dims: [usize; 3], threshold: f64) -> Vec<Candidate> {
        let [nx, ny, nz] = dims;
        let depths = if self.volume { 0..nz } else { 0..1 };
        let mut candidates = Vec::new();
        for z in depths {
            for y in 1..ny - 1 {
                let row = nx * (y + ny * z);
                for x in 1..nx - 1 {
                    let index = row + x;
                    let value = smoothed[index];
                    if !value.is_finite() || f64::from(value) < threshold {
                        continue;
                    }
                    if self.peak(smoothed, dims, [x, y, z], index, value) {
                        candidates.push(Candidate {
                            value,
                            at: [x, y, z],
                        });
                    }
                }
            }
        }
        candidates.sort_by(|left, right| {
            right
                .value
                .total_cmp(&left.value)
                .then(left.at.cmp(&right.at))
        });
        candidates
    }

    fn peak(
        &self,
        smoothed: &[f32],
        dims: [usize; 3],
        at: [usize; 3],
        index: usize,
        value: f32,
    ) -> bool {
        let [nx, ny, nz] = dims;
        let zlow = if self.volume { -1i64 } else { 0 };
        let zhigh = if self.volume { 1i64 } else { 0 };
        for dz in zlow..=zhigh {
            let z = at[2] as i64 + dz;
            if z < 0 || z >= nz as i64 {
                continue;
            }
            for dy in -1i64..=1 {
                let y = at[1] as i64 + dy;
                for dx in -1i64..=1 {
                    if dx == 0 && dy == 0 && dz == 0 {
                        continue;
                    }
                    let x = at[0] as i64 + dx;
                    let neighbour = x as usize + nx * (y as usize + ny * z as usize);
                    let held = smoothed[neighbour];
                    if held > value || (held == value && neighbour < index) {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn samples(&self, values: &[f32], dims: [usize; 3], candidate: Candidate) -> Vec<Sample> {
        let [nx, ny, nz] = dims;
        let mut out = Vec::new();
        for dz in -(self.reach[2] as i64)..=self.reach[2] as i64 {
            let z = candidate.at[2] as i64 + dz;
            if z < 0 || z >= nz as i64 {
                continue;
            }
            for dy in -(self.reach[1] as i64)..=self.reach[1] as i64 {
                let y = candidate.at[1] as i64 + dy;
                if y < 0 || y >= ny as i64 {
                    continue;
                }
                for dx in -(self.reach[0] as i64)..=self.reach[0] as i64 {
                    let x = candidate.at[0] as i64 + dx;
                    if x < 0 || x >= nx as i64 {
                        continue;
                    }
                    let value = values[x as usize + nx * (y as usize + ny * z as usize)];
                    if !value.is_finite() {
                        continue;
                    }
                    out.push(Sample {
                        x: dx as f64,
                        y: dy as f64,
                        z: dz as f64,
                        value: f64::from(value),
                    });
                }
            }
        }
        out
    }

    fn merge(&self, level: Level, spots: &mut Vec<Spot>) {
        if spots.len() < 2 {
            return;
        }
        spots.sort_by(|left, right| {
            right.quality().total_cmp(&left.quality()).then_with(|| {
                let a = left.center();
                let b = right.center();
                a[0].total_cmp(&b[0])
                    .then(a[1].total_cmp(&b[1]))
                    .then(a[2].total_cmp(&b[2]))
            })
        });
        let spacing = level.voxel();
        let merge = MERGE_FRACTION * spacing[0].min(spacing[1]);
        let cell = merge.max(f32::MIN_POSITIVE);
        let mut grid = HashMap::<[i32; 3], Vec<usize>>::new();
        let mut kept: Vec<Spot> = Vec::with_capacity(spots.len());
        for spot in spots.iter() {
            let center = spot.center();
            let key = [
                (center[0] / cell).floor() as i32,
                (center[1] / cell).floor() as i32,
                (center[2] / cell).floor() as i32,
            ];
            let mut close = false;
            'search: for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let Some(held) = grid.get(&[key[0] + dx, key[1] + dy, key[2] + dz]) else {
                            continue;
                        };
                        for index in held {
                            let other = kept[*index].center();
                            if (0..3).all(|axis| (other[axis] - center[axis]).abs() < merge) {
                                close = true;
                                break 'search;
                            }
                        }
                    }
                }
            }
            if close {
                continue;
            }
            grid.entry(key).or_default().push(kept.len());
            kept.push(*spot);
        }
        *spots = kept;
    }
}

fn kernel_of(sigma: f32) -> Vec<f32> {
    let radius = (3.0 * sigma).ceil().min(SMOOTH_LIMIT as f32) as usize;
    grana_volume::gaussian(sigma, radius)
}

fn statistics(values: &[f32]) -> (f64, f64) {
    let stride = (values.len() / SAMPLE_LIMIT).max(1);
    let mut sample = Vec::with_capacity(values.len().div_ceil(stride));
    let mut maximum = f64::NEG_INFINITY;
    for value in values.iter().step_by(stride) {
        if value.is_finite() {
            let held = f64::from(*value);
            maximum = maximum.max(held);
            sample.push(held);
        }
    }
    if sample.is_empty() {
        return (0.0, 1.0);
    }
    sample.sort_by(f64::total_cmp);
    let median = sample[sample.len() / 2];
    let mut deviations = sample
        .iter()
        .map(|value| (value - median).abs())
        .collect::<Vec<_>>();
    deviations.sort_by(f64::total_cmp);
    let mad = deviations[deviations.len() / 2];
    let noise = 1.482_602_218_505_602_2 * mad;
    if noise > f64::EPSILON {
        (median, noise)
    } else {
        let fallback = (maximum - median).abs() * 0.01;
        (median, if fallback > 0.0 { fallback } else { 1.0e-6 })
    }
}

fn sample_median(samples: &[Sample]) -> f64 {
    let mut values = samples
        .iter()
        .map(|sample| sample.value)
        .collect::<Vec<_>>();
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn sample_maximum(samples: &[Sample]) -> f64 {
    samples
        .iter()
        .map(|sample| sample.value)
        .fold(f64::NEG_INFINITY, f64::max)
}

fn precision_variance(sx: f64, sy: f64, photons: f64, background: f64, pixel: [f64; 2]) -> f64 {
    let area = pixel[0] * pixel[1];
    let physical = sx * sy * area;
    let model = physical + area / 12.0;
    let noise = 16.0 / 9.0 + 8.0 * PI * physical * background / (photons * area);
    model / photons * noise
}

fn fit_plane(
    level: Level,
    samples: &[Sample],
    candidate: Candidate,
    seeds: [f64; 3],
    spacing: [f32; 3],
) -> Option<Spot> {
    let background = sample_median(samples);
    let amplitude = (sample_maximum(samples) - background).max(1.0e-6);
    let sx_max = (seeds[0] * SIGMA_FACTOR).max(MINIMUM_SIGMA_LIMIT);
    let sy_max = (seeds[1] * SIGMA_FACTOR).max(MINIMUM_SIGMA_LIMIT);
    let start = [0.0, 0.0, seeds[0], seeds[1], amplitude, background];
    let low = [
        -CENTER_MOVE,
        -CENTER_MOVE,
        MINIMUM_SIGMA,
        MINIMUM_SIGMA,
        0.0,
        -PARAMETER_LIMIT,
    ];
    let high = [
        CENTER_MOVE,
        CENTER_MOVE,
        sx_max,
        sy_max,
        PARAMETER_LIMIT,
        PARAMETER_LIMIT,
    ];
    let model = |sample: &Sample, p: &[f64; 6]| {
        let dx = sample.x - p[0];
        let dy = sample.y - p[1];
        let sx = p[2];
        let sy = p[3];
        let exponent = -0.5 * (dx * dx / (sx * sx) + dy * dy / (sy * sy));
        let envelope = exponent.exp();
        let amplitude = p[4] * envelope;
        (
            amplitude + p[5],
            [
                amplitude * dx / (sx * sx),
                amplitude * dy / (sy * sy),
                amplitude * dx * dx / (sx * sx * sx),
                amplitude * dy * dy / (sy * sy * sy),
                envelope,
                1.0,
            ],
        )
    };
    let (parameters, _) = optimize(samples, start, low, high, model)?;
    let [dx, dy, sx, sy, amplitude, background] = parameters;
    if amplitude <= 0.0
        || !(MINIMUM_SIGMA..=sx_max).contains(&sx)
        || !(MINIMUM_SIGMA..=sy_max).contains(&sy)
    {
        return None;
    }
    let photons = 2.0 * PI * amplitude * sx * sy;
    if !(photons.is_finite() && photons > 0.0) {
        return None;
    }
    let pixel = [f64::from(spacing[0]), f64::from(spacing[1])];
    let variance = precision_variance(sx, sy, photons, background.max(0.0), pixel);
    if !(variance.is_finite() && variance > 0.0) {
        return None;
    }
    let precision = variance.sqrt() as f32;
    if !(precision.is_finite() && precision > 0.0) {
        return None;
    }
    let center = level.voxel_center([
        candidate.at[0] as f32 + dx as f32,
        candidate.at[1] as f32 + dy as f32,
        candidate.at[2] as f32,
    ]);
    Some(Spot::gaussian(
        center,
        [precision, precision, precision],
        photons as f32,
    ))
}

fn fit_volume(
    level: Level,
    samples: &[Sample],
    candidate: Candidate,
    seeds: [f64; 3],
    spacing: [f32; 3],
) -> Option<Spot> {
    let background = sample_median(samples);
    let amplitude = (sample_maximum(samples) - background).max(1.0e-6);
    let sx_max = (seeds[0] * SIGMA_FACTOR).max(MINIMUM_SIGMA_LIMIT);
    let sy_max = (seeds[1] * SIGMA_FACTOR).max(MINIMUM_SIGMA_LIMIT);
    let sz_max = (seeds[2] * SIGMA_FACTOR).max(MINIMUM_SIGMA_LIMIT);
    let start = [
        0.0, 0.0, 0.0, seeds[0], seeds[1], seeds[2], amplitude, background,
    ];
    let low = [
        -CENTER_MOVE,
        -CENTER_MOVE,
        -CENTER_MOVE,
        MINIMUM_SIGMA,
        MINIMUM_SIGMA,
        MINIMUM_SIGMA,
        0.0,
        -PARAMETER_LIMIT,
    ];
    let high = [
        CENTER_MOVE,
        CENTER_MOVE,
        CENTER_MOVE,
        sx_max,
        sy_max,
        sz_max,
        PARAMETER_LIMIT,
        PARAMETER_LIMIT,
    ];
    let model = |sample: &Sample, p: &[f64; 8]| {
        let dx = sample.x - p[0];
        let dy = sample.y - p[1];
        let dz = sample.z - p[2];
        let sx = p[3];
        let sy = p[4];
        let sz = p[5];
        let exponent = -0.5 * (dx * dx / (sx * sx) + dy * dy / (sy * sy) + dz * dz / (sz * sz));
        let envelope = exponent.exp();
        let amplitude = p[6] * envelope;
        (
            amplitude + p[7],
            [
                amplitude * dx / (sx * sx),
                amplitude * dy / (sy * sy),
                amplitude * dz / (sz * sz),
                amplitude * dx * dx / (sx * sx * sx),
                amplitude * dy * dy / (sy * sy * sy),
                amplitude * dz * dz / (sz * sz * sz),
                envelope,
                1.0,
            ],
        )
    };
    let (parameters, _) = optimize(samples, start, low, high, model)?;
    let [dx, dy, dz, sx, sy, sz, amplitude, background] = parameters;
    if amplitude <= 0.0
        || !(MINIMUM_SIGMA..=sx_max).contains(&sx)
        || !(MINIMUM_SIGMA..=sy_max).contains(&sy)
        || !(MINIMUM_SIGMA..=sz_max).contains(&sz)
    {
        return None;
    }
    let photons = (2.0 * PI).powf(1.5) * amplitude * sx * sy * sz;
    if !(photons.is_finite() && photons > 0.0) {
        return None;
    }
    let pixel = [f64::from(spacing[0]), f64::from(spacing[1])];
    let variance = precision_variance(sx, sy, photons, background.max(0.0), pixel);
    let axis = f64::from(spacing[2]);
    let axial = (sz * axis) * (sz * axis) + axis * axis / 12.0;
    let variance_z = axial / photons * 16.0 / 9.0;
    if !(variance.is_finite() && variance > 0.0 && variance_z.is_finite() && variance_z > 0.0) {
        return None;
    }
    let precision = variance.sqrt() as f32;
    let precision_z = variance_z.sqrt() as f32;
    if !(precision.is_finite() && precision > 0.0 && precision_z.is_finite() && precision_z > 0.0) {
        return None;
    }
    let center = level.voxel_center([
        candidate.at[0] as f32 + dx as f32,
        candidate.at[1] as f32 + dy as f32,
        candidate.at[2] as f32 + dz as f32,
    ]);
    Some(Spot::gaussian(
        center,
        [precision, precision, precision_z],
        photons as f32,
    ))
}

fn optimize<const P: usize>(
    samples: &[Sample],
    start: [f64; P],
    low: [f64; P],
    high: [f64; P],
    model: impl Fn(&Sample, &[f64; P]) -> (f64, [f64; P]),
) -> Option<([f64; P], f64)> {
    let mut parameters = [0.0f64; P];
    for index in 0..P {
        parameters[index] = start[index].clamp(low[index], high[index]);
    }
    let cost = |p: &[f64; P]| {
        samples.iter().fold(0.0f64, |total, sample| {
            let (value, _) = model(sample, p);
            let residual = value - sample.value;
            total + residual * residual
        })
    };
    let mut current = cost(&parameters);
    if !current.is_finite() {
        return None;
    }
    let mut damping = 1.0e-3;
    for _ in 0..ITERATIONS {
        let mut normal = [[0.0f64; P]; P];
        let mut gradient = [0.0f64; P];
        for sample in samples {
            let (value, jacobian) = model(sample, &parameters);
            let residual = value - sample.value;
            for row in 0..P {
                gradient[row] += jacobian[row] * residual;
                for column in 0..P {
                    normal[row][column] += jacobian[row] * jacobian[column];
                }
            }
        }
        let mut accepted = None;
        for _ in 0..ATTEMPTS {
            let mut system = normal;
            for index in 0..P {
                system[index][index] += damping * normal[index][index].max(1.0e-12);
            }
            let right = gradient.map(|value| -value);
            let Some(delta) = solve::<P>(system, right) else {
                damping *= 10.0;
                continue;
            };
            let mut candidate = parameters;
            for index in 0..P {
                candidate[index] =
                    (parameters[index] + delta[index]).clamp(low[index], high[index]);
            }
            let next = cost(&candidate);
            if next.is_finite() && next < current {
                let converged = (0..P).all(|index| {
                    let change = (candidate[index] - parameters[index]).abs();
                    change <= 1.0e-7 * (parameters[index].abs() + 1.0)
                });
                accepted = Some((candidate, next, converged));
                break;
            }
            damping *= 10.0;
        }
        let Some((candidate, next, converged)) = accepted else {
            break;
        };
        parameters = candidate;
        current = next;
        damping = (damping * 0.3).max(1.0e-9);
        if converged {
            break;
        }
    }
    Some((parameters, current))
}

fn solve<const P: usize>(mut matrix: [[f64; P]; P], mut right: [f64; P]) -> Option<[f64; P]> {
    for column in 0..P {
        let mut pivot = column;
        for row in column + 1..P {
            if matrix[row][column].abs() > matrix[pivot][column].abs() {
                pivot = row;
            }
        }
        if matrix[pivot][column].abs() <= f64::EPSILON {
            return None;
        }
        if pivot != column {
            matrix.swap(column, pivot);
            right.swap(column, pivot);
        }
        let held = matrix[column];
        for row in column + 1..P {
            let factor = matrix[row][column] / matrix[column][column];
            if factor == 0.0 {
                continue;
            }
            for slot in column..P {
                matrix[row][slot] -= factor * held[slot];
            }
            right[row] -= factor * right[column];
        }
    }
    let mut solution = [0.0f64; P];
    for row in (0..P).rev() {
        let mut sum = right[row];
        for column in row + 1..P {
            sum -= matrix[row][column] * solution[column];
        }
        solution[row] = sum / matrix[row][row];
    }
    solution
        .iter()
        .all(|value| value.is_finite())
        .then_some(solution)
}
