use std::path::Path;

use grana_volume::VoxelFormat;
use weezl::BitOrder;
use weezl::decode::Decoder as LzwDecoder;

use crate::tiff::error::Error;

const COMPRESSION_NONE: u16 = 1;
const COMPRESSION_LZW: u16 = 5;
const COMPRESSION_FAX3: u16 = 3;
const COMPRESSION_FAX4: u16 = 4;
const COMPRESSION_JPEG: u16 = 7;
const COMPRESSION_DEFLATE: u16 = 8;
const COMPRESSION_DEFLATE_LEGACY: u16 = 32946;
const COMPRESSION_PACKBITS: u16 = 32773;
const COMPRESSION_ZSTD: u16 = 50000;

const JPEG_START: [u8; 2] = [0xff, 0xd8];
const JPEG_END: [u8; 2] = [0xff, 0xd9];
const JPEG_QUANTIZATION: u8 = 0xdb;
const JPEG_HUFFMAN: u8 = 0xc4;
const JPEG_RESTART: u8 = 0xdd;
const JPEG_SCAN: u8 = 0xda;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Compression {
    None,
    Lzw,
    Fax { group: u32 },
    Deflate,
    PackBits,
    Jpeg,
    Zstd,
    Other(u16),
}

impl Compression {
    pub(crate) fn of(code: u16) -> Self {
        match code {
            COMPRESSION_NONE => Self::None,
            COMPRESSION_LZW => Self::Lzw,
            COMPRESSION_FAX3 => Self::Other(COMPRESSION_FAX3),
            COMPRESSION_FAX4 => Self::Fax { group: 4 },
            COMPRESSION_JPEG => Self::Jpeg,
            COMPRESSION_DEFLATE | COMPRESSION_DEFLATE_LEGACY => Self::Deflate,
            COMPRESSION_PACKBITS => Self::PackBits,
            COMPRESSION_ZSTD => Self::Zstd,
            other => Self::Other(other),
        }
    }

    pub(crate) fn stores_rgb_samples(self) -> bool {
        self == Self::Jpeg
    }

    pub(crate) fn decode(
        self,
        input: &[u8],
        block: &Block<'_>,
        scratch: &mut Scratch,
    ) -> Result<Vec<u8>, String> {
        let cap = input
            .len()
            .saturating_mul(2048)
            .saturating_add(64 * 1024 * 1024);
        if block.expected > cap {
            return Err(
                "the TIFF block decodes past what its compressed size can hold".to_string(),
            );
        }
        match self {
            Self::None => Ok(input.to_vec()),
            Self::Lzw => lzw(input, block.expected),
            Self::Fax { group } => fax(input, block, group),
            Self::Deflate => scratch.inflate(input, block.expected),
            Self::PackBits => packbits(input, block.expected),
            Self::Jpeg => jpeg(input, block),
            Self::Zstd => scratch.expand(input, block.expected),
            Self::Other(code) => Err(format!(
                "the TIFF compression {code} is not supported; Grana reads uncompressed, LZW, Deflate, PackBits, JPEG, ZSTD and CCITT Group 4 blocks"
            )),
        }
    }
}

#[derive(Default)]
pub(crate) struct Scratch {
    inflate: Option<flate2::Decompress>,
    zstd: Option<zstd::bulk::Decompressor<'static>>,
}

impl Scratch {
    fn inflate(&mut self, input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
        let state = self
            .inflate
            .get_or_insert_with(|| flate2::Decompress::new(true));
        let overlong = "the TIFF deflate stream decodes past its declared block";
        match run(state, true, input, expected) {
            Ok(decoded) => Ok(decoded),
            Err(RunError::Overlong) => Err(overlong.to_string()),
            Err(RunError::Invalid(header)) if input.len() >= 2 => {
                match run(state, false, input, expected) {
                    Ok(decoded) => Ok(decoded),
                    Err(RunError::Overlong) => Err(overlong.to_string()),
                    Err(RunError::Invalid(detail)) => Err(format!(
                        "the TIFF deflate stream is invalid: {header}, and as a raw stream: {detail}"
                    )),
                }
            }
            Err(RunError::Invalid(detail)) => {
                Err(format!("the TIFF deflate stream is invalid: {detail}"))
            }
        }
    }

    fn expand(&mut self, input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
        let state = match &mut self.zstd {
            Some(state) => state,
            None => self.zstd.insert(
                zstd::bulk::Decompressor::new()
                    .map_err(|error| format!("the ZSTD decoder does not start: {error}"))?,
            ),
        };
        state
            .decompress(input, expected + 1)
            .map_err(|error| format!("the TIFF ZSTD stream is invalid: {error}"))
    }
}

enum RunError {
    Invalid(String),
    Overlong,
}

fn run(
    state: &mut flate2::Decompress,
    zlib: bool,
    input: &[u8],
    expected: usize,
) -> Result<Vec<u8>, RunError> {
    use flate2::{FlushDecompress, Status};
    state.reset(zlib);
    let mut decoded = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut read = 0usize;
    loop {
        let before_in = state.total_in() as usize;
        let before_out = state.total_out() as usize;
        let status = state
            .decompress(&input[read..], &mut chunk, FlushDecompress::None)
            .map_err(|error| RunError::Invalid(error.to_string()))?;
        read += state.total_in() as usize - before_in;
        let produced = state.total_out() as usize - before_out;
        decoded.extend_from_slice(&chunk[..produced]);
        if decoded.len() > expected {
            return Err(RunError::Overlong);
        }
        let idle = produced == 0 && read == before_in;
        if status == Status::StreamEnd || read >= input.len() || idle {
            break;
        }
    }
    if decoded.len() > expected {
        return Err(RunError::Overlong);
    }
    Ok(decoded)
}

fn lzw(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    use weezl::LzwStatus;
    let mut decoder = LzwDecoder::with_tiff_size_switch(BitOrder::Msb, 8);
    let mut decoded = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut rest = input;
    loop {
        let result = decoder.decode_bytes(rest, &mut chunk);
        let status = result
            .status
            .map_err(|error| format!("the TIFF LZW stream is invalid: {error}"))?;
        decoded.extend_from_slice(&chunk[..result.consumed_out]);
        if decoded.len() > expected {
            return Err("the TIFF LZW stream decodes past its declared block".to_string());
        }
        rest = &rest[result.consumed_in..];
        match status {
            LzwStatus::Done => break,
            LzwStatus::Ok => {
                if result.consumed_in == 0 && result.consumed_out == 0 {
                    break;
                }
            }
            LzwStatus::NoProgress => {
                if !rest.is_empty() {
                    return Err("the TIFF LZW stream stalls mid-block".to_string());
                }
                break;
            }
        }
    }
    Ok(decoded)
}

fn packbits(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut decoded = Vec::new();
    let mut index = 0;
    while index < input.len() && decoded.len() < expected {
        let header = input[index] as i8;
        index += 1;
        if header >= 0 {
            let count = header as usize + 1;
            if index + count > input.len() {
                return Err("the TIFF PackBits stream ends inside a literal run".to_string());
            }
            if decoded.len() + count > expected {
                return Err("the TIFF PackBits stream decodes past its declared block".to_string());
            }
            decoded.extend_from_slice(&input[index..index + count]);
            index += count;
        } else if header != i8::MIN {
            let count = (1 - i32::from(header)) as usize;
            let Some(value) = input.get(index) else {
                return Err("the TIFF PackBits stream ends inside a repeat run".to_string());
            };
            if decoded.len() + count > expected {
                return Err("the TIFF PackBits stream decodes past its declared block".to_string());
            }
            decoded.extend(std::iter::repeat_n(*value, count));
            index += 1;
        }
    }
    Ok(decoded)
}

fn jpeg(input: &[u8], block: &Block<'_>) -> Result<Vec<u8>, String> {
    let stream = jpeg_stream(input, block.tables);
    let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(stream));
    decoder
        .decode_headers()
        .map_err(|error| format!("the TIFF JPEG stream is invalid: {error}"))?;
    let info = decoder
        .info()
        .ok_or_else(|| "the TIFF JPEG stream carries no frame header".to_string())?;
    if u32::from(info.width) != block.width {
        return Err(format!(
            "the TIFF JPEG block measures {} pixels across instead of its declared {}",
            info.width, block.width
        ));
    }
    if u32::from(info.height) != block.rows {
        return Err(format!(
            "the TIFF JPEG block measures {} rows instead of its declared {}",
            info.height, block.rows
        ));
    }
    let needed = block.width as usize * block.rows as usize * usize::from(info.components.max(1));
    let cap = input
        .len()
        .saturating_mul(64)
        .saturating_add(16 * 1024 * 1024);
    if needed > cap {
        return Err(
            "the TIFF JPEG block decodes past what its compressed size can hold".to_string(),
        );
    }
    let pixels = decoder
        .decode()
        .map_err(|error| format!("the TIFF JPEG stream is invalid: {error}"))?;
    if pixels.len() != needed {
        return Err("the TIFF JPEG block does not cover its declared pixels".to_string());
    }
    Ok(pixels)
}

fn jpeg_stream(input: &[u8], tables: Option<&[u8]>) -> Vec<u8> {
    let mut stream = Vec::with_capacity(tables.map_or(0, <[u8]>::len) + input.len() + 2);
    match tables {
        Some(tables) => {
            stream.extend_from_slice(tables);
            stream.extend_from_slice(input.strip_prefix(&JPEG_START).unwrap_or(input));
        }
        None => {
            if !input.starts_with(&JPEG_START) {
                stream.extend_from_slice(&JPEG_START);
            }
            stream.extend_from_slice(input);
        }
    }
    stream
}

pub(crate) fn tables(bytes: &[u8], path: &Path) -> Result<Vec<u8>, Error> {
    let mut header = JPEG_START.to_vec();
    let mut found = 0;
    for (marker, segment) in segments(bytes, path)? {
        if marker == JPEG_QUANTIZATION || marker == JPEG_HUFFMAN || marker == JPEG_RESTART {
            header.extend_from_slice(segment);
            found += 1;
        }
    }
    if found == 0 {
        return Err(Error::metadata(
            path,
            "the TIFF JPEG tables hold no quantization or Huffman table",
        ));
    }
    Ok(header)
}

fn segments<'a>(bytes: &'a [u8], path: &Path) -> Result<Vec<(u8, &'a [u8])>, Error> {
    let body = bytes.strip_prefix(&JPEG_START).unwrap_or(bytes);
    let mut found = Vec::new();
    let mut index = 0;
    while index + 1 < body.len() {
        if body[index] != 0xff {
            return Err(Error::metadata(
                path,
                "the TIFF JPEG tables are not a marker stream",
            ));
        }
        let marker = body[index + 1];
        if marker == JPEG_END[1] || marker == 0x00 || (0xd0..=0xd7).contains(&marker) {
            index += 2;
            continue;
        }
        if index + 4 > body.len() {
            return Err(Error::metadata(
                path,
                "the TIFF JPEG tables end inside a marker",
            ));
        }
        let length = u16::from_be_bytes([body[index + 2], body[index + 3]]) as usize;
        if length < 2 || index + 2 + length > body.len() {
            return Err(Error::metadata(
                path,
                "the TIFF JPEG tables carry a truncated marker",
            ));
        }
        if marker == JPEG_SCAN {
            break;
        }
        found.push((marker, &body[index..index + 2 + length]));
        index += 2 + length;
    }
    Ok(found)
}

pub(crate) fn swap(format: VoxelFormat, data: &mut [u8]) {
    let width = format.bytes();
    if width == 1 {
        return;
    }
    for sample in data.chunks_exact_mut(width) {
        sample.reverse();
    }
}

pub(crate) fn reverse_predictor(
    format: VoxelFormat,
    data: &mut [u8],
    width: usize,
    rows: usize,
    samples: usize,
    floating: bool,
) -> Result<(), String> {
    let slots = width * samples;
    let size = format.bytes();
    if data.len() < slots * rows * size {
        return Err("the TIFF predictor meets a block shorter than its geometry".to_string());
    }
    if floating {
        return reverse_floating(format, data, slots, rows, samples);
    }
    match format {
        VoxelFormat::U8 => horizontal::<u8>(data, slots, rows, samples),
        VoxelFormat::I8 => horizontal::<i8>(data, slots, rows, samples),
        VoxelFormat::U16 => horizontal::<u16>(data, slots, rows, samples),
        VoxelFormat::I16 => horizontal::<i16>(data, slots, rows, samples),
        VoxelFormat::U32 => horizontal::<u32>(data, slots, rows, samples),
        VoxelFormat::U64 => horizontal::<u64>(data, slots, rows, samples),
        VoxelFormat::I32 => horizontal::<i32>(data, slots, rows, samples),
        VoxelFormat::I64 => horizontal::<i64>(data, slots, rows, samples),
        VoxelFormat::F32 => horizontal::<f32>(data, slots, rows, samples),
        VoxelFormat::F64 => horizontal::<f64>(data, slots, rows, samples),
    }
    Ok(())
}

trait Predicted: Copy {
    fn read(sample: &[u8]) -> Self;

    fn write(self, sample: &mut [u8]);

    fn added(self, other: Self) -> Self;
}

macro_rules! predicted {
    ($type:ty) => {
        impl Predicted for $type {
            fn read(sample: &[u8]) -> Self {
                <$type>::from_ne_bytes(sample.try_into().expect("a whole sample is read"))
            }

            fn write(self, sample: &mut [u8]) {
                sample.copy_from_slice(&self.to_ne_bytes());
            }

            fn added(self, other: Self) -> Self {
                self.wrapping_add(other)
            }
        }
    };
}

predicted!(u8);
predicted!(i8);
predicted!(u16);
predicted!(i16);
predicted!(u32);
predicted!(u64);
predicted!(i32);
predicted!(i64);

impl Predicted for f32 {
    fn read(sample: &[u8]) -> Self {
        Self::from_ne_bytes(sample.try_into().expect("a whole sample is read"))
    }

    fn write(self, sample: &mut [u8]) {
        sample.copy_from_slice(&self.to_ne_bytes());
    }

    fn added(self, other: Self) -> Self {
        f32::from_bits(self.to_bits().wrapping_add(other.to_bits()))
    }
}

impl Predicted for f64 {
    fn read(sample: &[u8]) -> Self {
        Self::from_ne_bytes(sample.try_into().expect("a whole sample is read"))
    }

    fn write(self, sample: &mut [u8]) {
        sample.copy_from_slice(&self.to_ne_bytes());
    }

    fn added(self, other: Self) -> Self {
        f64::from_bits(self.to_bits().wrapping_add(other.to_bits()))
    }
}

fn horizontal<T: Predicted>(data: &mut [u8], slots: usize, rows: usize, samples: usize) {
    let size = size_of::<T>();
    let mut values: Vec<T> = Vec::with_capacity(slots);
    for line in 0..rows {
        let start = line * slots * size;
        let row = &mut data[start..start + slots * size];
        values.clear();
        values.extend(row.chunks_exact(size).map(T::read));
        for index in samples..slots {
            values[index] = values[index].added(values[index - samples]);
        }
        for (sample, value) in row.chunks_exact_mut(size).zip(&values) {
            value.write(sample);
        }
    }
}

fn reverse_floating(
    format: VoxelFormat,
    data: &mut [u8],
    slots: usize,
    rows: usize,
    samples: usize,
) -> Result<(), String> {
    if matches!(format, VoxelFormat::U8 | VoxelFormat::I8) {
        return Err("the TIFF floating point predictor needs a wide sample".to_string());
    }
    let size = format.bytes();
    let row = slots * size;
    let mut native = vec![0u8; row];
    for line in 0..rows {
        let source = &mut data[line * row..(line + 1) * row];
        for plane in 0..size {
            let bytes = &mut source[plane * slots..(plane + 1) * slots];
            for index in samples..slots {
                bytes[index] = bytes[index].wrapping_add(bytes[index - samples]);
            }
        }
        for pixel in 0..slots {
            for plane in 0..size {
                native[pixel * size + plane] = source[plane * slots + pixel];
            }
        }
        if cfg!(target_endian = "little") {
            for sample in native.chunks_exact_mut(size) {
                sample.reverse();
            }
        }
        source.copy_from_slice(&native);
    }
    Ok(())
}

pub(crate) struct Block<'a> {
    pub expected: usize,
    pub width: u32,
    pub rows: u32,
    pub lsb_first: bool,
    pub tables: Option<&'a [u8]>,
}

fn fax(input: &[u8], block: &Block<'_>, group: u32) -> Result<Vec<u8>, String> {
    let width = block.width as usize;
    let rows = block.rows as usize;
    let row_bytes = width.div_ceil(8);
    let size = row_bytes
        .checked_mul(rows)
        .ok_or_else(|| "the TIFF fax block geometry overflows this platform".to_string())?;
    let mut packed = vec![0u8; size];
    let source: Vec<u8> = if block.lsb_first {
        input.iter().map(|byte| byte.reverse_bits()).collect()
    } else {
        input.to_vec()
    };
    let mut line = 0usize;
    let mut draw = |positions: &[u32]| {
        if line >= rows {
            return;
        }
        let base = line * row_bytes;
        let mut white = true;
        let mut next = 0usize;
        for x in 0..width {
            while next < positions.len() && positions[next] as usize <= x {
                white = !white;
                next += 1;
            }
            if !white {
                packed[base + x / 8] |= 1 << (7 - x % 8);
            }
        }
        line += 1;
    };
    let decoded = if group == 4 {
        fax::decoder::decode_g4(source.into_iter(), block.width, Some(block.rows), &mut draw)
    } else {
        fax::decoder::decode_g3(source.into_iter(), &mut draw)
    };
    if decoded.is_none() {
        return Err("the TIFF fax stream is invalid".to_string());
    }
    if line == 0 {
        return Err("the TIFF fax stream holds no line".to_string());
    }
    if packed.len() != block.expected {
        return Err("the TIFF fax stream does not cover its geometry".to_string());
    }
    Ok(packed)
}
