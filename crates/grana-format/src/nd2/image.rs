use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_volume::{
    Calibration, Census, ChannelInfo, Extent, Illumination, Level, Measured, Pyramid, Spacing,
    VoxelData, VoxelFormat, name_of, tint_of,
};

use crate::nd2::Error;
use crate::nd2::container::Container;
use crate::nd2::lv;
use crate::nd2::meta::{self, Attributes, FrameLayout, LoopKind, PlaneDesc};
use crate::nd2::plane;
use crate::nd2::store::Store;

const RED: [f32; 3] = [1.0, 0.0, 0.0];
const GREEN: [f32; 3] = [0.0, 1.0, 0.0];
const BLUE: [f32; 3] = [0.0, 0.0, 1.0];
const MAX_COMPONENTS: u32 = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    extent: Extent,
    channels: usize,
    frames: u32,
    name: Option<String>,
}

impl Scene {
    fn new(extent: Extent, channels: usize, frames: u32, name: Option<String>) -> Self {
        Self {
            extent,
            channels,
            frames,
            name,
        }
    }

    pub fn extent(&self) -> Extent {
        self.extent
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

#[derive(Clone, Debug)]
struct ViewSpec {
    name: String,
    tint: [f32; 3],
    illumination: Option<Illumination>,
    component: u32,
}

struct Document {
    store: Store,
    format: VoxelFormat,
    compression: i64,
    stride: usize,
    frame_bytes: usize,
    components: u32,
    layout: FrameLayout,
    views: Vec<ViewSpec>,
    frame_chunks: HashMap<u32, u64>,
    scenes: Vec<Scene>,
    extent: Extent,
    spacing: Spacing,
    calibration: Calibration,
    interval: f32,
}

pub struct Image {
    path: PathBuf,
    name: String,
    series: usize,
    scenes: Vec<Scene>,
    pyramid: Pyramid,
    document: Document,
}

pub fn scenes(path: &Path) -> Result<Vec<Scene>, Error> {
    Ok(Document::open(path)?.scenes)
}

pub fn scene_count(path: &Path) -> Result<usize, Error> {
    Ok(Document::open(path)?.scenes.len())
}

pub fn dataset_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("ND2")
        .to_string()
}

impl Document {
    fn open(path: &Path) -> Result<Self, Error> {
        let store = Store::open(path)?;
        let container = Container::open(&store)?;
        let attributes = chunk_value(
            &container,
            &store,
            &["ImageAttributesLV!", "ImageAttributes!"],
        )?
        .ok_or_else(|| Error::metadata(path, "no readable ImageAttributes chunk"))?;
        let attrs =
            Attributes::from_value(&attributes).map_err(|detail| Error::metadata(path, detail))?;
        if !(0..=2).contains(&attrs.compression) {
            return Err(Error::metadata(
                path,
                format!(
                    "ImageAttributes declare the unknown compression {}",
                    attrs.compression
                ),
            ));
        }
        if attrs.width == 0 || attrs.height == 0 || attrs.components == 0 {
            return Err(Error::metadata(
                path,
                "ImageAttributes declare an empty image",
            ));
        }
        let frame_count = if attrs.frame_count == 0 {
            let written = container
                .entries
                .iter()
                .filter(|entry| entry.name.starts_with("ImageDataSeq|"))
                .count();
            u32::try_from(written)
                .map_err(|_| Error::metadata(path, "the file holds too many frames"))?
        } else {
            attrs.frame_count
        };
        let experiment = chunk_value(&container, &store, &["ImageMetadataLV!", "ImageMetadata!"])?;
        let loops = experiment
            .as_ref()
            .map(meta::loops_from_value)
            .unwrap_or_default();
        let layout = FrameLayout::from_loops(&loops, frame_count)
            .map_err(|detail| Error::metadata(path, detail))?;
        let sequence = chunk_value(
            &container,
            &store,
            &["ImageMetadataSeqLV|0!", "ImageMetadataSeq|0!"],
        )?;
        let calibration_chunk = chunk_value(
            &container,
            &store,
            &["ImageCalibrationLV|0!", "ImageCalibration|0!"],
        )?;
        let planes = sequence
            .as_ref()
            .map(meta::planes_from_value)
            .unwrap_or_default();
        let calibration_um = meta::calibration_um(sequence.as_ref(), calibration_chunk.as_ref());
        let format = pixel_format(&attrs).ok_or_else(|| {
            Error::unsupported(
                path,
                format!(
                    "pixel kind {} with {} bits per sample",
                    attrs.pixel_kind, attrs.bits_in_memory
                ),
            )
        })?;
        let samples = channel_samples(&planes, attrs.components, path)?;
        let views = views(&planes, &samples);
        let bytes_per_sample = format.bytes() as u64;
        let row_pixels = u64::from(attrs.width)
            .checked_mul(u64::from(attrs.components))
            .and_then(|samples| samples.checked_mul(bytes_per_sample))
            .ok_or_else(|| Error::metadata(path, "the image row is too large"))?;
        let stride = if attrs.row_bytes == 0 {
            row_pixels
        } else {
            u64::from(attrs.row_bytes)
        };
        if stride < row_pixels {
            return Err(Error::metadata(
                path,
                format!(
                    "the row stride {stride} is smaller than {} pixels of row data",
                    attrs.width
                ),
            ));
        }
        let frame_bytes = stride
            .checked_mul(u64::from(attrs.height))
            .filter(|bytes| *bytes <= u64::from(u32::MAX))
            .and_then(|bytes| usize::try_from(bytes).ok())
            .ok_or_else(|| Error::metadata(path, "a frame is too large"))?;
        let stride = usize::try_from(stride)
            .map_err(|_| Error::metadata(path, "the image row is too large"))?;
        let extent =
            Extent::checked(attrs.width, attrs.height, layout.depth_count).ok_or_else(|| {
                Error::metadata(path, "the image extent is outside the supported range")
            })?;
        let (spacing, calibration) = spacing_of(calibration_um, &loops, layout.depth_count);
        let interval = meta::time_increment_ms(&loops)
            .map(|period| period / 1000.0)
            .and_then(|seconds| {
                let seconds = seconds as f32;
                (seconds.is_finite() && seconds > 0.0).then_some(seconds)
            })
            .unwrap_or(1.0);
        let position_count = layout.position_count.max(1);
        let position_names = loops
            .iter()
            .find(|loop_| loop_.kind == LoopKind::XyPosition)
            .map(|loop_| loop_.position_names.clone())
            .unwrap_or_default();
        let scenes = (0..position_count)
            .map(|position| {
                let name = if position_count > 1 {
                    Some(
                        position_names
                            .get(position as usize)
                            .and_then(|held| held.clone())
                            .unwrap_or_else(|| format!("Position {position}")),
                    )
                } else {
                    None
                };
                Scene::new(extent, views.len(), layout.time_count, name)
            })
            .collect();
        let frame_chunks = container
            .entries
            .iter()
            .filter_map(|entry| {
                let frame = entry
                    .name
                    .strip_prefix("ImageDataSeq|")?
                    .strip_suffix('!')?
                    .parse()
                    .ok()?;
                Some((frame, entry.chunk_offset))
            })
            .collect();
        Ok(Self {
            store,
            format,
            compression: attrs.compression,
            stride,
            frame_bytes,
            components: attrs.components,
            layout,
            views,
            frame_chunks,
            scenes,
            extent,
            spacing,
            calibration,
            interval,
        })
    }

    fn probe(&self, series: usize, view: &ViewSpec) -> Result<Measured, Error> {
        let mut census = Census::of(self.extent, self.layout.time_count);
        census.measure(None, |time, ranges| {
            self.region_bytes(series as u32, time, view.component, &ranges)
                .map(|bytes| VoxelData::reinterpret(self.format, &bytes))
        })
    }

    fn region_bytes(
        &self,
        position: u32,
        time: u32,
        component: u32,
        ranges: &[Range<u32>; 3],
    ) -> Result<Vec<u8>, Error> {
        let path = self.store.path();
        if self.compression != 0 && self.compression != 2 {
            return Err(Error::unsupported(
                path,
                format!(
                    "lossy-compressed frames (eCompression {}) are not supported",
                    self.compression
                ),
            ));
        }
        let sample = self.format.bytes();
        let width = (ranges[0].end - ranges[0].start) as usize;
        let height = (ranges[1].end - ranges[1].start) as usize;
        let dimensions = [
            ranges[0].end - ranges[0].start,
            ranges[1].end - ranges[1].start,
            ranges[2].end - ranges[2].start,
        ];
        let voxels = grana_volume::voxel_count(dimensions, sample)
            .ok_or_else(|| Error::region(path, "the requested region exceeds the voxel budget"))?;
        let total = voxels
            .checked_mul(sample)
            .ok_or_else(|| Error::region(path, "the requested region exceeds the voxel budget"))?;
        let mut bytes = vec![0u8; total];
        let pixel_in = self.components as usize * sample;
        let row_out = width * sample;
        let component_offset = component as usize * sample;
        for (index, depth) in ranges[2].clone().enumerate() {
            let frame = u32::try_from(self.layout.frame_index(position, time, depth))
                .map_err(|_| Error::region(path, "the requested frame lies outside the image"))?;
            let chunk_offset = self.frame_chunks.get(&frame).copied().ok_or_else(|| {
                Error::read(
                    path,
                    format!("frame chunk ImageDataSeq|{frame}! is missing"),
                )
            })?;
            let chunk = plane::frame_chunk(&self.store, chunk_offset, frame)?;
            let target = &mut bytes[index * row_out * height..(index + 1) * row_out * height];
            if self.compression == 0 {
                let decoded = self.decoded_frame(&chunk, frame)?;
                for line in 0..height {
                    let source_y = ranges[1].start as usize + line;
                    let start = source_y * self.stride + ranges[0].start as usize * pixel_in;
                    let row = &decoded[start..start + width * pixel_in];
                    scatter(
                        &mut target[line * row_out..(line + 1) * row_out],
                        row,
                        pixel_in,
                        component_offset,
                        sample,
                    );
                }
            } else {
                let need = 8u64.saturating_add(self.frame_bytes as u64);
                if chunk.data_len < need {
                    return Err(Error::metadata(
                        path,
                        format!(
                            "frame {frame} holds {} bytes and its geometry needs {need}",
                            chunk.data_len
                        ),
                    ));
                }
                if pixel_in == sample {
                    for line in 0..height {
                        let source_y = ranges[1].start as usize + line;
                        let offset = chunk.payload_offset
                            + 8
                            + (source_y * self.stride + ranges[0].start as usize * sample) as u64;
                        self.store
                            .read_into(&mut target[line * row_out..(line + 1) * row_out], offset)?;
                    }
                } else {
                    let decoded = self.raw_frame(&chunk)?;
                    for line in 0..height {
                        let source_y = ranges[1].start as usize + line;
                        let start = source_y * self.stride + ranges[0].start as usize * pixel_in;
                        let row = &decoded[start..start + width * pixel_in];
                        scatter(
                            &mut target[line * row_out..(line + 1) * row_out],
                            row,
                            pixel_in,
                            component_offset,
                            sample,
                        );
                    }
                }
            }
        }
        Ok(bytes)
    }

    fn raw_frame(&self, chunk: &plane::FrameChunk) -> Result<Arc<Vec<u8>>, Error> {
        let store = &self.store;
        let frame_bytes = self.frame_bytes;
        crate::nd2::cache().load((self.store.identity(), chunk.payload_offset), || {
            plane::raw(store, chunk, frame_bytes)
        })
    }

    fn decoded_frame(&self, chunk: &plane::FrameChunk, frame: u32) -> Result<Arc<Vec<u8>>, Error> {
        let store = &self.store;
        let frame_bytes = self.frame_bytes;
        crate::nd2::cache().load((self.store.identity(), chunk.payload_offset), || {
            plane::decoded(store, chunk, frame, frame_bytes)
        })
    }
}

fn scatter(target: &mut [u8], row: &[u8], pixel_in: usize, component_offset: usize, sample: usize) {
    for (pixel, source) in row.chunks_exact(pixel_in).enumerate() {
        let start = component_offset;
        target[pixel * sample..pixel * sample + sample]
            .copy_from_slice(&source[start..start + sample]);
    }
}

fn chunk_value(
    container: &Container,
    store: &Store,
    names: &[&str],
) -> Result<Option<lv::Value>, Error> {
    for name in names {
        let Some(entry) = container.entry(name) else {
            continue;
        };
        let payload = container.payload(store, entry)?;
        let decoded = if crate::nd2::variant::is_xml(&payload) {
            crate::nd2::variant::decode(&payload)
        } else {
            lv::decode(&payload)
        };
        return decoded.map(Some).map_err(|detail| {
            Error::metadata(store.path(), format!("the '{name}' chunk: {detail}"))
        });
    }
    Ok(None)
}

fn pixel_format(attrs: &Attributes) -> Option<VoxelFormat> {
    match (attrs.pixel_kind, attrs.bits_in_memory) {
        (1, 8) => Some(VoxelFormat::U8),
        (1, 16) => Some(VoxelFormat::U16),
        (1, 32) => Some(VoxelFormat::U32),
        (2, 32) => Some(VoxelFormat::F32),
        (2, 64) => Some(VoxelFormat::F64),
        _ => None,
    }
}

fn channel_samples(
    planes: &[PlaneDesc],
    components: u32,
    path: &Path,
) -> Result<Vec<(u32, u32)>, Error> {
    if components > MAX_COMPONENTS {
        return Err(Error::metadata(
            path,
            format!(
                "image attributes declare {components} components per pixel (limit {MAX_COMPONENTS})"
            ),
        ));
    }
    let total: u64 = planes
        .iter()
        .map(|plane| u64::from(plane.component_count))
        .sum();
    if !planes.is_empty() && total == u64::from(components) {
        let mut samples = Vec::with_capacity(planes.len());
        let mut first = 0u32;
        for plane in planes {
            samples.push((first, plane.component_count));
            first = first.saturating_add(plane.component_count);
        }
        return Ok(samples);
    }
    Ok((0..components.max(1))
        .map(|component| (component, 1))
        .collect())
}

fn views(planes: &[PlaneDesc], samples: &[(u32, u32)]) -> Vec<ViewSpec> {
    let mut views = Vec::new();
    for (plane_index, &(first, count)) in samples.iter().enumerate() {
        let plane = planes.get(plane_index);
        let base = plane
            .and_then(|plane| {
                plane
                    .description
                    .clone()
                    .or_else(|| plane.fluorophore.clone())
            })
            .unwrap_or_else(|| name_of(plane_index as u32));
        let illumination =
            plane.and_then(|plane| meta::illumination_of(plane.modality_mask, count));
        if count <= 1 {
            let tint = plane
                .and_then(|plane| plane.color_abgr)
                .map(|color| {
                    [
                        (color & 0xFF) as f32 / 255.0,
                        ((color >> 8) & 0xFF) as f32 / 255.0,
                        ((color >> 16) & 0xFF) as f32 / 255.0,
                    ]
                })
                .unwrap_or_else(|| tint_of(views.len() as u32));
            views.push(ViewSpec {
                name: base,
                tint,
                illumination,
                component: first,
            });
            continue;
        }
        for sample in 0..count {
            let (suffix, tint) = match sample {
                0 => ("Red", RED),
                1 => ("Green", GREEN),
                _ => ("Blue", BLUE),
            };
            let component = if count == 3 {
                first + (2 - sample)
            } else {
                first + sample
            };
            views.push(ViewSpec {
                name: format!("{base} {suffix}"),
                tint,
                illumination,
                component,
            });
        }
    }
    views
}

fn spacing_of(
    calibration_um: Option<f64>,
    loops: &[meta::Loop],
    depth_count: u32,
) -> (Spacing, Calibration) {
    let lateral = calibration_um
        .map(|value| value as f32)
        .filter(|value| value.is_finite() && *value > 0.0);
    let Some(x) = lateral else {
        return (Spacing::new(1.0, 1.0, 1.0), Calibration::Uncalibrated);
    };
    let depth = loops
        .iter()
        .find(|loop_| loop_.kind == LoopKind::ZStack)
        .and_then(|loop_| loop_.z_step_um)
        .map(|value| value as f32)
        .filter(|value| value.is_finite() && *value > 0.0);
    match depth {
        Some(z) => (Spacing::new(x, x, z), Calibration::Recorded),
        None if depth_count > 1 => (Spacing::new(x, x, x), Calibration::Assumed),
        None => (Spacing::new(x, x, x), Calibration::Recorded),
    }
}

impl Image {
    pub fn open(path: &Path, series: usize) -> Result<Self, Error> {
        let document = Document::open(path)?;
        if series >= document.scenes.len() {
            return Err(Error::region(
                path,
                format!(
                    "the ND2 image holds {} scenes and scene {} was requested",
                    document.scenes.len(),
                    series + 1
                ),
            ));
        }
        let mut channels = Vec::with_capacity(document.views.len());
        for view in &document.views {
            let measured = document.probe(series, view)?;
            channels.push(
                ChannelInfo::measured(view.name.clone(), view.tint, measured, document.format)
                    .with_illumination(view.illumination),
            );
        }
        let pyramid = Pyramid::new(
            vec![Level::new(document.extent, document.spacing)],
            1,
            channels,
            document.layout.time_count,
            document.interval,
            document.calibration,
        );
        let name = document.scenes[series]
            .name()
            .map(str::to_string)
            .unwrap_or_else(|| dataset_name(path));
        Ok(Self {
            path: path.to_path_buf(),
            name,
            series,
            scenes: document.scenes.clone(),
            pyramid,
            document,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn stamp(&self) -> u64 {
        self.document.store.identity()
    }

    pub fn scenes(&self) -> &[Scene] {
        &self.scenes
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    pub fn read_region(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        x: Range<u32>,
        y: Range<u32>,
        z: Range<u32>,
    ) -> Result<VoxelData, Error> {
        self.validate(time, level, channel, &x, &y, &z)?;
        let component = self.document.views[channel].component;
        let bytes = self
            .document
            .region_bytes(self.series as u32, time, component, &[x, y, z])?;
        Ok(VoxelData::reinterpret(self.document.format, &bytes))
    }

    fn validate(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        x: &Range<u32>,
        y: &Range<u32>,
        z: &Range<u32>,
    ) -> Result<(), Error> {
        if level >= self.pyramid.level_count() {
            return Err(Error::region(
                &self.path,
                "the requested resolution level does not exist",
            ));
        }
        if time >= self.document.layout.time_count {
            return Err(Error::region(
                &self.path,
                "the requested frame does not exist",
            ));
        }
        if channel >= self.document.views.len() {
            return Err(Error::region(
                &self.path,
                "the requested channel does not exist",
            ));
        }
        let extent = self.document.extent;
        let inside = x.start < x.end
            && x.end <= extent.x()
            && y.start < y.end
            && y.end <= extent.y()
            && z.start < z.end
            && z.end <= extent.z();
        if !inside {
            return Err(Error::region(
                &self.path,
                "the region lies outside the image extent",
            ));
        }
        Ok(())
    }
}
