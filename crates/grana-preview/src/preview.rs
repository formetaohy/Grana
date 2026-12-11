use std::ops::Range;
use std::sync::Arc;

use grana_file::{START, Stamp, mix};
use grana_image::{Image, Source};
use grana_raster::Bitmap;
use grana_sync::Mutex;
use grana_volume::{Extent, Pyramid, VoxelData, linear_to_srgb, srgb_to_linear};

const PLANE_LIMIT: u64 = 8 << 20;

const CACHE_LIMIT: usize = 512;

const EXPOSURE: f32 = 1.6;

pub fn size(fields: usize) -> u32 {
    match fields {
        0..=400 => 96,
        401..=900 => 64,
        _ => 48,
    }
}

pub fn thumbnail(source: &Source, size: u32) -> Result<Bitmap, String> {
    assert!(size > 0, "a preview covers at least one pixel");
    if let Some(key) = file_key(source, size) {
        if let Some(found) = cached(&key) {
            return Ok(found);
        }
        let bitmap = field(source, size)?;
        store(key, bitmap.clone());
        return Ok(bitmap);
    }
    let image = Image::open_with_cache(source, None).map_err(|error| error.to_string())?;
    let level = level(image.pyramid(), size);
    let key = Key::of(source, &image, size, level)?;
    if let Some(held) = key.as_ref()
        && let Some(found) = cached(held)
    {
        return Ok(found);
    }
    let bitmap = compute(&image, size, level)?;
    if let Some(held) = key {
        store(held, bitmap.clone());
    }
    Ok(bitmap)
}

pub fn field(source: &Source, size: u32) -> Result<Bitmap, String> {
    assert!(size > 0, "a preview covers at least one pixel");
    let image = Image::open_with_cache(source, None).map_err(|error| error.to_string())?;
    let level = level(image.pyramid(), size);
    compute(&image, size, level)
}

fn compute(image: &Image, size: u32, level: usize) -> Result<Bitmap, String> {
    let pyramid = image.pyramid();
    let extent = pyramid.level(level).extent();
    let [width, height] = fit(extent, size);
    let mut pixels = vec![[0.0f32; 3]; width as usize * height as usize];
    for channel in 0..pyramid.channel_count() {
        let info = &pyramid.channels()[channel];
        let data: VoxelData = image
            .read_region(
                0,
                level,
                channel,
                &[0..extent.x(), 0..extent.y(), 0..extent.z()],
                &grana_warp::Warp::IDENTITY,
            )
            .map_err(|error| error.to_string())?;
        let projected = project(&data, extent, width, height);
        let tint = srgb_to_linear(info.tint());
        let window = info.intensity();
        for (pixel, value) in pixels.iter_mut().zip(projected) {
            let unit = window.unit(value).clamp(0.0, 1.0);
            for axis in 0..3 {
                pixel[axis] += tint[axis] * unit;
            }
        }
    }
    let mut bytes = Vec::with_capacity(pixels.len() * 4);
    for pixel in pixels {
        for channel in pixel {
            let mapped = 1.0 - (-EXPOSURE * channel).exp();
            bytes.push((linear_to_srgb(mapped.clamp(0.0, 1.0)) * 255.0).round() as u8);
        }
        bytes.push(255);
    }
    Ok(Bitmap::new([width, height], Arc::from(bytes)))
}

fn level(pyramid: &Pyramid, size: u32) -> usize {
    let count = pyramid.level_count();
    let mut chosen = count - 1;
    for index in 0..count {
        let extent = pyramid.level(index).extent();
        if plane(extent) > PLANE_LIMIT {
            continue;
        }
        chosen = index;
        if extent.x() < size || extent.y() < size {
            break;
        }
    }
    chosen
}

fn plane(extent: Extent) -> u64 {
    u64::from(extent.x()) * u64::from(extent.y())
}

fn fit(extent: Extent, size: u32) -> [u32; 2] {
    let longest = extent.x().max(extent.y());
    if longest <= size {
        return [extent.x(), extent.y()];
    }
    let scale = f64::from(size) / f64::from(longest);
    [
        ((f64::from(extent.x()) * scale).round() as u32).max(1),
        ((f64::from(extent.y()) * scale).round() as u32).max(1),
    ]
}

fn project(data: &VoxelData, extent: Extent, width: u32, height: u32) -> Vec<f32> {
    let columns: Vec<Range<u32>> = (0..width).map(|x| band(x, width, extent.x())).collect();
    let rows: Vec<Range<u32>> = (0..height).map(|y| band(y, height, extent.y())).collect();
    let mut plane = vec![f32::NEG_INFINITY; width as usize * height as usize];
    for y in 0..height {
        for x in 0..width {
            let mut maximum = f32::NEG_INFINITY;
            let row_range = rows[y as usize].start..rows[y as usize].end;
            let column_range = columns[x as usize].start..columns[x as usize].end;
            for z in 0..extent.z() {
                for row in row_range.clone() {
                    for column in column_range.clone() {
                        let value = data.value(extent.index(column, row, z) as usize);
                        if value.is_finite() && value > maximum {
                            maximum = value;
                        }
                    }
                }
            }
            plane[(x + width * y) as usize] = maximum;
        }
    }
    plane
        .into_iter()
        .map(|value| if value.is_finite() { value } else { 0.0 })
        .collect()
}

fn band(index: u32, count: u32, extent: u32) -> Range<u32> {
    let start = ((u64::from(index) * u64::from(extent)) / u64::from(count)) as u32;
    let end = (((u64::from(index) + 1) * u64::from(extent)) / u64::from(count)) as u32;
    start..end.max(start + 1).min(extent)
}

#[derive(PartialEq, Eq)]
struct Key {
    location: String,
    series: usize,
    group: Option<String>,
    size: u32,
    stamp: Option<Stamp>,
    digest: Option<u64>,
}

impl Key {
    fn of(source: &Source, image: &Image, size: u32, level: usize) -> Result<Option<Self>, String> {
        let Some(identity) = image.identity() else {
            return Ok(None);
        };
        let pyramid = image.pyramid();
        let extent = pyramid.level(level).extent();
        let mut hash = mix(START, identity);
        for channel in 0..pyramid.channel_count() {
            let stamp = image
                .stamp(0, level, channel, 0..extent.z())
                .map_err(|error| error.to_string())?;
            let Some(stamp) = stamp else {
                return Ok(None);
            };
            hash = mix(hash, stamp);
            hash = mix(hash, channel as u64);
        }
        Ok(Some(Self {
            location: location(source),
            series: source.series(),
            group: source.group().map(str::to_string),
            size,
            stamp: None,
            digest: Some(hash),
        }))
    }
}

fn file_key(source: &Source, size: u32) -> Option<Key> {
    let Source::File { path, .. } = source else {
        return None;
    };
    if path.is_dir() {
        return None;
    }
    let stamp = Stamp::held(path)?;
    Some(Key {
        location: location(source),
        series: source.series(),
        group: source.group().map(str::to_string),
        size,
        stamp: Some(stamp),
        digest: None,
    })
}

fn location(source: &Source) -> String {
    match source {
        Source::File { path, .. } => path.display().to_string(),
        Source::Remote { url, .. } => url.clone(),
    }
}

fn cached(key: &Key) -> Option<Bitmap> {
    let cache = cache().lock_or_reset(|held| held.clear());
    cache
        .iter()
        .find(|entry| entry.0 == *key)
        .map(|entry| entry.1.clone())
}

fn store(key: Key, bitmap: Bitmap) {
    let mut cache = cache().lock_or_reset(|held| held.clear());
    cache.retain(|entry| entry.0 != key);
    cache.push((key, bitmap));
    while cache.len() > CACHE_LIMIT {
        cache.remove(0);
    }
}

fn cache() -> &'static Mutex<Vec<(Key, Bitmap)>> {
    static CACHE: Mutex<Vec<(Key, Bitmap)>> = Mutex::new(Vec::new());
    &CACHE
}
