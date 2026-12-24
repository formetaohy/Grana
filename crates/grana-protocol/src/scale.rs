use grana_core::VoxelData;

const SAMPLE_SIDE: f32 = 1024.0;
const SMOOTH_DIVISOR: f32 = 256.0;
const THRESHOLD_HEADROOM: f32 = 0.4;
const MINIMUM_AREA: usize = 4;
const HISTOGRAM_BINS: usize = 512;

pub fn estimate_diameter(
    plane: &VoxelData,
    width: u32,
    height: u32,
    spacing: (f32, f32),
) -> Option<f32> {
    let width = width as usize;
    let height = height as usize;
    if width == 0 || height == 0 || plane.voxel_count() != width * height {
        return None;
    }
    let side = width.max(height) as f32;
    let stride = (side / SAMPLE_SIDE).ceil().max(1.0) as usize;
    let sigma = (side / SMOOTH_DIVISOR / stride as f32).max(0.5);
    let sampled_width = width.div_ceil(stride);
    let sampled_height = height.div_ceil(stride);
    let mut sampled = vec![0.0f32; sampled_width * sampled_height];
    for sy in 0..sampled_height {
        let y0 = sy * stride;
        let y1 = (y0 + stride).min(height);
        for sx in 0..sampled_width {
            let x0 = sx * stride;
            let x1 = (x0 + stride).min(width);
            let mut sum = 0.0f64;
            let mut count = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let value = plane.wide_value(x + width * y);
                    if value.is_finite() {
                        sum += value;
                        count += 1;
                    }
                }
            }
            if count > 0 {
                sampled[sx + sampled_width * sy] = (sum / f64::from(count)) as f32;
            }
        }
    }
    let smoothed = blur(&sampled, sampled_width, sampled_height, sigma);
    let mut low = f32::INFINITY;
    let mut high = f32::NEG_INFINITY;
    for value in &smoothed {
        if value.is_finite() {
            low = low.min(*value);
            high = high.max(*value);
        }
    }
    if !(low.is_finite() && high.is_finite() && high > low) {
        return None;
    }
    let span = high - low;
    let mut histogram = [0u64; HISTOGRAM_BINS];
    let mut total = 0u64;
    for value in &smoothed {
        if value.is_finite() {
            let bin = (((*value - low) / span) * HISTOGRAM_BINS as f32)
                .floor()
                .clamp(0.0, (HISTOGRAM_BINS - 1) as f32) as usize;
            histogram[bin] += 1;
            total += 1;
        }
    }
    let mode = histogram
        .iter()
        .enumerate()
        .max_by_key(|(_, count)| **count)
        .map(|(bin, _)| bin)?;
    let background = low + (mode as f32 + 0.5) / HISTOGRAM_BINS as f32 * span;
    let target = (total as f64 * 0.995) as u64;
    let mut seen = 0u64;
    let mut ceiling_bin = mode;
    for (bin, count) in histogram.iter().enumerate() {
        seen += count;
        if seen >= target {
            ceiling_bin = bin;
            break;
        }
    }
    let ceiling = low + (ceiling_bin as f32 + 0.5) / HISTOGRAM_BINS as f32 * span;
    if ceiling <= background {
        return None;
    }
    let mut capped = histogram;
    for bin in ceiling_bin + 1..HISTOGRAM_BINS {
        capped[ceiling_bin] += capped[bin];
        capped[bin] = 0;
    }
    let threshold = otsu_threshold(&capped)
        .map(|bin| low + (bin as f32 + 0.5) / HISTOGRAM_BINS as f32 * span)
        .filter(|value| *value > background && *value < ceiling)
        .unwrap_or(background + THRESHOLD_HEADROOM * (ceiling - background));
    let mut mask = vec![false; sampled_width * sampled_height];
    for (slot, value) in mask.iter_mut().zip(&smoothed) {
        *slot = *value > threshold;
    }
    let mut visited = vec![false; mask.len()];
    let mut areas = Vec::new();
    let mut stack = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] || visited[start] {
            continue;
        }
        visited[start] = true;
        stack.clear();
        stack.push(start);
        let mut area = 0usize;
        while let Some(slot) = stack.pop() {
            area += 1;
            let x = slot % sampled_width;
            let y = slot / sampled_width;
            for dy in -1i64..=1 {
                let ny = y as i64 + dy;
                if ny < 0 || ny >= sampled_height as i64 {
                    continue;
                }
                for dx in -1i64..=1 {
                    let nx = x as i64 + dx;
                    if nx < 0 || nx >= sampled_width as i64 {
                        continue;
                    }
                    let next = nx as usize + sampled_width * ny as usize;
                    if mask[next] && !visited[next] {
                        visited[next] = true;
                        stack.push(next);
                    }
                }
            }
        }
        if area >= MINIMUM_AREA && area * 4 < mask.len() {
            areas.push(area);
        }
    }
    if areas.is_empty() {
        return None;
    }
    let middle = areas.len() / 2;
    let median = *areas.select_nth_unstable(middle).1;
    let pixel_diameter = 2.0 * (median as f64 / std::f64::consts::PI).sqrt() * stride as f64;
    let world = pixel_diameter * 0.5 * f64::from(spacing.0 + spacing.1);
    let world = world as f32;
    (world.is_finite() && world > 0.0).then_some(world)
}

fn otsu_threshold(histogram: &[u64; HISTOGRAM_BINS]) -> Option<usize> {
    let total = histogram.iter().sum::<u64>() as f64;
    if total <= 0.0 {
        return None;
    }
    let weighted = histogram
        .iter()
        .enumerate()
        .map(|(bin, count)| (bin as f64 + 0.5) * *count as f64)
        .sum::<f64>();
    let mut weight = 0.0f64;
    let mut sum = 0.0f64;
    let mut best = -1.0f64;
    let mut split = None;
    for (bin, count) in histogram.iter().enumerate() {
        weight += *count as f64;
        sum += (bin as f64 + 0.5) * *count as f64;
        let remaining = total - weight;
        if weight <= 0.0 || remaining <= 0.0 {
            continue;
        }
        let difference = sum / weight - (weighted - sum) / remaining;
        let between = weight * remaining * difference * difference;
        if between > best {
            best = between;
            split = Some(bin);
        }
    }
    split
}

fn blur(values: &[f32], width: usize, height: usize, sigma: f32) -> Vec<f32> {
    let radius = (3.0 * sigma).ceil() as i64;
    let weights = (-radius..=radius)
        .map(|offset| {
            let distance = offset as f32 / sigma;
            (-0.5 * distance * distance).exp()
        })
        .collect::<Vec<_>>();
    let total = weights.iter().sum::<f32>();
    let weights = weights
        .iter()
        .map(|weight| weight / total)
        .collect::<Vec<_>>();
    let mut horizontal = vec![0.0f32; values.len()];
    for y in 0..height {
        for x in 0..width {
            let mut sum = 0.0f32;
            for (index, weight) in weights.iter().enumerate() {
                let offset = index as i64 - radius;
                let sample = (x as i64 + offset).clamp(0, width as i64 - 1) as usize;
                sum += weight * values[sample + width * y];
            }
            horizontal[x + width * y] = sum;
        }
    }
    let mut output = vec![0.0f32; values.len()];
    for y in 0..height {
        for x in 0..width {
            let mut sum = 0.0f32;
            for (index, weight) in weights.iter().enumerate() {
                let offset = index as i64 - radius;
                let sample = (y as i64 + offset).clamp(0, height as i64 - 1) as usize;
                sum += weight * horizontal[x + width * sample];
            }
            output[x + width * y] = sum;
        }
    }
    output
}
