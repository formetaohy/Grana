use std::io::Cursor;

use grana_volume::VoxelFormat;
use openreadout_jpegxr::SampleType;

use crate::czi::directory::{Compression, PixelType};

const DECODE_LIMIT_FACTOR: usize = 4;
const ZSTD1_HEADER: usize = 3;

pub(crate) fn decompress(
    compression: Compression,
    pixel: PixelType,
    input: &[u8],
    size: [u32; 2],
    depth: u32,
) -> Result<Vec<u8>, String> {
    let planes = (size[0] as usize)
        .checked_mul(size[1] as usize)
        .and_then(|voxels| voxels.checked_mul(pixel.bytes()))
        .ok_or_else(|| "a CZI subblock declares an impossible pixel count".to_string())?;
    let expected = planes
        .checked_mul(depth as usize)
        .ok_or_else(|| "a CZI subblock declares an impossible pixel count".to_string())?;
    match compression {
        Compression::None => fit(input.to_vec(), expected, "raw"),
        Compression::Jpeg => jpeg(pixel, input, expected, size, depth),
        Compression::Lzw => fit(crate::lzw::decode(input, expected, "CZI")?, expected, "lzw"),
        Compression::JpegXr => {
            if depth != 1 {
                return Err(
                    "a CZI JPEG XR subblock spanning several planes is not supported".to_string(),
                );
            }
            jpeg_xr(pixel, input, expected, size)
        }
        Compression::Zstd0 => zstd(input, expected),
        Compression::Zstd1 => zstd1(input, expected),
    }
}

fn jpeg(
    pixel: PixelType,
    input: &[u8],
    expected: usize,
    size: [u32; 2],
    depth: u32,
) -> Result<Vec<u8>, String> {
    if depth != 1 {
        return Err("a CZI JPEG subblock spanning several planes is not supported".to_string());
    }
    if pixel != PixelType::Gray8 && pixel != PixelType::Bgr24 {
        return Err(format!(
            "the CZI JPEG subblock holds {:?} samples for a {:?} plane",
            pixel.format(),
            pixel
        ));
    }
    let decoded = crate::jpeg::decode(input, "CZI")?;
    if usize::from(decoded.components) != pixel.components() {
        return Err(format!(
            "the CZI JPEG subblock holds {} samples per pixel",
            decoded.components
        ));
    }
    if u32::from(decoded.width) != size[0] || u32::from(decoded.height) != size[1] {
        return Err(format!(
            "the CZI JPEG subblock holds {}x{} pixels for a {}x{} plane",
            decoded.width, decoded.height, size[0], size[1]
        ));
    }
    let mut pixels = decoded.pixels;
    if pixels.len() != expected {
        return Err(format!(
            "the CZI JPEG subblock holds {} bytes and its geometry needs {expected}",
            pixels.len()
        ));
    }
    if pixel.components() == 3 {
        for triple in pixels.as_chunks_mut::<3>().0 {
            triple.swap(0, 2);
        }
    }
    Ok(pixels)
}

fn jpeg_xr(
    pixel: PixelType,
    input: &[u8],
    expected: usize,
    size: [u32; 2],
) -> Result<Vec<u8>, String> {
    let limit = expected.saturating_mul(DECODE_LIMIT_FACTOR).max(1);
    let image = openreadout_jpegxr::decode(input, limit).map_err(|error| error.to_string())?;
    if image.channels as usize != pixel.components() {
        return Err(format!(
            "the CZI JPEG XR subblock holds {} samples per pixel",
            image.channels
        ));
    }
    let wanted = match pixel.format() {
        VoxelFormat::U8 => SampleType::U8,
        VoxelFormat::U16 => SampleType::U16,
        VoxelFormat::F32 => SampleType::F32,
        other => {
            return Err(format!(
                "the CZI JPEG XR subblock holds {:?} samples for a {:?} plane",
                other, pixel
            ));
        }
    };
    if image.sample != wanted {
        return Err(format!(
            "the CZI JPEG XR subblock holds {:?} samples for a {:?} plane",
            image.sample, pixel
        ));
    }
    let total = (image.width as usize)
        .checked_mul(pixel.bytes())
        .and_then(|row| row.checked_mul(image.height as usize));
    if total != Some(image.data.len()) {
        return Err("the CZI JPEG XR subblock is truncated".to_string());
    }
    if image.width != size[0] || image.height != size[1] {
        return Err(format!(
            "the CZI JPEG XR subblock holds {}x{} pixels for a {}x{} plane",
            image.width, image.height, size[0], size[1]
        ));
    }
    Ok(image.data)
}

fn zstd(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut decoder =
        zstd::stream::Decoder::new(Cursor::new(input)).map_err(|error| error.to_string())?;
    let mut data = Vec::new();
    decoder
        .by_ref()
        .take(expected.saturating_add(1) as u64)
        .read_to_end(&mut data)
        .map_err(|error| error.to_string())?;
    if data.is_empty() {
        return Err("the CZI zstd subblock decodes to nothing".to_string());
    }
    fit(data, expected, "zstd")
}

fn zstd1(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let (header, packed) = zstd1_header(input)?;
    let data = zstd(&input[header..], expected)?;
    if packed {
        return unpack_hi_lo(&data, expected);
    }
    Ok(data)
}

fn zstd1_header(input: &[u8]) -> Result<(usize, bool), String> {
    match input.first() {
        Some(1) => Ok((1, false)),
        Some(3) => {
            if input.len() < ZSTD1_HEADER || input[1] != 1 {
                return Err("the CZI zstd subblock carries an invalid header".to_string());
            }
            Ok((ZSTD1_HEADER, input[2] & 1 == 1))
        }
        _ => Err("the CZI zstd subblock carries an invalid header".to_string()),
    }
}

fn unpack_hi_lo(data: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    if !expected.is_multiple_of(2) || data.len() < expected {
        return Err("the CZI hi-lo byte packing needs a whole number of samples".to_string());
    }
    let words = expected / 2;
    let (low, high) = data.split_at(words);
    let mut samples = Vec::with_capacity(expected);
    for index in 0..words {
        samples.push(low[index]);
        samples.push(high[index]);
    }
    Ok(samples)
}

fn fit(data: Vec<u8>, expected: usize, kind: &str) -> Result<Vec<u8>, String> {
    if data.len() != expected {
        return Err(format!(
            "the CZI {kind} subblock holds {} bytes and its geometry needs {expected}",
            data.len()
        ));
    }
    Ok(data)
}
