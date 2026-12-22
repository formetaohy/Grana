use std::path::Path;

use openh264::OpenH264API;
use openh264::decoder::{Decoder, DecoderConfig};
use openh264::formats::YUVSource;

use crate::error::Error;

pub struct DecodedFrame {
    size: [u32; 2],
    rgba: Vec<u8>,
}

impl DecodedFrame {
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

fn damaged(detail: impl Into<String>) -> Error {
    Error::Decode(detail.into())
}

type Boxed<'a> = Vec<([u8; 4], &'a [u8])>;

fn boxes(bytes: &[u8]) -> Result<Boxed<'_>, Error> {
    let mut found = Vec::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        if offset + 8 > bytes.len() {
            return Err(damaged(format!(
                "the movie box header at offset {offset} is truncated"
            )));
        }
        let size =
            u32::from_be_bytes(bytes[offset..offset + 4].try_into().expect("four bytes")) as u64;
        let kind: [u8; 4] = bytes[offset + 4..offset + 8]
            .try_into()
            .expect("four bytes");
        let (header, size) = if size == 1 {
            if offset + 16 > bytes.len() {
                return Err(damaged(format!(
                    "the large movie box at offset {offset} is truncated"
                )));
            }
            let large = u64::from_be_bytes(
                bytes[offset + 8..offset + 16]
                    .try_into()
                    .expect("eight bytes"),
            );
            (16u64, large)
        } else if size == 0 {
            (8u64, (bytes.len() - offset) as u64)
        } else {
            (8u64, size)
        };
        if size < header || offset as u64 + size > bytes.len() as u64 {
            return Err(damaged(format!(
                "the movie box `{}` at offset {offset} declares {size} bytes beyond the {} available",
                String::from_utf8_lossy(&kind),
                bytes.len().saturating_sub(offset)
            )));
        }
        let start = offset + header as usize;
        let end = offset + size as usize;
        found.push((kind, &bytes[start..end]));
        offset = end;
    }
    Ok(found)
}

fn child<'a>(children: &[([u8; 4], &'a [u8])], kind: &[u8; 4]) -> Result<&'a [u8], Error> {
    children
        .iter()
        .find(|(held, _)| held == kind)
        .map(|(_, payload)| *payload)
        .ok_or_else(|| {
            damaged(format!(
                "the movie holds no `{}` box",
                String::from_utf8_lossy(kind)
            ))
        })
}

fn full_payload(bytes: &[u8]) -> Result<&[u8], Error> {
    bytes
        .get(4..)
        .ok_or_else(|| damaged("a movie full box is truncated"))
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, Error> {
    bytes
        .get(offset..offset + 4)
        .and_then(|slice| slice.try_into().ok())
        .map(u32::from_be_bytes)
        .ok_or_else(|| damaged("a movie box is truncated"))
}

fn u16_at(bytes: &[u8], offset: usize) -> Result<u16, Error> {
    bytes
        .get(offset..offset + 2)
        .and_then(|slice| slice.try_into().ok())
        .map(u16::from_be_bytes)
        .ok_or_else(|| damaged("a movie box is truncated"))
}

enum Codec {
    Png,
    H264 { sps: Vec<u8>, pps: Vec<u8> },
}

struct Table {
    codec: Codec,
    size: [u32; 2],
    sample_offsets: Vec<usize>,
    sample_sizes: Vec<usize>,
}

fn sample_entry(stsd: &[u8]) -> Result<(Codec, [u32; 2]), Error> {
    let payload = full_payload(stsd)?;
    let count = u32_at(payload, 0)?;
    if count == 0 {
        return Err(damaged("the movie sample table lists no codec entry"));
    }
    let entries = boxes(payload.get(4..).unwrap_or_default())?;
    let Some((kind, entry)) = entries.first() else {
        return Err(damaged("the movie sample entry is missing"));
    };
    if entry.len() < 78 {
        return Err(damaged("the movie sample entry is truncated"));
    }
    let size = [u32::from(u16_at(entry, 24)?), u32::from(u16_at(entry, 26)?)];
    let codec = match kind {
        b"png " => Codec::Png,
        b"avc1" => {
            let config = child(&boxes(&entry[78..])?, b"avcC")?;
            if config.len() < 8 {
                return Err(damaged("the movie avcC box is truncated"));
            }
            let sps_length = usize::from(u16_at(config, 6)?);
            let sps = config
                .get(8..8 + sps_length)
                .ok_or_else(|| damaged("the movie avcC sequence parameter set is truncated"))?
                .to_vec();
            let pps_count_offset = 8 + sps_length;
            if config.get(pps_count_offset).copied().unwrap_or(0) == 0 {
                return Err(damaged("the movie avcC box lists no picture parameter set"));
            }
            let pps_length = usize::from(u16_at(config, pps_count_offset + 1)?);
            let pps = config
                .get(pps_count_offset + 3..pps_count_offset + 3 + pps_length)
                .ok_or_else(|| damaged("the movie avcC picture parameter set is truncated"))?
                .to_vec();
            Codec::H264 { sps, pps }
        }
        other => {
            return Err(damaged(format!(
                "the movie codec `{}` is not supported",
                String::from_utf8_lossy(other)
            )));
        }
    };
    Ok((codec, size))
}

fn tidy(bytes: &[u8]) -> Result<Table, Error> {
    let top = boxes(bytes)?;
    let moov = child(&top, b"moov")?;
    let trak = child(&boxes(moov)?, b"trak")?;
    let mdia = child(&boxes(trak)?, b"mdia")?;
    let minf = child(&boxes(mdia)?, b"minf")?;
    let stbl = child(&boxes(minf)?, b"stbl")?;
    let stbl_children = boxes(stbl)?;
    let (codec, size) = sample_entry(child(&stbl_children, b"stsd")?)?;
    let stsz = full_payload(child(&stbl_children, b"stsz")?)?;
    let uniform = u32_at(stsz, 0)? as usize;
    let count = u32_at(stsz, 4)? as usize;
    let mut sample_sizes = Vec::with_capacity(count);
    if uniform == 0 {
        for index in 0..count {
            sample_sizes.push(u32_at(stsz, 8 + index * 4)? as usize);
        }
    } else {
        sample_sizes.resize(count, uniform);
    }
    let offsets: Vec<u64> =
        if let Some((_, stco)) = stbl_children.iter().find(|(kind, _)| *kind == *b"stco") {
            let payload = full_payload(stco)?;
            let count = u32_at(payload, 0)? as usize;
            let mut offsets = Vec::with_capacity(count);
            for index in 0..count {
                offsets.push(u64::from(u32_at(payload, 4 + index * 4)?));
            }
            offsets
        } else {
            let co64 = full_payload(child(&stbl_children, b"co64")?)?;
            let count = u32_at(co64, 0)? as usize;
            let mut offsets = Vec::with_capacity(count);
            for index in 0..count {
                let start = 4 + index * 8;
                let bytes = co64
                    .get(start..start + 8)
                    .ok_or_else(|| damaged("the movie chunk offset table is truncated"))?;
                offsets.push(u64::from_be_bytes(bytes.try_into().expect("eight bytes")));
            }
            offsets
        };
    let stsc = full_payload(child(&stbl_children, b"stsc")?)?;
    let run_count = u32_at(stsc, 0)? as usize;
    let mut runs = Vec::with_capacity(run_count);
    for index in 0..run_count {
        let base = 4 + index * 12;
        runs.push((
            u32_at(stsc, base)? as usize,
            u32_at(stsc, base + 4)? as usize,
        ));
    }
    let mut sample_offsets = Vec::with_capacity(count);
    let mut sample_index = 0usize;
    for (chunk_index, chunk_offset) in offsets.iter().copied().enumerate() {
        let chunk_number = chunk_index + 1;
        let samples_in_chunk = runs
            .iter()
            .rev()
            .find(|(first, _)| *first <= chunk_number)
            .map(|(_, count)| *count)
            .ok_or_else(|| damaged("the movie sample-to-chunk table does not cover its chunks"))?;
        let mut offset = chunk_offset;
        for _ in 0..samples_in_chunk {
            let size = *sample_sizes
                .get(sample_index)
                .ok_or_else(|| damaged("the movie sample table holds fewer sizes than samples"))?;
            sample_offsets.push(offset as usize);
            offset += size as u64;
            sample_index += 1;
        }
    }
    if sample_index != count {
        return Err(damaged("the movie chunk table does not cover every sample"));
    }
    Ok(Table {
        codec,
        size,
        sample_offsets,
        sample_sizes,
    })
}

fn annex_b(sample: &[u8], sps: &[u8], pps: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(sample.len() + sps.len() + pps.len() + 12);
    for nal in [sps, pps] {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
    }
    let mut at = 0usize;
    while at < sample.len() {
        let length = u32_at(sample, at)? as usize;
        at += 4;
        let nal = sample
            .get(at..at + length)
            .ok_or_else(|| damaged("an H.264 sample NAL unit runs past its sample"))?;
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
        at += length;
    }
    Ok(out)
}

pub fn decode_frames(path: &Path) -> Result<Vec<DecodedFrame>, Error> {
    let bytes = std::fs::read(path)
        .map_err(|error| Error::Decode(format!("failed to read {}: {error}", path.display())))?;
    let table = tidy(&bytes)?;
    let mut frames = Vec::with_capacity(table.sample_sizes.len());
    match table.codec {
        Codec::Png => {
            for (offset, size) in table.sample_offsets.iter().zip(&table.sample_sizes) {
                let sample = bytes
                    .get(*offset..*offset + *size)
                    .ok_or_else(|| damaged("a movie PNG sample runs past the file"))?;
                let raster = grana_graphics::decode(sample)
                    .map_err(|error| damaged(format!("a movie PNG frame is invalid: {error}")))?;
                if [raster.width(), raster.height()] != table.size {
                    return Err(damaged(
                        "a movie PNG frame measures another size than its header",
                    ));
                }
                frames.push(DecodedFrame {
                    size: [raster.width(), raster.height()],
                    rgba: raster.pixels().to_vec(),
                });
            }
        }
        Codec::H264 { sps, pps } => {
            let mut decoder =
                Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::default())
                    .map_err(|error| {
                        damaged(format!("the H.264 decoder could not start: {error}"))
                    })?;
            for (offset, size) in table.sample_offsets.iter().zip(&table.sample_sizes) {
                let sample = bytes
                    .get(*offset..*offset + *size)
                    .ok_or_else(|| damaged("a movie H.264 sample runs past the file"))?;
                let packet = annex_b(sample, &sps, &pps)?;
                if let Some(yuv) = decoder
                    .decode(&packet)
                    .map_err(|error| damaged(format!("an H.264 frame failed to decode: {error}")))?
                {
                    let (width, height) = yuv.dimensions();
                    if [width as u32, height as u32] != table.size {
                        return Err(damaged(
                            "an H.264 frame measures another size than its header",
                        ));
                    }
                    let mut rgba = vec![0u8; width * height * 4];
                    yuv.write_rgba8(&mut rgba);
                    frames.push(DecodedFrame {
                        size: table.size,
                        rgba,
                    });
                }
            }
            for yuv in decoder.flush_remaining().map_err(|error| {
                damaged(format!("framing the last H.264 frames failed: {error}"))
            })? {
                let (width, height) = yuv.dimensions();
                if [width as u32, height as u32] != table.size {
                    return Err(damaged(
                        "an H.264 frame measures another size than its header",
                    ));
                }
                let mut rgba = vec![0u8; width * height * 4];
                yuv.write_rgba8(&mut rgba);
                frames.push(DecodedFrame {
                    size: table.size,
                    rgba,
                });
            }
            if frames.len() != table.sample_sizes.len() {
                return Err(damaged(format!(
                    "the movie holds {} coded frames but {} decoded",
                    table.sample_sizes.len(),
                    frames.len()
                )));
            }
        }
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MovieFrames, MovieSpec, encode_rgba_png};

    fn frame(seed: u8) -> Vec<u8> {
        let mut pixels = vec![0u8; 24 * 24 * 4];
        for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let value = ((index + usize::from(seed) * 13) % 200 + 30) as u8;
            *pixel = [value, value.saturating_add(20), seed.wrapping_mul(30), 255];
        }
        pixels
    }

    fn record(path: &Path, size: [u32; 2], transparent: bool, fps: u32) {
        let start = MovieFrames::start(MovieSpec {
            path,
            size,
            fps,
            transparent,
            frames: 2,
            fingerprint: "decode",
            metadata: None,
            resume: false,
        })
        .unwrap();
        let mut frames = start.frames;
        for time in 0..2u32 {
            let png = encode_rgba_png(size, &frame(time as u8)).unwrap();
            frames.push_png(time, &png).unwrap();
        }
        frames.finish().unwrap();
    }

    #[test]
    fn decodes_png_and_h264_movie_frames() {
        let root = std::env::temp_dir().join(format!("grana-video-decode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let size = [24, 24];
        let lossless = root.join("lossless.mov");
        record(&lossless, size, true, 6);
        let decoded = decode_frames(&lossless).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].size(), size);
        assert_eq!(decoded[0].rgba(), frame(0).as_slice());
        assert_eq!(decoded[1].rgba(), frame(1).as_slice());
        let lossy = root.join("lossy.mp4");
        record(&lossy, size, false, 6);
        let decoded = decode_frames(&lossy).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].size(), size);
        assert!(
            decoded[0]
                .rgba()
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[..3] != [0, 0, 0])
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
