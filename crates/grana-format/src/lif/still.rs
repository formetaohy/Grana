use std::io::Read;
use std::path::Path;

use crate::lif::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StillFormat {
    Png,
    Jpeg,
    Bmp,
}

pub(crate) struct StillImage {
    pub width: u32,
    pub height: u32,
    pub components: usize,
    pub sample_bytes: usize,
    pub data: Vec<u8>,
}

fn fault(document: &Path, path: &Path, detail: String) -> Error {
    Error::read(
        document,
        format!("the external frame `{}`: {detail}", path.display()),
    )
}

pub(crate) fn probe(
    path: &Path,
    format: StillFormat,
    document: &Path,
) -> Result<(u32, u32, usize, usize), Error> {
    match format {
        StillFormat::Png => png_info(path, document).map(|info| {
            (
                info.width,
                info.height,
                png_components(info.color_type),
                info.bit_depth as usize / 8,
            )
        }),
        StillFormat::Jpeg => {
            let bytes = read_file(path, document)?;
            let info = jpeg_info(&bytes, path, document)?;
            Ok((info.width, info.height, info.components, 1))
        }
        StillFormat::Bmp => {
            let header = bmp_header(path, document)?;
            Ok((header.width, header.height, header.components, 1))
        }
    }
}

pub(crate) fn decode(
    path: &Path,
    format: StillFormat,
    document: &Path,
) -> Result<StillImage, Error> {
    match format {
        StillFormat::Png => png_decode(path, document),
        StillFormat::Jpeg => {
            let bytes = read_file(path, document)?;
            let info = jpeg_info(&bytes, path, document)?;
            let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(&bytes));
            let pixels = decoder.decode().map_err(|error| {
                fault(
                    document,
                    path,
                    format!("the JPEG stream is invalid: {error}"),
                )
            })?;
            let components = info.components;
            Ok(StillImage {
                width: info.width,
                height: info.height,
                components,
                sample_bytes: 1,
                data: pixels,
            })
        }
        StillFormat::Bmp => bmp_decode(path, document),
    }
}

fn read_file(path: &Path, document: &Path) -> Result<Vec<u8>, Error> {
    std::fs::read(path).map_err(|error| fault(document, path, error.to_string()))
}

struct JpegInfo {
    width: u32,
    height: u32,
    components: usize,
}

fn jpeg_info(bytes: &[u8], path: &Path, document: &Path) -> Result<JpegInfo, Error> {
    let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(bytes));
    decoder.decode_headers().map_err(|error| {
        fault(
            document,
            path,
            format!("the JPEG stream is invalid: {error}"),
        )
    })?;
    let info = decoder.info().ok_or_else(|| {
        fault(
            document,
            path,
            "the JPEG stream carries no frame header".to_string(),
        )
    })?;
    Ok(JpegInfo {
        width: u32::from(info.width),
        height: u32::from(info.height),
        components: usize::from(info.components.max(1)),
    })
}

struct PngInfo {
    width: u32,
    height: u32,
    color_type: png::ColorType,
    bit_depth: png::BitDepth,
}

fn png_components(color_type: png::ColorType) -> usize {
    match color_type {
        png::ColorType::Grayscale | png::ColorType::GrayscaleAlpha => 1,
        png::ColorType::Indexed | png::ColorType::Rgb | png::ColorType::Rgba => 3,
    }
}

fn png_info(path: &Path, document: &Path) -> Result<PngInfo, Error> {
    let file =
        std::fs::File::open(path).map_err(|error| fault(document, path, error.to_string()))?;
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let reader = decoder.read_info().map_err(|error| {
        fault(
            document,
            path,
            format!("the PNG stream is invalid: {error}"),
        )
    })?;
    let info = reader.info();
    Ok(PngInfo {
        width: info.width,
        height: info.height,
        color_type: info.color_type,
        bit_depth: info.bit_depth,
    })
}

fn png_decode(path: &Path, document: &Path) -> Result<StillImage, Error> {
    let file =
        std::fs::File::open(path).map_err(|error| fault(document, path, error.to_string()))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().map_err(|error| {
        fault(
            document,
            path,
            format!("the PNG stream is invalid: {error}"),
        )
    })?;
    let info = PngInfo {
        width: reader.info().width,
        height: reader.info().height,
        color_type: reader.info().color_type,
        bit_depth: reader.info().bit_depth,
    };
    let mut buffer = vec![
        0u8;
        reader.output_buffer_size().ok_or_else(|| {
            fault(document, path, "the PNG stream sizes no pixels".to_string())
        })?
    ];
    let frame = reader.next_frame(&mut buffer).map_err(|error| {
        fault(
            document,
            path,
            format!("the PNG stream is invalid: {error}"),
        )
    })?;
    buffer.truncate(frame.buffer_size());
    let sample_bytes = frame.bit_depth as usize / 8;
    if sample_bytes == 2 {
        for pair in buffer.as_chunks_mut::<2>().0 {
            pair.swap(0, 1);
        }
    }
    let (components, data) = match frame.color_type {
        png::ColorType::Rgba => (3, strip_alpha(&buffer, 4, sample_bytes)),
        png::ColorType::GrayscaleAlpha => (1, strip_alpha(&buffer, 2, sample_bytes)),
        other => (png_components(other), buffer),
    };
    Ok(StillImage {
        width: info.width,
        height: info.height,
        components,
        sample_bytes,
        data,
    })
}

fn strip_alpha(bytes: &[u8], components: usize, sample_bytes: usize) -> Vec<u8> {
    let stride = components * sample_bytes;
    let mut out = Vec::with_capacity(bytes.len() / components);
    for pixel in bytes.chunks_exact(stride) {
        out.extend_from_slice(&pixel[..stride - sample_bytes]);
    }
    out
}

struct BmpHeader {
    width: u32,
    height: u32,
    components: usize,
    bit_count: u16,
    compression: u32,
    data_offset: usize,
    top_down: bool,
    header_size: usize,
}

fn bmp_header(path: &Path, document: &Path) -> Result<BmpHeader, Error> {
    let mut file =
        std::fs::File::open(path).map_err(|error| fault(document, path, error.to_string()))?;
    let mut head = vec![0u8; 54];
    file.read_exact(&mut head)
        .map_err(|error| fault(document, path, error.to_string()))?;
    bmp_header_of(&head, path, document)
}

fn bmp_header_of(head: &[u8], path: &Path, document: &Path) -> Result<BmpHeader, Error> {
    let bad = |detail: &str| {
        fault(
            document,
            path,
            format!("the BMP stream is invalid: {detail}"),
        )
    };
    if head.len() < 54 || &head[0..2] != b"BM" {
        return Err(bad("missing the BM signature"));
    }
    let u32_at = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().expect("four bytes"));
    let data_offset = u32_at(10) as usize;
    let header_size = u32_at(14) as usize;
    if header_size < 40 {
        return Err(bad("the DIB header is smaller than BITMAPINFOHEADER"));
    }
    let width_raw = u32_at(18);
    let height_raw = i32::from_le_bytes(head[22..26].try_into().expect("four bytes"));
    let planes = u16::from_le_bytes(head[26..28].try_into().expect("two bytes"));
    let bit_count = u16::from_le_bytes(head[28..30].try_into().expect("two bytes"));
    let compression = u32_at(30);
    if planes != 1 {
        return Err(bad("the DIB header holds more than one plane"));
    }
    if i32::try_from(width_raw).is_err() {
        return Err(bad("the image width is negative"));
    }
    if width_raw == 0 || height_raw == 0 {
        return Err(bad("the image covers no pixels"));
    }
    let components = match bit_count {
        24 | 32 => 3,
        8 => 3,
        _ => return Err(bad("the bit count is neither 8, 24 nor 32")),
    };
    if compression != 0 && !(compression == 3 && bit_count == 32) {
        return Err(bad("the compression is neither BI_RGB nor BI_BITFIELDS"));
    }
    Ok(BmpHeader {
        width: width_raw,
        height: height_raw.unsigned_abs(),
        components,
        bit_count,
        compression,
        data_offset,
        top_down: height_raw < 0,
        header_size,
    })
}

fn bmp_decode(path: &Path, document: &Path) -> Result<StillImage, Error> {
    let bytes = read_file(path, document)?;
    // Re-read the header from the full bytes (probe path reads only the head).
    let header = bmp_header_of(&bytes, path, document)?;
    let row_stride = (header.width as usize * header.bit_count as usize).div_ceil(32) * 4;
    let pixel_bytes = header.bit_count as usize / 8;
    let pixels_end = row_stride
        .checked_mul(header.height as usize)
        .and_then(|body| header.data_offset.checked_add(body));
    match pixels_end {
        Some(end) if end <= bytes.len() => {}
        _ => {
            return Err(fault(
                document,
                path,
                "the BMP pixels run past the file".to_string(),
            ));
        }
    }
    let capacity = (header.width as usize)
        .checked_mul(header.height as usize)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| fault(document, path, "the BMP geometry overflows".to_string()))?;
    let mut data = Vec::with_capacity(capacity);
    let palette: &[u8] = if header.bit_count == 8 {
        let start = 14 + header.header_size;
        let count = ((bytes.len().saturating_sub(start)) / 4).min(256);
        bytes.get(start..start + count * 4).ok_or_else(|| {
            fault(
                document,
                path,
                "the BMP palette runs past the file".to_string(),
            )
        })?
    } else {
        &[]
    };
    if header.compression == 3 {
        let at = 14 + header.header_size;
        let standard = at + 12 <= bytes.len()
            && bytes[at..at + 4] == 0x00ff_0000u32.to_le_bytes()
            && bytes[at + 4..at + 8] == 0x0000_ff00u32.to_le_bytes()
            && bytes[at + 8..at + 12] == 0x0000_00ffu32.to_le_bytes();
        if !standard {
            return Err(fault(
                document,
                path,
                "the BMP bitfield masks are not the standard BGRA layout".to_string(),
            ));
        }
    }
    for row in 0..header.height as usize {
        let source_row = if header.top_down {
            row
        } else {
            header.height as usize - 1 - row
        };
        let row_start = header.data_offset + source_row * row_stride;
        for column in 0..header.width as usize {
            let at = row_start + column * pixel_bytes;
            let pixel: [u8; 3] = match header.bit_count {
                8 => {
                    let index = *bytes.get(at).ok_or_else(|| {
                        fault(
                            document,
                            path,
                            "the BMP palette index runs past the file".to_string(),
                        )
                    })? as usize;
                    let entry = palette.get(index * 4..index * 4 + 4).ok_or_else(|| {
                        fault(
                            document,
                            path,
                            "the BMP palette index runs past the palette".to_string(),
                        )
                    })?;
                    [entry[2], entry[1], entry[0]]
                }
                24 | 32 => {
                    let slice = bytes.get(at..at + 3).ok_or_else(|| {
                        fault(
                            document,
                            path,
                            "the BMP pixels run past the file".to_string(),
                        )
                    })?;
                    [slice[2], slice[1], slice[0]]
                }
                _ => unreachable!("the BMP bit count was validated"),
            };
            data.extend_from_slice(&pixel);
        }
    }
    Ok(StillImage {
        width: header.width,
        height: header.height,
        components: header.components,
        sample_bytes: 1,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bmp_head(width: u32, height: i32) -> Vec<u8> {
        let mut head = vec![0u8; 54];
        head[0..2].copy_from_slice(b"BM");
        head[10..14].copy_from_slice(&54u32.to_le_bytes());
        head[14..18].copy_from_slice(&40u32.to_le_bytes());
        head[18..22].copy_from_slice(&width.to_le_bytes());
        head[22..26].copy_from_slice(&height.to_le_bytes());
        head[26..28].copy_from_slice(&1u16.to_le_bytes());
        head[28..30].copy_from_slice(&24u16.to_le_bytes());
        head
    }

    #[test]
    fn bmp_header_rejects_a_negative_width() {
        let path = Path::new("frame.bmp");
        assert!(bmp_header_of(&bmp_head(0x8000_0000, 4), path, path).is_err());
        assert!(bmp_header_of(&bmp_head(4, 4), path, path).is_ok());
    }

    #[test]
    fn bmp_decode_rejects_pixels_past_the_file_before_allocating() {
        let path = std::env::temp_dir().join("grana-bmp-truncated.bmp");
        std::fs::write(&path, bmp_head(100_000, 100_000)).expect("the fixture writes");
        let document = Path::new("document.lif");
        assert!(bmp_decode(&path, document).is_err());
        let _ = std::fs::remove_file(&path);
    }
}
