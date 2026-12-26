use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowParams {
    pub levels: usize,
    pub window: usize,
    pub iterations: usize,
    pub smoothing: f32,
    pub epsilon: f32,
    pub max_step: f32,
    pub background_radius: usize,
}

impl Default for FlowParams {
    fn default() -> Self {
        Self {
            levels: 3,
            window: 21,
            iterations: 4,
            smoothing: 1.0,
            epsilon: 1.0e-4,
            max_step: 2.0,
            background_radius: 16,
        }
    }
}

impl FlowParams {
    pub fn checked(self) -> Result<Self, String> {
        if self.levels == 0 || self.levels > 8 {
            return Err("the flow pyramid needs 1 to 8 levels".to_string());
        }
        if self.window == 0 || self.window.is_multiple_of(2) || self.window > 129 {
            return Err("the flow window must be an odd number between 1 and 129".to_string());
        }
        if self.iterations == 0 || self.iterations > 32 {
            return Err("the flow iterations must lie between 1 and 32".to_string());
        }
        if !(self.smoothing.is_finite() && (0.0..=16.0).contains(&self.smoothing)) {
            return Err("the flow smoothing sigma must lie between 0 and 16 pixels".to_string());
        }
        if !(self.max_step.is_finite() && self.max_step > 0.0) {
            return Err("the flow step cap must be a positive finite value".to_string());
        }
        if self.background_radius > 256 {
            return Err("the flow background radius must lie between 0 and 256 pixels".to_string());
        }
        Ok(self)
    }
}

pub fn prepare_frame(
    values: &[f32],
    width: usize,
    height: usize,
    background_radius: usize,
) -> Vec<f32> {
    assert!(width > 0 && height > 0, "a flow frame spans a positive box");
    assert_eq!(
        values.len(),
        width * height,
        "a flow frame holds every pixel of its box"
    );
    let mut data = values.to_vec();
    if background_radius > 0 {
        let background = box_average(&data, width, height, background_radius as isize);
        for (value, blurred) in data.iter_mut().zip(background) {
            *value -= blurred;
        }
    }
    normalize(&data)
}

fn box_average(values: &[f32], width: usize, height: usize, radius: isize) -> Vec<f32> {
    let horizontal = horizontal_box(values, width, height, radius);
    let mut output = vec![0.0f32; width * height];
    let inv = 1.0 / ((2 * radius + 1) as f32);
    let mut column = vec![0.0f32; width];
    for tap in -radius..=radius {
        let row = tap.clamp(0, height as isize - 1) as usize;
        let source = &horizontal[row * width..(row + 1) * width];
        for (sum, value) in column.iter_mut().zip(source) {
            *sum += *value;
        }
    }
    for y in 0..height {
        let output_row = &mut output[y * width..(y + 1) * width];
        for (slot, sum) in output_row.iter_mut().zip(&column) {
            *slot = sum * inv * inv;
        }
        if y + 1 < height {
            let remove = (y as isize - radius).clamp(0, height as isize - 1) as usize;
            let add = (y as isize + 1 + radius).clamp(0, height as isize - 1) as usize;
            let removed = &horizontal[remove * width..(remove + 1) * width];
            let added = &horizontal[add * width..(add + 1) * width];
            for (sum, (removed, added)) in column.iter_mut().zip(removed.iter().zip(added)) {
                *sum += *added - *removed;
            }
        }
    }
    output
}

pub struct Flow {
    width: usize,
    height: usize,
    x: Vec<f32>,
    y: Vec<f32>,
}

impl Flow {
    pub fn from_vectors(width: usize, height: usize, x: Vec<f32>, y: Vec<f32>) -> Self {
        assert!(
            width > 0 && height > 0 && x.len() == width * height && y.len() == width * height,
            "a flow holds one vector per pixel of its box"
        );
        Self {
            width,
            height,
            x,
            y,
        }
    }

    pub fn estimate(
        a: &[f32],
        b: &[f32],
        width: usize,
        height: usize,
        params: &FlowParams,
    ) -> Self {
        let first = prepare_frame(a, width, height, params.background_radius);
        let second = prepare_frame(b, width, height, params.background_radius);
        Self::estimate_prepared(&first, &second, width, height, params)
    }

    pub fn estimate_prepared(
        first: &[f32],
        second: &[f32],
        width: usize,
        height: usize,
        params: &FlowParams,
    ) -> Self {
        assert!(width > 0 && height > 0, "a flow frame spans a positive box");
        let count = width * height;
        assert!(
            first.len() == count && second.len() == count,
            "a flow frame holds every pixel of its box"
        );
        let mut left = vec![Level {
            width,
            height,
            data: first.to_vec(),
        }];
        let mut right = vec![Level {
            width,
            height,
            data: second.to_vec(),
        }];
        while left.len() < params.levels {
            let current = &left[left.len() - 1];
            let (width, height) = (current.width, current.height);
            if width < 16 || height < 16 {
                break;
            }
            let blurred_left = blur(&current.data, width, height, 1.0);
            let blurred_right = blur(&right[right.len() - 1].data, width, height, 1.0);
            left.push(downsample(&blurred_left, width, height));
            right.push(downsample(&blurred_right, width, height));
        }
        let mut flow: Option<(Vec<f32>, Vec<f32>)> = None;
        let mut coarser = (0usize, 0usize);
        for level in (0..left.len()).rev() {
            let a = &left[level];
            let b = &right[level];
            let (width, height) = (a.width, a.height);
            let (mut flow_x, mut flow_y) = match &flow {
                None => (vec![0.0f32; width * height], vec![0.0f32; width * height]),
                Some((x, y)) => upsample(x, y, coarser.0, coarser.1, width, height),
            };
            for _ in 0..params.iterations {
                let warped = warp(&b.data, width, height, &flow_x, &flow_y);
                let products = products(&warped, &a.data, width, height);
                let boxed = box_filter(products, width, height, params.window);
                solve(&boxed, &mut flow_x, &mut flow_y, params);
            }
            if params.smoothing > 0.0 {
                flow_x = blur(&flow_x, width, height, params.smoothing);
                flow_y = blur(&flow_y, width, height, params.smoothing);
            }
            flow = Some((flow_x, flow_y));
            coarser = (width, height);
        }
        let (x, y) = flow.expect("the pyramid holds at least one level");
        Self {
            width,
            height,
            x,
            y,
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn x(&self) -> &[f32] {
        &self.x
    }

    pub fn y(&self) -> &[f32] {
        &self.y
    }
}

struct Level {
    width: usize,
    height: usize,
    data: Vec<f32>,
}

fn normalize(values: &[f32]) -> Vec<f32> {
    let mut low = f32::INFINITY;
    let mut high = f32::NEG_INFINITY;
    for value in values {
        if value.is_finite() {
            low = low.min(*value);
            high = high.max(*value);
        }
    }
    let span = high - low;
    if !(span.is_finite() && span > 0.0) {
        return vec![0.0; values.len()];
    }
    values
        .iter()
        .map(|value| match value.is_finite() {
            true => (*value - low) / span,
            false => 0.0,
        })
        .collect()
}

fn gaussian(sigma: f32) -> Vec<f32> {
    let radius = (3.0 * sigma).ceil().max(1.0) as usize;
    let mut kernel = Vec::with_capacity(2 * radius + 1);
    let mut sum = 0.0f32;
    for offset in -(radius as isize)..=(radius as isize) {
        let value = (-(offset * offset) as f32 / (2.0 * sigma * sigma)).exp();
        kernel.push(value);
        sum += value;
    }
    for value in &mut kernel {
        *value /= sum;
    }
    kernel
}

fn blur(values: &[f32], width: usize, height: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 0.0 || width == 0 || height == 0 {
        return values.to_vec();
    }
    let kernel = gaussian(sigma);
    let radius = (kernel.len() / 2) as isize;
    let mut horizontal = vec![0.0f32; width * height];
    horizontal
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(y, row)| {
            let source = &values[y * width..(y + 1) * width];
            for (x, slot) in row.iter_mut().enumerate() {
                let mut sum = 0.0f32;
                for (tap, weight) in kernel.iter().enumerate() {
                    let sx =
                        (x as isize + tap as isize - radius).clamp(0, width as isize - 1) as usize;
                    sum += weight * source[sx];
                }
                *slot = sum;
            }
        });
    let mut output = vec![0.0f32; width * height];
    output
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(y, row)| {
            for (tap, weight) in kernel.iter().enumerate() {
                let sy =
                    (y as isize + tap as isize - radius).clamp(0, height as isize - 1) as usize;
                let source = &horizontal[sy * width..(sy + 1) * width];
                for (target, value) in row.iter_mut().zip(source) {
                    *target += weight * value;
                }
            }
        });
    output
}

fn downsample(values: &[f32], width: usize, height: usize) -> Level {
    let next_width = width / 2;
    let next_height = height / 2;
    assert!(
        next_width > 0 && next_height > 0,
        "a pyramid level downsamples to a positive box"
    );
    let mut data = vec![0.0f32; next_width * next_height];
    data.par_chunks_mut(next_width)
        .enumerate()
        .for_each(|(y, row)| {
            let top = 2 * y * width;
            let bottom = top + width;
            for (x, slot) in row.iter_mut().enumerate() {
                let left = 2 * x;
                *slot = 0.25
                    * (values[top + left]
                        + values[top + left + 1]
                        + values[bottom + left]
                        + values[bottom + left + 1]);
            }
        });
    Level {
        width: next_width,
        height: next_height,
        data,
    }
}

fn upsample(
    source_x: &[f32],
    source_y: &[f32],
    source_width: usize,
    source_height: usize,
    width: usize,
    height: usize,
) -> (Vec<f32>, Vec<f32>) {
    assert!(
        width >= source_width && height >= source_height,
        "an upsampled flow covers its coarser level"
    );
    let mut output_x = vec![0.0f32; width * height];
    let mut output_y = vec![0.0f32; width * height];
    let scale_x = width as f32 / source_width as f32;
    let scale_y = height as f32 / source_height as f32;
    output_x
        .par_chunks_mut(width)
        .zip(output_y.par_chunks_mut(width))
        .enumerate()
        .for_each(|(y, (row_x, row_y))| {
            for x in 0..width {
                let sx = ((x as f32 + 0.5) / scale_x - 0.5).clamp(0.0, source_width as f32 - 1.0);
                let sy = ((y as f32 + 0.5) / scale_y - 0.5).clamp(0.0, source_height as f32 - 1.0);
                let x0 = sx.floor() as usize;
                let y0 = sy.floor() as usize;
                let x1 = (x0 + 1).min(source_width - 1);
                let y1 = (y0 + 1).min(source_height - 1);
                let ax = sx - x0 as f32;
                let ay = sy - y0 as f32;
                let sample = |values: &[f32]| -> f32 {
                    let top = values[y0 * source_width + x0] * (1.0 - ax)
                        + values[y0 * source_width + x1] * ax;
                    let bottom = values[y1 * source_width + x0] * (1.0 - ax)
                        + values[y1 * source_width + x1] * ax;
                    top * (1.0 - ay) + bottom * ay
                };
                row_x[x] = sample(source_x) * scale_x;
                row_y[x] = sample(source_y) * scale_y;
            }
        });
    (output_x, output_y)
}

fn warp(values: &[f32], width: usize, height: usize, flow_x: &[f32], flow_y: &[f32]) -> Vec<f32> {
    let mut output = vec![0.0f32; width * height];
    output
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, slot) in row.iter_mut().enumerate() {
                let index = y * width + x;
                let sx = (x as f32 + flow_x[index]).clamp(0.0, width as f32 - 1.0);
                let sy = (y as f32 + flow_y[index]).clamp(0.0, height as f32 - 1.0);
                let x0 = sx.floor() as usize;
                let y0 = sy.floor() as usize;
                let x1 = (x0 + 1).min(width - 1);
                let y1 = (y0 + 1).min(height - 1);
                let ax = sx - x0 as f32;
                let ay = sy - y0 as f32;
                let top = values[y0 * width + x0] * (1.0 - ax) + values[y0 * width + x1] * ax;
                let bottom = values[y1 * width + x0] * (1.0 - ax) + values[y1 * width + x1] * ax;
                *slot = top * (1.0 - ay) + bottom * ay;
            }
        });
    output
}

fn products(warped: &[f32], reference: &[f32], width: usize, height: usize) -> [Vec<f32>; 5] {
    let mut xx = vec![0.0f32; width * height];
    let mut xy = vec![0.0f32; width * height];
    let mut yy = vec![0.0f32; width * height];
    let mut xt = vec![0.0f32; width * height];
    let mut yt = vec![0.0f32; width * height];
    xx.par_chunks_mut(width)
        .zip(xy.par_chunks_mut(width))
        .zip(yy.par_chunks_mut(width))
        .zip(xt.par_chunks_mut(width))
        .zip(yt.par_chunks_mut(width))
        .enumerate()
        .for_each(|(y, ((((xx, xy), yy), xt), yt))| {
            let above = y.saturating_sub(1);
            let below = (y + 1).min(height - 1);
            for x in 0..width {
                let left = x.saturating_sub(1);
                let right = (x + 1).min(width - 1);
                let top = above * width;
                let middle = y * width;
                let bottom = below * width;
                let ix =
                    (warped[top + right] + 2.0 * warped[middle + right] + warped[bottom + right]
                        - warped[top + left]
                        - 2.0 * warped[middle + left]
                        - warped[bottom + left])
                        * 0.125;
                let iy =
                    (warped[bottom + left] + 2.0 * warped[bottom + x] + warped[bottom + right]
                        - warped[top + left]
                        - 2.0 * warped[top + x]
                        - warped[top + right])
                        * 0.125;
                let it = warped[middle + x] - reference[middle + x];
                xx[x] = ix * ix;
                xy[x] = ix * iy;
                yy[x] = iy * iy;
                xt[x] = ix * it;
                yt[x] = iy * it;
            }
        });
    [xx, xy, yy, xt, yt]
}

fn box_filter(
    products: [Vec<f32>; 5],
    width: usize,
    height: usize,
    window: usize,
) -> [Vec<f32>; 5] {
    let radius = (window / 2) as isize;
    let horizontal: [Vec<f32>; 5] =
        products.map(|values| horizontal_box(&values, width, height, radius));
    let mut output: [Vec<f32>; 5] = std::array::from_fn(|_| vec![0.0f32; width * height]);
    let rows = (2 * radius + 1) as f32;
    let inverse = 1.0 / (rows * rows);
    let mut columns: [Vec<f32>; 5] = std::array::from_fn(|_| vec![0.0f32; width]);
    for tap in -radius..=radius {
        let source_row = tap.clamp(0, height as isize - 1) as usize;
        for field in 0..5 {
            let row = &horizontal[field][source_row * width..(source_row + 1) * width];
            for (sum, value) in columns[field].iter_mut().zip(row) {
                *sum += *value;
            }
        }
    }
    for y in 0..height {
        for field in 0..5 {
            let out_row = &mut output[field][y * width..(y + 1) * width];
            let column = &columns[field];
            for (slot, sum) in out_row.iter_mut().zip(column) {
                *slot = sum * inverse;
            }
        }
        if y + 1 < height {
            let remove_row = (y as isize - radius).clamp(0, height as isize - 1) as usize;
            let add_row = (y as isize + 1 + radius).clamp(0, height as isize - 1) as usize;
            for field in 0..5 {
                let removed = &horizontal[field][remove_row * width..(remove_row + 1) * width];
                let added = &horizontal[field][add_row * width..(add_row + 1) * width];
                let column = &mut columns[field];
                for (sum, (removed, added)) in column.iter_mut().zip(removed.iter().zip(added)) {
                    *sum += *added - *removed;
                }
            }
        }
    }
    output
}

fn horizontal_box(values: &[f32], width: usize, height: usize, radius: isize) -> Vec<f32> {
    let mut output = vec![0.0f32; width * height];
    output
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(y, row)| {
            let source = &values[y * width..(y + 1) * width];
            let mut sum = 0.0f32;
            for tap in -radius..=radius {
                let sx = tap.clamp(0, width as isize - 1) as usize;
                sum += source[sx];
            }
            row[0] = sum;
            for (x, slot) in row.iter_mut().enumerate().skip(1) {
                let remove = ((x as isize) - 1 - radius).clamp(0, width as isize - 1) as usize;
                let add = ((x as isize) + radius).clamp(0, width as isize - 1) as usize;
                sum += source[add] - source[remove];
                *slot = sum;
            }
        });
    output
}

fn solve(boxed: &[Vec<f32>; 5], flow_x: &mut [f32], flow_y: &mut [f32], params: &FlowParams) {
    let width = flow_x.len();
    let floor = params.epsilon * params.epsilon;
    flow_x
        .par_chunks_mut(width)
        .zip(flow_y.par_chunks_mut(width))
        .enumerate()
        .for_each(|(y, (row_x, row_y))| {
            let start = y * width;
            for x in 0..width {
                let index = start + x;
                let ixx = boxed[0][index];
                let ixy = boxed[1][index];
                let iyy = boxed[2][index];
                let ixt = boxed[3][index];
                let iyt = boxed[4][index];
                let det = (ixx * iyy - ixy * ixy).max(floor);
                let du = (-iyy * ixt + ixy * iyt) / det;
                let dv = (ixy * ixt - ixx * iyt) / det;
                let magnitude = (du * du + dv * dv).sqrt();
                let scale = match magnitude > params.max_step {
                    true => params.max_step / magnitude,
                    false => 1.0,
                };
                row_x[x] += du * scale;
                row_y[x] += dv * scale;
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_recovers_a_translation() {
        let width = 64;
        let height = 64;
        let pattern = |x: usize, y: usize| -> f32 {
            let x = x as f32;
            let y = y as f32;
            0.5 + 0.25 * (0.31 * x + 0.17 * y).sin() + 0.2 * (0.13 * x - 0.27 * y).cos()
        };
        let mut a = vec![0.0f32; width * height];
        let mut b = vec![0.0f32; width * height];
        for y in 0..height {
            for x in 0..width {
                a[y * width + x] = pattern(x, y);
                b[y * width + x] = pattern(x.saturating_sub(1), y);
            }
        }
        let params = FlowParams {
            window: 11,
            smoothing: 0.5,
            background_radius: 0,
            ..FlowParams::default()
        };
        let flow = Flow::estimate_prepared(&a, &b, width, height, &params);
        let mut sum_x = 0.0f32;
        let mut sum_y = 0.0f32;
        let mut count = 0.0f32;
        for y in 12..height - 12 {
            for x in 12..width - 12 {
                let index = y * width + x;
                sum_x += flow.x()[index];
                sum_y += flow.y()[index];
                count += 1.0;
            }
        }
        let mean_x = sum_x / count;
        let mean_y = sum_y / count;
        assert!(
            (mean_x - 1.0).abs() < 0.15 && mean_y.abs() < 0.1,
            "translation recovered as ({mean_x}, {mean_y})"
        );
    }
}
