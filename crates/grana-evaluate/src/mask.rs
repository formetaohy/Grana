use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use grana_core::VoxelData;
use grana_image::{Image, Source};
use grana_warp::Warp;

use crate::error::Error;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    extent: [u32; 3],
    labels: Vec<u32>,
}

impl Mask {
    pub fn new(extent: [u32; 3], labels: Vec<u32>) -> Self {
        let count = extent
            .iter()
            .try_fold(1usize, |held, side| held.checked_mul(*side as usize))
            .expect("a mask extent fits the addressable labels");
        assert_eq!(
            labels.len(),
            count,
            "a mask holds one label per voxel of its extent"
        );
        Self { extent, labels }
    }

    pub fn extent(&self) -> [u32; 3] {
        self.extent
    }

    pub fn width(&self) -> u32 {
        self.extent[0]
    }

    pub fn height(&self) -> u32 {
        self.extent[1]
    }

    pub fn depth(&self) -> u32 {
        self.extent[2]
    }

    pub fn labels(&self) -> &[u32] {
        &self.labels
    }

    pub fn objects(&self) -> usize {
        let mut ids: Vec<u32> = self
            .labels
            .iter()
            .copied()
            .filter(|label| *label != 0)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len()
    }

    pub(crate) fn areas(&self) -> HashMap<u32, u64> {
        let mut areas = HashMap::new();
        for label in &self.labels {
            if *label != 0 {
                *areas.entry(*label).or_insert(0) += 1;
            }
        }
        areas
    }

    pub(crate) fn plane(&self, index: u32) -> Self {
        let [width, height, depth] = self.extent;
        assert!(index < depth, "a mask plane lies inside its depth");
        let stride = width as usize * height as usize;
        let start = stride * index as usize;
        Self {
            extent: [width, height, 1],
            labels: self.labels[start..start + stride].to_vec(),
        }
    }
}

pub fn open(path: &Path, label: Option<&str>) -> Result<Vec<Mask>, Error> {
    open_at(path, label, None)
}

pub fn open_at(
    path: &Path,
    label: Option<&str>,
    extent: Option<[u32; 3]>,
) -> Result<Vec<Mask>, Error> {
    if path.is_dir() {
        return open_store(path, label, extent);
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => Ok(vec![png_mask(path)?]),
        "tif" | "tiff" => open_tiff(path),
        _ => Err(Error::Unsupported {
            path: path.display().to_string(),
            detail: "mask inputs are png, tif, tiff, or an OME-Zarr label store".to_string(),
        }),
    }
}

pub(crate) fn open_single(path: &Path) -> Result<Mask, Error> {
    let mut masks = open(path, None)?;
    if masks.len() != 1 {
        return Err(Error::Invalid {
            detail: format!(
                "{} holds {} frames where a single mask is expected",
                path.display(),
                masks.len()
            ),
        });
    }
    Ok(masks.remove(0))
}

fn open_store(
    path: &Path,
    label: Option<&str>,
    extent: Option<[u32; 3]>,
) -> Result<Vec<Mask>, Error> {
    let source = Source::file_series(path.to_path_buf(), 0);
    let labels = match Image::open_stored_with_cache(&source, None) {
        Ok(image) => {
            let labels = image.labels().map_err(|error| Error::Read {
                path: path.display().to_string(),
                detail: error.to_string(),
            })?;
            if labels.images().is_empty() {
                grana_image::Labels::read_archive(path).map_err(|error| Error::Read {
                    path: path.display().to_string(),
                    detail: error.to_string(),
                })?
            } else {
                labels
            }
        }
        Err(_) => grana_image::Labels::read_archive(path).map_err(|error| Error::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?,
    };
    let chosen = match label {
        Some(name) => labels.get(name).ok_or_else(|| Error::Invalid {
            detail: format!(
                "{} holds no label image named {name}; available: {}",
                path.display(),
                labels.names().collect::<Vec<_>>().join(", ")
            ),
        })?,
        None => {
            let images = labels.images();
            if images.len() == 1 {
                &images[0]
            } else {
                return Err(Error::Invalid {
                    detail: format!(
                        "{} holds {} label images; pass --label with one of: {}",
                        path.display(),
                        images.len(),
                        labels.names().collect::<Vec<_>>().join(", ")
                    ),
                });
            }
        }
    };
    let index = extent
        .and_then(|extent| {
            (0..chosen.level_count()).find(|index| {
                chosen
                    .level(*index)
                    .map(|level| {
                        let size = level.extent();
                        [size.x(), size.y(), size.z()] == extent
                    })
                    .unwrap_or(false)
            })
        })
        .unwrap_or(0);
    let level = chosen.level(index).ok_or_else(|| Error::Invalid {
        detail: format!("{} has no full-resolution label level", path.display()),
    })?;
    let extent = level.extent();
    let extent = [extent.x(), extent.y(), extent.z()];
    let frames = chosen.frames();
    let mut masks = Vec::with_capacity(frames as usize);
    for time in 0..frames {
        let ranges = [0..extent[0], 0..extent[1], 0..extent[2]];
        let labels = chosen
            .read(time, index, &ranges, [0, 0, 0])
            .map_err(|error| Error::Read {
                path: path.display().to_string(),
                detail: error.to_string(),
            })?;
        masks.push(Mask::new(extent, labels));
    }
    Ok(masks)
}

fn open_tiff(path: &Path) -> Result<Vec<Mask>, Error> {
    let source = Source::file_series(path.to_path_buf(), 0);
    let image = Image::open_stored_with_cache(&source, None).map_err(|error| Error::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    if image.pyramid().channel_count() != 1 {
        return Err(Error::Unsupported {
            path: path.display().to_string(),
            detail: format!(
                "a mask holds one channel, the image holds {}",
                image.pyramid().channel_count()
            ),
        });
    }
    let level = image.pyramid().level(0);
    let extent = level.extent();
    let sizes = [extent.x(), extent.y(), extent.z()];
    let ranges = [0..sizes[0], 0..sizes[1], 0..sizes[2]];
    let frames = image.pyramid().frame_count();
    let mut masks = Vec::with_capacity(frames as usize);
    for time in 0..frames {
        let data = image
            .read_region(time, 0, 0, &ranges, &Warp::IDENTITY)
            .map_err(|error| Error::Read {
                path: path.display().to_string(),
                detail: error.to_string(),
            })?;
        masks.push(Mask::new(sizes, labels_of(path, &data)?));
    }
    Ok(masks)
}

fn labels_of(path: &Path, data: &VoxelData) -> Result<Vec<u32>, Error> {
    fn collect<T: Copy>(
        path: &Path,
        values: &[T],
        convert: impl Fn(T) -> Option<u32>,
    ) -> Result<Vec<u32>, Error> {
        values
            .iter()
            .map(|value| {
                convert(*value).ok_or_else(|| Error::Unsupported {
                    path: path.display().to_string(),
                    detail: "a label mask stores non-negative integer labels".to_string(),
                })
            })
            .collect()
    }
    match data {
        VoxelData::U8(values) => Ok(values.iter().map(|value| u32::from(*value)).collect()),
        VoxelData::U16(values) => Ok(values.iter().map(|value| u32::from(*value)).collect()),
        VoxelData::U32(values) => Ok(values.clone()),
        VoxelData::U64(values) => collect(path, values, |value| u32::try_from(value).ok()),
        VoxelData::I8(values) => collect(path, values, |value| u32::try_from(value).ok()),
        VoxelData::I16(values) => collect(path, values, |value| u32::try_from(value).ok()),
        VoxelData::I32(values) => collect(path, values, |value| u32::try_from(value).ok()),
        VoxelData::I64(values) => collect(path, values, |value| u32::try_from(value).ok()),
        VoxelData::F32(values) => collect(path, values, |value| {
            let rounded = value.round();
            (value.is_finite()
                && value >= 0.0
                && (value - rounded).abs() <= f32::EPSILON * rounded.abs().max(1.0)
                && rounded <= u32::MAX as f32)
                .then_some(rounded as u32)
        }),
        VoxelData::F64(values) => collect(path, values, |value| {
            let rounded = value.round();
            (value.is_finite()
                && value >= 0.0
                && (value - rounded).abs() <= f64::EPSILON * rounded.abs().max(1.0)
                && rounded <= f64::from(u32::MAX))
            .then_some(rounded as u32)
        }),
    }
}

fn png_mask(path: &Path) -> Result<Mask, Error> {
    let file = File::open(path).map_err(|error| Error::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    let decoder = png::Decoder::new(BufReader::new(file));
    let mut reader = decoder.read_info().map_err(|error| Error::Decode {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut buffer = vec![
        0;
        reader.output_buffer_size().ok_or_else(|| Error::Decode {
            path: path.display().to_string(),
            detail: "the PNG dimensions overflow the addressable buffer".to_string(),
        })?
    ];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|error| Error::Decode {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
    buffer.truncate(info.buffer_size());
    let width = info.width;
    let height = info.height;
    let depth = info.bit_depth as usize;
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Indexed => 1,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
    };
    let row_bytes = (width as usize * channels * depth).div_ceil(8);
    let sample = |x: u32, y: u32, channel: usize| -> u32 {
        let row = &buffer[y as usize * row_bytes..(y as usize + 1) * row_bytes];
        let bit = ((x as usize * channels + channel) * depth) as usize;
        if depth == 16 {
            let at = bit / 8;
            u32::from(u16::from_be_bytes([row[at], row[at + 1]]))
        } else if depth == 8 {
            u32::from(row[bit / 8])
        } else {
            let shift = 8 - depth - (bit % 8);
            (u32::from(row[bit / 8]) >> shift) & ((1 << depth) as u32 - 1)
        }
    };
    let extent = [width, height, 1];
    match info.color_type {
        png::ColorType::Grayscale | png::ColorType::Indexed => {
            let mut labels = Vec::with_capacity(width as usize * height as usize);
            for y in 0..height {
                for x in 0..width {
                    labels.push(sample(x, y, 0));
                }
            }
            Ok(Mask::new(extent, components_if_binary(extent, labels)))
        }
        png::ColorType::Rgb | png::ColorType::Rgba | png::ColorType::GrayscaleAlpha => {
            let alpha_channel = match info.color_type {
                png::ColorType::Rgba => Some(3),
                png::ColorType::GrayscaleAlpha => Some(1),
                _ => None,
            };
            if info.color_type == png::ColorType::GrayscaleAlpha {
                let mut labels = Vec::with_capacity(width as usize * height as usize);
                for y in 0..height {
                    for x in 0..width {
                        labels.push(sample(x, y, 0));
                    }
                }
                return Ok(Mask::new(extent, components_if_binary(extent, labels)));
            }
            let alpha_full = alpha_channel.map(|_| (1u32 << depth) - 1);
            let mut bbbc = info.color_type == png::ColorType::Rgba;
            let mut red_max = 0u32;
            if bbbc {
                for y in 0..height {
                    for x in 0..width {
                        let (r, g, b) = (sample(x, y, 0), sample(x, y, 1), sample(x, y, 2));
                        let a = sample(x, y, 3);
                        if g != 0 || b != 0 || Some(a) != alpha_full || r > 15 {
                            bbbc = false;
                            break;
                        }
                        red_max = red_max.max(r);
                    }
                    if !bbbc {
                        break;
                    }
                }
                bbbc = bbbc && red_max <= 15;
            }
            if bbbc {
                let mut labels = vec![0u32; width as usize * height as usize];
                for y in 0..height {
                    for x in 0..width {
                        if sample(x, y, 0) != 0 {
                            labels[y as usize * width as usize + x as usize] = 1;
                        }
                    }
                }
                return Ok(Mask::new(extent, components(extent, labels)));
            }
            let mut labels = vec![0u32; width as usize * height as usize];
            let mut colors: HashMap<(u32, u32, u32, u32), u32> = HashMap::new();
            let mut next = 1u32;
            for y in 0..height {
                for x in 0..width {
                    let r = sample(x, y, 0);
                    let g = sample(x, y, 1);
                    let b = sample(x, y, 2);
                    let a = alpha_channel
                        .map_or_else(|| (1u32 << depth) - 1, |channel| sample(x, y, channel));
                    let transparent = alpha_channel.is_some() && a == 0;
                    if transparent || (r == 0 && g == 0 && b == 0) {
                        continue;
                    }
                    let id = *colors.entry((r, g, b, a)).or_insert_with(|| {
                        let id = next;
                        next += 1;
                        id
                    });
                    labels[y as usize * width as usize + x as usize] = id;
                }
            }
            Ok(Mask::new(extent, labels))
        }
    }
}

fn components_if_binary(extent: [u32; 3], labels: Vec<u32>) -> Vec<u32> {
    if extent[2] != 1 {
        return labels;
    }
    let mut distinct: Vec<u32> = labels.iter().copied().filter(|label| *label != 0).collect();
    distinct.sort_unstable();
    distinct.dedup();
    if distinct.len() != 1 {
        return labels;
    }
    let binary = labels
        .into_iter()
        .map(|label| u32::from(label != 0))
        .collect();
    components(extent, binary)
}

fn components(extent: [u32; 3], mut labels: Vec<u32>) -> Vec<u32> {
    let width = extent[0] as usize;
    let height = extent[1] as usize;
    for label in &mut labels {
        if *label != 0 {
            *label = u32::MAX;
        }
    }
    let mut next = 1u32;
    let mut stack = Vec::new();
    for start in 0..labels.len() {
        if labels[start] != u32::MAX {
            continue;
        }
        labels[start] = next;
        stack.push(start);
        while let Some(index) = stack.pop() {
            let x = (index % width) as i64;
            let y = (index / width) as i64;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx < 0 || ny < 0 || nx >= width as i64 || ny >= height as i64 {
                        continue;
                    }
                    let neighbour = ny as usize * width + nx as usize;
                    if labels[neighbour] == u32::MAX {
                        labels[neighbour] = next;
                        stack.push(neighbour);
                    }
                }
            }
        }
        next += 1;
    }
    labels
}
