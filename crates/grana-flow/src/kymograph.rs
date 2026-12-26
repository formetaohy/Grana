use crate::Flow;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KymographParams {
    pub pixel_size_um: f32,
    pub frame_interval_s: f32,
    pub patch_um: f32,
    pub distance_px: usize,
    pub minimum_area_um2: f32,
}

impl KymographParams {
    pub fn patch_pixels(&self) -> usize {
        (self.patch_um / self.pixel_size_um).ceil().max(1.0) as usize
    }

    pub fn bins(&self) -> usize {
        self.distance_px / self.patch_pixels()
    }

    pub fn checked(&self) -> Result<Self, String> {
        for (name, value) in [
            ("pixel size", self.pixel_size_um),
            ("frame interval", self.frame_interval_s),
            ("patch size", self.patch_um),
            ("minimum area", self.minimum_area_um2),
        ] {
            if !(value.is_finite() && value > 0.0) {
                return Err(format!("the {name} must be a positive finite number"));
            }
        }
        if self.distance_px == 0 {
            return Err("the maximum distance from the wound edge must be positive".to_string());
        }
        if self.bins() == 0 {
            return Err(
                "the maximum distance from the wound edge is narrower than one spatial bin"
                    .to_string(),
            );
        }
        Ok(*self)
    }
}

pub fn clean_roi(roi: &[bool], width: usize, height: usize, minimum_area_px: f64) -> Vec<bool> {
    assert_eq!(roi.len(), width * height, "a ROI mask covers its frame");
    assert!(minimum_area_px.is_finite(), "a minimum area is finite");
    let foreground = keep_large(roi, width, height, minimum_area_px);
    let background_mask: Vec<bool> = roi.iter().map(|value| !*value).collect();
    let background = keep_large(&background_mask, width, height, minimum_area_px);
    foreground
        .iter()
        .zip(background)
        .map(|(inner, outer)| *inner && !outer)
        .collect()
}

fn keep_large(mask: &[bool], width: usize, height: usize, minimum_area_px: f64) -> Vec<bool> {
    let count = width * height;
    let mut labels = vec![0u32; count];
    let mut sizes = Vec::new();
    let mut stack = Vec::new();
    for start in 0..count {
        if !mask[start] || labels[start] != 0 {
            continue;
        }
        let id = sizes.len() as u32 + 1;
        labels[start] = id;
        stack.push(start);
        let mut size = 0usize;
        while let Some(at) = stack.pop() {
            size += 1;
            let x = at % width;
            let y = at / width;
            let mut visit = |next: usize| {
                if mask[next] && labels[next] == 0 {
                    labels[next] = id;
                    stack.push(next);
                }
            };
            if x > 0 {
                visit(at - 1);
            }
            if x + 1 < width {
                visit(at + 1);
            }
            if y > 0 {
                visit(at - width);
            }
            if y + 1 < height {
                visit(at + width);
            }
        }
        sizes.push(size);
    }
    mask.iter()
        .enumerate()
        .map(|(index, inside)| {
            *inside && sizes[labels[index] as usize - 1] as f64 > minimum_area_px
        })
        .collect()
}

fn squared_distance(roi: &[bool], width: usize, height: usize) -> Vec<f64> {
    let mut field = vec![0.0f64; width * height];
    for (value, inside) in field.iter_mut().zip(roi) {
        if *inside {
            *value = f64::INFINITY;
        }
    }
    let mut line = vec![0.0f64; width.max(height)];
    let mut locations = vec![0usize; width.max(height)];
    let mut boundaries = vec![0.0f64; width.max(height) + 1];
    for y in 0..height {
        let row = &mut field[y * width..(y + 1) * width];
        line[..width].copy_from_slice(row);
        transform_line(&mut line[..width], &mut locations, &mut boundaries);
        row.copy_from_slice(&line[..width]);
    }
    for x in 0..width {
        for y in 0..height {
            line[y] = field[y * width + x];
        }
        transform_line(&mut line[..height], &mut locations, &mut boundaries);
        for y in 0..height {
            field[y * width + x] = line[y];
        }
    }
    field
}

fn transform_line(line: &mut [f64], locations: &mut [usize], boundaries: &mut [f64]) {
    let length = line.len();
    let mut size = 0usize;
    for position in 0..length {
        if !line[position].is_finite() {
            continue;
        }
        if size == 0 {
            locations[0] = position;
            boundaries[0] = f64::NEG_INFINITY;
            boundaries[1] = f64::INFINITY;
            size = 1;
            continue;
        }
        let mut boundary = crossing(line, locations[size - 1], position);
        while size >= 2 && boundary <= boundaries[size - 1] {
            size -= 1;
            boundary = crossing(line, locations[size - 1], position);
        }
        locations[size] = position;
        boundaries[size] = boundary;
        boundaries[size + 1] = f64::INFINITY;
        size += 1;
    }
    if size == 0 {
        line.fill(f64::INFINITY);
        return;
    }
    let mut slot = 0usize;
    for position in 0..length {
        while boundaries[slot + 1] < position as f64 {
            slot += 1;
        }
        let distance = position as f64 - locations[slot] as f64;
        line[position] = distance * distance + line[locations[slot]];
    }
}

fn crossing(line: &[f64], anchor: usize, position: usize) -> f64 {
    ((line[position] + (position * position) as f64) - (line[anchor] + (anchor * anchor) as f64))
        / (2.0 * (position as f64 - anchor as f64))
}

pub struct Kymograph {
    width: usize,
    height: usize,
    bins: usize,
    columns: usize,
    patch_pixels: usize,
    pixel_size_um: f32,
    frame_interval_s: f32,
    values: Vec<f32>,
    masks: Vec<Vec<u32>>,
}

impl Kymograph {
    pub fn new(
        roi: &[bool],
        width: usize,
        height: usize,
        params: KymographParams,
        columns: usize,
    ) -> Self {
        assert_eq!(roi.len(), width * height, "a ROI mask covers its frame");
        assert!(columns > 0, "a kymograph holds at least one column");
        let patch_pixels = params.patch_pixels();
        let bins = params.bins();
        assert!(bins > 0, "a kymograph holds at least one distance bin");
        let threshold =
            f64::from(params.minimum_area_um2) / f64::from(params.pixel_size_um).powi(2);
        let clean = clean_roi(roi, width, height, threshold);
        let squared = squared_distance(&clean, width, height);
        let mut masks = vec![Vec::new(); bins];
        for (index, inside) in clean.iter().enumerate() {
            if !*inside {
                continue;
            }
            let distance = squared[index].sqrt();
            let bin = (distance / patch_pixels as f64).ceil() as usize;
            if bin >= 1 && bin <= bins {
                let upper = (patch_pixels * bin) as f64;
                let lower = (patch_pixels * (bin - 1)) as f64;
                if distance > lower && distance < upper {
                    masks[bin - 1].push(index as u32);
                }
            }
        }
        Self {
            width,
            height,
            bins,
            columns,
            patch_pixels,
            pixel_size_um: params.pixel_size_um,
            frame_interval_s: params.frame_interval_s,
            values: vec![f32::NAN; bins * columns],
            masks,
        }
    }

    pub fn bins(&self) -> usize {
        self.bins
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn patch_pixels(&self) -> usize {
        self.patch_pixels
    }

    pub fn values(&self) -> &[f32] {
        &self.values
    }

    pub fn accumulate(&mut self, column: usize, flow: &Flow) {
        assert!(
            column < self.columns,
            "a kymograph column lies in its time span"
        );
        assert_eq!(
            (flow.width(), flow.height()),
            (self.width(), self.height()),
            "a flow field covers the ROI frame"
        );
        let scale = f64::from(self.pixel_size_um) / (f64::from(self.frame_interval_s) / 3600.0);
        for (bin, indices) in self.masks.iter().enumerate() {
            let mut sum = 0.0f64;
            let mut count = 0usize;
            for &index in indices {
                let index = index as usize;
                let vx = f64::from(flow.x()[index]);
                let vy = f64::from(flow.y()[index]);
                let speed = (vx * vx + vy * vy).sqrt() * scale;
                if speed.is_finite() {
                    sum += speed;
                    count += 1;
                }
            }
            self.values[bin * self.columns + column] = match count {
                0 => f32::NAN,
                _ => (sum / count as f64) as f32,
            };
        }
    }

    pub fn smooth_time(&mut self, window: usize) {
        if window <= 1 {
            return;
        }
        assert!(
            !window.is_multiple_of(2),
            "a temporal smoothing window is odd"
        );
        let radius = (window / 2) as isize;
        let mut smoothed = vec![f32::NAN; self.values.len()];
        for bin in 0..self.bins {
            for column in 0..self.columns {
                let mut sum = 0.0f64;
                let mut count = 0usize;
                for offset in -radius..=radius {
                    let column =
                        (column as isize + offset).clamp(0, self.columns as isize - 1) as usize;
                    let value = self.values[bin * self.columns + column];
                    if value.is_finite() {
                        sum += f64::from(value);
                        count += 1;
                    }
                }
                smoothed[bin * self.columns + column] = match count {
                    0 => f32::NAN,
                    _ => (sum / count as f64) as f32,
                };
            }
        }
        self.values = smoothed;
    }

    pub fn mean_speed(&self) -> f32 {
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for value in &self.values {
            if value.is_finite() {
                sum += f64::from(*value);
                count += 1;
            }
        }
        match count {
            0 => f32::NAN,
            _ => (sum / count as f64) as f32,
        }
    }

    fn width(&self) -> usize {
        self.width
    }

    fn height(&self) -> usize {
        self.height
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Flow;

    #[test]
    fn kymograph_averages_each_distance_bin() {
        let (width, height) = (40, 20);
        let mut roi = vec![false; width * height];
        for y in 0..height {
            for x in 10..30 {
                roi[y * width + x] = true;
            }
        }
        let cleaned = clean_roi(&roi, width, height, 4.0);
        assert_eq!(cleaned, roi);
        let params = KymographParams {
            pixel_size_um: 2.0,
            frame_interval_s: 3600.0,
            patch_um: 4.0,
            distance_px: 8,
            minimum_area_um2: 1.0,
        };
        let mut kymograph = Kymograph::new(&roi, width, height, params, 2);
        assert_eq!(kymograph.bins(), 4);
        assert_eq!(kymograph.patch_pixels(), 2);
        let flow = Flow::from_vectors(
            width,
            height,
            vec![1.0; width * height],
            vec![0.0; width * height],
        );
        kymograph.accumulate(0, &flow);
        kymograph.accumulate(1, &flow);
        for value in kymograph.values() {
            assert!((*value - 2.0).abs() < 1.0e-4, "bin speed {value}");
        }
        assert!((kymograph.mean_speed() - 2.0).abs() < 1.0e-4);
    }

    #[test]
    fn clean_roi_drops_small_components() {
        let (width, height) = (12, 10);
        let mut roi = vec![false; width * height];
        for y in 1..9 {
            for x in 1..11 {
                roi[y * width + x] = true;
            }
        }
        roi[5 * width + 5] = false;
        roi[0] = true;
        let cleaned = clean_roi(&roi, width, height, 4.0);
        assert!(!cleaned[0]);
        assert!(!cleaned[5 * width + 5]);
        assert_eq!(cleaned.iter().filter(|value| **value).count(), 79);
    }
}
