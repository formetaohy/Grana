use super::Grid;
use super::volume::{self, Gate};

const SCALES: [f32; 3] = [1.5, 2.0, 2.5];
const BETA: f32 = 0.5;
const FRACTION_GAIN: f32 = 0.1;
const MIN_COMPONENT: usize = 12;
const BINS: usize = 2048;
const QUANTILE: f64 = 0.999;

pub(super) struct Request<'a> {
    pub(super) raw: &'a mut [f32],
    pub(super) response: &'a mut [f32],
    pub(super) grid: &'a Grid,
    pub(super) gate: &'a Gate<'a>,
    pub(super) fraction: f32,
    pub(super) mask: &'a mut [u8],
}

struct Kernel {
    g: Vec<f32>,
    d1: Vec<f32>,
    d2: Vec<f32>,
}

impl Kernel {
    fn new(sigma: f32) -> Self {
        let radius = (4.0 * sigma).ceil() as i32;
        let mut g = Vec::with_capacity((2 * radius + 1) as usize);
        let mut total = 0.0f32;
        for offset in -radius..=radius {
            let value = (-0.5 * (offset as f32 / sigma).powi(2)).exp();
            g.push(value);
            total += value;
        }
        for value in &mut g {
            *value /= total;
        }
        let d1 = (-radius..=radius)
            .map(|offset| {
                let x = offset as f32;
                -x / (sigma * sigma) * g[(offset + radius) as usize]
            })
            .collect();
        let d2 = (-radius..=radius)
            .map(|offset| {
                let x = offset as f32;
                (x * x / (sigma * sigma * sigma * sigma) - 1.0 / (sigma * sigma))
                    * g[(offset + radius) as usize]
            })
            .collect();
        Self { g, d1, d2 }
    }
}

pub(super) fn detect(request: Request<'_>) {
    let Request {
        raw,
        response,
        grid,
        gate,
        fraction,
        mask,
    } = request;
    let width = grid.dims[0] as usize;
    let height = grid.dims[1] as usize;
    let row = grid.stride[1];
    let base = grid.stride[2] + row + 1;
    let count = width * height;
    let mut source = vec![0.0f32; count];
    let mut admitted = vec![false; count];
    for y in 0..height {
        let start = base + y * row;
        for x in 0..width {
            source[x + width * y] = raw[start + x];
            admitted[x + width * y] = gate.admits(volume::position(grid, start + x));
        }
    }
    let mut max_response = vec![0.0f32; count];
    let mut vertical_g = vec![0.0f32; count];
    let mut vertical_d1 = vec![0.0f32; count];
    let mut vertical_d2 = vec![0.0f32; count];
    let mut hessian_xx = vec![0.0f32; count];
    let mut hessian_yy = vec![0.0f32; count];
    let mut hessian_xy = vec![0.0f32; count];
    let mut rb = vec![0.0f32; count];
    let mut magnitude = vec![0.0f32; count];
    for &sigma in &SCALES {
        let kernel = Kernel::new(sigma);
        let radius = (kernel.g.len() / 2) as i32;
        for y in 0..height {
            for x in 0..width {
                let mut sum_g = 0.0f32;
                let mut sum_d1 = 0.0f32;
                let mut sum_d2 = 0.0f32;
                for (tap, weight) in kernel.g.iter().enumerate() {
                    let offset = tap as i32 - radius;
                    let source_y = (y as i32 + offset).clamp(0, height as i32 - 1) as usize;
                    let value = source[x + width * source_y];
                    sum_g += value * weight;
                    sum_d1 += value * kernel.d1[tap];
                    sum_d2 += value * kernel.d2[tap];
                }
                let at = x + width * y;
                vertical_g[at] = sum_g;
                vertical_d1[at] = sum_d1;
                vertical_d2[at] = sum_d2;
            }
        }
        for y in 0..height {
            for x in 0..width {
                let mut xx = 0.0f32;
                let mut yy = 0.0f32;
                let mut xy = 0.0f32;
                for (tap, weight) in kernel.g.iter().enumerate() {
                    let offset = tap as i32 - radius;
                    let source_x = (x as i32 + offset).clamp(0, width as i32 - 1) as usize;
                    let at = source_x + width * y;
                    xx += vertical_g[at] * kernel.d2[tap];
                    yy += vertical_d2[at] * weight;
                    xy += vertical_d1[at] * kernel.d1[tap];
                }
                let at = x + width * y;
                hessian_xx[at] = xx * sigma * sigma;
                hessian_yy[at] = yy * sigma * sigma;
                hessian_xy[at] = xy * sigma * sigma;
            }
        }
        let mut max_magnitude = 0.0f32;
        for at in 0..count {
            let xx = hessian_xx[at];
            let yy = hessian_yy[at];
            let xy = hessian_xy[at];
            let trace = xx + yy;
            let difference = xx - yy;
            let root = (difference * difference + 4.0 * xy * xy).sqrt();
            let first = 0.5 * (trace + root);
            let second = 0.5 * (trace - root);
            let value = (first * first + second * second).sqrt();
            magnitude[at] = value;
            max_magnitude = max_magnitude.max(value);
            let (small, large) = match first.abs() <= second.abs() {
                true => (first, second),
                false => (second, first),
            };
            if large >= 0.0 {
                rb[at] = f32::INFINITY;
                continue;
            }
            let strong = -large;
            let weak = small.abs();
            rb[at] = weak / strong.max(1.0e-10);
        }
        if !max_magnitude.is_finite() || max_magnitude <= 0.0 {
            continue;
        }
        let gamma = max_magnitude * 0.5;
        for at in 0..count {
            if !rb[at].is_finite() {
                continue;
            }
            let blob = (-rb[at] * rb[at] / (2.0 * BETA * BETA)).exp();
            let structure = 1.0 - (-(magnitude[at] * magnitude[at]) / (2.0 * gamma * gamma)).exp();
            let value = blob * structure;
            if value > max_response[at] {
                max_response[at] = value;
            }
        }
    }
    response[..count].copy_from_slice(&max_response);
    let mut histogram = vec![0u64; BINS];
    let mut total = 0u64;
    for at in 0..count {
        if !admitted[at] {
            continue;
        }
        let value = max_response[at].max(0.0);
        let bin = ((value * BINS as f32) as usize).min(BINS - 1);
        histogram[bin] += 1;
        total += 1;
    }
    if total == 0 {
        mask.fill(0);
        return;
    }
    let target = (total as f64 * QUANTILE) as u64;
    let mut seen = 0u64;
    let mut reference = 0.0f32;
    for (bin, hits) in histogram.iter().enumerate() {
        seen += hits;
        if seen > target {
            reference = (bin as f32 + 0.5) / BINS as f32;
            break;
        }
    }
    let threshold = fraction * FRACTION_GAIN * reference;
    mask.fill(0);
    for y in 0..height {
        let start = base + y * row;
        for x in 0..width {
            let at = x + width * y;
            if admitted[at] && max_response[at] > threshold {
                mask[start + x] = 1;
            }
        }
    }
    remove_small(mask, grid);
}

fn remove_small(mask: &mut [u8], grid: &Grid) {
    let width = grid.dims[0] as usize;
    let height = grid.dims[1] as usize;
    let row = grid.stride[1];
    let base = grid.stride[2] + row + 1;
    let mut visited = vec![false; width * height];
    let mut members = Vec::new();
    let mut stack = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let at = x + width * y;
            if mask[base + y * row + x] == 0 || visited[at] {
                continue;
            }
            visited[at] = true;
            stack.push([x as i32, y as i32]);
            members.clear();
            while let Some([cx, cy]) = stack.pop() {
                members.push([cx, cy]);
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = cx + dx;
                        let ny = cy + dy;
                        if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                            continue;
                        }
                        let neighbour = nx as usize + width * ny as usize;
                        if visited[neighbour] || mask[base + ny as usize * row + nx as usize] == 0 {
                            continue;
                        }
                        visited[neighbour] = true;
                        stack.push([nx, ny]);
                    }
                }
            }
            if members.len() < MIN_COMPONENT {
                for [cx, cy] in &members {
                    mask[base + *cy as usize * row + *cx as usize] = 0;
                }
            }
        }
    }
}
