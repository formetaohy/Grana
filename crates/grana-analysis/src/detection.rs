use grana_base::sync::Cancel;
mod spill;

use std::borrow::Cow;
use std::collections::VecDeque;
use std::mem::size_of;
use std::ops::Range;
use std::sync::mpsc;

use grana_base::fault::Fault;
use grana_core::{Histogram, Intensity, NoData, VoxelData};
use grana_object::Polarity;

use self::spill::Storage;
use crate::budget::Budget;
use crate::local::{BlockLevels, Field};

const BAND: u32 = 32;
const HISTOGRAM_SAMPLES: usize = 1 << 20;
const HAZE_RATIO: f32 = 1.9;

fn flatten_haze(
    image: &mut DetectionImage,
    intensity: Intensity,
    workers: usize,
) -> Option<AutoThreshold> {
    let dims = image.dims;
    let plane = image.plane;
    let total = dims[0] * dims[1] * dims[2];
    let narrow = dims[0].min(dims[1]);
    let sigma = (narrow as f32 / 32.0).max(1.0);
    let radius = (3.0 * sigma).ceil() as usize;
    if radius * 2 + 1 >= narrow {
        return None;
    }
    let kernel = grana_core::gaussian(sigma, radius);
    let mut background = image.storage.floats(0, total).to_vec();
    blur(
        &mut background,
        &[kernel.clone(), kernel, vec![1.0]],
        dims,
        plane,
        workers,
    );
    image.storage.subtract(&background, total);
    let mut histogram = Histogram::new(intensity);
    let stride = (total / HISTOGRAM_SAMPLES).max(1);
    for value in image.storage.floats(0, total).iter().step_by(stride) {
        histogram.insert(*value);
    }
    let corrected = histogram.otsu().and_then(|otsu| {
        let base = histogram.background();
        (otsu > base).then_some(AutoThreshold::plain(base, otsu))
    });
    if corrected.is_none() {
        image.storage.restore(&background, total);
    }
    corrected
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldMode {
    Local,
    Auto,
    Raw,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct AutoThreshold {
    base: f32,
    otsu: f32,
    scale: f32,
}

impl AutoThreshold {
    fn plain(base: f32, otsu: f32) -> Self {
        Self {
            base,
            otsu,
            scale: 1.0,
        }
    }

    pub(crate) fn resolve(self, local: f32) -> f32 {
        if self.otsu > self.base {
            self.base + 2.0 * local * self.scale * (self.otsu - self.base)
        } else {
            self.base
        }
    }
}

const DENSE_OCCUPANCY: f32 = 0.04;
const DENSE_CONTRAST: f32 = 2.0;
const DENSE_SCALE: f32 = 0.8;

fn dense_scale(histogram: &Histogram, otsu: f32, inverted: bool, intensity: Intensity) -> f32 {
    let (low, high) = (intensity.min(), intensity.max());
    let (occupancy, upper, oriented) = if inverted {
        (
            histogram.cdf(otsu) as f32,
            low + high - histogram.quantile(0.01),
            low + high - otsu,
        )
    } else {
        (histogram.above(otsu), histogram.quantile(0.99), otsu)
    };
    let dense =
        oriented > 0.0 && occupancy >= DENSE_OCCUPANCY && upper >= DENSE_CONTRAST * oriented;
    if dense { DENSE_SCALE } else { 1.0 }
}

pub(crate) type Read<'a> = dyn Fn(&[Range<u32>; 3]) -> Result<VoxelData, Fault> + Sync + 'a;

type Band = (u32, Vec<f32>);

pub(crate) struct Plan<'a> {
    pub(crate) cover: [Range<u32>; 3],
    pub(crate) kernels: &'a [Vec<f32>; 3],
    pub(crate) anchor: [i64; 3],
    pub(crate) region: [Range<u32>; 3],
    pub(crate) intensity: Intensity,
    pub(crate) floor: f32,
    pub(crate) no_data: Option<NoData>,
    pub(crate) image_bytes: u64,
    pub(crate) field: FieldMode,
    pub(crate) polarity: Polarity,
    pub(crate) budget: Budget,
    pub(crate) cancel: &'a Cancel,
    pub(crate) read: &'a Read<'a>,
}

pub(crate) struct Build {
    pub(crate) image: DetectionImage,
    pub(crate) field: Field,
    pub(crate) threshold: Option<AutoThreshold>,
}

pub(crate) struct DetectionImage {
    storage: Storage,
    start: [i64; 3],
    dims: [usize; 3],
    plane: usize,
}

pub(crate) struct Slab<'a> {
    values: &'a [f32],
    start: [i64; 3],
    dims: [usize; 3],
    strides: [usize; 3],
}

pub(crate) struct Patch<'a> {
    values: Cow<'a, [f32]>,
    dims: [usize; 3],
}

struct Production<'a> {
    levels: Option<BlockLevels>,
    histogram: Option<Histogram>,
    kernels: &'a [Vec<f32>; 3],
    radius: usize,
    workers: usize,
}

impl Plan<'_> {
    pub(crate) fn bands(&self) -> usize {
        let dims = dims_of(&self.cover);
        if dims.contains(&0) {
            return 0;
        }
        dims[2].div_ceil(band_planes(dims[0] * dims[1], self.budget) as usize)
    }

    pub(crate) fn build(
        self,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Option<Build>, Fault> {
        let Plan {
            cover,
            kernels,
            anchor,
            region,
            intensity,
            floor,
            no_data,
            image_bytes,
            field,
            polarity,
            budget,
            cancel,
            read,
        } = self;
        let dims = dims_of(&cover);
        if dims.contains(&0) || cover[2].is_empty() {
            return Ok(None);
        }
        let field_mode = field;
        let plane = dims[0] * dims[1];
        let total = plane * dims[2];
        let bytes = total as u64 * size_of::<f32>() as u64;
        let storage = if bytes <= image_bytes {
            Storage::Memory(vec![0.0; total])
        } else {
            spill::acquire(bytes)?
        };
        let mut image = DetectionImage {
            storage,
            start: [
                i64::from(cover[0].start),
                i64::from(cover[1].start),
                i64::from(cover[2].start),
            ],
            dims,
            plane,
        };
        let last = cover[2].end - 1;
        let band = band_planes(plane, budget);
        let bands = (cover[2].end - cover[2].start).div_ceil(band) as usize;
        let mut done = 0usize;
        let mut production = Production {
            levels: (field_mode == FieldMode::Local)
                .then(|| BlockLevels::new(anchor, region, cover.clone(), intensity, floor, budget)),
            histogram: (field_mode == FieldMode::Auto).then(|| Histogram::new(intensity)),
            kernels,
            radius: kernels[2].len() / 2,
            workers: budget.workers(),
        };
        let completed = std::thread::scope(|scope| -> Result<bool, Fault> {
            let (sender, receiver) = mpsc::sync_channel::<Result<Band, Fault>>(1);
            let (recycle_tx, recycle_rx) = mpsc::sync_channel::<Vec<f32>>(4);
            {
                let read = &*read;
                let cancel = &*cancel;
                let cover = &cover;
                scope.spawn(move || {
                    let mut z = cover[2].start;
                    while z < cover[2].end {
                        if cancel.cancelled() {
                            return;
                        }
                        let end = cover[2].end.min(z.saturating_add(band));
                        let ranges = [cover[0].clone(), cover[1].clone(), z..end];
                        let mut raw = recycle_rx.try_recv().unwrap_or_default();
                        raw.resize(plane * (end - z) as usize, 0.0);
                        let band = match grana_base::exec::contain(|| read(&ranges)) {
                            Ok(Ok(data)) => {
                                assert_eq!(
                                    data.voxel_count(),
                                    raw.len(),
                                    "the detection band covers the requested region"
                                );
                                data.write_values_absent_as_nan(no_data, &mut raw);
                                Ok((z, raw))
                            }
                            Ok(Err(detail)) => Err(detail),
                            Err(fault) => {
                                Err(fault.describe(&format!("the detection band at plane {z}")))
                            }
                        };
                        let failed = band.is_err();
                        if sender.send(band).is_err() || failed {
                            return;
                        }
                        z = end;
                    }
                });
            }
            let mut window = Window::new(plane);
            let mut output = cover[2].start;
            while let Ok(message) = receiver.recv() {
                let (z, mut raw) = message?;
                let planes = (raw.len() / plane) as u32;
                blur(&mut raw, kernels, dims, plane, production.workers);
                window.push(z, raw);
                let available = z + planes;
                let radius = production.radius;
                let ready = if available > last {
                    cover[2].end
                } else {
                    available.saturating_sub(radius as u32).max(output)
                };
                if ready > output {
                    image.write_block(&window, output, ready, &mut production)?;
                    output = ready;
                }
                for retired in window.trim(output.saturating_sub(radius as u32)) {
                    let _ = recycle_tx.send(retired);
                }
                done += 1;
                progress(done, bands);
                if cancel.cancelled() {
                    return Ok(false);
                }
            }
            if cancel.cancelled() {
                return Ok(false);
            }
            if !window.is_empty() && output < cover[2].end {
                image.write_block(&window, output, cover[2].end, &mut production)?;
            }
            Ok(true)
        })?;
        if !completed {
            return Ok(None);
        }
        let field = match production.levels {
            Some(levels) => Field::Local(levels.finish()),
            None => Field::Raw,
        };
        if field_mode == FieldMode::Raw && polarity == Polarity::Dark {
            image.invert(intensity.min(), intensity.max());
        }
        let threshold = production.histogram.and_then(|histogram| {
            histogram.otsu().map(|otsu| {
                let (low, high) = (intensity.min(), intensity.max());
                let background = histogram.background();
                let otsu = match polarity {
                    Polarity::Bright if otsu <= background => {
                        histogram.quantile(0.995).max(background)
                    }
                    _ => otsu,
                };
                let detected_dark = otsu < background;
                let dense_dark = polarity == Polarity::Auto
                    && !detected_dark
                    && histogram.cdf(otsu) >= 0.5
                    && dense_dark_foreground(&image, otsu);
                let inverted = polarity.inverted().unwrap_or(detected_dark || dense_dark);
                let base = match polarity {
                    Polarity::Auto if dense_dark => histogram.background_above(otsu),
                    Polarity::Auto => background,
                    Polarity::Dark => histogram.background_above(otsu),
                    Polarity::Bright => histogram.background_below(otsu),
                };
                let (oriented_otsu, oriented_p90) = if inverted {
                    (low + high - otsu, low + high - histogram.quantile(0.10))
                } else {
                    (otsu, histogram.quantile(0.90))
                };
                let hazy = oriented_otsu > 0.0 && oriented_p90 > HAZE_RATIO * oriented_otsu;
                if hazy {
                    if inverted {
                        image.invert(low, high);
                    }
                    if let Some(corrected) = flatten_haze(&mut image, intensity, budget.workers()) {
                        return corrected;
                    }
                    if inverted {
                        image.invert(low, high);
                        return AutoThreshold::plain(base, otsu);
                    }
                }
                let scale = if dims[2] == 1 {
                    dense_scale(&histogram, otsu, inverted, intensity)
                } else {
                    1.0
                };
                if inverted {
                    image.invert(low, high);
                    AutoThreshold {
                        base: low + high - base,
                        otsu: low + high - otsu,
                        scale,
                    }
                } else {
                    AutoThreshold { base, otsu, scale }
                }
            })
        });
        Ok(Some(Build {
            image,
            field,
            threshold,
        }))
    }
}

struct Fragmentation {
    covered: f64,
    components: usize,
    fragment: f64,
}

fn dense_dark_foreground(image: &DetectionImage, threshold: f32) -> bool {
    const SIDE: usize = 1024;
    const MINIMUM_COMPONENTS: usize = 4;
    const MINIMUM_FRAGMENT: f64 = 0.08;
    let width = image.dims[0];
    let height = image.dims[1];
    let plane = image.plane;
    let span_x = width.min(SIDE);
    let span_y = height.min(SIDE);
    let start_x = (width - span_x) / 2;
    let start_y = (height - span_y) / 2;
    let base = (image.dims[2] / 2) * plane;
    let crop = Crop {
        base,
        span_x,
        span_y,
        start_x,
        start_y,
        total: (span_x * span_y) as f64,
    };
    let dark = fragmentation(image, threshold, true, crop);
    if dark.covered < 0.5 * crop.total
        || dark.components < MINIMUM_COMPONENTS
        || dark.fragment < MINIMUM_FRAGMENT
    {
        return false;
    }
    let bright = fragmentation(image, threshold, false, crop);
    dark.fragment > bright.fragment
}

#[derive(Clone, Copy)]
struct Crop {
    base: usize,
    span_x: usize,
    span_y: usize,
    start_x: usize,
    start_y: usize,
    total: f64,
}

fn fragmentation(image: &DetectionImage, threshold: f32, dark: bool, crop: Crop) -> Fragmentation {
    const MINIMUM_AREA: usize = 16;
    let width = image.dims[0];
    let Crop {
        base,
        span_x,
        span_y,
        start_x,
        start_y,
        total,
    } = crop;
    let mut mask = vec![false; span_x * span_y];
    let mut covered = 0usize;
    for y in 0..span_y {
        let row = base + (start_y + y) * width + start_x;
        let values = image.storage.floats(row, span_x);
        for (x, value) in values.iter().enumerate() {
            let member = if dark {
                *value < threshold
            } else {
                *value >= threshold && value.is_finite()
            };
            if member {
                mask[y * span_x + x] = true;
                covered += 1;
            }
        }
    }
    let mut largest = 0usize;
    let mut components = 0usize;
    let mut queue = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] {
            continue;
        }
        mask[start] = false;
        queue.clear();
        queue.push(start);
        let mut area = 0usize;
        while let Some(at) = queue.pop() {
            area += 1;
            let x = at % span_x;
            let y = at / span_x;
            if x > 0 && mask[at - 1] {
                mask[at - 1] = false;
                queue.push(at - 1);
            }
            if x + 1 < span_x && mask[at + 1] {
                mask[at + 1] = false;
                queue.push(at + 1);
            }
            if y > 0 && mask[at - span_x] {
                mask[at - span_x] = false;
                queue.push(at - span_x);
            }
            if y + 1 < span_y && mask[at + span_x] {
                mask[at + span_x] = false;
                queue.push(at + span_x);
            }
        }
        largest = largest.max(area);
        if area >= MINIMUM_AREA {
            components += 1;
        }
    }
    Fragmentation {
        covered: covered as f64,
        components,
        fragment: (covered - largest) as f64 / total,
    }
}

fn accumulate(histogram: Option<&mut Histogram>, values: &[f32]) {
    let Some(histogram) = histogram else {
        return;
    };
    let stride = (values.len() / HISTOGRAM_SAMPLES).max(1);
    for value in values.iter().step_by(stride) {
        histogram.insert(*value);
    }
}

impl DetectionImage {
    fn write_block(
        &mut self,
        window: &Window,
        start: u32,
        end: u32,
        production: &mut Production<'_>,
    ) -> Result<(), Fault> {
        let plane = self.plane;
        let low = self.start[2] as u32;
        let planes = (end - start) as usize;
        let radius = production.radius;
        let kernel = &production.kernels[2];
        let workers = production.workers;
        let levels = &mut production.levels;
        let histogram = &mut production.histogram;
        let target = |values: &mut [f32]| {
            depth(window, start, radius, kernel, workers, plane, values);
        };
        match &mut self.storage {
            Storage::Memory(store) => {
                let offset = (start - low) as usize * plane;
                let values = &mut store[offset..offset + planes * plane];
                target(values);
                accumulate(histogram.as_mut(), values);
                if let Some(levels) = levels.as_mut() {
                    levels.push(start, values, planes);
                }
            }
            Storage::Spill(scratch) => {
                let mut values = vec![0.0f32; planes * plane];
                target(&mut values);
                accumulate(histogram.as_mut(), &values);
                let offset = (start - low) as usize * plane;
                spill::write(scratch, offset, &values)?;
                if let Some(levels) = levels.as_mut() {
                    levels.push(start, &values, planes);
                }
            }
        }
        Ok(())
    }

    fn invert(&mut self, min: f32, max: f32) {
        let count = self.dims[0] * self.dims[1] * self.dims[2];
        self.storage.invert(min, max, count);
    }

    pub(crate) fn slab(&self, z: Range<u32>) -> Option<Slab<'_>> {
        let low = self.start[2] as u32;
        let high = low + self.dims[2] as u32;
        if z.is_empty() || z.start < low || z.end > high {
            return None;
        }
        let offset = (z.start - low) as usize * self.plane;
        let length = (z.end - z.start) as usize * self.plane;
        let dims = [self.dims[0], self.dims[1], (z.end - z.start) as usize];
        Some(Slab {
            values: self.storage.floats(offset, length),
            start: [self.start[0], self.start[1], i64::from(z.start)],
            dims,
            strides: strides_of(dims),
        })
    }

    pub(crate) fn patch(&self, range: &[Range<u32>; 3]) -> Patch<'_> {
        let low = [
            self.start[0] as u32,
            self.start[1] as u32,
            self.start[2] as u32,
        ];
        for axis in 0..3 {
            let high = low[axis] + self.dims[axis] as u32;
            assert!(
                !range[axis].is_empty()
                    && range[axis].start >= low[axis]
                    && range[axis].end <= high,
                "the detection image covers the requested block"
            );
        }
        let dims = dims_of(range);
        let count = dims[0] * dims[1] * dims[2];
        let offset = [0, 1, 2].map(|axis| (range[axis].start - low[axis]) as usize);
        let values = if dims[0] == self.dims[0] && dims[1] == self.dims[1] {
            let base = offset[0] + self.dims[0] * (offset[1] + self.dims[1] * offset[2]);
            Cow::Borrowed(self.storage.floats(base, count))
        } else {
            let mut values = vec![0.0f32; count];
            if dims[0] == self.dims[0] {
                let length = dims[0] * dims[1];
                for z in 0..dims[2] {
                    let source =
                        offset[0] + self.dims[0] * (offset[1] + self.dims[1] * (offset[2] + z));
                    let target = length * z;
                    values[target..target + length]
                        .copy_from_slice(self.storage.floats(source, length));
                }
            } else {
                for z in 0..dims[2] {
                    for y in 0..dims[1] {
                        let source = offset[0]
                            + self.dims[0] * (offset[1] + y + self.dims[1] * (offset[2] + z));
                        let target = dims[0] * (y + dims[1] * z);
                        values[target..target + dims[0]]
                            .copy_from_slice(self.storage.floats(source, dims[0]));
                    }
                }
            }
            Cow::Owned(values)
        };
        Patch { values, dims }
    }
}

impl Patch<'_> {
    pub(crate) fn dims(&self) -> [usize; 3] {
        self.dims
    }

    pub(crate) fn values(&self) -> &[f32] {
        &self.values
    }
}

impl Slab<'_> {
    pub(crate) fn offset(&self, x: i64) -> usize {
        (x - self.start[0]) as usize
    }

    pub(crate) fn value(&self, voxel: [i64; 3]) -> Option<f32> {
        let mut local = [0usize; 3];
        for axis in 0..3 {
            let value = voxel[axis] - self.start[axis];
            if value < 0 || value >= self.dims[axis] as i64 {
                return None;
            }
            local[axis] = value as usize;
        }
        let slot =
            self.strides[0] * local[0] + self.strides[1] * local[1] + self.strides[2] * local[2];
        Some(self.values[slot])
    }

    pub(crate) fn row(&self, y: i64, z: i64) -> Option<&[f32]> {
        let y = y - self.start[1];
        let z = z - self.start[2];
        if y < 0 || z < 0 || y >= self.dims[1] as i64 || z >= self.dims[2] as i64 {
            return None;
        }
        let base = self.strides[1] * y as usize + self.strides[2] * z as usize;
        Some(&self.values[base..base + self.dims[0]])
    }

    pub(crate) fn values(&self) -> &[f32] {
        self.values
    }

    pub(crate) fn dims(&self) -> [usize; 3] {
        self.dims
    }
}

fn blur(
    values: &mut [f32],
    kernels: &[Vec<f32>; 3],
    dims: [usize; 3],
    plane: usize,
    workers: usize,
) {
    let active = kernels
        .iter()
        .take(2)
        .enumerate()
        .filter(|(_, kernel)| kernel.len() > 1)
        .collect::<Vec<_>>();
    if active.is_empty() {
        return;
    }
    planes(values, plane, workers, |part, _| {
        for (axis, kernel) in &active {
            if *axis == 0 {
                horizontal(part, dims, part.len() / plane, kernel);
            } else {
                vertical(part, dims, part.len() / plane, kernel);
            }
        }
    });
}

fn depth(
    window: &Window,
    start: u32,
    radius: usize,
    kernel: &[f32],
    workers: usize,
    plane: usize,
    target: &mut [f32],
) {
    if target.is_empty() {
        return;
    }
    let planes = target.len() / plane;
    let workers = workers.clamp(1, planes.max(1));
    if workers == 1 {
        let mut weight = vec![0.0f32; plane];
        for (index, values) in target.chunks_mut(plane).enumerate() {
            depth_plane(
                window,
                start + index as u32,
                radius,
                kernel,
                values,
                &mut weight,
            );
        }
        return;
    }
    let each = planes.div_ceil(workers);
    crate::schedule::parallel(|scope| {
        for (block, values) in target.chunks_mut(each * plane).enumerate() {
            let first = start + (block * each) as u32;
            scope.spawn(move |_| {
                let mut weight = vec![0.0f32; plane];
                for (index, plane_values) in values.chunks_mut(plane).enumerate() {
                    depth_plane(
                        window,
                        first + index as u32,
                        radius,
                        kernel,
                        plane_values,
                        &mut weight,
                    );
                }
            });
        }
    });
}

fn depth_plane(
    window: &Window,
    z: u32,
    radius: usize,
    kernel: &[f32],
    values: &mut [f32],
    weight: &mut [f32],
) {
    values.fill(0.0);
    weight.fill(0.0);
    for (tap, weight_at) in kernel.iter().enumerate() {
        let source = window.plane((z as i64 + tap as i64 - radius as i64).max(0) as u32);
        for ((sum, held), sample) in values.iter_mut().zip(weight.iter_mut()).zip(source) {
            if sample.is_finite() {
                *sum += weight_at * sample;
                *held += weight_at;
            }
        }
    }
    let centre = window.plane(z);
    for (index, value) in values.iter_mut().enumerate() {
        *value = match centre[index].is_finite() {
            true => *value / weight[index],
            false => f32::NAN,
        };
    }
}

struct Window {
    bands: VecDeque<Band>,
    plane: usize,
}

impl Window {
    fn new(plane: usize) -> Self {
        Self {
            bands: VecDeque::new(),
            plane,
        }
    }

    fn push(&mut self, z: u32, values: Vec<f32>) {
        assert!(
            !values.is_empty() && values.len().is_multiple_of(self.plane),
            "a detection band holds whole planes"
        );
        self.bands.push_back((z, values));
    }

    fn first(&self) -> u32 {
        self.bands.front().map_or(0, |(z, _)| *z)
    }

    fn is_empty(&self) -> bool {
        self.bands.is_empty()
    }

    fn last(&self) -> u32 {
        self.bands
            .back()
            .map_or(0, |(z, values)| z + (values.len() / self.plane) as u32 - 1)
    }

    fn plane(&self, z: u32) -> &[f32] {
        let z = z.clamp(self.first(), self.last());
        for (start, values) in self.bands.iter().rev() {
            let count = (values.len() / self.plane) as u32;
            if z >= *start && z < *start + count {
                let offset = (z - *start) as usize * self.plane;
                return &values[offset..offset + self.plane];
            }
        }
        unreachable!("the detection window holds every retained plane")
    }

    fn trim(&mut self, low: u32) -> Vec<Vec<f32>> {
        let mut retired = Vec::new();
        while self.bands.len() > 1 {
            let end = {
                let (start, values) = self
                    .bands
                    .front()
                    .expect("the detection window holds a band");
                start + (values.len() / self.plane) as u32
            };
            if end > low {
                break;
            }
            if let Some((_, values)) = self.bands.pop_front() {
                retired.push(values);
            }
        }
        retired
    }
}

fn band_planes(plane: usize, budget: Budget) -> u32 {
    let bytes = (plane as u64 * size_of::<f32>() as u64).max(1);
    (budget.band_bytes() / bytes).clamp(1, u64::from(BAND)) as u32
}

fn planes(
    values: &mut [f32],
    plane: usize,
    workers: usize,
    body: impl Fn(&mut [f32], usize) + Sync,
) {
    if plane == 0 || values.is_empty() {
        return;
    }
    let available = values.len().div_ceil(plane);
    let workers = workers.clamp(1, available.max(1));
    let each = available.div_ceil(workers).max(1);
    if workers == 1 {
        body(values, 0);
        return;
    }
    let body = &body;
    crate::schedule::parallel(|scope| {
        for (index, chunk) in values.chunks_mut(each * plane).enumerate() {
            let first = index * each;
            scope.spawn(move |_| body(chunk, first));
        }
    });
}

fn horizontal(part: &mut [f32], dims: [usize; 3], depth: usize, kernel: &[f32]) {
    let plane = dims[0] * dims[1];
    let radius = kernel.len() / 2;
    let last = dims[0] - 1;
    let mut line = vec![0.0f32; dims[0]];
    let mut blurred = vec![0.0f32; dims[0]];
    let mut padded = vec![0.0f32; dims[0] + 2 * radius];
    for z in 0..depth {
        let base = plane * z;
        for y in 0..dims[1] {
            let start = base + dims[0] * y;
            line.copy_from_slice(&part[start..start + dims[0]]);
            padded[..radius].fill(line[0]);
            padded[radius..radius + dims[0]].copy_from_slice(&line);
            padded[radius + dims[0]..].fill(line[last]);
            blur_line(&padded, &mut blurred, kernel, radius);
            part[start..start + dims[0]].copy_from_slice(&blurred);
        }
    }
}

const BLOCK: usize = 32;

fn vertical(part: &mut [f32], dims: [usize; 3], depth: usize, kernel: &[f32]) {
    let plane = dims[0] * dims[1];
    let radius = (kernel.len() / 2) as i64;
    let last = dims[1] as i64 - 1;
    let mut block = vec![0.0f32; dims[1] * BLOCK];
    let mut blurred = vec![0.0f32; dims[1] * BLOCK];
    for z in 0..depth {
        let base = plane * z;
        let mut x0 = 0;
        while x0 < dims[0] {
            let width = (dims[0] - x0).min(BLOCK);
            for y in 0..dims[1] {
                let start = base + y * dims[0] + x0;
                block[y * width..(y + 1) * width].copy_from_slice(&part[start..start + width]);
            }
            for y in 0..dims[1] {
                let centre = &block[y * width..(y + 1) * width];
                let target = &mut blurred[y * width..(y + 1) * width];
                for x in 0..width {
                    if !centre[x].is_finite() {
                        target[x] = f32::NAN;
                        continue;
                    }
                    let mut sum = 0.0f32;
                    let mut weight = 0.0f32;
                    for (tap, weight_at) in kernel.iter().enumerate() {
                        let sample = (y as i64 + tap as i64 - radius).clamp(0, last) as usize;
                        let value = block[sample * width + x];
                        if value.is_finite() {
                            sum += weight_at * value;
                            weight += weight_at;
                        }
                    }
                    target[x] = match weight > 0.0 {
                        true => sum / weight,
                        false => f32::NAN,
                    };
                }
            }
            for y in 0..dims[1] {
                let start = base + y * dims[0] + x0;
                part[start..start + width].copy_from_slice(&blurred[y * width..(y + 1) * width]);
            }
            x0 += width;
        }
    }
}

fn blur_line(padded: &[f32], blurred: &mut [f32], kernel: &[f32], radius: usize) {
    let length = blurred.len();
    for (x, slot) in blurred.iter_mut().enumerate() {
        if !padded[radius + x].is_finite() {
            *slot = f32::NAN;
            continue;
        }
        let source = &padded[x..x + 2 * radius + 1];
        let mut sum = 0.0f32;
        let mut weight = 0.0f32;
        for (value, weight_at) in source.iter().zip(kernel) {
            if value.is_finite() {
                sum += value * weight_at;
                weight += weight_at;
            }
        }
        *slot = match weight > 0.0 {
            true => sum / weight,
            false => f32::NAN,
        };
    }
    assert!(
        padded.len() >= length + 2 * radius,
        "a padded line holds its halo"
    );
}

pub(crate) fn dims_of(ranges: &[Range<u32>; 3]) -> [usize; 3] {
    [0, 1, 2].map(|axis| (ranges[axis].end - ranges[axis].start) as usize)
}

pub(crate) fn strides_of(dims: [usize; 3]) -> [usize; 3] {
    [1, dims[0], dims[0] * dims[1]]
}
