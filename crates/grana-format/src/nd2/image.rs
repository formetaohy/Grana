use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_core::{
    Calibration, Census, ChannelInfo, Extent, Illumination, Level, Measured, Pyramid, Spacing,
    VoxelData, VoxelFormat, name_of, tint_for_name, tint_of,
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

pub(crate) struct LegacyData {
    pub(crate) codestreams: Vec<(u64, u64)>,
    planes: usize,
    plane_components: Vec<u32>,
    cache: std::sync::Mutex<Option<(usize, Arc<plane::DecodedPlane>)>>,
}

pub(crate) struct Document {
    pub(crate) store: Store,
    pub(crate) format: VoxelFormat,
    pub(crate) compression: i64,
    stride: usize,
    pub(crate) frame_bytes: usize,
    components: u32,
    pub(crate) layout: FrameLayout,
    views: Vec<ViewSpec>,
    pub(crate) frame_chunks: HashMap<u32, u64>,
    pub(crate) scenes: Vec<Scene>,
    pub(crate) extent: Extent,
    pub(crate) spacing: Spacing,
    calibration: Calibration,
    interval: f32,
    pub(crate) legacy: Option<LegacyData>,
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
    pub(crate) fn open(path: &Path) -> Result<Self, Error> {
        let store = Store::open(crate::error::Format::Nd2, path)?;
        if crate::nd2::legacy::is_legacy(&store) {
            return Self::open_legacy(store, path);
        }
        let container = Container::open(&store)?;
        let attributes = chunk_value(
            &container,
            &store,
            &["ImageAttributesLV!", "ImageAttributes!"],
        )?
        .ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                "no readable ImageAttributes chunk",
            )
        })?;
        let attrs = Attributes::from_value(&attributes).map_err(|detail| {
            crate::error::Error::metadata(crate::error::Format::Nd2, path, detail)
        })?;
        if !(0..=2).contains(&attrs.compression) {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                format!(
                    "ImageAttributes declare the unknown compression {}",
                    attrs.compression
                ),
            ));
        }
        if attrs.width == 0 || attrs.height == 0 || attrs.components == 0 {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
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
            u32::try_from(written).map_err(|_| {
                crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "the file holds too many frames",
                )
            })?
        } else {
            attrs.frame_count
        };
        let experiment = chunk_value(&container, &store, &["ImageMetadataLV!", "ImageMetadata!"])?;
        let loops = experiment
            .as_ref()
            .map(meta::loops_from_value)
            .unwrap_or_default();
        let layout = FrameLayout::from_loops(&loops, frame_count).map_err(|detail| {
            crate::error::Error::metadata(crate::error::Format::Nd2, path, detail)
        })?;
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
            crate::error::Error::unsupported(
                crate::error::Format::Nd2,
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
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "the image row is too large",
                )
            })?;
        let stride = if attrs.row_bytes == 0 {
            row_pixels
        } else {
            u64::from(attrs.row_bytes)
        };
        if stride < row_pixels {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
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
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "a frame is too large",
                )
            })?;
        let stride = usize::try_from(stride).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                "the image row is too large",
            )
        })?;
        let extent =
            Extent::checked(attrs.width, attrs.height, layout.depth_count).ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "the image extent is outside the supported range",
                )
            })?;
        let (spacing, calibration) = spacing_of(calibration_um, &loops, layout.depth_count);
        let interval = meta::time_increment_ms(&loops)
            .map(|period| period / 1000.0)
            .and_then(|seconds| {
                let seconds = seconds as f32;
                (seconds.is_finite() && seconds > 0.0).then_some(seconds)
            })
            .unwrap_or(1.0);
        let scenes = scenes_of(extent, views.len(), &layout, &loops);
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
        let mut document = Self {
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
            legacy: None,
        };
        if planes.len() > 1
            && planes.iter().any(|plane| plane.component_count > 1)
            && planes
                .iter()
                .map(|plane| u64::from(plane.component_count))
                .sum::<u64>()
                == u64::from(document.components)
        {
            document.resolve_color_planes(&planes)?;
        }
        Ok(document)
    }

    fn open_legacy(store: Store, path: &Path) -> Result<Self, Error> {
        let parts = crate::nd2::legacy::open(&store)?;
        if parts.width == 0 || parts.height == 0 || parts.components == 0 {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                "the legacy image header declares an empty image",
            ));
        }
        let decode_at = |index: usize| -> Result<plane::DecodedPlane, Error> {
            let (offset, len) = parts.codestreams.get(index).copied().ok_or_else(|| {
                crate::error::Error::read(
                    crate::error::Format::Nd2,
                    path,
                    format!("codestream {index} is missing"),
                )
            })?;
            let len = usize::try_from(len).map_err(|_| {
                crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "a codestream is too large",
                )
            })?;
            let data = store.read(offset, len)?;
            plane::codestream(&data, path)
        };
        let first = decode_at(0)?;
        if first.width != parts.width
            || first.height != parts.height
            || first.components != parts.components
        {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                format!(
                    "the first codestream measures {} by {} with {} components instead of the {} by {} with {} in the header",
                    first.width,
                    first.height,
                    first.components,
                    parts.width,
                    parts.height,
                    parts.components
                ),
            ));
        }
        if parts.bits != 0 && first.bit_depth != parts.bits {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                format!(
                    "the first codestream holds {} bit samples instead of the {} in the header",
                    first.bit_depth, parts.bits
                ),
            ));
        }
        let bit_depth = if parts.bits == 0 {
            first.bit_depth
        } else {
            parts.bits
        };
        let format = match bit_depth {
            8 => VoxelFormat::U8,
            16 => VoxelFormat::U16,
            other => {
                return Err(crate::error::Error::unsupported(
                    crate::error::Format::Nd2,
                    path,
                    format!("legacy samples of {other} bits"),
                ));
            }
        };
        if first.sample_bytes != format.bytes() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                "the first codestream sample width does not match its bit depth",
            ));
        }
        let mut by_tag: HashMap<String, Vec<lv::Value>> = HashMap::new();
        for (tag, payload) in &parts.xml {
            let value = crate::nd2::variant::decode(payload).map_err(|detail| {
                crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    format!("the '{tag}' metadata box: {detail}"),
                )
            })?;
            by_tag.entry(tag.clone()).or_default().push(value);
        }
        let frames = by_tag
            .get("VCAL")
            .map(Vec::len)
            .filter(|count| *count > 0)
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "the legacy ND2 holds no CalibrationSeq boxes",
                )
            })?;
        let vimd = by_tag.get("VIMD").and_then(|values| values.first());
        let mut planes = vimd.map(meta::planes_from_value).unwrap_or_default();
        let planes_count = if planes.is_empty() {
            if parts.codestreams.len() % frames != 0 {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "the legacy codestreams do not divide into frames",
                ));
            }
            let count = parts.codestreams.len() / frames;
            planes = (0..count)
                .map(|_| PlaneDesc {
                    component_count: parts.components,
                    ..PlaneDesc::default()
                })
                .collect();
            count
        } else {
            planes.len()
        };
        if parts.codestreams.len() != frames * planes_count {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                "the legacy codestreams do not match the frames times the planes",
            ));
        }
        let plane_components: Vec<u32> = planes
            .iter()
            .map(|plane| plane.component_count.max(1))
            .collect();
        for (plane, expected) in plane_components.iter().enumerate() {
            let decoded = decode_at(plane)?;
            if decoded.components != *expected
                || decoded.width != parts.width
                || decoded.height != parts.height
                || decoded.bit_depth != bit_depth
            {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    format!(
                        "plane {plane} decodes to {} by {} with {} components at {} bits instead of the declared shape",
                        decoded.width, decoded.height, decoded.components, decoded.bit_depth
                    ),
                ));
            }
        }
        let components: u32 = plane_components.iter().sum();
        if components == 0 || components > MAX_COMPONENTS {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                format!("the legacy image declares {components} components per pixel"),
            ));
        }
        let samples = channel_samples(&planes, components, path)?;
        let views = views(&planes, &samples);
        let loops = by_tag
            .get("AIMD")
            .and_then(|values| values.first())
            .or_else(|| by_tag.get("AIM1").and_then(|values| values.first()))
            .map(meta::loops_from_value)
            .unwrap_or_default();
        let frame_count = u32::try_from(frames).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                "the legacy ND2 holds too many frames",
            )
        })?;
        let layout = FrameLayout::from_loops(&loops, frame_count).map_err(|detail| {
            crate::error::Error::metadata(crate::error::Format::Nd2, path, detail)
        })?;
        let extent =
            Extent::checked(parts.width, parts.height, layout.depth_count).ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "the image extent is outside the supported range",
                )
            })?;
        let calibration_um = by_tag
            .get("ACAL")
            .and_then(|values| values.first())
            .and_then(|value| number_at(lv::unwrap_root(value), "Calibration_11"))
            .or_else(|| {
                by_tag
                    .get("VCAL")
                    .and_then(|values| values.first())
                    .and_then(|value| number_at(lv::unwrap_root(value), "dCalibration"))
            });
        let (spacing, calibration) = spacing_of(calibration_um, &loops, layout.depth_count);
        let interval = meta::time_increment_ms(&loops)
            .map(|period| period / 1000.0)
            .and_then(|seconds| {
                let seconds = seconds as f32;
                (seconds.is_finite() && seconds > 0.0).then_some(seconds)
            })
            .unwrap_or(1.0);
        let scenes = scenes_of(extent, views.len(), &layout, &loops);
        let sample = format.bytes() as u64;
        let stride = u64::from(parts.width)
            .checked_mul(u64::from(components))
            .and_then(|samples| samples.checked_mul(sample))
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "the image row is too large",
                )
            })?;
        let frame_bytes = stride
            .checked_mul(u64::from(parts.height))
            .filter(|bytes| *bytes <= u64::from(u32::MAX))
            .and_then(|bytes| usize::try_from(bytes).ok())
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "a frame is too large",
                )
            })?;
        let stride = usize::try_from(stride).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                "the image row is too large",
            )
        })?;
        Ok(Self {
            store,
            format,
            compression: 0,
            stride,
            frame_bytes,
            components,
            layout,
            views,
            frame_chunks: HashMap::new(),
            scenes,
            extent,
            spacing,
            calibration,
            interval,
            legacy: Some(LegacyData {
                codestreams: parts.codestreams,
                planes: planes_count,
                plane_components,
                cache: std::sync::Mutex::new(None),
            }),
        })
    }

    fn resolve_color_planes(&mut self, planes: &[PlaneDesc]) -> Result<(), Error> {
        let width = self.extent.x();
        let height = self.extent.y();
        let side_x = width.min(256);
        let side_y = height.min(256);
        let x0 = (width - side_x) / 2;
        let y0 = (height - side_y) / 2;
        let ranges = [x0..x0 + side_x, y0..y0 + side_y, 0..1];
        let mean_of = |component: u32| -> Result<f64, Error> {
            let bytes = self.region_bytes(0, 0, component, &ranges)?;
            let data = VoxelData::reinterpret(self.format, &bytes);
            let mut sum = 0.0f64;
            let mut count = 0u64;
            data.for_each_present_wide(None, |value| {
                if value.is_finite() {
                    sum += value;
                    count += 1;
                }
            });
            Ok(if count > 0 { sum / count as f64 } else { 0.0 })
        };
        let mut views = Vec::with_capacity(planes.len());
        let mut first = 0u32;
        for (index, plane) in planes.iter().enumerate() {
            let count = plane.component_count;
            let end = first.saturating_add(count);
            let filter = plane
                .filter
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty());
            let lower_filter = filter.unwrap_or("").to_ascii_lowercase();
            let opt_text = plane
                .optical_config
                .as_deref()
                .map(|text| {
                    let tail = text.rsplit(':').next().unwrap_or(text).trim();
                    tail.to_string()
                })
                .unwrap_or_default();
            let lower_opt = opt_text.to_ascii_lowercase();
            let name = if lower_opt.contains("dic") || lower_filter.contains("dic") {
                "DIC".to_string()
            } else if lower_filter.contains("dapi") || lower_filter.contains("uv-") {
                "DAPI".to_string()
            } else if lower_filter.contains("fitc")
                || lower_filter.contains("gfp")
                || lower_filter.contains("fgp")
            {
                "GFP".to_string()
            } else if lower_filter.contains("texas") {
                "Texas Red".to_string()
            } else if lower_filter.contains("tritc") {
                "TRITC".to_string()
            } else if let Some(filter) = filter {
                filter.to_string()
            } else if !opt_text.is_empty() {
                opt_text.clone()
            } else if let Some(description) =
                plane.description.as_deref().map(str::trim).filter(|text| {
                    !text.is_empty()
                        && planes
                            .iter()
                            .filter(|other| other.description.as_deref() == Some(*text))
                            .count()
                            == 1
                })
            {
                description.to_string()
            } else {
                name_of(index as u32)
            };
            let fluorescence_keyword = [
                "dapi", "fitc", "gfp", "fgp", "texas", "tritc", "cy3", "cy5", "uv-", "alexa", "af5",
            ]
            .iter()
            .any(|word| lower_filter.contains(word) || name.to_ascii_lowercase().contains(word));
            let illumination = if name == "DIC"
                || Illumination::of(&opt_text) == Some(Illumination::Transmitted)
            {
                Some(Illumination::Transmitted)
            } else if fluorescence_keyword {
                Some(Illumination::Fluorescence)
            } else {
                Illumination::of(&name)
            };
            let mut component = first;
            if illumination == Some(Illumination::Transmitted) && count == 3 {
                component = first + 1;
            } else {
                let mut best_mean = f64::NEG_INFINITY;
                for candidate in first..end {
                    let mean = mean_of(candidate)?;
                    if mean > best_mean {
                        best_mean = mean;
                        component = candidate;
                    }
                }
            }
            let tint = tint_for_name(&name).unwrap_or_else(|| {
                plane
                    .color_abgr
                    .filter(|color| color & 0x00ff_ffff != 0x00ff_ffff)
                    .map(|color| {
                        [
                            (color & 0xFF) as f32 / 255.0,
                            ((color >> 8) & 0xFF) as f32 / 255.0,
                            ((color >> 16) & 0xFF) as f32 / 255.0,
                        ]
                    })
                    .unwrap_or_else(|| tint_of(views.len() as u32))
            });
            views.push(ViewSpec {
                name,
                tint,
                illumination,
                component,
            });
            first = end;
        }
        self.views = views;
        for scene in &mut self.scenes {
            scene.channels = self.views.len();
        }
        Ok(())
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
        if self.legacy.is_some() {
            return self.legacy_region_bytes(position, time, component, ranges);
        }
        if self.compression == 1 {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Nd2,
                path,
                "lossy-compressed frames (eCompression 1) use an undocumented codec",
            ));
        }
        if !matches!(self.compression, 0 | 2) {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Nd2,
                path,
                format!(
                    "frames declare the unknown compression {}",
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
        let voxels = grana_core::voxel_count(dimensions, sample).ok_or_else(|| {
            crate::error::Error::region(
                crate::error::Format::Nd2,
                path,
                "the requested region exceeds the voxel budget",
            )
        })?;
        let total = voxels.checked_mul(sample).ok_or_else(|| {
            crate::error::Error::region(
                crate::error::Format::Nd2,
                path,
                "the requested region exceeds the voxel budget",
            )
        })?;
        let mut bytes = vec![0u8; total];
        let pixel_in = self.components as usize * sample;
        let row_out = width * sample;
        let component_offset = component as usize * sample;
        for (index, depth) in ranges[2].clone().enumerate() {
            let frame =
                u32::try_from(self.layout.frame_index(position, time, depth)).map_err(|_| {
                    crate::error::Error::region(
                        crate::error::Format::Nd2,
                        path,
                        "the requested frame lies outside the image",
                    )
                })?;
            let chunk_offset = self.frame_chunks.get(&frame).copied().ok_or_else(|| {
                crate::error::Error::read(
                    crate::error::Format::Nd2,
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
                    return Err(crate::error::Error::metadata(
                        crate::error::Format::Nd2,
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
                    let decoded = self.raw_frame(&chunk, frame)?;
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

    fn raw_frame(&self, chunk: &plane::FrameChunk, frame: u32) -> Result<Arc<Vec<u8>>, Error> {
        let store = &self.store;
        let frame_bytes = self.frame_bytes;
        crate::nd2::cache().load((self.store.identity(), chunk.payload_offset), || {
            plane::raw(store, chunk, frame, frame_bytes)
        })
    }

    fn decoded_frame(&self, chunk: &plane::FrameChunk, frame: u32) -> Result<Arc<Vec<u8>>, Error> {
        let store = &self.store;
        let frame_bytes = self.frame_bytes;
        crate::nd2::cache().load((self.store.identity(), chunk.payload_offset), || {
            plane::decoded(store, chunk, frame, frame_bytes)
        })
    }

    fn legacy_plane(
        &self,
        legacy: &LegacyData,
        index: usize,
        offset: u64,
        len: u64,
    ) -> Result<Arc<plane::DecodedPlane>, Error> {
        if let Some((held, plane)) = legacy
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            && *held == index
        {
            return Ok(Arc::clone(plane));
        }
        let len = usize::try_from(len).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Nd2,
                self.store.path(),
                "a codestream is too large",
            )
        })?;
        let data = self.store.read(offset, len)?;
        let decoded = Arc::new(plane::codestream(&data, self.store.path())?);
        *legacy
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((index, Arc::clone(&decoded)));
        Ok(decoded)
    }

    fn legacy_region_bytes(
        &self,
        position: u32,
        time: u32,
        component: u32,
        ranges: &[Range<u32>; 3],
    ) -> Result<Vec<u8>, Error> {
        let path = self.store.path();
        let legacy = self
            .legacy
            .as_ref()
            .expect("the legacy branch holds legacy frames");
        let mut plane_index = legacy.planes;
        let mut sub = component;
        for (index, count) in legacy.plane_components.iter().enumerate() {
            if sub < *count {
                plane_index = index;
                break;
            }
            sub -= *count;
        }
        if plane_index >= legacy.planes {
            return Err(crate::error::Error::region(
                crate::error::Format::Nd2,
                path,
                "the requested component lies outside the image",
            ));
        }
        let plane_components = legacy.plane_components[plane_index] as usize;
        let sample = self.format.bytes();
        let width = (ranges[0].end - ranges[0].start) as usize;
        let height = (ranges[1].end - ranges[1].start) as usize;
        let dimensions = [
            ranges[0].end - ranges[0].start,
            ranges[1].end - ranges[1].start,
            ranges[2].end - ranges[2].start,
        ];
        let voxels = grana_core::voxel_count(dimensions, sample).ok_or_else(|| {
            crate::error::Error::region(
                crate::error::Format::Nd2,
                path,
                "the requested region exceeds the voxel budget",
            )
        })?;
        let total = voxels.checked_mul(sample).ok_or_else(|| {
            crate::error::Error::region(
                crate::error::Format::Nd2,
                path,
                "the requested region exceeds the voxel budget",
            )
        })?;
        let mut bytes = vec![0u8; total];
        let pixel_in = plane_components * sample;
        let row_out = width * sample;
        let component_offset = sub as usize * sample;
        let packed_stride = self.extent.x() as usize * pixel_in;
        for (index, depth) in ranges[2].clone().enumerate() {
            let frame = self.layout.frame_index(position, time, depth) as usize;
            let codestream = frame * legacy.planes + plane_index;
            let (offset, len) = legacy.codestreams.get(codestream).copied().ok_or_else(|| {
                crate::error::Error::read(
                    crate::error::Format::Nd2,
                    path,
                    format!("codestream {codestream} is missing"),
                )
            })?;
            let decoded = self.legacy_plane(legacy, codestream, offset, len)?;
            if decoded.width != self.extent.x()
                || decoded.height != self.extent.y()
                || decoded.components as usize != plane_components
                || decoded.sample_bytes != sample
            {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    format!(
                        "codestream {codestream} decodes to {} by {} with {} components instead of the declared shape",
                        decoded.width, decoded.height, decoded.components
                    ),
                ));
            }
            let target = &mut bytes[index * row_out * height..(index + 1) * row_out * height];
            for line in 0..height {
                let source_y = ranges[1].start as usize + line;
                let start = source_y * packed_stride + ranges[0].start as usize * pixel_in;
                let row = &decoded.data[start..start + width * pixel_in];
                scatter(
                    &mut target[line * row_out..(line + 1) * row_out],
                    row,
                    pixel_in,
                    component_offset,
                    sample,
                );
            }
        }
        Ok(bytes)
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
            crate::error::Error::metadata(
                crate::error::Format::Nd2,
                store.path(),
                format!("the '{name}' chunk: {detail}"),
            )
        });
    }
    Ok(None)
}

fn scenes_of(
    extent: Extent,
    view_count: usize,
    layout: &FrameLayout,
    loops: &[meta::Loop],
) -> Vec<Scene> {
    let position_count = layout.position_count.max(1);
    let position_names = loops
        .iter()
        .find(|loop_| loop_.kind == LoopKind::XyPosition)
        .map(|loop_| loop_.position_names.clone())
        .unwrap_or_default();
    (0..position_count)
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
            Scene::new(extent, view_count, layout.time_count, name)
        })
        .collect()
}

fn number_at(value: &lv::Value, key: &str) -> Option<f64> {
    value.get(key).and_then(|held| {
        held.as_f64()
            .or_else(|| held.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

fn pixel_format(attrs: &Attributes) -> Option<VoxelFormat> {
    match (attrs.pixel_kind, attrs.bits_in_memory) {
        (0, 8) => Some(VoxelFormat::I8),
        (0, 16) => Some(VoxelFormat::I16),
        (0, 32) => Some(VoxelFormat::I32),
        (0, 64) => Some(VoxelFormat::I64),
        (1, 8) => Some(VoxelFormat::U8),
        (1, 16) => Some(VoxelFormat::U16),
        (1, 32) => Some(VoxelFormat::U32),
        (1, 64) => Some(VoxelFormat::U64),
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
        return Err(crate::error::Error::metadata(
            crate::error::Format::Nd2,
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
            return Err(crate::error::Error::region(
                crate::error::Format::Nd2,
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
            return Err(crate::error::Error::region(
                crate::error::Format::Nd2,
                &self.path,
                "the requested resolution level does not exist",
            ));
        }
        if time >= self.document.layout.time_count {
            return Err(crate::error::Error::region(
                crate::error::Format::Nd2,
                &self.path,
                "the requested frame does not exist",
            ));
        }
        if channel >= self.document.views.len() {
            return Err(crate::error::Error::region(
                crate::error::Format::Nd2,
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
            return Err(crate::error::Error::region(
                crate::error::Format::Nd2,
                &self.path,
                "the region lies outside the image extent",
            ));
        }
        Ok(())
    }
}
