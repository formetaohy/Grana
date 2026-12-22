use crate::dicom::metadata::{Compression, Header, Layout, Photometric};
use crate::dicom::source::Source;
use crate::error::Error;

pub(crate) fn decode(source: &Source, header: &Header, frame: u32) -> Result<Vec<u8>, Error> {
    if frame >= header.frames {
        return Err(source.read_error("the requested frame does not exist"));
    }
    let raw = match &header.layout {
        Layout::Native { offset, length } => {
            let frame_bytes = frame_bytes(header)
                .map_err(|_| source.read_error("the DICOM frame size overflows"))?;
            let start = offset
                .checked_add(u64::from(frame) * frame_bytes)
                .ok_or_else(|| source.read_error("the frame offset overflows"))?;
            let end = start
                .checked_add(frame_bytes)
                .ok_or_else(|| source.read_error("the frame offset overflows"))?;
            if end > *offset + u64::from(*length) {
                return Err(source.read_error("the frame lies past the PixelData"));
            }
            let mut bytes = source.read(start, frame_bytes as usize)?;
            if header.big_endian && header.bytes_per_sample > 1 {
                swap_samples(&mut bytes, header.bytes_per_sample);
            }
            if header.planar && header.samples > 1 {
                bytes = deplanar(&bytes, header)?;
            }
            bytes
        }
        Layout::Encapsulated { offsets, fragments } => {
            let bytes = frame_bytes_of(source, header, frame, offsets, fragments)?;
            decode_compressed(source, header, &bytes)?
        }
    };
    Ok(normalize(raw, header))
}

fn frame_bytes(header: &Header) -> Result<u64, Error> {
    u64::from(header.rows)
        .checked_mul(u64::from(header.columns))
        .and_then(|pixels| pixels.checked_mul(u64::from(header.samples)))
        .and_then(|samples| samples.checked_mul(header.bytes_per_sample as u64))
        .ok_or_else(|| io_fault("the DICOM frame size overflows"))
}

fn swap_samples(bytes: &mut [u8], width: usize) {
    for sample in bytes.chunks_exact_mut(width) {
        sample.reverse();
    }
}

fn deplanar(bytes: &[u8], header: &Header) -> Result<Vec<u8>, Error> {
    let pixels = (header.rows as usize)
        .checked_mul(header.columns as usize)
        .ok_or_else(|| io_fault("the DICOM plane size overflows"))?;
    let width = header.bytes_per_sample;
    let samples = header.samples as usize;
    let mut out = vec![0u8; pixels * samples * width];
    let plane = pixels * width;
    for pixel in 0..pixels {
        for sample in 0..samples {
            let source = sample * plane + pixel * width;
            let target = (pixel * samples + sample) * width;
            out[target..target + width].copy_from_slice(&bytes[source..source + width]);
        }
    }
    Ok(out)
}

fn io_fault(detail: &str) -> Error {
    Error::read(
        crate::error::Format::Dicom,
        std::path::Path::new(""),
        detail,
    )
}

fn frame_bytes_of(
    source: &Source,
    header: &Header,
    frame: u32,
    offsets: &[u32],
    fragments: &[crate::dicom::parse::Fragment],
) -> Result<Vec<u8>, Error> {
    let selected = if !offsets.is_empty() {
        if offsets.len() != header.frames as usize {
            return Err(source.fault("the DICOM frame offset table does not name every frame"));
        }
        let start = u64::from(offsets[frame as usize]);
        let end = offsets
            .get(frame as usize + 1)
            .map_or(u64::MAX, |next| u64::from(*next));
        fragments
            .iter()
            .filter(|fragment| fragment.relative >= start && fragment.relative < end)
            .collect::<Vec<_>>()
    } else if header.frames == 1 {
        fragments.iter().collect()
    } else if fragments.len() == header.frames as usize {
        vec![&fragments[frame as usize]]
    } else {
        return Err(source.fault(
            "the compressed DICOM pixel data names no offset table and holds several fragments per frame",
        ));
    };
    if selected.is_empty() {
        return Err(source.fault("the compressed DICOM frame names no fragment"));
    }
    let total = selected.iter().try_fold(0usize, |total, fragment| {
        total.checked_add(fragment.length as usize).ok_or(())
    });
    let total = total.map_err(|_| source.fault("the compressed DICOM frame size overflows"))?;
    let mut bytes = Vec::with_capacity(total);
    for fragment in selected {
        bytes.extend_from_slice(&source.read(fragment.offset, fragment.length as usize)?);
    }
    Ok(bytes)
}

fn decode_compressed(source: &Source, header: &Header, input: &[u8]) -> Result<Vec<u8>, Error> {
    match header.compression {
        Compression::Rle => rle(source, header, input),
        Compression::JpegBaseline | Compression::JpegExtended => jpeg(source, header, input),
        Compression::JpegLossless => lossless_jpeg(source, header, input),
        Compression::JpegLs => jpegls(source, header, input),
        Compression::Jpeg2000 => jpeg2000(source, header, input),
        Compression::None => {
            Err(source.fault("encapsulated data needs a compressed transfer syntax"))
        }
    }
}

fn rle(source: &Source, header: &Header, input: &[u8]) -> Result<Vec<u8>, Error> {
    if input.len() < 64 {
        return Err(source.fault("the DICOM RLE frame is shorter than its header"));
    }
    let segments = u32::from_le_bytes([input[0], input[1], input[2], input[3]]) as usize;
    let expected_segments = header.samples as usize * header.bytes_per_sample;
    if segments != expected_segments || !(1..=15).contains(&segments) {
        return Err(source.fault("the DICOM RLE frame names an unexpected segment count"));
    }
    let pixels = (header.rows as usize) * (header.columns as usize);
    let mut planes = Vec::with_capacity(segments);
    for segment in 0..segments {
        let offset = u32::from_le_bytes([
            input[4 + segment * 4],
            input[5 + segment * 4],
            input[6 + segment * 4],
            input[7 + segment * 4],
        ]) as usize;
        let end = if segment + 1 < segments {
            u32::from_le_bytes([
                input[4 + (segment + 1) * 4],
                input[5 + (segment + 1) * 4],
                input[6 + (segment + 1) * 4],
                input[7 + (segment + 1) * 4],
            ]) as usize
        } else {
            input.len()
        };
        if offset < 64 || end <= offset || end > input.len() {
            return Err(source.fault("the DICOM RLE segment lies outside its frame"));
        }
        planes.push(packbits(&input[offset..end], pixels).map_err(|detail| source.fault(&detail))?);
    }
    let width = header.bytes_per_sample;
    let samples = header.samples as usize;
    let mut out = vec![0u8; pixels * samples * width];
    for pixel in 0..pixels {
        for sample in 0..samples {
            let mut value = 0u32;
            for byte in 0..width {
                let plane = &planes[sample * width + byte];
                value = (value << 8) | u32::from(plane[pixel]);
            }
            let target = (pixel * samples + sample) * width;
            out[target..target + width].copy_from_slice(&value.to_le_bytes()[..width]);
        }
    }
    Ok(out)
}

fn packbits(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected);
    let mut at = 0usize;
    while out.len() < expected {
        let Some(&control) = input.get(at) else {
            return Err("the DICOM RLE segment ends before its row is complete".to_string());
        };
        at += 1;
        let count = match control {
            0..=127 => {
                let count = usize::from(control) + 1;
                if at + count > input.len() {
                    return Err("the DICOM RLE literal run ends early".to_string());
                }
                out.extend_from_slice(&input[at..at + count]);
                at += count;
                count
            }
            129..=255 => {
                let count = 257usize - usize::from(control);
                let Some(&value) = input.get(at) else {
                    return Err("the DICOM RLE repeat run holds no byte".to_string());
                };
                at += 1;
                out.extend(std::iter::repeat_n(value, count));
                count
            }
            _ => 0,
        };
        if out.len() > expected && count > 0 {
            out.truncate(expected);
        }
    }
    Ok(out)
}

fn jpeg(source: &Source, header: &Header, input: &[u8]) -> Result<Vec<u8>, Error> {
    let decoded = crate::jpeg::decode(input, "DICOM").map_err(|detail| source.fault(&detail))?;
    if u32::from(decoded.width) != header.columns || u32::from(decoded.height) != header.rows {
        return Err(source.fault("the DICOM JPEG frame measures another size than its header"));
    }
    if u32::from(decoded.components) != header.samples {
        return Err(source.fault("the DICOM JPEG frame holds another sample count than its header"));
    }
    if decoded.pixels.len()
        != (header.rows as usize) * (header.columns as usize) * header.samples as usize
    {
        return Err(source.fault("the DICOM JPEG frame holds an unexpected number of samples"));
    }
    let mut out = vec![0u8; decoded.pixels.len() * header.bytes_per_sample];
    for (index, value) in decoded.pixels.iter().enumerate() {
        let target = index * header.bytes_per_sample;
        let value = u32::from(*value);
        out[target..target + header.bytes_per_sample]
            .copy_from_slice(&value.to_le_bytes()[..header.bytes_per_sample]);
    }
    if header.photometric == Photometric::Ybr && header.samples == 1 {
        return Err(source.fault("a colour JPEG frame needs three DICOM samples"));
    }
    Ok(out)
}

fn lossless_jpeg(source: &Source, header: &Header, input: &[u8]) -> Result<Vec<u8>, Error> {
    let info = oxideav_mjpeg::info(input).map_err(|error| {
        source.fault(&format!(
            "the DICOM lossless JPEG frame is invalid: {error}"
        ))
    })?;
    if !info.lossless {
        return Err(source.fault("the DICOM lossless JPEG frame is not lossless"));
    }
    if info.width != header.columns || info.height != header.rows {
        return Err(
            source.fault("the DICOM lossless JPEG frame measures another size than its header")
        );
    }
    if u32::from(info.components) != header.samples {
        return Err(source
            .fault("the DICOM lossless JPEG frame holds another sample count than its header"));
    }
    let mut options = oxideav_mjpeg::DecodeOptions::new();
    options.max_width = Some(header.columns);
    options.max_height = Some(header.rows);
    options.max_pixels = Some(u64::from(header.columns) * u64::from(header.rows));
    let image = oxideav_mjpeg::decode_with(input, &options).map_err(|error| {
        source.fault(&format!(
            "the DICOM lossless JPEG frame is invalid: {error}"
        ))
    })?;
    let components = header.samples as usize;
    let pixels = header.rows as usize * header.columns as usize;
    let sample_bytes = if info.precision <= 8 { 1 } else { 2 };
    let mut out = vec![0u8; pixels * components * header.bytes_per_sample];
    if image.planes.len() == 1 {
        let plane = &image.planes[0];
        let row_bytes = header.columns as usize * components * sample_bytes;
        if plane.stride < row_bytes || plane.data.len() < plane.stride * header.rows as usize {
            return Err(source.fault("the DICOM lossless JPEG plane is truncated"));
        }
        for row in 0..header.rows as usize {
            for column in 0..header.columns as usize {
                for sample in 0..components {
                    let at = row * plane.stride + (column * components + sample) * sample_bytes;
                    let value = read_plane_sample(&plane.data[at..], sample_bytes);
                    let target = ((row * header.columns as usize + column) * components + sample)
                        * header.bytes_per_sample;
                    out[target..target + header.bytes_per_sample]
                        .copy_from_slice(&value.to_le_bytes()[..header.bytes_per_sample]);
                }
            }
        }
    } else if image.planes.len() == components {
        let tight = header.columns as usize * sample_bytes;
        for (sample, plane) in image.planes.iter().enumerate() {
            if plane.stride < tight || plane.data.len() < plane.stride * header.rows as usize {
                return Err(source.fault("the DICOM lossless JPEG plane is truncated"));
            }
            for row in 0..header.rows as usize {
                for column in 0..header.columns as usize {
                    let at = row * plane.stride + column * sample_bytes;
                    let value = read_plane_sample(&plane.data[at..], sample_bytes);
                    let target = ((row * header.columns as usize + column) * components + sample)
                        * header.bytes_per_sample;
                    out[target..target + header.bytes_per_sample]
                        .copy_from_slice(&value.to_le_bytes()[..header.bytes_per_sample]);
                }
            }
        }
    } else {
        return Err(source.fault("the DICOM lossless JPEG frame carries an unexpected plane count"));
    }
    Ok(out)
}

fn read_plane_sample(bytes: &[u8], width: usize) -> u32 {
    if width == 1 {
        u32::from(bytes[0])
    } else {
        u32::from(u16::from_le_bytes([bytes[0], bytes[1]]))
    }
}

#[cfg(feature = "jpegls")]
fn jpegls(source: &Source, header: &Header, input: &[u8]) -> Result<Vec<u8>, Error> {
    if header.samples != 1 {
        return Err(source.fault("multi-component JPEG-LS DICOM frames are not supported"));
    }
    let (values, width, height) = jpegls::decode(input, header.columns, header.rows)
        .map_err(|error| source.fault(&format!("the DICOM JPEG-LS frame is invalid: {error}")))?;
    if width != header.columns || height != header.rows {
        return Err(source.fault("the DICOM JPEG-LS frame measures another size than its header"));
    }
    let mut out = vec![0u8; values.len() * header.bytes_per_sample];
    for (index, value) in values.into_iter().enumerate() {
        let target = index * header.bytes_per_sample;
        out[target..target + header.bytes_per_sample]
            .copy_from_slice(&u32::from(value).to_le_bytes()[..header.bytes_per_sample]);
    }
    Ok(out)
}

#[cfg(not(feature = "jpegls"))]
fn jpegls(source: &Source, _header: &Header, _input: &[u8]) -> Result<Vec<u8>, Error> {
    Err(source.fault("the jpegls feature is not compiled"))
}

fn jpeg2000(source: &Source, header: &Header, input: &[u8]) -> Result<Vec<u8>, Error> {
    let decoded = crate::jpeg2000::decode(input).map_err(|detail| {
        source.fault(&format!("the DICOM JPEG 2000 frame is invalid: {detail}"))
    })?;
    if decoded.width != header.columns || decoded.height != header.rows {
        return Err(source.fault("the DICOM JPEG 2000 frame measures another size than its header"));
    }
    if decoded.components != header.samples {
        return Err(
            source.fault("the DICOM JPEG 2000 frame holds another sample count than its header")
        );
    }
    let samples = decoded.components as usize * decoded.width as usize * decoded.height as usize;
    let width = header.bytes_per_sample;
    if decoded.data.len() != samples * decoded.sample_bytes {
        return Err(source.fault("the DICOM JPEG 2000 frame holds an unexpected number of samples"));
    }
    let mut out = vec![0u8; samples * width];
    for index in 0..samples {
        let source_bytes = decoded.sample_bytes;
        let value = if source_bytes == 1 {
            u32::from(decoded.data[index])
        } else if source_bytes == 2 {
            let at = index * 2;
            u32::from(u16::from_le_bytes([decoded.data[at], decoded.data[at + 1]]))
        } else {
            return Err(source.fault("the DICOM JPEG 2000 frame holds samples of an unusual width"));
        };
        if source_bytes > width && value > u32::from(u8::MAX) {
            return Err(source.fault("the DICOM JPEG 2000 frame exceeds its sample width"));
        }
        let target = index * width;
        out[target..target + width].copy_from_slice(&value.to_le_bytes()[..width]);
    }
    Ok(out)
}

fn normalize(mut data: Vec<u8>, header: &Header) -> Vec<u8> {
    let width = header.bytes_per_sample;
    let stored = u32::from(header.bits_stored);
    let allocated = u32::from(header.bits_allocated);
    let shift = u32::from(header.high_bit + 1 - header.bits_stored);
    let mask = if stored == 32 {
        u32::MAX
    } else {
        (1u32 << stored) - 1
    };
    if stored == allocated && shift == 0 && !header.invert {
        return data;
    }
    let allocated_mask = if allocated == 32 {
        u32::MAX
    } else {
        (1u32 << allocated) - 1
    };
    for sample in data.chunks_exact_mut(width) {
        let raw = match width {
            1 => u32::from(sample[0]),
            2 => u32::from(u16::from_le_bytes([sample[0], sample[1]])),
            _ => u32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]),
        };
        let mut value = (raw >> shift) & mask;
        if header.signed {
            let sign = 1u32 << (stored - 1);
            if value & sign != 0 {
                value |= !mask & allocated_mask;
            }
            if header.invert {
                value = (!value) & allocated_mask;
            }
        } else if header.invert {
            value = mask - value;
        }
        let bytes = value.to_le_bytes();
        sample.copy_from_slice(&bytes[..width]);
    }
    data
}
