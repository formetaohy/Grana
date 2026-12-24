use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use grana_core::VoxelData;
use grana_warp::Warp;

use crate::{Image, Labels, Source};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("failed to read {path}: {detail}")]
    Read { path: String, detail: String },
    #[error("failed to decode {path}: {detail}")]
    Decode { path: String, detail: String },
    #[error("unsupported {path}: {detail}")]
    Unsupported { path: String, detail: String },
    #[error("{detail}")]
    Invalid { detail: String },
}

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

    pub fn areas(&self) -> HashMap<u32, u64> {
        let mut areas = HashMap::new();
        for label in &self.labels {
            if *label != 0 {
                *areas.entry(*label).or_insert(0) += 1;
            }
        }
        areas
    }

    pub fn plane(&self, index: u32) -> Self {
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
        if ["zarr.json", ".zgroup"]
            .iter()
            .any(|name| path.join(name).is_file())
        {
            return open_store(path, label, extent);
        }
        return open_directory(path);
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => Ok(vec![png_mask(path)?]),
        "tif" | "tiff" | "bmp" => open_image(path),
        "ozx" => open_store(path, label, extent),
        _ => Err(Error::Unsupported {
            path: path.display().to_string(),
            detail: "mask inputs are png, bmp, tif, tiff, mask folders, or OME-Zarr label stores"
                .to_string(),
        }),
    }
}

fn open_directory(path: &Path) -> Result<Vec<Mask>, Error> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(path).map_err(|error| Error::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })? {
        let entry = entry.map_err(|error| Error::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !entry.path().is_file() {
            continue;
        }
        let extension = entry
            .path()
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(extension.as_str(), "png" | "tif" | "tiff" | "bmp") {
            files.push((name, entry.path()));
        }
    }
    files.sort_by(|left, right| natural_order(&left.0, &right.0));
    if files.is_empty() {
        return Err(Error::Invalid {
            detail: format!("{} holds no png, bmp or tif mask files", path.display()),
        });
    }
    let mut masks = Vec::with_capacity(files.len());
    for (_, file) in files {
        let is_png = file
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case("png"));
        if is_png {
            masks.push(png_mask(&file)?);
        } else {
            masks.extend(open_image(&file)?);
        }
    }
    Ok(masks)
}

fn natural_order(left: &str, right: &str) -> std::cmp::Ordering {
    let a = left.as_bytes();
    let b = right.as_bytes();
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let ai = i;
            let bj = j;
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let na = std::str::from_utf8(&a[ai..i])
                .unwrap_or("0")
                .parse::<u64>()
                .unwrap_or(u64::MAX);
            let nb = std::str::from_utf8(&b[bj..j])
                .unwrap_or("0")
                .parse::<u64>()
                .unwrap_or(u64::MAX);
            if na != nb {
                return na.cmp(&nb);
            }
            continue;
        }
        let la = a[i].to_ascii_lowercase();
        let lb = b[j].to_ascii_lowercase();
        if la != lb {
            return la.cmp(&lb);
        }
        i += 1;
        j += 1;
    }
    (a.len() - i)
        .cmp(&(b.len() - j))
        .then_with(|| left.cmp(right))
}

pub fn open_single(path: &Path) -> Result<Mask, Error> {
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
                Labels::read_archive(path).map_err(|error| Error::Read {
                    path: path.display().to_string(),
                    detail: error.to_string(),
                })?
            } else {
                labels
            }
        }
        Err(_) => Labels::read_archive(path).map_err(|error| Error::Read {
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

fn open_image(path: &Path) -> Result<Vec<Mask>, Error> {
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
        png::ColorType::Grayscale | png::ColorType::Indexed | png::ColorType::GrayscaleAlpha => {
            let mut labels = Vec::with_capacity(width as usize * height as usize);
            for y in 0..height {
                for x in 0..width {
                    labels.push(sample(x, y, 0));
                }
            }
            Ok(Mask::new(extent, labels))
        }
        png::ColorType::Rgb | png::ColorType::Rgba => {
            let alpha_channel = (info.color_type == png::ColorType::Rgba).then_some(3);
            let pixels = (width as usize) * (height as usize);
            let mut colors = Vec::with_capacity(pixels);
            for y in 0..height {
                for x in 0..width {
                    let r = sample(x, y, 0);
                    let g = sample(x, y, 1);
                    let b = sample(x, y, 2);
                    let a = alpha_channel
                        .map_or_else(|| (1u32 << depth) - 1, |channel| sample(x, y, channel));
                    colors.push((r, g, b, a));
                }
            }
            Ok(Mask::new(
                extent,
                color_components(width as usize, height as usize, &colors),
            ))
        }
    }
}

fn color_components(width: usize, height: usize, colors: &[(u32, u32, u32, u32)]) -> Vec<u32> {
    let mut labels = vec![0u32; width * height];
    let mut stack = Vec::new();
    let mut next = 1u32;
    for start in 0..colors.len() {
        let color = colors[start];
        if labels[start] != 0 || color.3 == 0 || (color.0 == 0 && color.1 == 0 && color.2 == 0) {
            continue;
        }
        labels[start] = next;
        stack.push(start);
        while let Some(index) = stack.pop() {
            let x = (index % width) as isize;
            let y = (index / width) as isize;
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx < 0 || ny < 0 || nx >= width as isize || ny >= height as isize {
                        continue;
                    }
                    let neighbour = ny as usize * width + nx as usize;
                    if labels[neighbour] == 0 && colors[neighbour] == color {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufWriter;

    #[test]
    fn color_cycled_rgba_masks_split_by_connected_color_regions() {
        let path = std::env::temp_dir().join(format!("grana-mask-rgba-{}.png", std::process::id()));
        let (w, h) = (8u32, 4u32);
        let mut raw = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let r = match (x, y) {
                    (0..=1, 0..=1) => 1,
                    (2..=3, 0..=1) => 2,
                    (5..=6, 2..=3) => 1,
                    _ => 0,
                };
                raw.extend_from_slice(&[r, 0, 0, 255]);
            }
        }
        let file = File::create(&path).unwrap();
        let mut encoder = png::Encoder::new(BufWriter::new(file), w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&raw)
            .unwrap();
        let mask = open(&path, None).unwrap().remove(0);
        assert_eq!(mask.objects(), 3);
        assert_eq!(mask.labels()[0], mask.labels()[9]);
        assert_ne!(mask.labels()[1], mask.labels()[2]);
        assert_ne!(mask.labels()[0], mask.labels()[2 * 8 + 5]);
        std::fs::remove_file(&path).unwrap();
    }
}
