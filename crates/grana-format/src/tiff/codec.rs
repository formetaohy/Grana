use std::path::Path;

use grana_volume::VoxelFormat;

use crate::tiff::error::Error;

const COMPRESSION_NONE: u16 = 1;
const COMPRESSION_LZW: u16 = 5;
const COMPRESSION_FAX3: u16 = 3;
const COMPRESSION_FAX4: u16 = 4;
const COMPRESSION_OJPEG: u16 = 6;
const COMPRESSION_JPEG: u16 = 7;
const COMPRESSION_DEFLATE: u16 = 8;
const COMPRESSION_DEFLATE_LEGACY: u16 = 32946;
const COMPRESSION_PACKBITS: u16 = 32773;
const COMPRESSION_JPEG2000: u16 = 34712;
const COMPRESSION_JPEG2000_RAW: u16 = 34713;
const COMPRESSION_JBIG: u16 = 34661;
const COMPRESSION_LERC: u16 = 34887;
const COMPRESSION_XZ: u16 = 34925;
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
    Jpeg2000,
    Jbig,
    Lerc,
    Xz,
    Zstd,
    Other(u16),
}

impl Compression {
    pub(crate) fn of(code: u16) -> Self {
        match code {
            COMPRESSION_NONE => Self::None,
            COMPRESSION_LZW => Self::Lzw,
            COMPRESSION_FAX3 => Self::Fax { group: 3 },
            COMPRESSION_FAX4 => Self::Fax { group: 4 },
            COMPRESSION_OJPEG | COMPRESSION_JPEG => Self::Jpeg,
            COMPRESSION_JPEG2000 | COMPRESSION_JPEG2000_RAW => Self::Jpeg2000,
            COMPRESSION_JBIG => Self::Jbig,
            COMPRESSION_DEFLATE | COMPRESSION_DEFLATE_LEGACY => Self::Deflate,
            COMPRESSION_PACKBITS => Self::PackBits,
            COMPRESSION_LERC => Self::Lerc,
            COMPRESSION_XZ => Self::Xz,
            COMPRESSION_ZSTD => Self::Zstd,
            other => Self::Other(other),
        }
    }

    pub(crate) fn stores_rgb_samples(self) -> bool {
        self == Self::Jpeg
    }

    pub(crate) fn decodes_native(self) -> bool {
        matches!(self, Self::Jpeg | Self::Jpeg2000 | Self::Lerc)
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
            Self::Lzw => crate::lzw::decode(input, block.expected, "TIFF"),
            Self::Fax { group } => fax(input, block, group),
            Self::Deflate => scratch.inflate(input, block.expected),
            Self::PackBits => packbits(input, block.expected),
            Self::Jpeg => jpeg(input, block),
            Self::Jpeg2000 => jpeg2000(input, block),
            Self::Jbig => Err(
                "the TIFF JBIG compression is not supported; Grana holds no JBIG layout sample or decoder"
                    .to_string(),
            ),
            Self::Lerc => lerc(input, block),
            Self::Xz => scratch.xz(input, block.expected),
            Self::Zstd => scratch.expand(input, block.expected),
            Self::Other(code) => Err(format!(
                "the TIFF compression {code} is not supported; Grana reads uncompressed, LZW, Deflate, PackBits, JPEG, JPEG 2000, XZ, LERC, ZSTD and CCITT Group 3 and 4 blocks"
            )),
        }
    }
}

#[derive(Default)]
pub(crate) struct Scratch {
    inflate: Option<flate2::Decompress>,
    xz: Option<oxiarc_lzma::xz::XzDecoder>,
    zstd: Option<crate::zstd::Decoder>,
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

    fn xz(&mut self, input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
        let state = self.xz.get_or_insert_with(oxiarc_lzma::xz::XzDecoder::new);
        let mut decoded = vec![0u8; expected];
        let written = state
            .decompress_into(input, &mut decoded)
            .map_err(|error| format!("the TIFF XZ stream is invalid: {error}"))?;
        if written != expected {
            return Err(format!(
                "the TIFF XZ stream decodes to {written} bytes where its geometry needs {expected}"
            ));
        }
        Ok(decoded)
    }

    fn expand(&mut self, input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
        let state = match &mut self.zstd {
            Some(state) => state,
            None => self.zstd.insert(crate::zstd::Decoder::new()),
        };
        state.decode(input, expected)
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
    let mut decoded = Vec::with_capacity(expected);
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

fn packbits(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut decoded = Vec::with_capacity(expected);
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
    let decoded = crate::jpeg::decode(&stream, "TIFF")?;
    if u32::from(decoded.width) != block.width {
        return Err(format!(
            "the TIFF JPEG block measures {} pixels across instead of its declared {}",
            decoded.width, block.width
        ));
    }
    if u32::from(decoded.height) != block.rows {
        return Err(format!(
            "the TIFF JPEG block measures {} rows instead of its declared {}",
            decoded.height, block.rows
        ));
    }
    if usize::from(decoded.components) != block.samples {
        return Err(format!(
            "the TIFF JPEG block holds {} samples per pixel instead of its declared {}",
            decoded.components, block.samples
        ));
    }
    let needed = (block.width as usize)
        .checked_mul(block.rows as usize)
        .and_then(|pixels| pixels.checked_mul(block.samples));
    let cap = input
        .len()
        .saturating_mul(64)
        .saturating_add(16 * 1024 * 1024);
    if needed.is_none_or(|needed| needed > cap) {
        return Err(
            "the TIFF JPEG block decodes past what its compressed size can hold".to_string(),
        );
    }
    if decoded.pixels.len() != block.expected {
        return Err(format!(
            "the TIFF JPEG block holds {} bytes and its geometry needs {}",
            decoded.pixels.len(),
            block.expected
        ));
    }
    Ok(decoded.pixels)
}

fn jpeg2000(input: &[u8], block: &Block<'_>) -> Result<Vec<u8>, String> {
    let decoded = crate::jpeg2000::decode(input)
        .map_err(|detail| format!("the TIFF JPEG 2000 stream is invalid: {detail}"))?;
    if decoded.width != block.width {
        return Err(format!(
            "the TIFF JPEG 2000 block measures {} pixels across instead of its declared {}",
            decoded.width, block.width
        ));
    }
    if decoded.height != block.rows {
        return Err(format!(
            "the TIFF JPEG 2000 block measures {} rows instead of its declared {}",
            decoded.height, block.rows
        ));
    }
    let needed = (block.width as usize)
        .checked_mul(block.rows as usize)
        .and_then(|pixels| {
            (decoded.components as usize)
                .checked_mul(decoded.sample_bytes)
                .filter(|whole| *whole > 0)
                .and_then(|whole| pixels.checked_mul(whole))
        });
    if needed != Some(decoded.data.len()) {
        return Err(format!(
            "the TIFF JPEG 2000 block holds {} samples inside its declared geometry",
            decoded.data.len()
        ));
    }
    if decoded.data.len() != block.expected {
        return Err(format!(
            "the TIFF JPEG 2000 block holds {} bytes and its geometry needs {}",
            decoded.data.len(),
            block.expected
        ));
    }
    Ok(decoded.data)
}

fn lerc(input: &[u8], block: &Block<'_>) -> Result<Vec<u8>, String> {
    lerc_headers(input)?;
    let info = lerc::decode_info(input)
        .map_err(|error| format!("the TIFF LERC blob is invalid: {error}"))?;
    if info.width != block.width || info.height != block.rows {
        return Err(format!(
            "the TIFF LERC blob measures {}x{} pixels for a {}x{} block",
            info.width, info.height, block.width, block.rows
        ));
    }
    let sample_bytes: usize = match info.data_type {
        lerc::DataType::Char | lerc::DataType::Byte => 1,
        lerc::DataType::Short | lerc::DataType::UShort => 2,
        lerc::DataType::Int | lerc::DataType::UInt | lerc::DataType::Float => 4,
        lerc::DataType::Double => 8,
    };
    let values = u64::from(info.width)
        .saturating_mul(u64::from(info.height))
        .saturating_mul(u64::from(info.depth.max(1)))
        .saturating_mul(u64::from(info.bands.max(1)));
    let bytes = values.checked_mul(sample_bytes as u64);
    if bytes != Some(block.expected as u64) {
        return Err(format!(
            "the TIFF LERC blob holds samples of {sample_bytes} bytes for a block that needs {}",
            block.expected
        ));
    }
    let image =
        lerc::decode(input).map_err(|error| format!("the TIFF LERC blob is invalid: {error}"))?;
    if image.width != block.width || image.height != block.rows {
        return Err("the TIFF LERC blob disagrees with its header".to_string());
    }
    let mut data = sample_bytes_of(&image.data);
    let depth = image.depth.max(1) as usize;
    let bands = image.bands.max(1) as usize;
    let per_band = block.width as usize * block.rows as usize * depth * sample_bytes;
    if data.len() != per_band * bands {
        return Err("the TIFF LERC blob decodes to an unexpected size".to_string());
    }
    if image.no_data_value.is_none() {
        for (band, mask) in image.valid_masks.iter().enumerate().take(bands) {
            let lerc::bitmask::BitMask::Explicit(bits) = mask else {
                continue;
            };
            let plane = &mut data[band * per_band..(band + 1) * per_band];
            for (pixel, chunk) in plane.chunks_exact_mut(depth * sample_bytes).enumerate() {
                if !bits.get(pixel).is_some_and(|valid| *valid) {
                    chunk.fill(0);
                }
            }
        }
    }
    if bands == 1 {
        return Ok(data);
    }
    let pixels = block.width as usize * block.rows as usize;
    let channels = depth * bands;
    let mut interleaved = vec![0u8; data.len()];
    for pixel in 0..pixels {
        for band in 0..bands {
            let from = (band * pixels + pixel) * depth * sample_bytes;
            let to = (pixel * channels + band * depth) * sample_bytes;
            interleaved[to..to + depth * sample_bytes]
                .copy_from_slice(&data[from..from + depth * sample_bytes]);
        }
    }
    Ok(interleaved)
}

fn sample_bytes_of(data: &lerc::SampleData) -> Vec<u8> {
    match data {
        lerc::SampleData::I8(values) => values.iter().map(|value| *value as u8).collect(),
        lerc::SampleData::U8(values) => values.clone(),
        lerc::SampleData::I16(values) => values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect(),
        lerc::SampleData::U16(values) => values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect(),
        lerc::SampleData::I32(values) => values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect(),
        lerc::SampleData::U32(values) => values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect(),
        lerc::SampleData::F32(values) => values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect(),
        lerc::SampleData::F64(values) => values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect(),
    }
}

fn lerc_headers(mut rest: &[u8]) -> Result<(), String> {
    while !rest.is_empty() {
        let field = |slice: &[u8], offset: usize| -> Result<i32, String> {
            slice
                .get(offset..offset + 4)
                .map(|bytes| i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                .ok_or_else(|| "the TIFF LERC blob header is truncated".to_string())
        };
        if !rest.starts_with(b"Lerc2 ") {
            return Err("the TIFF block is not a LERC2 blob".to_string());
        }
        let version = field(rest, 6)?;
        if !(2..=6).contains(&version) {
            return Err(format!(
                "the TIFF LERC blob version {version} is not supported"
            ));
        }
        let mut offset = if version >= 3 { 14 } else { 10 };
        let rows = field(rest, offset)?;
        let columns = field(rest, offset + 4)?;
        offset += 8;
        let depth = if version >= 4 {
            let held = field(rest, offset)?;
            offset += 4;
            held
        } else {
            1
        };
        let valid = field(rest, offset)?;
        let block_size = field(rest, offset + 4)?;
        let size = field(rest, offset + 8)?;
        let pixels = i64::from(rows) * i64::from(columns);
        if rows < 1
            || columns < 1
            || depth < 1
            || valid < 0
            || i64::from(valid) > pixels
            || !(1..=1 << 16).contains(&block_size)
        {
            return Err(format!(
                "the TIFF LERC blob header is invalid: {rows} rows, {columns} columns, depth {depth}, {valid} valid pixels, micro-block size {block_size}"
            ));
        }
        let size =
            usize::try_from(size).map_err(|_| "the TIFF LERC blob size is invalid".to_string())?;
        if size < offset + 12 || size > rest.len() {
            return Err("the TIFF LERC blob size runs past the block".to_string());
        }
        rest = &rest[size..];
    }
    Ok(())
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
        return Err(crate::error::Error::metadata(
            crate::error::Format::Tiff,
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
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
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
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the TIFF JPEG tables end inside a marker",
            ));
        }
        let length = u16::from_be_bytes([body[index + 2], body[index + 3]]) as usize;
        if length < 2 || index + 2 + length > body.len() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Tiff,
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
    for line in 0..rows {
        let start = line * slots * size;
        for index in samples..slots {
            let at = start + index * size;
            let before = at - samples * size;
            let value = T::read(&data[at..at + size]).added(T::read(&data[before..before + size]));
            value.write(&mut data[at..at + size]);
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
    pub samples: usize,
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
    let mut source = input.to_vec();
    if block.lsb_first {
        source
            .iter_mut()
            .for_each(|byte| *byte = byte.reverse_bits());
    }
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
    if group == 4 {
        let decoded =
            fax::decoder::decode_g4(source.into_iter(), block.width, Some(block.rows), &mut draw);
        if decoded.is_none() {
            return Err("the TIFF fax stream is invalid".to_string());
        }
    } else {
        let mut decoder = fax::decoder::Group3Decoder::new(
            source.into_iter().map(Ok::<u8, std::convert::Infallible>),
        )
        .map_err(|_| "the TIFF fax stream is invalid".to_string())?;
        let mut done = 0usize;
        while done < rows {
            let status = decoder
                .advance()
                .map_err(|_| "the TIFF fax stream is invalid".to_string())?;
            draw(decoder.transitions());
            done += 1;
            if status == fax::decoder::DecodeStatus::End {
                break;
            }
        }
    }
    if line != rows {
        return Err("the TIFF fax stream does not cover its geometry".to_string());
    }
    if packed.len() != block.expected {
        return Err("the TIFF fax stream does not cover its geometry".to_string());
    }
    Ok(packed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compression_codes_route_to_their_decoders() {
        assert_eq!(
            Compression::of(COMPRESSION_FAX3),
            Compression::Fax { group: 3 }
        );
        assert_eq!(Compression::of(COMPRESSION_JPEG2000), Compression::Jpeg2000);
        assert_eq!(
            Compression::of(COMPRESSION_JPEG2000_RAW),
            Compression::Jpeg2000
        );
        assert_eq!(Compression::of(COMPRESSION_LERC), Compression::Lerc);
        assert_eq!(Compression::of(COMPRESSION_XZ), Compression::Xz);
    }

    fn push_bits(bits: &mut Vec<u8>, value: u32, length: u32) {
        for shift in (0..length).rev() {
            bits.push(((value >> shift) & 1) as u8);
        }
    }

    fn g3_stream() -> Vec<u8> {
        let mut bits = Vec::new();
        push_bits(&mut bits, 1, 12);
        push_bits(&mut bits, 0b10011, 5);
        push_bits(&mut bits, 0b000101, 6);
        push_bits(&mut bits, 1, 12);
        while !bits.len().is_multiple_of(8) {
            bits.push(0);
        }
        bits.as_chunks::<8>()
            .0
            .iter()
            .map(|byte| byte.iter().fold(0u8, |held, bit| (held << 1) | bit))
            .collect()
    }

    #[test]
    fn fax3_decodes_a_white_then_black_line() {
        let block = Block {
            expected: 2,
            width: 16,
            rows: 1,
            samples: 1,
            lsb_first: false,
            tables: None,
        };
        let decoded = fax(&g3_stream(), &block, 3).expect("the group 3 line decodes");
        assert_eq!(decoded, vec![0x00, 0xFF]);
    }

    fn predicted_u16(original: &[u16], samples: usize) -> Vec<u8> {
        original
            .iter()
            .enumerate()
            .flat_map(|(index, value)| {
                let before = if index >= samples {
                    original[index - samples]
                } else {
                    0
                };
                value.wrapping_sub(before).to_le_bytes()
            })
            .collect()
    }

    #[test]
    fn horizontal_predictor_reverses_u16_rows() {
        let original: Vec<u16> = (0..24).map(|index| index as u16 * 37 + 5).collect();
        let mut data = predicted_u16(&original, 3);
        reverse_predictor(VoxelFormat::U16, &mut data, 8, 1, 3, false)
            .expect("the predictor reverses");
        let restored: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        assert_eq!(restored, original);
    }

    #[test]
    fn horizontal_predictor_reverses_each_row_independently() {
        let original: Vec<u16> = (0..16).map(|index| index as u16 * 91 + 7).collect();
        let mut first = predicted_u16(&original[..8], 1);
        first.extend(predicted_u16(&original[8..], 1));
        reverse_predictor(VoxelFormat::U16, &mut first, 8, 2, 1, false)
            .expect("the predictor reverses");
        let restored: Vec<u16> = first
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        assert_eq!(restored, original);
    }

    #[test]
    fn fax4_decodes_encoded_lines() {
        let line: Vec<fax::Color> = std::iter::repeat_n(fax::Color::White, 8)
            .chain(std::iter::repeat_n(fax::Color::Black, 8))
            .collect();
        let mut encoder = fax::encoder::Encoder::new(fax::VecWriter::new());
        encoder
            .encode_line(line.iter().copied(), 16)
            .expect("the first line encodes");
        encoder
            .encode_line(line.iter().copied(), 16)
            .expect("the second line encodes");
        let stream = encoder.finish().expect("the fax stream finishes").finish();
        let block = Block {
            expected: 4,
            width: 16,
            rows: 2,
            samples: 1,
            lsb_first: false,
            tables: None,
        };
        let decoded = fax(&stream, &block, 4).expect("the group 4 lines decode");
        assert_eq!(decoded, vec![0x00, 0xFF, 0x00, 0xFF]);
    }
}
