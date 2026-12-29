use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use burn::prelude::*;
use burn::tensor::TensorData;
use burn::tensor::TensorReadError;
use grana_base::fault::Fault;

use crate::Result;
use crate::cache;
use crate::error::Error;
use crate::model::encoder::SIDE;
use crate::normalize;
use crate::postprocess::{self, IntensityProfile, Prediction};
use crate::settings::Settings;
use crate::volume::Volume;

const ALIGN: usize = 16;
const TAPER_SIGMA: f32 = 7.5;
const TAPER_FLAT: f32 = 20.0;
const OVERLAP: f64 = 0.1;
const CHANNELS: usize = 3;
const OUTPUT_TO_CHANNEL: [usize; CHANNELS] = [1, 2, 0];
const PREDICTION_BYTES_PER_VOXEL: u64 = (CHANNELS * size_of::<f32>()) as u64;
const PREDICTION_BUDGET: u64 = 2 << 30;
const BATCH: usize = 4;
const SCALED_PLANE_LIMIT: usize = 16_777_216;

pub struct VolumeInput<'a> {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub spacing: [f64; 3],
    pub read: &'a mut dyn FnMut(u32) -> std::result::Result<Vec<f32>, Fault>,
}

pub struct Segmenter {
    resident: Arc<cache::Resident>,
    settings: Settings,
}

impl Segmenter {
    pub fn open(path: &Path, settings: Settings) -> Result<Self> {
        Ok(Self {
            resident: cache::acquire(path)?,
            settings,
        })
    }

    pub fn resident_bytes(&self) -> u64 {
        self.resident.model.resident_bytes()
    }

    pub fn settings(&self) -> Settings {
        self.settings
    }

    pub fn context(&self) -> [u32; 3] {
        [128, 128, 0]
    }

    pub fn voxel_budget(&self) -> u64 {
        PREDICTION_BUDGET / PREDICTION_BYTES_PER_VOXEL
    }

    pub fn segment(
        &self,
        input: VolumeInput<'_>,
        cancel: &grana_base::sync::Cancel,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Volume> {
        if let Some(report) = grana_gpu::health() {
            return Err(Error::device(report.detail));
        }
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run(input, cancel, progress)
        }));
        let cleanup = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Ok(_execution) = self.resident.execution.lock() {
                self.resident.model.device().memory_cleanup();
            }
        }));
        let mut cleanup_lost: Option<String> = None;
        if let Err(payload) = cleanup {
            if crate::device::dead(self.resident.model.device()) {
                cleanup_lost = Some(format!(
                    "the segmentation device was lost: {}",
                    crate::device::describe(payload.as_ref())
                ));
            } else {
                if let Err(predicted) = &caught {
                    grana_base::error!(
                        target: "grana::segment",
                        "the segmentation also panicked during inference: {}",
                        crate::device::describe(predicted.as_ref())
                    );
                }
                std::panic::resume_unwind(payload);
            }
        }
        if let Some(detail) = cleanup_lost {
            return Err(Error::device_lost(detail));
        }
        match caught {
            Ok(volume) => volume,
            Err(payload) => {
                if crate::device::dead(self.resident.model.device()) {
                    return Err(Error::device_lost(format!(
                        "the segmentation device was lost: {}",
                        crate::device::describe(payload.as_ref())
                    )));
                }
                std::panic::resume_unwind(payload);
            }
        }
    }

    fn run(
        &self,
        input: VolumeInput<'_>,
        cancel: &grana_base::sync::Cancel,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Volume> {
        let VolumeInput {
            width,
            height,
            depth,
            spacing,
            read,
        } = input;
        if width == 0 || height == 0 || depth == 0 {
            return Err(Error::input(
                "a segmented volume needs a positive width, height and depth",
            ));
        }
        if spacing
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
        {
            return Err(Error::input(
                "a segmented volume needs a finite positive voxel spacing",
            ));
        }
        let area = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| Error::input("the plane dimensions overflow the address space"))?;
        let voxels = (area as u64)
            .checked_mul(u64::from(depth))
            .ok_or_else(|| Error::input("the volume dimensions overflow the address space"))?;
        let voxels = usize::try_from(voxels)
            .map_err(|_| Error::input("the volume dimensions overflow the address space"))?;
        let plane_count = depth as usize;
        let stride = normalize::stride(voxels);
        let mut sample = Vec::with_capacity(voxels.div_ceil(stride));
        for z in 0..plane_count {
            if cancel.cancelled() {
                return Err(Error::Cancelled);
            }
            let raw = read_plane(read, z as u32, area)?;
            normalize::collect(&raw, z * area, stride, &mut sample);
        }
        let started = Instant::now();
        let normalization = normalize::Normalization::measure(&mut sample);
        let normalize_ms = millis(started);
        let two_dimensional = depth == 1;
        let keep_intensity = plane_count >= postprocess::FOCUS_DEPTH_FLOOR;
        let scale = self.settings.scale();
        let predict_width = ((width as f64) * f64::from(scale)).round().max(1.0) as u32;
        let predict_height = ((height as f64) * f64::from(scale)).round().max(1.0) as u32;
        let predict_area = (predict_width as usize)
            .checked_mul(predict_height as usize)
            .ok_or_else(|| {
                Error::input("the scaled plane dimensions overflow the address space")
            })?;
        if predict_area > SCALED_PLANE_LIMIT {
            return Err(Error::input(format!(
                "the scaled segmentation plane holds {predict_area} pixels, more than {SCALED_PLANE_LIMIT}; lower the scale"
            )));
        }
        let scaled = scale != 1.0;
        let mut labels = vec![0u32; voxels];
        let mut offsets = Vec::with_capacity(plane_count);
        let mut shared = Vec::with_capacity(plane_count);
        let mut intensity = Vec::with_capacity(if keep_intensity { plane_count } else { 0 });
        let mut normalized = Vec::new();
        let mut resized = Vec::new();
        let mut offset = 0u32;
        let mut volume_started = None;
        for index in 0..plane_count {
            if cancel.cancelled() {
                return Err(Error::Cancelled);
            }
            let raw = read_plane(read, index as u32, area)?;
            if volume_started.is_none() {
                volume_started = Some(Instant::now());
            }
            let plane_started = Instant::now();
            normalization.normalise(&raw, &mut normalized);
            let normalize_plane_ms = millis(plane_started);
            let predict_started = Instant::now();
            let source = if scaled {
                resize_plane(
                    &normalized,
                    width as usize,
                    height as usize,
                    predict_width as usize,
                    predict_height as usize,
                    &mut resized,
                );
                resized.as_slice()
            } else {
                normalized.as_slice()
            };
            let prediction = self.predict_plane(source, predict_width, predict_height, cancel)?;
            let predict_ms = millis(predict_started);
            let labels_started = Instant::now();
            let mut source_labels = postprocess::labels(
                &prediction,
                self.settings.foreground_threshold(),
                self.settings.density_threshold(),
                self.settings.flow_threshold(),
            );
            if two_dimensional {
                postprocess::clean(
                    &mut source_labels,
                    &prediction.channels[0],
                    &prediction.channels[1],
                    &prediction.channels[2],
                );
            } else {
                shared.push(postprocess::Labels::measure(
                    &source_labels,
                    &prediction.channels[0],
                    &prediction.channels[1],
                    &prediction.channels[2],
                ));
            }
            let mut plane_labels = if scaled {
                downsample_labels(
                    &source_labels,
                    predict_width as usize,
                    predict_height as usize,
                    width as usize,
                    height as usize,
                )
            } else {
                source_labels
            };
            if !two_dimensional && keep_intensity {
                intensity.push(IntensityProfile::measure(&plane_labels, &raw));
            }
            let label_ms = millis(labels_started);
            let local = plane_labels.iter().copied().max().unwrap_or(0);
            offsets.push(offset);
            for value in &mut plane_labels {
                if *value > 0 {
                    *value += offset;
                }
            }
            offset = offset
                .checked_add(local)
                .ok_or_else(|| Error::input("the segmentation labels overflow the object count"))?;
            labels[index * area..(index + 1) * area].copy_from_slice(&plane_labels);
            progress(index + 1);
            if index == 0 {
                grana_base::info!(
                    target: "grana::segment",
                    normalize_ms,
                    normalize_plane_ms,
                    predict_ms,
                    label_ms,
                    first_plane_ms = millis(volume_started.expect("the first plane started")),
                    width,
                    height,
                    planes = depth,
                    "the first segmentation plane finished"
                );
            }
        }
        if depth > 1 {
            let maps = crate::stitch::link(
                &mut labels,
                width as usize,
                height as usize,
                plane_count,
                &offsets,
            );
            let remap = postprocess::clean_shared(&mut labels, &maps, &shared);
            postprocess::trim_out_of_focus(
                &mut labels,
                width as usize,
                height as usize,
                plane_count,
                &maps,
                &remap,
                &intensity,
            );
        }
        let mut volume = Volume::new(width, height, depth, labels);
        let mut measure = spacing[0] * spacing[1] * spacing[2];
        if two_dimensional {
            measure /= spacing[2];
        }
        volume.retain_above(self.settings.minimum_voxel_count(measure));
        Ok(volume)
    }

    fn predict_plane(
        &self,
        plane: &[f32],
        width: u32,
        height: u32,
        cancel: &grana_base::sync::Cancel,
    ) -> Result<Prediction> {
        let width = width as usize;
        let height = height as usize;
        let (pad_top, padded_height) = padding(height);
        let (pad_left, padded_width) = padding(width);
        let mut padded = vec![0f32; padded_width * padded_height];
        for row in 0..height {
            let target = (row + pad_top) * padded_width + pad_left;
            padded[target..target + width].copy_from_slice(&plane[row * width..(row + 1) * width]);
        }
        let x_starts = starts(padded_width);
        let y_starts = starts(padded_height);
        let mut origins = Vec::with_capacity(x_starts.len() * y_starts.len());
        for y in &y_starts {
            for x in &x_starts {
                origins.push((*x, *y));
            }
        }
        let taper = (0..SIDE).map(taper).collect::<Vec<_>>();
        let mut sums = vec![[0f32; CHANNELS]; padded_width * padded_height];
        let mut weights = vec![0f32; padded_width * padded_height];
        let device = self.resident.model.device().clone();
        let batches = origins.len().div_ceil(BATCH).max(1);
        let batch_size = origins.len().div_ceil(batches).max(1);
        for chunk in origins.chunks(batch_size) {
            if cancel.cancelled() {
                return Err(Error::Cancelled);
            }
            let mut values = vec![0f32; chunk.len() * SIDE * SIDE];
            for (slot, &(origin_x, origin_y)) in chunk.iter().enumerate() {
                let base = slot * SIDE * SIDE;
                for local_y in 0..SIDE {
                    let source_row = (origin_y + local_y) * padded_width + origin_x;
                    let target_row = base + local_y * SIDE;
                    values[target_row..target_row + SIDE]
                        .copy_from_slice(&padded[source_row..source_row + SIDE]);
                }
            }
            let read = {
                let _execution = self
                    .resident
                    .execution
                    .lock()
                    .map_err(|_| Error::Poisoned)?;
                let input = Tensor::<4>::from_data(
                    TensorData::new(values, vec![chunk.len(), 1, SIDE, SIDE]),
                    (&device, self.resident.model.dtype()),
                );
                let output = self.resident.model.forward(input)?;
                readback(output.try_into_vec_as::<f32>())?
            };
            let tile = CHANNELS * SIDE * SIDE;
            for (slot, &(origin_x, origin_y)) in chunk.iter().enumerate() {
                let values = &read[slot * tile..(slot + 1) * tile];
                for (local_y, weight_y) in taper.iter().copied().enumerate() {
                    let target_row = (origin_y + local_y) * padded_width + origin_x;
                    for (local_x, weight_x) in taper.iter().copied().enumerate() {
                        let weight = weight_y * weight_x;
                        let source = local_y * SIDE + local_x;
                        let target = target_row + local_x;
                        for channel in 0..CHANNELS {
                            sums[target][OUTPUT_TO_CHANNEL[channel]] +=
                                values[channel * SIDE * SIDE + source] * weight;
                        }
                        weights[target] += weight;
                    }
                }
            }
        }
        let area = width * height;
        let mut channels = [vec![0f32; area], vec![0f32; area], vec![0f32; area]];
        for row in 0..height {
            for column in 0..width {
                let source = (row + pad_top) * padded_width + column + pad_left;
                let weight = weights[source];
                let target = row * width + column;
                for (channel, values) in channels.iter_mut().enumerate() {
                    values[target] = sums[source][channel] / weight;
                }
            }
        }
        Ok(Prediction {
            width,
            height,
            channels,
        })
    }
}

fn read_plane(
    read: &mut dyn FnMut(u32) -> std::result::Result<Vec<f32>, Fault>,
    z: u32,
    area: usize,
) -> Result<Vec<f32>> {
    let plane = read(z).map_err(|fault| match fault {
        Fault::Cancelled => Error::Cancelled,
        fault => Error::Source { fault },
    })?;
    if plane.len() != area {
        return Err(Error::input(format!(
            "plane {z} must contain {area} values, found {}",
            plane.len()
        )));
    }
    if plane.iter().any(|value| !value.is_finite()) {
        return Err(Error::input(
            "a segmented plane contains a non-finite value",
        ));
    }
    Ok(plane)
}

fn millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn resize_plane(
    source: &[f32],
    width: usize,
    height: usize,
    target_width: usize,
    target_height: usize,
    target: &mut Vec<f32>,
) {
    assert_eq!(source.len(), width * height, "a plane holds every pixel");
    assert!(
        target_width > 0 && target_height > 0,
        "a resized plane keeps positive dimensions"
    );
    target.clear();
    if target_width == width && target_height == height {
        target.extend_from_slice(source);
        return;
    }
    let mut horizontal = vec![0.0f32; target_width * height];
    resize_axis(source, width, height, target_width, true, &mut horizontal);
    target.resize(target_width * target_height, 0.0);
    resize_axis(
        &horizontal,
        target_width,
        height,
        target_height,
        false,
        target,
    );
}

fn resize_axis(
    source: &[f32],
    width: usize,
    height: usize,
    target: usize,
    horizontal: bool,
    output: &mut [f32],
) {
    let source_len = if horizontal { width } else { height };
    let output_width = if horizontal { target } else { width };
    let output_height = if horizontal { height } else { target };
    assert_eq!(
        output.len(),
        output_width * output_height,
        "an axis resample keeps the orthogonal extent"
    );
    if target == source_len {
        output.copy_from_slice(source);
        return;
    }
    if target > source_len {
        let ratio = source_len as f64 / target as f64;
        let last = (source_len - 1) as f64;
        for outer in 0..if horizontal { height } else { width } {
            for at in 0..target {
                let position = (((at as f64) + 0.5) * ratio - 0.5).clamp(0.0, last);
                let low = position.floor() as usize;
                let high = (low + 1).min(source_len - 1);
                let weight = (position - low as f64) as f32;
                let first = if horizontal {
                    source[low + width * outer]
                } else {
                    source[outer + width * low]
                };
                let second = if horizontal {
                    source[high + width * outer]
                } else {
                    source[outer + width * high]
                };
                let value = first + (second - first) * weight;
                if horizontal {
                    output[at + output_width * outer] = value;
                } else {
                    output[outer + output_width * at] = value;
                }
            }
        }
        return;
    }
    let ratio = source_len as f64 / target as f64;
    for outer in 0..if horizontal { height } else { width } {
        for at in 0..target {
            let start = at as f64 * ratio;
            let end = (at + 1) as f64 * ratio;
            let first = start.floor() as usize;
            let last = (end.ceil() as usize).min(source_len);
            let mut sum = 0.0f64;
            let mut weight = 0.0f64;
            for index in first..last {
                let overlap = (index as f64 + 1.0).min(end) - (index as f64).max(start);
                if overlap <= 0.0 {
                    continue;
                }
                let sample = if horizontal {
                    source[index + width * outer]
                } else {
                    source[outer + width * index]
                };
                sum += f64::from(sample) * overlap;
                weight += overlap;
            }
            let value = (sum / weight) as f32;
            if horizontal {
                output[at + output_width * outer] = value;
            } else {
                output[outer + output_width * at] = value;
            }
        }
    }
}

fn downsample_labels(
    source: &[u32],
    width: usize,
    height: usize,
    target_width: usize,
    target_height: usize,
) -> Vec<u32> {
    assert_eq!(
        source.len(),
        width * height,
        "a label plane holds every pixel"
    );
    let mut labels = vec![0u32; target_width * target_height];
    let ratio_x = width as f64 / target_width as f64;
    let ratio_y = height as f64 / target_height as f64;
    for y in 0..target_height {
        let source_y = (((y as f64) + 0.5) * ratio_y).floor() as usize;
        let source_y = source_y.min(height - 1);
        let target_row = y * target_width;
        let source_row = source_y * width;
        for x in 0..target_width {
            let source_x = (((x as f64) + 0.5) * ratio_x).floor() as usize;
            let source_x = source_x.min(width - 1);
            labels[target_row + x] = source[source_row + source_x];
        }
    }
    labels
}

fn padding(length: usize) -> (usize, usize) {
    let gap = if length >= SIDE {
        (ALIGN - length % ALIGN) % ALIGN
    } else {
        SIDE.saturating_sub(length + ALIGN)
    };
    let before = ALIGN / 2 + gap / 2;
    let after = ALIGN / 2 + gap - gap / 2;
    (before, length + before + after)
}

fn starts(length: usize) -> Vec<usize> {
    if length <= SIDE {
        return vec![0];
    }
    let stride = SIDE as f64 * (1.0 - OVERLAP);
    let count = (((length - SIDE) as f64) / stride).ceil() as usize + 1;
    let span = (length - SIDE) as f64;
    (0..count)
        .map(|index| (span * index as f64 / (count - 1) as f64) as usize)
        .collect()
}

fn taper(index: usize) -> f32 {
    let center = (SIDE as f32 - 1.0) / 2.0;
    let distance = (index as f32 - center).abs();
    let edge = SIDE as f32 / 2.0 - TAPER_FLAT;
    1.0 / (1.0 + ((distance - edge) / TAPER_SIGMA).exp())
}

fn readback(values: std::result::Result<Vec<f32>, TensorReadError>) -> Result<Vec<f32>> {
    match values {
        Ok(values) => Ok(values),
        Err(TensorReadError::Execution(error)) if error.is_device_poisoned() => Err(
            Error::device_lost(format!("the segmentation device was lost: {error}")),
        ),
        Err(error) => Err(Error::inference(format!(
            "the model output cannot be read: {error}"
        ))),
    }
}
