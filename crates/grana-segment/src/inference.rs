use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use burn::prelude::*;
use burn::tensor::TensorData;
use burn::tensor::TensorReadError;
use burn::tensor::module::interpolate;
use burn::tensor::ops::{InterpolateMode, InterpolateOptions};

use crate::Result;
use crate::cache;
use crate::error::Error;
use crate::model::Model;
use crate::normalize;
use crate::plan::{Plan, SIDE};
use crate::postprocess::{self, Prediction};
use crate::settings::Settings;
use crate::volume::Volume;

const TILING_THRESHOLD: u32 = SIDE as u32;
const TILE: u32 = 768;
const HALO: u32 = 128;
const SLAB: u32 = 8;
const CONTEXT: [u32; 3] = [HALO, HALO, SLAB];
const PREDICTION_BYTES_PER_VOXEL: u64 = (CHANNELS * size_of::<f32>()) as u64;
const PREDICTION_BUDGET: u64 = 2 << 30;
const CHANNELS: usize = 4;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STANDARD_DEVIATION: [f32; 3] = [0.229, 0.224, 0.225];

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
        CONTEXT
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
            self.predict(planes, width, height, plan, progress)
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
        let prediction = match caught {
            Ok(Ok(prediction)) => prediction,
            Ok(Err(error)) => {
                if matches!(error, Error::Device { .. }) {
                    return Err(error);
                }
                if crate::device::dead(self.model.device()) {
                    return Err(Error::device_lost(format!(
                        "the segmentation device was lost: {error}"
                    )));
                }
                return Err(error);
            }
            Err(payload) => {
                if crate::device::dead(self.model.device()) {
                    return Err(Error::device_lost(format!(
                        "the segmentation device was lost: {}",
                        crate::device::describe(payload.as_ref())
                    )));
                }
                std::panic::resume_unwind(payload);
            }
        };
        if let Some(detail) = cleanup_lost {
            return Err(Error::device_lost(detail));
        }
        let labels = postprocess::labels(
            &prediction,
            spacing,
            self.settings.foreground_threshold(),
            self.settings.density_threshold(),
        );
        drop(prediction);
        let mut volume = Volume::new(width, height, planes.len() as u32, labels);
        let mut measure = spacing[0] * spacing[1] * spacing[2];
        if planes.len() == 1 {
            measure /= spacing[2];
        }
        volume.retain_above(self.settings.minimum_voxel_count(measure));
        Ok(volume)
    }

    fn predict(
        &self,
        planes: &[Vec<f32>],
        width: u32,
        height: u32,
        plan: Plan,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Prediction> {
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
        let voxels = usize::try_from(voxels)
            .map_err(|_| Error::input("the volume dimensions overflow the address space"))?;
        let mut channels = std::array::from_fn(|_| vec![0f32; voxels]);
        let tiled = width > TILING_THRESHOLD || height > TILING_THRESHOLD;
        let x_blocks = if tiled {
            blocking(width, TILE, HALO)
        } else {
            vec![whole(width)]
        };
        let y_blocks = if tiled {
            blocking(height, TILE, HALO)
        } else {
            vec![whole(height)]
        };
        let tiles = (x_blocks.len() * y_blocks.len()).max(1);
        let emitted = Cell::new(0usize);
        for y in &y_blocks {
            for x in &x_blocks {
                self.infer(
                    planes,
                    [width, height, depth],
                    [*x, *y],
                    plan,
                    &mut channels,
                    &mut || {
                        emitted.set(emitted.get() + 1);
                        progress((emitted.get() / tiles).min(depth as usize));
                    },
                )?;
            }
        }
        progress(depth as usize);
        Ok(Prediction {
            width: width as usize,
            height: height as usize,
            depth: depth as usize,
            channels,
        })
    }

    fn infer(
        &self,
        planes: &[Vec<f32>],
        shape: [u32; 3],
        blocks: [Block; 2],
        plan: Plan,
        channels: &mut [Vec<f32>; CHANNELS],
        slice_done: &mut dyn FnMut(),
    ) -> Result<()> {
        let [x, y] = blocks;
        let [width, height, depth] = shape;
        let tile_width = x.extent + 2 * x.halo;
        let tile_height = y.extent + 2 * y.halo;
        let tile_area = tile_width as usize * tile_height as usize;
        let (resized_height, resized_width) =
            resized_shape(tile_height as usize, tile_width as usize);
        let device = self.model.device().clone();
        let mean =
            Tensor::<4>::from_data(TensorData::new(MEAN.to_vec(), vec![1, 3, 1, 1]), &device);
        let deviation = Tensor::<4>::from_data(
            TensorData::new(STANDARD_DEVIATION.to_vec(), vec![1, 3, 1, 1]),
            &device,
        );

        let cache = RefCell::new(FeatureCache {
            encoded: VecDeque::new(),
            frontier: 0,
        });
        let encode = |slice: usize| -> Result<Tensor<4>> {
            let plane = &planes[slice];
            let mut values = Vec::with_capacity(tile_area);
            for local_y in 0..tile_height {
                let source_y = reflect(
                    y.start as isize + local_y as isize - y.halo as isize,
                    height as usize,
                );
                let row = source_y * width as usize;
                for local_x in 0..tile_width {
                    let source_x = reflect(
                        x.start as isize + local_x as isize - x.halo as isize,
                        width as usize,
                    );
                    values.push(plane[row + source_x]);
                }
            }
            let values = normalize::plane(&values);
            let tensor = Tensor::<4>::from_data(
                TensorData::new(
                    values,
                    vec![1, 1, tile_height as usize, tile_width as usize],
                ),
                &device,
            );
            let resized = interpolate(
                tensor,
                InterpolateOptions::new(InterpolateMode::Bilinear)
                    .with_align_corners(false)
                    .with_output_size([resized_height, resized_width]),
            );
            let rgb = Tensor::cat(vec![resized; 3], 1);
            let normalised = (rgb - mean.clone()) / deviation.clone();
            let padded = normalised.pad(
                [
                    (0, 0),
                    (0, 0),
                    (0, SIDE - resized_height),
                    (0, SIDE - resized_width),
                ],
                burn::tensor::ops::PadMode::Constant(0.0),
            );
            self.model.encode(padded, plan.queries())
        };

        let features = |range: Range<usize>| -> Result<Tensor<5>> {
            let mut cache = cache.borrow_mut();
            while cache.frontier < range.end {
                let feature = encode(cache.frontier)?;
                cache.encoded.push_back(feature);
                cache.frontier += 1;
            }
            cache.evict(range.start);
            cache.window(range)
        };

        let copy = Copy {
            width: width as usize,
            height: height as usize,
            tile_width: tile_width as usize,
            tile_area,
            x_start: x.start as usize,
            y_start: y.start as usize,
            x_inner: x.inner as usize,
            y_inner: y.inner as usize,
            x_halo: x.halo as usize,
            y_halo: y.halo as usize,
        };
        self.model.decode(
            &features,
            depth as usize,
            plan.splits(),
            &mut |start: usize, slices: Tensor<5>| {
                let count = slices.dims()[2];
                let flattened = slices
                    .reshape([1, CHANNELS, count, SIDE, SIDE])
                    .permute([0, 2, 1, 3, 4])
                    .reshape([count, CHANNELS, SIDE, SIDE])
                    .narrow(2, 0, resized_height)
                    .narrow(3, 0, resized_width);
                let resized = interpolate(
                    flattened,
                    InterpolateOptions::new(InterpolateMode::Bilinear)
                        .with_align_corners(false)
                        .with_output_size([tile_height as usize, tile_width as usize]),
                );
                let values = readback(resized.try_into_vec_as::<f32>())?;
                let plane = CHANNELS * tile_height as usize * tile_width as usize;
                for index in 0..count {
                    copy.planes(
                        channels,
                        start + index,
                        &values[index * plane..(index + 1) * plane],
                    );
                    slice_done();
                }
                Ok(())
            },
        )?;
        Ok(())
    }
}

struct FeatureCache {
    encoded: VecDeque<Tensor<4>>,
    frontier: usize,
}

impl FeatureCache {
    fn evict(&mut self, keep_from: usize) {
        while self.frontier - self.encoded.len() < keep_from && !self.encoded.is_empty() {
            self.encoded.pop_front();
        }
    }

    fn window(&self, range: Range<usize>) -> Result<Tensor<5>> {
        let start = self.frontier - self.encoded.len();
        let mut pieces = Vec::with_capacity(range.end - range.start);
        for slice in range {
            let index = slice.checked_sub(start).ok_or_else(|| {
                Error::inference("the feature window lost a slice it still needs")
            })?;
            let feature = self.encoded.get(index).ok_or_else(|| {
                Error::inference("the feature window lost a slice it still needs")
            })?;
            let [batch, feature_channels, feature_height, feature_width] = feature.dims();
            pieces.push(feature.clone().reshape([
                batch,
                feature_channels,
                1,
                feature_height,
                feature_width,
            ]));
        }
        Ok(Tensor::cat(pieces, 2))
    }
}

struct Copy {
    width: usize,
    height: usize,
    tile_width: usize,
    tile_area: usize,
    x_start: usize,
    y_start: usize,
    x_inner: usize,
    y_inner: usize,
    x_halo: usize,
    y_halo: usize,
}

impl Copy {
    fn planes(&self, channels: &mut [Vec<f32>; CHANNELS], index: usize, values: &[f32]) {
        for channel in 0..CHANNELS {
            let source = &values[channel * self.tile_area..(channel + 1) * self.tile_area];
            for local_y in 0..self.y_inner {
                let source_row = (local_y + self.y_halo) * self.tile_width + self.x_halo;
                let target_y = self.y_start + local_y;
                let target = self.x_start + self.width * (target_y + self.height * index);
                channels[channel][target..target + self.x_inner]
                    .copy_from_slice(&source[source_row..source_row + self.x_inner]);
            }
        }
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

#[derive(Clone, Copy)]
struct Block {
    start: u32,
    inner: u32,
    extent: u32,
    halo: u32,
}

fn whole(length: u32) -> Block {
    Block {
        start: 0,
        inner: length,
        extent: length,
        halo: 0,
    }
}

fn blocking(length: u32, tile: u32, halo: u32) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut start = 0;
    while start < length {
        let inner = tile.min(length - start);
        blocks.push(Block {
            start,
            inner,
            extent: tile,
            halo,
        });
        start += tile;
    }
    blocks
}

fn reflect(index: isize, length: usize) -> usize {
    if length == 1 {
        return 0;
    }
    let length = length as isize;
    let period = 2 * (length - 1);
    let mut value = index.rem_euclid(period);
    if value >= length {
        value = period - value;
    }
    value as usize
}

fn resized_shape(height: usize, width: usize) -> (usize, usize) {
    let scale = SIDE as f64 / height.max(width) as f64;
    (
        (height as f64 * scale + 0.5) as usize,
        (width as f64 * scale + 0.5) as usize,
    )
}
