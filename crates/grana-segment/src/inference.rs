use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use burn::prelude::*;
use burn::tensor::TensorData;
use burn::tensor::TensorReadError;

use crate::Result;
use crate::cache;
use crate::error::Error;
use crate::model::encoder::SIDE;
use crate::normalize;
use crate::plan::Plan;
use crate::postprocess::{self, Prediction};
use crate::settings::Settings;
use crate::volume::Volume;

const STRIDE: u32 = 192;
const CHANNELS: usize = 4;
const PREDICTION_BYTES_PER_VOXEL: u64 = (CHANNELS * size_of::<f32>()) as u64;
const PREDICTION_BUDGET: u64 = 2 << 30;

pub struct VolumeInput<'a> {
    pub planes: &'a [Vec<f32>],
    pub width: u32,
    pub height: u32,
    pub spacing: [f64; 3],
}

pub struct Segmenter {
    resident: Arc<cache::Resident>,
    settings: Settings,
}

impl Segmenter {
    pub fn open(path: &Path, settings: Settings, ledger: &Arc<grana_gpu::Ledger>) -> Result<Self> {
        Ok(Self {
            resident: cache::acquire(path, ledger)?,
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

    pub fn plan(&self, spare: u64) -> Result<Plan> {
        Plan::of(spare)
    }

    pub fn segment(
        &self,
        input: VolumeInput<'_>,
        plan: Plan,
        cancel: &grana_sync::Cancel,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Volume> {
        if let Some(report) = grana_gpu::health() {
            return Err(Error::device(report.detail));
        }
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run(input, plan, cancel, progress)
        }));
        let cleanup = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.resident.model.device().memory_cleanup();
        }));
        let mut cleanup_lost: Option<String> = None;
        if let Err(payload) = cleanup {
            if crate::device::dead(self.resident.model.device()) {
                let detail = format!(
                    "the segmentation device was lost: {}",
                    crate::device::describe(payload.as_ref())
                );
                grana_gpu::report(grana_gpu::LostKind::Lost, detail.clone());
                cleanup_lost = Some(detail);
            } else {
                if let Err(predicted) = &caught {
                    grana_log::error!(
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
        plan: Plan,
        cancel: &grana_sync::Cancel,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Volume> {
        let VolumeInput {
            planes,
            width,
            height,
            spacing,
        } = input;
        let depth = planes.len() as u32;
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
        for (index, plane) in planes.iter().enumerate() {
            if plane.len() != area {
                return Err(Error::input(format!(
                    "plane {index} must contain {area} values, found {}",
                    plane.len()
                )));
            }
            if plane.iter().any(|value| !value.is_finite()) {
                return Err(Error::input(
                    "a segmented plane contains a non-finite value",
                ));
            }
        }
        let voxels = (area as u64)
            .checked_mul(u64::from(depth))
            .ok_or_else(|| Error::input("the volume dimensions overflow the address space"))?;
        if voxels > self.voxel_budget() {
            return Err(Error::input(
                "the segmentation region exceeds the prediction budget; narrow the region",
            ));
        }
        let started = Instant::now();
        let normalised = normalize::stack(planes);
        let normalize_ms = millis(started);
        let mut labels = vec![0u32; area * depth as usize];
        let mut offset = 0u32;
        for (index, plane) in normalised.iter().enumerate() {
            if cancel.cancelled() {
                return Err(Error::Cancelled);
            }
            let prediction = self.predict_plane(plane, width, height, plan, cancel)?;
            let mut plane_labels = postprocess::labels(
                &prediction,
                spacing,
                self.settings.foreground_threshold(),
                self.settings.density_threshold(),
            );
            let local = plane_labels
                .iter()
                .copied()
                .max()
                .expect("a segmented plane holds at least one label");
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
                grana_log::info!(
                    target: "grana::segment",
                    normalize_ms,
                    first_plane_ms = millis(started),
                    width,
                    height,
                    planes = depth,
                    "the first segmentation plane finished"
                );
            }
        }
        if depth > 1 {
            crate::stitch::link(
                &mut labels,
                width as usize,
                height as usize,
                depth as usize,
                spacing,
            );
        }
        let mut volume = Volume::new(width, height, depth, labels);
        let mut measure = spacing[0] * spacing[1] * spacing[2];
        if planes.len() == 1 {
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
        plan: Plan,
        cancel: &grana_sync::Cancel,
    ) -> Result<Prediction> {
        let width = width as usize;
        let height = height as usize;
        let area = width * height;
        let mut sums = vec![[0f32; 3]; area];
        let mut counts = vec![0f32; area];
        let mut origins = Vec::new();
        for y in starts(height as u32) {
            for x in starts(width as u32) {
                origins.push((x, y));
            }
        }
        let device = self.resident.model.device().clone();
        for chunk in origins.chunks(plan.batch()) {
            if cancel.cancelled() {
                return Err(Error::Cancelled);
            }
            let mut values = vec![0f32; chunk.len() * SIDE * SIDE];
            for (slot, &(origin_x, origin_y)) in chunk.iter().enumerate() {
                let base = slot * SIDE * SIDE;
                for local_y in 0..SIDE {
                    let source_y = origin_y as usize + local_y;
                    if source_y >= height {
                        continue;
                    }
                    let row = base + local_y * SIDE;
                    let source_row = source_y * width + origin_x as usize;
                    let span = SIDE.min(width - origin_x as usize);
                    values[row..row + span].copy_from_slice(&plane[source_row..source_row + span]);
                }
            }
            let input = Tensor::<4>::from_data(
                TensorData::new(values, vec![chunk.len(), 1, SIDE, SIDE]),
                (&device, self.resident.model.dtype()),
            );
            let output = self.resident.model.forward(input)?;
            let read = readback(output.try_into_vec_as::<f32>())?;
            let tile = 3 * SIDE * SIDE;
            for (slot, &(origin_x, origin_y)) in chunk.iter().enumerate() {
                let values = &read[slot * tile..(slot + 1) * tile];
                for local_y in 0..SIDE {
                    let target_y = origin_y as usize + local_y;
                    if target_y >= height {
                        continue;
                    }
                    let span = SIDE.min(width - origin_x as usize);
                    let target_row = target_y * width + origin_x as usize;
                    for local_x in 0..span {
                        let source = local_x + local_y * SIDE;
                        let target = target_row + local_x;
                        for channel in 0..3 {
                            sums[target][channel] += values[channel * SIDE * SIDE + source];
                        }
                        counts[target] += 1.0;
                    }
                }
            }
        }
        let mut foreground = vec![0f32; area];
        let mut flow_y = vec![0f32; area];
        let mut flow_x = vec![0f32; area];
        for index in 0..area {
            let count = counts[index].max(1.0);
            foreground[index] = sigmoid(sums[index][2] / count);
            flow_y[index] = -sums[index][0] / count;
            flow_x[index] = -sums[index][1] / count;
        }
        Ok(Prediction {
            width,
            height,
            depth: 1,
            channels: [foreground, vec![0f32; area], flow_y, flow_x],
        })
    }
}

fn millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn starts(length: u32) -> Vec<u32> {
    if length <= SIDE as u32 {
        return vec![0];
    }
    let mut positions = vec![0u32];
    loop {
        let last = *positions.last().expect("the first tile starts at zero");
        if last + SIDE as u32 >= length {
            break;
        }
        let next = (last + STRIDE).min(length - SIDE as u32);
        positions.push(next);
        if next + SIDE as u32 >= length {
            break;
        }
    }
    positions
}

fn sigmoid(value: f32) -> f32 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let raised = value.exp();
        raised / (1.0 + raised)
    }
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
