use crate::jpegxr::SampleType;
use grana_core::VoxelFormat;

use crate::czi::directory::{Compression, PixelType};

const DECODE_LIMIT_FACTOR: usize = 4;
const ZSTD1_HEADER: usize = 3;

pub(crate) fn decompress(
    compression: Compression,
    pixel: PixelType,
    input: &[u8],
    size: [u32; 2],
    depth: u32,
    decoder: &mut crate::zstd::Decoder,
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
        Compression::LosslessJpeg => lossless_jpeg(pixel, input, expected, size, depth),
        Compression::Chunked => chunked(pixel, input, expected, decoder),
        Compression::Lzw => fit(crate::lzw::decode(input, expected, "CZI")?, expected, "lzw"),
        Compression::JpegXr => {
            if depth != 1 {
                return Err(
                    "a CZI JPEG XR subblock spanning several planes is not supported".to_string(),
                );
            }
            jpeg_xr(pixel, input, expected, size)
        }
        Compression::Zstd0 => zstd(decoder, input, expected),
        Compression::Zstd1 => zstd1(decoder, input, expected),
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

fn lossless_jpeg(
    pixel: PixelType,
    input: &[u8],
    expected: usize,
    size: [u32; 2],
    depth: u32,
) -> Result<Vec<u8>, String> {
    if depth != 1 {
        return Err(
            "a CZI lossless JPEG subblock spanning several planes is not supported".to_string(),
        );
    }
    let precision = (pixel.format().bytes() * 8) as u8;
    match pixel {
        PixelType::Gray8 | PixelType::Gray16 | PixelType::Bgr24 | PixelType::Bgr48 => {}
        other => {
            return Err(format!(
                "the CZI lossless JPEG subblock holds {:?} samples for a {:?} plane",
                other.format(),
                other
            ));
        }
    }
    let info = oxideav_mjpeg::info(input)
        .map_err(|error| format!("the CZI lossless JPEG stream is invalid: {error}"))?;
    if !info.lossless {
        return Err("the CZI lossless JPEG subblock is not a lossless frame".to_string());
    }
    if info.width != size[0] || info.height != size[1] {
        return Err(format!(
            "the CZI lossless JPEG subblock holds {}x{} pixels for a {}x{} plane",
            info.width, info.height, size[0], size[1]
        ));
    }
    if usize::from(info.components) != pixel.components() || info.precision != precision {
        return Err(format!(
            "the CZI lossless JPEG subblock holds {} samples of {} bits per pixel",
            info.components, info.precision
        ));
    }
    let mut options = oxideav_mjpeg::DecodeOptions::new();
    options.max_width = Some(size[0]);
    options.max_height = Some(size[1]);
    options.max_pixels = Some(u64::from(size[0]) * u64::from(size[1]));
    let image = oxideav_mjpeg::decode_with(input, &options)
        .map_err(|error| format!("the CZI lossless JPEG stream is invalid: {error}"))?;
    let sample = pixel.format().bytes();
    let row = size[0] as usize * sample * pixel.components();
    let bytes = if image.planes.len() == 1 {
        let plane = &image.planes[0];
        if plane.stride != row {
            return Err("the CZI lossless JPEG plane is padded".to_string());
        }
        plane.data.clone()
    } else if image.planes.len() == pixel.components() {
        let mut packed = Vec::with_capacity(expected);
        for line in 0..size[1] as usize {
            for pixel_index in 0..size[0] as usize {
                for plane in &image.planes {
                    if plane.stride != size[0] as usize * sample {
                        return Err("the CZI lossless JPEG plane is padded".to_string());
                    }
                    let at = line * plane.stride + pixel_index * sample;
                    packed.extend_from_slice(&plane.data[at..at + sample]);
                }
            }
        }
        packed
    } else {
        return Err("the CZI lossless JPEG stream carries an unexpected plane count".to_string());
    };
    fit(bytes, expected, "lossless jpeg")
}

fn chunked(
    pixel: PixelType,
    input: &[u8],
    expected: usize,
    decoder: &mut crate::zstd::Decoder,
) -> Result<Vec<u8>, String> {
    let mut at = 0usize;
    let mut sizes: Option<Vec<u64>> = None;
    let mut raw_sizes: Option<Vec<u64>> = None;
    let mut method = 0u8;
    let mut hilo = false;
    loop {
        let id = chunked_varint(input, &mut at, 2, "header entry id")?;
        if id == 0 {
            break;
        }
        let length = usize::try_from(chunked_varint(input, &mut at, 3, "header entry length")?)
            .map_err(|_| "a CZI chunked header entry is too long".to_string())?;
        let payload = at
            .checked_add(length)
            .and_then(|end| input.get(at..end))
            .ok_or_else(|| "a CZI chunked header entry runs past the subblock".to_string())?;
        at += length;
        match id {
            1 if sizes.is_none() => sizes = Some(chunked_sizes(payload)?),
            2 if payload.len() == 1 => method = payload[0],
            3 if raw_sizes.is_none() => raw_sizes = Some(chunked_sizes(payload)?),
            4 if payload.len() == 1 => match payload[0] {
                0 => hilo = false,
                1 => hilo = true,
                other => {
                    return Err(format!(
                        "the CZI chunked subblock uses the preprocessing {other}"
                    ));
                }
            },
            other => {
                return Err(format!(
                    "the CZI chunked subblock carries the header entry {other}"
                ));
            }
        }
    }
    let sizes = sizes.ok_or_else(|| "a CZI chunked subblock carries no chunk sizes".to_string())?;
    let raw_sizes = raw_sizes
        .ok_or_else(|| "a CZI chunked subblock carries no decompressed sizes".to_string())?;
    if sizes.is_empty() {
        return Err("a CZI chunked subblock carries no chunks".to_string());
    }
    if method > 1 {
        return Err(format!("the CZI chunked subblock uses the codec {method}"));
    }
    if hilo && pixel.format().bytes() != 2 {
        return Err(format!(
            "the CZI chunked subblock applies HiLo packing to {}-byte samples",
            pixel.format().bytes()
        ));
    }
    let count = sizes.len();
    let raw_size = |index: usize| -> Result<usize, String> {
        let held = match raw_sizes.len() {
            1 => raw_sizes[0],
            2 => {
                if index + 1 == count {
                    raw_sizes[1]
                } else {
                    raw_sizes[0]
                }
            }
            m if m == count => raw_sizes[index],
            m => {
                return Err(format!(
                    "a CZI chunked subblock lists {m} decompressed sizes for {count} chunks"
                ));
            }
        };
        usize::try_from(held).map_err(|_| "a CZI chunked chunk size overflows".to_string())
    };
    let mut total = 0u64;
    for index in 0..count {
        let held = u64::try_from(raw_size(index)?)
            .map_err(|_| "a CZI chunked chunk size overflows".to_string())?;
        total = total
            .checked_add(held)
            .ok_or_else(|| "a CZI chunked subblock declares an impossible size".to_string())?;
    }
    if total != expected as u64 {
        return Err(format!(
            "the CZI chunked subblock decompresses to {total} bytes and its geometry needs {expected}"
        ));
    }
    let mut decoded = Vec::with_capacity(expected);
    for (index, size) in sizes.iter().enumerate() {
        let packed =
            usize::try_from(*size).map_err(|_| "a CZI chunked chunk size overflows".to_string())?;
        let chunk = at
            .checked_add(packed)
            .and_then(|end| input.get(at..end))
            .ok_or_else(|| format!("the CZI chunked chunk {index} runs past the subblock"))?;
        at += packed;
        let want = raw_size(index)?;
        let mut data = if method == 0 {
            zstd(decoder, chunk, want)?
        } else {
            lz4_block(chunk, want)?
        };
        if hilo {
            data = unpack_chunk_hi_lo(&data)?;
        }
        decoded.extend_from_slice(&data);
    }
    if at != input.len() {
        return Err("the CZI chunked subblock carries bytes past its last chunk".to_string());
    }
    fit(decoded, expected, "chunked")
}

#[cfg(feature = "lz4")]
fn lz4_block(block: &[u8], want: usize) -> Result<Vec<u8>, String> {
    lz4_flex::block::decompress(block, want)
        .map_err(|error| format!("the CZI chunked LZ4 chunk cannot be decoded: {error}"))
}

#[cfg(not(feature = "lz4"))]
fn lz4_block(_block: &[u8], _want: usize) -> Result<Vec<u8>, String> {
    Err("the lz4 feature is not compiled".to_string())
}

fn chunked_varint(input: &[u8], at: &mut usize, bound: usize, what: &str) -> Result<u64, String> {
    let mut value = 0u64;
    for shift in (0..bound).map(|step| step * 7) {
        let byte = input
            .get(*at)
            .ok_or_else(|| format!("a CZI chunked {what} ends inside a number"))?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(format!("a CZI chunked {what} is too long"))
}

fn chunked_sizes(payload: &[u8]) -> Result<Vec<u64>, String> {
    let mut at = 0usize;
    let mut sizes = Vec::new();
    while at < payload.len() {
        sizes.push(chunked_varint(payload, &mut at, 4, "chunk size")?);
    }
    Ok(sizes)
}

fn unpack_chunk_hi_lo(data: &[u8]) -> Result<Vec<u8>, String> {
    if !data.len().is_multiple_of(2) {
        return Err("a CZI chunked HiLo chunk holds half a sample".to_string());
    }
    let half = data.len() / 2;
    let (low, high) = data.split_at(half);
    let mut samples = Vec::with_capacity(data.len());
    for index in 0..half {
        samples.push(low[index]);
        samples.push(high[index]);
    }
    Ok(samples)
}

fn jpeg_xr(
    pixel: PixelType,
    input: &[u8],
    expected: usize,
    size: [u32; 2],
) -> Result<Vec<u8>, String> {
    let limit = expected.saturating_mul(DECODE_LIMIT_FACTOR).max(1);
    let image = crate::jpegxr::decode(input, limit).map_err(|error| error.to_string())?;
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

fn zstd(
    decoder: &mut crate::zstd::Decoder,
    input: &[u8],
    expected: usize,
) -> Result<Vec<u8>, String> {
    let data = decoder.decode(input, expected)?;
    if data.is_empty() {
        return Err("the CZI zstd subblock decodes to nothing".to_string());
    }
    fit(data, expected, "zstd")
}

fn zstd1(
    decoder: &mut crate::zstd::Decoder,
    input: &[u8],
    expected: usize,
) -> Result<Vec<u8>, String> {
    let (header, packed) = zstd1_header(input)?;
    let data = zstd(decoder, &input[header..], expected)?;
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
