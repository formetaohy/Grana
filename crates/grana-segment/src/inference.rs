use std::path::Path;
use std::sync::Arc;

use burn::prelude::*;
use burn::tensor::TensorData;
use burn::tensor::TensorReadError;

use crate::Result;
use crate::cache;
use crate::error::Error;
use crate::model::Model;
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

pub struct Segmenter {
    model: Arc<Model>,
    settings: Settings,
}

impl Segmenter {
    pub fn open(path: &Path, settings: Settings) -> Result<Self> {
        Ok(Self {
            model: cache::acquire(path)?,
            settings,
        })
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

    pub fn plan(&self, depth: u32, spare: u64) -> Result<Plan> {
        Plan::of(self.model.weights(), depth as usize, spare)
    }

    pub fn segment(
        &self,
        planes: &[Vec<f32>],
        width: u32,
        height: u32,
        spacing: [f64; 3],
        plan: Plan,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Volume> {
        if let Some(report) = grana_gpu::health() {
            return Err(Error::device(report.detail));
        }
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run(planes, width, height, spacing, plan, progress)
        }));
        let cleanup = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.model.device().memory_cleanup();
        }));
        let mut cleanup_lost: Option<String> = None;
        if let Err(payload) = cleanup {
            if crate::device::dead(self.model.device()) {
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
                if crate::device::dead(self.model.device()) {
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
        planes: &[Vec<f32>],
        width: u32,
        height: u32,
        spacing: [f64; 3],
        plan: Plan,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Volume> {
        let depth = planes.len() as u32;
        if width == 0 || height == 0 || depth == 0 {
            return Err(Error::input(
                "a segmented volume needs a positive width, height and depth",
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
        let normalised = normalize::stack(planes);
        let mut labels = vec![0u32; area * depth as usize];
        let mut offset = 0u32;
        for (index, plane) in normalised.iter().enumerate() {
            let prediction = self.predict_plane(plane, width, height, plan)?;
            let mut plane_labels = postprocess::labels(
                &prediction,
                spacing,
                self.settings.foreground_threshold(),
                self.settings.density_threshold(),
            );
            let mut highest = 0u32;
            for value in &mut plane_labels {
                if *value > 0 {
                    *value += offset;
                    highest = highest.max(*value);
                }
            }
            offset = highest;
            labels[index * area..(index + 1) * area].copy_from_slice(&plane_labels);
            progress(index + 1);
        }
        if depth > 1 {
            stitch(&mut labels, area, depth as usize);
        }
        let mut volume = Volume::new(width, height, depth, labels);
        volume.renumber();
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
        let device = self.model.device().clone();
        for chunk in origins.chunks(plan.batch()) {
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
                &device,
            );
            let output = self.model.forward(input)?;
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

fn stitch(labels: &mut [u32], area: usize, depth: usize) {
    let maximum = labels.iter().copied().max().unwrap_or(0) as usize;
    if maximum == 0 {
        return;
    }
    let mut parent: Vec<u32> = (0..=maximum as u32).collect();
    fn root(parent: &mut [u32], mut label: u32) -> u32 {
        while parent[label as usize] != label {
            let next = parent[label as usize];
            parent[label as usize] = parent[next as usize];
            label = next;
        }
        label
    }
    for slice in 0..depth - 1 {
        let lower = &labels[slice * area..(slice + 1) * area];
        let upper = &labels[(slice + 1) * area..(slice + 2) * area];
        let mut areas: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
        for value in lower.iter().chain(upper) {
            if *value > 0 {
                *areas.entry(*value).or_insert(0) += 1;
            }
        }
        let mut overlaps: std::collections::HashMap<(u32, u32), usize> =
            std::collections::HashMap::new();
        for (first, second) in lower.iter().zip(upper) {
            if *first > 0 && *second > 0 && first != second {
                *overlaps.entry((*first, *second)).or_insert(0) += 1;
            }
        }
        for ((first, second), overlap) in overlaps {
            let first_area = areas[&first];
            let second_area = areas[&second];
            if overlap * 2 >= first_area.min(second_area) {
                let (left, right) = (root(&mut parent, first), root(&mut parent, second));
                if left != right {
                    let (keep, drop) = (left.min(right), left.max(right));
                    parent[drop as usize] = keep;
                }
            }
        }
    }
    for value in labels.iter_mut() {
        if *value > 0 {
            *value = root(&mut parent, *value);
        }
    }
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

#[cfg(test)]
mod tests {
    use super::stitch;

    fn plane(rows: &[&str], id: u32) -> Vec<u32> {
        rows.iter()
            .flat_map(|row| {
                row.chars()
                    .map(move |cell| if cell == '#' { id } else { 0 })
            })
            .collect()
    }

    #[test]
    fn an_object_spanning_planes_keeps_one_label() {
        let mut labels = plane(&["##..", "##..", "....", "...."], 1);
        labels.extend(plane(&[".##.", ".##.", "....", "...."], 2));
        labels.extend(plane(&["....", "....", "..##", "..##"], 3));
        stitch(&mut labels, 16, 3);
        let first = &labels[0..16];
        let second = &labels[16..32];
        let third = &labels[32..48];
        assert_eq!(
            first[0], second[5],
            "the shifted cross-section stays one object"
        );
        assert_ne!(first[0], third[10], "the distant object stays separate");
        assert_eq!(third[10], third[15]);
    }

    #[test]
    fn a_minority_overlap_does_not_merge_stacked_objects() {
        let mut labels = plane(&["####", "....", "....", "...."], 1);
        labels.extend(plane(&["...#", "...#", "...#", "...#"], 2));
        stitch(&mut labels, 16, 2);
        assert_ne!(
            labels[3],
            labels[16 + 3],
            "a corner touch is not the same object"
        );
    }
}
