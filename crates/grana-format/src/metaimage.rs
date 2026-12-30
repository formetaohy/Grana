//! MetaImage (`.mha`, `.mhd`) reader: the ITK / MetaIO open specification used by 3D Slicer,
//! SimpleITK and medical and light-sheet microscopy challenges.
//!
//! A MetaImage file is a text header of `Tag = Value` lines ending with `ElementDataFile`.
//! For `.mha` the payload follows the header (`ElementDataFile = LOCAL`); for `.mhd` it is a
//! separate raw file named by `ElementDataFile`. Binary samples are stored x-fastest in
//! little- or big-endian order and may be one zlib stream (`CompressedData = True`).

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde_json::{Map, Value, json};

use crate::core::error::MISSING_MEMBER;
use crate::core::model::{
    ChannelInfo, CheckReport, DetectConfidence, FileInfo, Finding, FormatDescriptor, ImageInfo,
    LsEntry, PhysicalSize,
};
use crate::core::pixel::MAX_PLANE_BYTES;
use crate::core::provenance::{Confidence, ProvenanceMap, Source};
use crate::core::reader::{Dataset, Detection, FormatReader, PlaneIndex, has_extension};
use crate::core::source::{Fs, Input, SourceFile};
use crate::core::{Error, PixelType, Plane, Result};

/// Format id used on the command line and in JSON.
pub const FORMAT_ID: &str = "metaimage";
const EXTENSIONS: [&str; 2] = ["mha", "mhd"];
const NAME: &str = "MetaImage (ITK/MetaIO)";
const MAX_HEADER: usize = 1 << 20;

/// The MetaImage reader.
#[derive(Debug, Default, Clone, Copy)]
pub struct MetaImageReader;

#[derive(Debug, Clone, PartialEq, Eq)]
enum DataFile {
    Local,
    External(String),
}

#[derive(Debug, Clone)]
struct MetaHeader {
    ndims: u32,
    x: u32,
    y: u32,
    z: u32,
    t: u32,
    samples: u32,
    pixel_type: PixelType,
    element_type: String,
    element_bytes: usize,
    msb: bool,
    compressed: bool,
    compressed_size: Option<u64>,
    spacing_mm: [f64; 3],
    data_file: DataFile,
    plane_bytes: usize,
    expected_bytes: u64,
    tags: Vec<(String, String)>,
    values: BTreeMap<String, String>,
}

struct MetaDataset {
    path: PathBuf,
    file_len: u64,
    header_end: u64,
    header: MetaHeader,
    source: SourceFile,
    payload_path: PathBuf,
    payload_file: Option<SourceFile>,
    payload_offset: u64,
    payload_len: u64,
    decoded: Option<Arc<Vec<u8>>>,
}

fn corrupt(path: &Path, detail: impl Into<String>) -> Error {
    Error::corrupt(FORMAT_ID, format!("{}: {}", path.display(), detail.into()))
}

fn header_key(line: &[u8]) -> std::result::Result<Option<String>, String> {
    if !line.is_ascii() {
        return Err("the header holds non-ASCII bytes before ElementDataFile".into());
    }
    let text = std::str::from_utf8(line).expect("ASCII bytes are UTF-8");
    let trimmed = text.trim_end_matches(['\r', '\n']).trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let Some((key, _)) = trimmed.split_once('=') else {
        return Err(format!("header line is not 'Tag = Value': {trimmed}"));
    };
    let key = key.trim().to_ascii_lowercase();
    if key.is_empty() {
        return Err("header line has an empty tag name".into());
    }
    Ok(Some(key))
}

fn read_header_bytes(file: &mut SourceFile, path: &Path) -> Result<(Vec<u8>, u64)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut line_start = 0usize;
    let mut line_number = 0usize;
    loop {
        let count = file.read(&mut chunk).map_err(|e| Error::io(path, e))?;
        if count == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..count]);
        if line_start == 0 && buffer.starts_with(&[0xEF, 0xBB, 0xBF]) {
            return Err(corrupt(path, "a UTF-8 byte-order mark precedes the header"));
        }
        if buffer.len() > MAX_HEADER {
            return Err(corrupt(
                path,
                "the header exceeds 1 MiB without an ElementDataFile line",
            ));
        }
        let mut cursor = line_start;
        while let Some(position) = buffer[cursor..].iter().position(|&b| b == b'\n') {
            let end = cursor + position + 1;
            line_number += 1;
            let key = header_key(&buffer[cursor..end])
                .map_err(|detail| corrupt(path, format!("line {line_number}: {detail}")))?;
            cursor = end;
            if key.as_deref() == Some("elementdatafile") {
                return Ok((buffer[..end].to_vec(), end as u64));
            }
        }
        line_start = cursor;
    }
    let trailing = buffer[line_start..].to_vec();
    match header_key(&trailing).map_err(|detail| corrupt(path, detail))? {
        Some(key) if key == "elementdatafile" => {
            let end = buffer.len() as u64;
            Ok((buffer, end))
        }
        _ => Err(corrupt(path, "the header has no ElementDataFile line")),
    }
}

fn parse_required<'a>(
    tags: &'a BTreeMap<String, String>,
    key: &str,
    path: &Path,
) -> Result<&'a str> {
    tags.get(key)
        .map(String::as_str)
        .ok_or_else(|| corrupt(path, format!("the header has no {key} tag")))
}

fn parse_bool(
    tags: &BTreeMap<String, String>,
    key: &str,
    default: bool,
    path: &Path,
) -> Result<bool> {
    match tags.get(key) {
        None => Ok(default),
        Some(value) => match value.to_ascii_lowercase().as_str() {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            _ => Err(corrupt(
                path,
                format!("{key} is not True or False: {value}"),
            )),
        },
    }
}

fn parse_numbers<T: std::str::FromStr>(value: &str, key: &str, path: &Path) -> Result<Vec<T>> {
    value
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|token| !token.is_empty())
        .map(|token| {
            token.parse::<T>().map_err(|_| {
                corrupt(
                    path,
                    format!("{key} holds a value that is not a number: {token}"),
                )
            })
        })
        .collect()
}

fn element_type(name: &str) -> Option<(PixelType, usize)> {
    Some(match name.to_ascii_uppercase().as_str() {
        "MET_CHAR" | "CHAR" => (PixelType::Int8, 1),
        "MET_UCHAR" | "UCHAR" => (PixelType::Uint8, 1),
        "MET_SHORT" | "SHORT" => (PixelType::Int16, 2),
        "MET_USHORT" | "USHORT" => (PixelType::Uint16, 2),
        "MET_INT" | "INT" => (PixelType::Int32, 4),
        "MET_UINT" | "UINT" => (PixelType::Uint32, 4),
        "MET_LONG" | "LONG" => (PixelType::Int32, 4),
        "MET_ULONG" | "ULONG" => (PixelType::Uint32, 4),
        "MET_LONGLONG" | "LONGLONG" => (PixelType::Int64, 8),
        "MET_ULONGLONG" | "ULONGLONG" => (PixelType::Uint64, 8),
        "MET_FLOAT" | "FLOAT" => (PixelType::Float, 4),
        "MET_DOUBLE" | "DOUBLE" => (PixelType::Double, 8),
        _ => return None,
    })
}

fn parse_header(bytes: &[u8], path: &Path) -> Result<MetaHeader> {
    let text = std::str::from_utf8(bytes).map_err(|_| corrupt(path, "the header is not text"))?;
    let mut tags = Vec::new();
    let mut values = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            return Err(corrupt(
                path,
                format!("header line is not 'Tag = Value': {trimmed}"),
            ));
        };
        let key = key.trim();
        let value = value.trim();
        tags.push((key.to_string(), value.to_string()));
        values.insert(key.to_ascii_lowercase(), value.to_string());
    }

    let object = parse_required(&values, "objecttype", path)?;
    if !object.eq_ignore_ascii_case("image") {
        return Err(Error::unsupported(
            FORMAT_ID,
            format!("ObjectType {object}"),
            "Only ObjectType Image is read; Mesh and Tensor MetaImage files are not.",
        ));
    }
    let ndims: u32 = parse_numbers::<u32>(parse_required(&values, "ndims", path)?, "NDims", path)?
        .first()
        .copied()
        .ok_or_else(|| corrupt(path, "NDims is empty"))?;
    if !(2..=4).contains(&ndims) {
        return Err(Error::unsupported(
            FORMAT_ID,
            format!("NDims={ndims}"),
            "MetaImage files with 2, 3 or 4 dimensions (X Y Z T) are read.",
        ));
    }
    let dims = parse_numbers::<u32>(parse_required(&values, "dimsize", path)?, "DimSize", path)?;
    if dims.len() != ndims as usize {
        return Err(corrupt(
            path,
            format!("NDims is {ndims} but DimSize holds {} values", dims.len()),
        ));
    }
    if dims.contains(&0) {
        return Err(corrupt(path, format!("DimSize {dims:?} has an empty axis")));
    }
    let x = dims[0];
    let y = dims[1];
    let z = dims.get(2).copied().unwrap_or(1);
    let t = dims.get(3).copied().unwrap_or(1);

    let element = parse_required(&values, "elementtype", path)?;
    let (pixel_type, element_bytes) = element_type(element).ok_or_else(|| {
        Error::unsupported(
            FORMAT_ID,
            format!("ElementType {element}"),
            "MET_CHAR, MET_UCHAR, MET_SHORT, MET_USHORT, MET_INT, MET_UINT, MET_LONG, MET_ULONG, MET_LONGLONG, MET_ULONGLONG, MET_FLOAT and MET_DOUBLE are read.",
        )
    })?;

    let samples = match values.get("elementnumberofchannels") {
        None => 1,
        Some(value) => {
            let parsed = parse_numbers::<u32>(value, "ElementNumberOfChannels", path)?;
            match parsed.as_slice() {
                [1] => 1,
                [3] => 3,
                [] => return Err(corrupt(path, "ElementNumberOfChannels is empty")),
                [other, ..] => {
                    return Err(Error::unsupported(
                        FORMAT_ID,
                        format!("ElementNumberOfChannels={other}"),
                        "Scalar (1) and RGB (3) samples per pixel are read.",
                    ));
                }
            }
        }
    };

    let binary = parse_bool(&values, "binarydata", true, path)?;
    if !binary {
        return Err(Error::unsupported(
            FORMAT_ID,
            "ASCII element data (BinaryData = False)",
            "Convert the file to binary MetaImage (.mha or .mhd with BinaryData = True).",
        ));
    }
    let compressed = parse_bool(&values, "compresseddata", false, path)?;
    let compressed_size = match values.get("compresseddatasize") {
        None => None,
        Some(value) => {
            let size = parse_numbers::<u64>(value, "CompressedDataSize", path)?
                .first()
                .copied()
                .ok_or_else(|| corrupt(path, "CompressedDataSize is empty"))?;
            Some(size)
        }
    };
    let msb = if values.contains_key("binarydatabyteordermsb") {
        parse_bool(&values, "binarydatabyteordermsb", false, path)?
    } else {
        parse_bool(&values, "elementbyteordermsb", false, path)?
    };

    let data_file = match parse_required(&values, "elementdatafile", path)? {
        value if value.eq_ignore_ascii_case("local") => DataFile::Local,
        value if value.to_ascii_uppercase().starts_with("LIST") => {
            return Err(Error::unsupported(
                FORMAT_ID,
                "ElementDataFile LIST",
                "Files whose payload is split across a list of files are not read; merge them into one .mha first.",
            ));
        }
        value => DataFile::External(value.to_string()),
    };

    let mut spacing_mm = [1.0, 1.0, 1.0];
    if let Some(value) = values.get("elementspacing") {
        let parsed = parse_numbers::<f64>(value, "ElementSpacing", path)?;
        for (axis, value) in parsed.iter().enumerate().take(3) {
            if !value.is_finite() || *value < 0.0 {
                return Err(corrupt(path, format!("ElementSpacing holds {value}")));
            }
            spacing_mm[axis] = *value;
        }
        if ndims == 2 {
            spacing_mm[2] = 1.0;
        }
    }

    let plane_bytes_u64 = u64::from(x)
        .checked_mul(u64::from(y))
        .and_then(|v| v.checked_mul(u64::from(samples)))
        .and_then(|v| v.checked_mul(element_bytes as u64))
        .ok_or_else(|| corrupt(path, "the plane size overflows"))?;
    if plane_bytes_u64 > MAX_PLANE_BYTES {
        return Err(Error::unsupported(
            FORMAT_ID,
            format!("planes of {plane_bytes_u64} bytes"),
            "Planes larger than 4 GiB are not assembled in memory.",
        ));
    }
    let plane_bytes = usize::try_from(plane_bytes_u64)
        .map_err(|_| corrupt(path, "the plane size exceeds the address space"))?;
    let expected_bytes = plane_bytes_u64
        .checked_mul(u64::from(z))
        .and_then(|v| v.checked_mul(u64::from(t)))
        .ok_or_else(|| corrupt(path, "the volume size overflows"))?;

    Ok(MetaHeader {
        ndims,
        x,
        y,
        z,
        t,
        samples,
        pixel_type,
        element_type: element.to_ascii_uppercase(),
        element_bytes,
        msb,
        compressed,
        compressed_size,
        spacing_mm,
        data_file,
        plane_bytes,
        expected_bytes,
        tags,
        values,
    })
}

impl MetaHeader {
    fn plane_offset(&self, z: u32, t: u32) -> u64 {
        (u64::from(t) * u64::from(self.z) + u64::from(z)) * self.plane_bytes as u64
    }

    fn compressed_len(&self, payload_len: u64) -> u64 {
        self.compressed_size.unwrap_or(payload_len)
    }

    fn physical_size(&self) -> PhysicalSize {
        let um = |mm: f64| (mm.is_finite() && mm > 0.0).then_some(mm * 1000.0);
        let x = um(self.spacing_mm[0]);
        let y = um(self.spacing_mm[1]);
        let z = if self.ndims >= 3 {
            um(self.spacing_mm[2])
        } else {
            None
        };
        if x.is_none() || y.is_none() {
            return PhysicalSize::micrometres(None, None, None);
        }
        PhysicalSize::micrometres(x, y, z)
    }

    fn json_number_list(&self, key: &str) -> Option<Value> {
        let value = self.values.get(key)?;
        let parsed = value
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|token| !token.is_empty())
            .map(|token| {
                token
                    .parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Value::Array(
            parsed.into_iter().map(Value::Number).collect(),
        ))
    }
}

fn resolve_payload(path: &Path, name: &str) -> PathBuf {
    let candidate = Path::new(name);
    if candidate.is_absolute() {
        return candidate.to_path_buf();
    }
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(candidate),
        _ => candidate.to_path_buf(),
    }
}

fn open_file(fs: &Fs, path: &Path) -> Result<SourceFile> {
    fs.open(path).map_err(|error| Error::io(path, error))
}

fn inflate(
    file: &mut SourceFile,
    path: &Path,
    offset: u64,
    compressed: u64,
    expected: usize,
) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| Error::io(path, error))?;
    let limited = Read::take(&mut *file, compressed);
    let mut decoder = flate2::read::ZlibDecoder::new(limited);
    let mut output = Vec::with_capacity(expected.min(64 << 20));
    let mut buffer = [0u8; 1 << 16];
    loop {
        let count = decoder
            .read(&mut buffer)
            .map_err(|error| corrupt(path, format!("the zlib payload does not decode: {error}")))?;
        if count == 0 {
            break;
        }
        if output.len() + count > expected {
            return Err(corrupt(
                path,
                format!("the zlib payload decodes past the {expected} bytes its geometry declares"),
            ));
        }
        output.extend_from_slice(&buffer[..count]);
    }
    if output.len() != expected {
        return Err(corrupt(
            path,
            format!(
                "the zlib payload decodes to {} bytes; the geometry declares {expected}",
                output.len()
            ),
        ));
    }
    Ok(output)
}

type CacheKey = (PathBuf, u64, usize);

fn decoded_cache() -> &'static Mutex<HashMap<CacheKey, Weak<Vec<u8>>>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, Weak<Vec<u8>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

impl MetaDataset {
    fn open_input(input: &Input) -> Result<Self> {
        let path = input.path();
        let fs = input.fs();
        let mut source = open_file(fs, path)?;
        let file_len = source
            .metadata()
            .map_err(|error| Error::io(path, error))?
            .len();
        let (header_bytes, header_end) = read_header_bytes(&mut source, path)?;
        let header = parse_header(&header_bytes, path)?;
        let (payload_path, payload_offset, payload_file, payload_len) = match &header.data_file {
            DataFile::Local => (
                path.to_path_buf(),
                header_end,
                None,
                file_len.saturating_sub(header_end),
            ),
            DataFile::External(name) => {
                let resolved = resolve_payload(path, name);
                let file = fs.open(&resolved).map_err(|error| {
                    if error.kind() == std::io::ErrorKind::NotFound {
                        Error::corrupt(
                            FORMAT_ID,
                            format!("data file {} {MISSING_MEMBER}", resolved.display()),
                        )
                    } else {
                        Error::io(&resolved, error)
                    }
                })?;
                let len = file
                    .metadata()
                    .map_err(|error| Error::io(&resolved, error))?
                    .len();
                (resolved, 0, Some(file), len)
            }
        };
        Ok(Self {
            path: path.to_path_buf(),
            file_len,
            header_end,
            header,
            source,
            payload_path,
            payload_file,
            payload_offset,
            payload_len,
            decoded: None,
        })
    }

    fn read_payload(&mut self, offset: u64, len: usize) -> Result<Vec<u8>> {
        let end = offset.checked_add(len as u64);
        if end.is_none_or(|end| end > self.payload_len) {
            return Err(Error::corrupt_at(
                FORMAT_ID,
                self.payload_offset + self.payload_len,
                format!(
                    "plane bytes {offset}..{} need more than the {} bytes the payload holds (truncated?)",
                    offset.saturating_add(len as u64),
                    self.payload_len
                ),
            ));
        }
        let path = self.payload_path.clone();
        let file = match self.payload_file.as_mut() {
            Some(file) => file,
            None => &mut self.source,
        };
        file.seek(SeekFrom::Start(self.payload_offset + offset))
            .map_err(|error| Error::io(&path, error))?;
        let mut buffer = vec![0u8; len];
        file.read_exact(&mut buffer)
            .map_err(|error| Error::io(&path, error))?;
        Ok(buffer)
    }

    fn decoded(&mut self) -> Result<Arc<Vec<u8>>> {
        if let Some(buffer) = &self.decoded {
            return Ok(Arc::clone(buffer));
        }
        let expected = usize::try_from(self.header.expected_bytes).map_err(|_| {
            corrupt(
                &self.path,
                "the decompressed payload exceeds the address space",
            )
        })?;
        let key = (self.payload_path.clone(), self.payload_offset, expected);
        if let Some(buffer) = decoded_cache()
            .lock()
            .ok()
            .and_then(|cache| cache.get(&key).and_then(Weak::upgrade))
        {
            self.decoded = Some(Arc::clone(&buffer));
            return Ok(buffer);
        }
        let compressed = self.header.compressed_len(self.payload_len);
        let end = self.payload_offset.checked_add(compressed);
        if compressed == 0 || end.is_none_or(|end| end > self.payload_offset + self.payload_len) {
            return Err(Error::corrupt_at(
                FORMAT_ID,
                self.payload_offset + self.payload_len,
                format!(
                    "the compressed payload declares {compressed} bytes but {} follow the header (truncated?)",
                    self.payload_len
                ),
            ));
        }
        let offset = self.payload_offset;
        let path = self.payload_path.clone();
        let file = match self.payload_file.as_mut() {
            Some(file) => file,
            None => &mut self.source,
        };
        let buffer = Arc::new(inflate(file, &path, offset, compressed, expected)?);
        let mut resolved = Arc::clone(&buffer);
        if let Ok(mut cache) = decoded_cache().lock() {
            cache.retain(|_, weak| weak.strong_count() > 0);
            let entry = cache.entry(key).or_insert_with(|| Arc::downgrade(&buffer));
            match entry.upgrade() {
                Some(existing) => resolved = existing,
                None => *entry = Arc::downgrade(&buffer),
            }
        }
        self.decoded = Some(Arc::clone(&resolved));
        Ok(resolved)
    }

    fn image_info(&self) -> ImageInfo {
        let h = &self.header;
        let mut image = ImageInfo::new(0, h.x, h.y, h.pixel_type);
        image.size_z = h.z;
        image.size_t = h.t;
        image.size_c = 1;
        image.samples_per_pixel = h.samples;
        image.dimension_order = if h.samples == 1 {
            "XYZTC".into()
        } else {
            "XYCZT".into()
        };
        image.physical_size = h.physical_size();
        image.channels = vec![ChannelInfo::default()];
        image.extra.insert("ndims".into(), Value::from(h.ndims));
        image
            .extra
            .insert("element_type".into(), Value::from(h.element_type.clone()));
        image
            .extra
            .insert("binary_data_byte_order_msb".into(), Value::from(h.msb));
        image
            .extra
            .insert("compressed_data".into(), Value::from(h.compressed));
        if let Some(size) = h.compressed_size {
            image
                .extra
                .insert("compressed_data_size".into(), Value::from(size));
        }
        image.extra.insert(
            "element_spacing_mm".into(),
            Value::Array(
                h.spacing_mm
                    .iter()
                    .map(|value| Value::from(*value))
                    .collect(),
            ),
        );
        for (tag, name) in [
            ("offset", "offset"),
            ("transformmatrix", "transform_matrix"),
        ] {
            if let Some(list) = h.json_number_list(tag) {
                image.extra.insert(name.into(), list);
            }
        }
        if let Some(orientation) = h.values.get("anatomicalorientation") {
            image.extra.insert(
                "anatomical_orientation".into(),
                Value::from(orientation.clone()),
            );
        }
        image.finish()
    }
}

impl Dataset for MetaDataset {
    fn info(&self) -> Result<FileInfo> {
        let h = &self.header;
        let image = self.image_info();
        let mut notes = Vec::new();
        if h.compressed {
            notes.push(format!(
                "compressed payload: {} bytes of zlib decompress to {} bytes",
                h.compressed_len(self.payload_len),
                h.expected_bytes
            ));
        }
        if h.msb && h.element_bytes > 1 {
            notes.push("big-endian samples are converted to little-endian when read".into());
        }
        if h.samples > 1 {
            notes.push("ElementNumberOfChannels: RGB samples are interleaved per voxel".into());
        }
        if h.ndims == 4 {
            notes.push("NDims=4: the fourth dimension is exposed as time frames".into());
        }
        if h.spacing_mm == [1.0, 1.0, 1.0] {
            notes.push(
                "ElementSpacing 1 1 1 mm is often written when no calibration is known; pass --spacing with the real voxel size".into(),
            );
        }
        if self.payload_len < h.compressed_len(self.payload_len) && h.compressed {
            notes.push(format!(
                "the compressed payload is short: {} bytes follow the header",
                self.payload_len
            ));
        } else if !h.compressed && self.payload_len < h.expected_bytes {
            notes.push(format!(
                "file holds {} data bytes but the header describes {}; it appears truncated (run `grana validate`)",
                self.payload_len, h.expected_bytes
            ));
        }
        Ok(FileInfo {
            path: self.path.display().to_string(),
            size_bytes: self.file_len,
            format: MetaImageReader.descriptor(),
            format_version: None,
            images: vec![image],
            tables: Vec::new(),
            spectra: Vec::new(),
            traces: Vec::new(),
            plane_count: u64::from(h.z) * u64::from(h.t),
            notes,
        })
    }

    fn vendor_metadata(&self) -> Result<Value> {
        let mut map = Map::new();
        for (key, value) in &self.header.tags {
            map.insert(key.clone(), Value::from(value.clone()));
        }
        Ok(Value::Object(map))
    }

    fn provenance(&self) -> ProvenanceMap {
        let mut map = ProvenanceMap::new();
        for key in [
            "images[].size_x",
            "images[].size_y",
            "images[].size_z",
            "images[].size_t",
            "images[].pixel_type",
            "images[].samples_per_pixel",
            "images[].dimension_order",
            "images[].physical_size",
            "images[].extra.ndims",
            "images[].extra.element_type",
            "images[].extra.element_spacing_mm",
            "images[].extra.compressed_data",
            "images[].extra.binary_data_byte_order_msb",
        ] {
            map.insert(key.into(), Source::Spec);
        }
        map
    }

    fn entries(&self) -> Result<Vec<LsEntry>> {
        let h = &self.header;
        let payload_size = if h.compressed {
            h.compressed_len(self.payload_len)
        } else {
            h.expected_bytes
        };
        let mut payload = json!({
            "compressed": h.compressed,
            "dims": [h.x, h.y, h.z, h.t],
            "samples_per_pixel": h.samples,
            "element_type": h.element_type,
        });
        if self.payload_file.is_some() {
            payload["file"] = Value::from(self.payload_path.display().to_string());
        }
        Ok(vec![
            LsEntry {
                kind: "header".into(),
                name: "MetaImage header".into(),
                offset: Some(0),
                size: Some(self.header_end),
                image: None,
                details: json!({ "tags": h.tags.len(), "ndims": h.ndims }),
            },
            LsEntry {
                kind: "image".into(),
                name: "pixels".into(),
                offset: Some(self.payload_offset),
                size: Some(payload_size),
                image: Some(0),
                details: payload,
            },
        ])
    }

    fn member_files(&self) -> Vec<PathBuf> {
        match self.payload_file {
            Some(_) => vec![self.payload_path.clone()],
            None => Vec::new(),
        }
    }

    fn read_plane(&mut self, image: u32, plane: PlaneIndex) -> Result<Plane> {
        let h = &self.header;
        if image != 0 || plane.c != 0 || plane.z >= h.z || plane.t >= h.t {
            return Err(Error::Usage(format!(
                "image {image}, channel {}, z {} and frame {} lie outside this MetaImage (one image, 1 channel, {} z, {} frames)",
                plane.c, plane.z, plane.t, h.z, h.t
            )));
        }
        let start = h.plane_offset(plane.z, plane.t);
        let len = h.plane_bytes;
        let pixel_type = h.pixel_type;
        let samples = h.samples;
        let msb = h.msb;
        let element_bytes = h.element_bytes;
        let width = h.x;
        let height = h.y;
        let compressed = h.compressed;
        let mut data = if compressed {
            let buffer = self.decoded()?;
            let end = usize::try_from(start)
                .ok()
                .and_then(|start| start.checked_add(len))
                .ok_or_else(|| corrupt(&self.path, "the plane offset overflows"))?;
            if end > buffer.len() {
                return Err(corrupt(
                    &self.path,
                    "a plane lies past the decompressed payload",
                ));
            }
            let start = end - len;
            buffer[start..end].to_vec()
        } else {
            self.read_payload(start, len)?
        };
        if msb && element_bytes > 1 {
            for sample in data.chunks_exact_mut(element_bytes) {
                sample.reverse();
            }
        }
        Ok(Plane {
            width,
            height,
            pixel_type,
            samples_per_pixel: samples,
            data,
        })
    }

    fn check(&mut self) -> Result<CheckReport> {
        let mut report = CheckReport::new(self.path.display().to_string(), FORMAT_ID);
        report.performed("MetaImage header tags and geometry");
        report.performed("payload length against the declared dimensions and element type");
        let compressed = self.header.compressed;
        let expected = self.header.expected_bytes;
        let payload_len = self.payload_len;
        let offset = self.payload_offset;
        if compressed {
            report.performed("zlib payload decompresses to the declared sample count");
            if let Err(error) = self.decoded() {
                report.push(Finding::error("decompress", error.to_string()));
            }
        } else if payload_len < expected {
            report.push(
                Finding::error(
                    "truncated",
                    format!(
                        "the payload holds {payload_len} bytes but the geometry declares {expected}"
                    ),
                )
                .at(offset + payload_len),
            );
        } else if payload_len > expected {
            report.push(Finding::info(
                "trailing_bytes",
                format!(
                    "{} bytes follow the declared samples",
                    payload_len - expected
                ),
            ));
        }
        Ok(report)
    }

    fn check_headers(&mut self) -> Result<CheckReport> {
        let mut report = CheckReport::new(self.path.display().to_string(), FORMAT_ID);
        report.performed("MetaImage header tags and geometry");
        report.performed("declared payload length against the file size");
        let h = &self.header;
        let needed = if h.compressed {
            h.compressed_len(self.payload_len)
        } else {
            h.expected_bytes
        };
        if self.payload_len < needed {
            report.push(
                Finding::error(
                    "truncated",
                    format!(
                        "the payload holds {} bytes but {} are needed",
                        self.payload_len, needed
                    ),
                )
                .at(self.payload_offset + self.payload_len),
            );
        }
        Ok(report)
    }
}

fn looks_like(head: &[u8]) -> bool {
    let limit = head.len().min(MAX_HEADER);
    let mut seen = BTreeMap::new();
    let mut start = 0usize;
    while start < limit && seen.len() <= 64 {
        let end = head[start..limit]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(limit, |position| start + position + 1);
        let line = &head[start..end];
        if !line.is_ascii() {
            break;
        }
        let trimmed = std::str::from_utf8(line).unwrap_or_default().trim();
        start = end;
        if trimmed.is_empty() {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            break;
        };
        let key = key.trim().to_ascii_lowercase();
        seen.insert(key.clone(), value.trim().to_string());
        if key == "elementdatafile" {
            break;
        }
    }
    let image = seen
        .get("objecttype")
        .is_some_and(|value| value.eq_ignore_ascii_case("image"));
    image
        && (seen.contains_key("ndims") || seen.contains_key("dimsize"))
        && (seen.contains_key("elementtype") || seen.contains_key("elementdatafile"))
}

impl FormatReader for MetaImageReader {
    fn descriptor(&self) -> FormatDescriptor {
        FormatDescriptor {
            id: FORMAT_ID.into(),
            name: NAME.into(),
            vendor: "MetaIO / ITK open specification (3D Slicer, SimpleITK, microscopy challenges)".into(),
            extensions: EXTENSIONS.map(String::from).to_vec(),
            family: "microscopy".into(),
            can_read: true,
            can_write: false,
            confidence: Confidence::Medium,
            known_gaps: vec![
                "ASCII element data (BinaryData = False) and ElementDataFile LIST are refused".into(),
                "Compressed payloads are decoded as one zlib stream; concatenated per-section streams are not".into(),
                "Scalar samples and 3-channel RGB are exposed; other ElementNumberOfChannels values are refused".into(),
                "ObjectType Mesh and Tensor files are refused".into(),
                "ElementSpacing is converted from millimetres to micrometres as the MetaIO specification defines; 1 1 1 is often uncalibrated placeholder spacing".into(),
            ],
        }
    }

    fn sniff(&self, head: &[u8], path: &Path) -> Option<Detection> {
        if looks_like(head) {
            return Some(Detection {
                format_id: FORMAT_ID,
                confidence: DetectConfidence::Definite,
                note: None,
            });
        }
        if has_extension(path, &EXTENSIONS) {
            return Some(Detection {
                format_id: FORMAT_ID,
                confidence: DetectConfidence::ExtensionOnly,
                note: Some(
                    "MetaImage extension, but the header does not look like MetaImage".into(),
                ),
            });
        }
        None
    }

    fn open(&self, path: &Path) -> Result<Box<dyn Dataset>> {
        self.open_input(&Input::local(path))
    }

    fn open_input(&self, input: &Input) -> Result<Box<dyn Dataset>> {
        Ok(Box::new(MetaDataset::open_input(input)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("grana-metaimage-{}-{name}", std::process::id()))
    }

    #[test]
    fn reads_compressed_big_endian_and_external_payloads() {
        let values: Vec<i16> = (0..24).map(|v| v * 7 - 30).collect();
        let big: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect();
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&big).unwrap();
        let compressed = encoder.finish().unwrap();
        let header = format!(
            "ObjectType = Image\nNDims = 3\nBinaryData = True\nBinaryDataByteOrderMSB = True\nCompressedData = True\nCompressedDataSize = {}\nDimSize = 4 3 2\nElementType = MET_SHORT\nElementSpacing = 0.5 0.5 2\nElementDataFile = LOCAL\n",
            compressed.len()
        );
        assert!(looks_like(header.as_bytes()));
        let path = temp("compressed.mha");
        let mut bytes = header.clone().into_bytes();
        bytes.extend_from_slice(&compressed);
        std::fs::write(&path, bytes).unwrap();
        let mut dataset = MetaImageReader.open(&path).unwrap();
        let info = dataset.info().unwrap();
        let image = &info.images[0];
        assert_eq!(
            (image.size_x, image.size_y, image.size_z, image.size_t),
            (4, 3, 2, 1)
        );
        assert_eq!(image.pixel_type, PixelType::Int16);
        assert_eq!(image.physical_size.x, Some(500.0));
        assert!(dataset.check().unwrap().ok);
        let plane = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 1, t: 0 })
            .unwrap();
        let expected: Vec<u8> = values[12..24]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        assert_eq!(plane.data, expected);
        std::fs::remove_file(&path).unwrap();

        let raw = temp("external.raw");
        let mhd = temp("external.mhd");
        let pixels: Vec<u8> = (0u8..24).collect();
        std::fs::write(&raw, &pixels).unwrap();
        std::fs::write(
            &mhd,
            format!(
                "ObjectType = Image\nNDims = 4\nBinaryData = True\nDimSize = 4 3 1 2\nElementType = MET_UCHAR\nElementSpacing = 1 1 1\nElementDataFile = {}\n",
                raw.file_name().unwrap().to_string_lossy()
            ),
        )
        .unwrap();
        let mut dataset = MetaImageReader.open(&mhd).unwrap();
        let info = dataset.info().unwrap();
        assert_eq!(info.images[0].size_t, 2);
        let frame = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 0, t: 1 })
            .unwrap();
        assert_eq!(frame.data, pixels[12..]);
        std::fs::remove_file(&raw).unwrap();
        assert!(matches!(
            MetaImageReader.open(&mhd),
            Err(Error::Corrupt { .. })
        ));
        std::fs::remove_file(&mhd).unwrap();
    }
}
