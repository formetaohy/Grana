use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_core::{
    Census, ChannelInfo, Extent, Illumination, Intensity, Level, Measured, Pyramid, Statistics,
    VoxelData, VoxelFormat, VoxelSemantics, name_of, tint_for_name, tint_of,
};

use crate::czi::Error;
use crate::czi::binary::u32_at;
use crate::czi::directory;
use crate::czi::directory::{Compression, PixelType};
use crate::czi::header::{self, Header};
use crate::czi::layout::{Layout, LevelLayout, Plan, PlaneKey, SceneLayout};
use crate::czi::metadata::{self, Metadata};
use crate::czi::plane;
use crate::czi::segment;
use crate::czi::store::Store;

const METADATA_XML_OFFSET: u64 = 256;
const DISPLAY_LIMIT: f32 = 1.5;
const RED: [f32; 3] = [1.0, 0.0, 0.0];
const GREEN: [f32; 3] = [0.0, 1.0, 0.0];
const BLUE: [f32; 3] = [0.0, 0.0, 1.0];

#[derive(Clone, Copy)]
struct View {
    source: u32,
    sample: usize,
    suffix: Option<&'static str>,
    tint: Option<[f32; 3]>,
}

fn expand(pixels: &[PixelType]) -> Vec<View> {
    let mut views = Vec::new();
    for (source, pixel) in pixels.iter().enumerate() {
        let source = source as u32;
        match pixel {
            PixelType::Bgr24 | PixelType::Bgr48 | PixelType::Bgr96Float | PixelType::Bgra32 => {
                for (sample, suffix, tint) in
                    [(2, "Red", RED), (1, "Green", GREEN), (0, "Blue", BLUE)]
                {
                    views.push(View {
                        source,
                        sample,
                        suffix: Some(suffix),
                        tint: Some(tint),
                    });
                }
            }
            PixelType::Gray64ComplexFloat => {
                for (sample, suffix) in [(0, "Real"), (1, "Imaginary")] {
                    views.push(View {
                        source,
                        sample,
                        suffix: Some(suffix),
                        tint: None,
                    });
                }
            }
            PixelType::Bgr192ComplexFloat => {
                for (sample, suffix, tint) in [
                    (4, "Red real", RED),
                    (5, "Red imaginary", RED),
                    (2, "Green real", GREEN),
                    (3, "Green imaginary", GREEN),
                    (0, "Blue real", BLUE),
                    (1, "Blue imaginary", BLUE),
                ] {
                    views.push(View {
                        source,
                        sample,
                        suffix: Some(suffix),
                        tint: Some(tint),
                    });
                }
            }
            _ => views.push(View {
                source,
                sample: 0,
                suffix: None,
                tint: None,
            }),
        }
    }
    views
}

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

pub struct Image {
    path: PathBuf,
    name: String,
    scene: usize,
    scenes: Vec<Scene>,
    layouts: Vec<SceneLayout>,
    views: Vec<View>,
    pyramid: Pyramid,
    store: Store,
    identity: u64,
}

pub(crate) struct Document {
    pub(crate) store: Store,
    pub(crate) metadata: Metadata,
    pub(crate) scenes: Vec<SceneLayout>,
    pub(crate) interval: f32,
}

impl Document {
    pub(crate) fn read(path: &Path) -> Result<Self, Error> {
        let store = Store::open(crate::error::Format::Czi, path)?;
        let header = header::read(&store, path)?;
        let metadata = xml(&store, &header, path)?;
        let entries = directory::read(&store, header.directory, path)?;
        let layout = Layout::of(entries, &metadata, path)?;
        Ok(Self {
            store,
            metadata,
            scenes: layout.scenes,
            interval: layout.interval,
        })
    }

    fn scenes(&self) -> Vec<Scene> {
        self.scenes
            .iter()
            .map(|scene| {
                Scene::new(
                    scene.levels[0].extent,
                    scene.pixels.iter().map(|pixel| pixel.views()).sum(),
                    scene.frames,
                    scene.name.clone(),
                )
            })
            .collect()
    }
}

pub fn scenes(path: &Path) -> Result<Vec<Scene>, Error> {
    Ok(Document::read(path)?.scenes())
}

pub fn scene_count(path: &Path) -> Result<usize, Error> {
    let store = Store::open(crate::error::Format::Czi, path)?;
    let header = header::read(&store, path)?;
    let entries = directory::read(&store, header.directory, path)?;
    crate::czi::layout::scene_count(entries, path)
}

impl Image {
    pub fn open(path: &Path, scene: usize) -> Result<Self, Error> {
        let document = Document::read(path)?;
        let selected = document.scenes.get(scene).ok_or_else(|| {
            crate::error::Error::region(
                crate::error::Format::Czi,
                path,
                format!(
                    "the CZI image holds {} scenes and scene {} was requested",
                    document.scenes.len(),
                    scene + 1
                ),
            )
        })?;
        let identity = document.store.identity();
        let base = &selected.levels[0];
        let metadata = &document.metadata;
        let views = expand(&selected.pixels);
        let mut channels = Vec::with_capacity(views.len());
        for (position, view) in views.iter().enumerate() {
            let index = view.source as usize;
            let pixel = selected.pixels[index];
            let format = pixel.format();
            let color = matches!(
                pixel,
                PixelType::Bgr24 | PixelType::Bgr48 | PixelType::Bgr96Float | PixelType::Bgra32
            );
            let display = metadata.display.get(index);
            let embedded = (!color)
                .then(|| display.and_then(|display| window(display.low, display.high, format)))
                .flatten();
            let sampled = (!color)
                .then(|| {
                    probe(
                        &document.store,
                        path,
                        identity,
                        base,
                        format,
                        view,
                        selected.frames,
                    )
                })
                .transpose()?;
            let source = metadata.channels.get(index);
            let base_name = display
                .and_then(|display| display.name.clone())
                .or_else(|| source.and_then(|channel| channel.name.clone()))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| name_of(index as u32));
            let name = match view.suffix {
                Some(suffix) => format!("{base_name} {suffix}"),
                None => base_name,
            };
            let tint = view.tint.unwrap_or_else(|| {
                source
                    .and_then(|channel| channel.tint)
                    .or_else(|| display.and_then(|display| display.tint))
                    .or_else(|| tint_for_name(&name))
                    .unwrap_or_else(|| tint_of(position as u32))
            });
            let illumination = source.and_then(|channel| {
                Illumination::of_fields([
                    channel.illumination_type.as_deref(),
                    channel.contrast_method.as_deref(),
                    channel.acquisition_mode.as_deref(),
                ])
            });
            let info = if color {
                let range = Intensity::new(0.0, format.display_maximum());
                ChannelInfo::new(
                    name,
                    tint,
                    Statistics::declared(range, VoxelSemantics::Scalar),
                    format,
                )
                .with_window(range)
                .with_color()
            } else {
                let sampled = sampled.expect("a scalar channel was probed");
                match embedded {
                    Some(embedded) => {
                        let noise = sampled.noise_at(embedded.span());
                        ChannelInfo::new(
                            name,
                            tint,
                            Statistics::declared(embedded, VoxelSemantics::Scalar)
                                .with_noise(noise),
                            format,
                        )
                        .with_window(embedded)
                        .with_measured(sampled)
                    }
                    None => ChannelInfo::measured(name, tint, sampled, format),
                }
            };
            channels.push(info.with_illumination(illumination));
        }
        let stored = selected.levels.len();
        let pyramid = Pyramid::new(
            selected
                .levels
                .iter()
                .map(|level| Level::new(level.extent, level.spacing))
                .collect(),
            stored,
            channels,
            selected.frames,
            document.interval,
            selected.calibration,
        );
        let scenes = document.scenes();
        Ok(Self {
            path: path.to_path_buf(),
            name: dataset_name(path),
            scene,
            scenes,
            layouts: document.scenes,
            views,
            pyramid,
            store: document.store,
            identity,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn stamp(&self) -> u64 {
        self.identity
    }

    pub fn scene(&self) -> usize {
        self.scene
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
        let level = &self.levels()[level];
        let channel = u32::try_from(channel).map_err(|_| {
            crate::error::Error::region(
                crate::error::Format::Czi,
                &self.path,
                "the requested channel is out of range",
            )
        })?;
        let format = self.pyramid.channels()[channel as usize].format();
        let view = self.views[channel as usize];
        let request = Request {
            format,
            time,
            channel: view.source,
            sample: view.sample,
            x: &x,
            y: &y,
            z: &z,
        };
        let bytes = region(
            &self.store,
            &self.path,
            self.identity,
            &level.plans,
            &request,
        )?;
        Ok(voxels(format, bytes))
    }

    fn levels(&self) -> &[LevelLayout] {
        &self.layouts[self.scene].levels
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
        if level >= self.levels().len() {
            return Err(crate::error::Error::region(
                crate::error::Format::Czi,
                &self.path,
                "the requested resolution level does not exist",
            ));
        }
        if time >= self.pyramid.frame_count() {
            return Err(crate::error::Error::region(
                crate::error::Format::Czi,
                &self.path,
                "the requested frame does not exist",
            ));
        }
        if channel >= self.pyramid.channel_count() {
            return Err(crate::error::Error::region(
                crate::error::Format::Czi,
                &self.path,
                "the requested channel does not exist",
            ));
        }
        let extent = self.levels()[level].extent;
        let inside = x.start < x.end
            && x.end <= extent.x()
            && y.start < y.end
            && y.end <= extent.y()
            && z.start < z.end
            && z.end <= extent.z();
        if !inside {
            return Err(crate::error::Error::region(
                crate::error::Format::Czi,
                &self.path,
                "the region lies outside the image extent",
            ));
        }
        Ok(())
    }
}

struct Request<'a> {
    format: VoxelFormat,
    time: u32,
    channel: u32,
    sample: usize,
    x: &'a Range<u32>,
    y: &'a Range<u32>,
    z: &'a Range<u32>,
}

fn region(
    store: &Store,
    path: &Path,
    identity: u64,
    plans: &HashMap<PlaneKey, Plan>,
    request: &Request<'_>,
) -> Result<Vec<u8>, Error> {
    let sample = request.format.bytes();
    let width = (request.x.end - request.x.start) as usize;
    let height = (request.y.end - request.y.start) as usize;
    let dimensions = [
        request.x.end - request.x.start,
        request.y.end - request.y.start,
        request.z.end - request.z.start,
    ];
    let voxels = grana_core::voxel_count(dimensions, sample).ok_or_else(|| {
        crate::error::Error::region(
            crate::error::Format::Czi,
            path,
            "the requested region exceeds the voxel budget",
        )
    })?;
    let total = voxels.checked_mul(sample).ok_or_else(|| {
        crate::error::Error::region(
            crate::error::Format::Czi,
            path,
            "the requested region exceeds the voxel budget",
        )
    })?;
    let row = width.checked_mul(sample).ok_or_else(|| {
        crate::error::Error::region(
            crate::error::Format::Czi,
            path,
            "the requested region exceeds the voxel budget",
        )
    })?;
    let mut bytes = vec![0u8; total];
    let mut zstd = crate::zstd::Decoder::new();
    for depth in request.z.clone() {
        let plan = plans
            .get(&(request.time, request.channel, depth))
            .ok_or_else(|| {
                crate::error::Error::region(
                    crate::error::Format::Czi,
                    path,
                    "the CZI image has no such plane",
                )
            })?;
        let target = (depth - request.z.start) as usize * row * height;
        blit(Blit {
            store,
            path,
            identity,
            plan,
            request,
            depth,
            zstd: &mut zstd,
            out: &mut bytes[target..target + row * height],
        })?;
    }
    Ok(bytes)
}

struct Blit<'a> {
    store: &'a Store,
    path: &'a Path,
    identity: u64,
    plan: &'a Plan,
    request: &'a Request<'a>,
    depth: u32,
    zstd: &'a mut crate::zstd::Decoder,
    out: &'a mut [u8],
}

fn blit(stage: Blit<'_>) -> Result<(), Error> {
    let Blit {
        store,
        path,
        identity,
        plan,
        request,
        depth,
        zstd,
        out,
    } = stage;
    let sample = request.format.bytes();
    let width = (request.x.end - request.x.start) as usize;
    let row = width * sample;
    for index in plan.overlapping(request.x.clone(), request.y.clone()) {
        let tile = plan.tile(index);
        let left = request.x.start.max(tile.x);
        let right = request.x.end.min(tile.x + tile.width);
        let top = request.y.start.max(tile.y);
        let bottom = request.y.end.min(tile.y + tile.height);
        if left >= right || top >= bottom {
            continue;
        }
        if depth < tile.plane || depth >= tile.plane + tile.depth {
            continue;
        }
        let held = (depth - tile.plane) as usize;
        let pixel = tile.pixel.bytes();
        let tile_row = tile.width as usize * pixel;
        let origin = held * tile_row * tile.height as usize;
        let samples = samples(store, path, identity, tile, zstd)?;
        let columns = (right - left) as usize * sample;
        let source_columns = (right - left) as usize * pixel;
        let stream = if tile.pixel.components() == 3 && tile.compression == Compression::JpegXr {
            2 - request.sample
        } else {
            request.sample
        };
        let offset = stream * sample;
        for line in top..bottom {
            let source =
                origin + ((line - tile.y) as usize * tile_row + (left - tile.x) as usize * pixel);
            let target = ((line - request.y.start) as usize) * row
                + (left - request.x.start) as usize * sample;
            let row_data = &samples[source..source + source_columns];
            if pixel == sample {
                out[target..target + columns].copy_from_slice(row_data);
            } else {
                for (index, source_pixel) in row_data.chunks_exact(pixel).enumerate() {
                    out[target + index * sample..target + index * sample + sample]
                        .copy_from_slice(&source_pixel[offset..offset + sample]);
                }
            }
        }
    }
    Ok(())
}

fn samples(
    store: &Store,
    path: &Path,
    identity: u64,
    tile: &plane::Tile,
    zstd: &mut crate::zstd::Decoder,
) -> Result<Arc<Vec<u8>>, Error> {
    let cache = crate::czi::cache();
    let key = (identity, tile.position);
    cache.load(key, || plane::samples(store, path, tile, zstd))
}

fn xml(store: &Store, header: &Header, path: &Path) -> Result<Metadata, Error> {
    if header.metadata == 0 {
        return Ok(Metadata::default());
    }
    let segment = segment::read(store, header.metadata, path)?;
    if !segment.is(b"ZISRAWMETADATA") {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Czi,
            path,
            "the file header does not point at a metadata segment",
        ));
    }
    let sizes = store.read(segment.data_offset(), 8)?;
    let size = u32_at(&sizes, 0)
        .and_then(|size| usize::try_from(size).ok())
        .filter(|size| *size > 0)
        .ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Czi,
                path,
                "the metadata segment holds no XML",
            )
        })?;
    let text = store.read(segment.data_offset() + METADATA_XML_OFFSET, size)?;
    metadata::parse(&String::from_utf8_lossy(&text))
        .map_err(|detail| crate::error::Error::metadata(crate::error::Format::Czi, path, detail))
}

fn window(low: Option<f32>, high: Option<f32>, format: VoxelFormat) -> Option<Intensity> {
    let low = low.unwrap_or(0.0);
    let high = high?;
    if !(0.0..=DISPLAY_LIMIT).contains(&low) || !(0.0..=DISPLAY_LIMIT).contains(&high) {
        return None;
    }
    if high <= low {
        return None;
    }
    let top = format.display_maximum();
    Some(Intensity::new(low * top, high * top))
}

fn probe(
    store: &Store,
    path: &Path,
    identity: u64,
    level: &LevelLayout,
    format: VoxelFormat,
    view: &View,
    frames: u32,
) -> Result<Measured, Error> {
    let extent = level.extent;
    let mut census = Census::of(extent, frames.max(1));
    let measured = census.measure(None, |time, ranges| {
        let request = Request {
            format,
            time,
            channel: view.source,
            sample: view.sample,
            x: &ranges[0],
            y: &ranges[1],
            z: &ranges[2],
        };
        region(store, path, identity, &level.plans, &request).map(|bytes| voxels(format, bytes))
    })?;
    Ok(measured)
}

fn voxels(format: VoxelFormat, bytes: Vec<u8>) -> VoxelData {
    VoxelData::reinterpret(format, &bytes)
}

pub fn dataset_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("CZI")
        .to_string()
}
