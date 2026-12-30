//! MetaImage (`.mha`, `.mhd`) reader: the ITK / MetaIO open specification used by 3D Slicer,
//! SimpleITK and medical and light-sheet microscopy challenges.
//!
//! A MetaImage file is a text header of `Tag = Value` lines ending with `ElementDataFile`.
//! For `.mha` the payload follows the header (`ElementDataFile = LOCAL`); for `.mhd` it is a
//! separate file named by `ElementDataFile`, a numbered list of slab files or a printf slice
//! pattern. Samples are stored x-fastest in little- or big-endian order, may be ASCII text,
//! and may be compressed as zlib or gzip streams (one stream for the whole volume or one per
//! slab file).

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    List { file_dim: usize },
    Pattern(String),
}

#[derive(Debug, Clone)]
struct MetaHeader {
    ndims: u32,
    dims: [u32; 4],
    x: u32,
    y: u32,
    z: u32,
    t: u32,
    samples: u32,
    pixel_type: PixelType,
    element_type: String,
    element_bytes: usize,
    binary: bool,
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

#[derive(Debug, Clone)]
struct Segment {
    path: PathBuf,
    offset: u64,
    raw_len: u64,
    expected: usize,
}

struct MetaDataset {
    path: PathBuf,
    file_len: u64,
    header_len: u64,
    header: MetaHeader,
    fs: Fs,
    main_source: Option<SourceFile>,
    segments: Vec<Segment>,
    segment_bytes: u64,
    decoded: Vec<Option<Arc<Vec<u8>>>>,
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

fn parse_data_file(value: &str, ndims: u32, path: &Path) -> Result<DataFile> {
    if value.eq_ignore_ascii_case("local") {
        return Ok(DataFile::Local);
    }
    let words: Vec<&str> = value.split_ascii_whitespace().collect();
    if words
        .first()
        .is_some_and(|first| first.eq_ignore_ascii_case("list"))
    {
        if words.len() > 2 {
            return Err(corrupt(
                path,
                format!("ElementDataFile LIST takes at most one dimension word: {value}"),
            ));
        }
        let file_dim = match words.get(1) {
            None => (ndims - 1) as usize,
            Some(word) => {
                let parsed = parse_numbers::<i64>(word, "ElementDataFile LIST", path)?;
                match parsed.as_slice() {
                    [dim] if *dim > 0 && *dim < i64::from(ndims) => *dim as usize,
                    [_] => (ndims - 1) as usize,
                    _ => {
                        return Err(corrupt(
                            path,
                            format!("ElementDataFile LIST dimension is not a number: {word}"),
                        ));
                    }
                }
            }
        };
        let file_dim = if (1..ndims as usize).contains(&file_dim) {
            file_dim
        } else {
            (ndims - 1) as usize
        };
        return Ok(DataFile::List { file_dim });
    }
    if value.contains('%') {
        return Ok(DataFile::Pattern(value.to_string()));
    }
    Ok(DataFile::External(value.to_string()))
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
    let dims_list =
        parse_numbers::<u32>(parse_required(&values, "dimsize", path)?, "DimSize", path)?;
    if dims_list.len() != ndims as usize {
        return Err(corrupt(
            path,
            format!(
                "NDims is {ndims} but DimSize holds {} values",
                dims_list.len()
            ),
        ));
    }
    if dims_list.contains(&0) {
        return Err(corrupt(
            path,
            format!("DimSize {dims_list:?} has an empty axis"),
        ));
    }
    let dims = [
        dims_list[0],
        dims_list[1],
        dims_list.get(2).copied().unwrap_or(1),
        dims_list.get(3).copied().unwrap_or(1),
    ];
    let [x, y, z, t] = dims;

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
    let compressed = parse_bool(&values, "compresseddata", false, path)?;
    let compressed_size = match values.get("compresseddatasize") {
        None => None,
        Some(value) => {
            let size = parse_numbers::<u64>(value, "CompressedDataSize", path)?
                .first()
                .copied()
                .ok_or_else(|| corrupt(path, "CompressedDataSize is empty"))?;
            (size > 0).then_some(size)
        }
    };
    let msb = if values.contains_key("binarydatabyteordermsb") {
        parse_bool(&values, "binarydatabyteordermsb", false, path)?
    } else {
        parse_bool(&values, "elementbyteordermsb", false, path)?
    };

    let data_file = parse_data_file(
        parse_required(&values, "elementdatafile", path)?,
        ndims,
        path,
    )?;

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
        dims,
        x,
        y,
        z,
        t,
        samples,
        pixel_type,
        element_type: element.to_ascii_uppercase(),
        element_bytes,
        binary,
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

    fn data_file_label(&self) -> &'static str {
        match self.data_file {
            DataFile::Local => "local",
            DataFile::External(_) => "external",
            DataFile::List { .. } => "list",
            DataFile::Pattern(_) => "pattern",
        }
    }

    fn encoded(&self) -> bool {
        !self.binary || self.compressed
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

fn read_text_lines(
    source: &SourceFile,
    start: u64,
    count: usize,
    path: &Path,
) -> Result<(Vec<String>, u64)> {
    let mut buffer = Vec::new();
    let mut offset = start;
    loop {
        let have = buffer.iter().filter(|&&byte| byte == b'\n').count();
        if have >= count {
            break;
        }
        let mut chunk = [0u8; 8192];
        let read = source
            .read_at(offset, &mut chunk)
            .map_err(|error| Error::io(path, error))?;
        if read == 0 {
            break;
        }
        offset += read as u64;
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > MAX_HEADER {
            return Err(corrupt(
                path,
                "the ElementDataFile LIST file names exceed 1 MiB",
            ));
        }
    }
    let text = std::str::from_utf8(&buffer)
        .map_err(|_| corrupt(path, "the ElementDataFile LIST file names are not UTF-8"))?;
    let mut names = Vec::with_capacity(count);
    let mut consumed = 0usize;
    let mut rest = text;
    while names.len() < count {
        let Some(end) = rest.find('\n') else {
            let trimmed = rest.trim();
            if trimmed.is_empty() {
                break;
            }
            names.push(trimmed.to_string());
            consumed += rest.len();
            break;
        };
        let line = &rest[..end];
        consumed += end + 1;
        rest = &rest[end + 1..];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Err(corrupt(
                path,
                format!("ElementDataFile LIST line {} is empty", names.len() + 1),
            ));
        }
        names.push(trimmed.to_string());
    }
    if names.len() < count {
        return Err(corrupt(
            path,
            format!(
                "ElementDataFile LIST names {} file(s), but the geometry needs {count}",
                names.len()
            ),
        ));
    }
    Ok((names, start + consumed as u64))
}

struct PatternSpec {
    pattern: String,
    min: i64,
    step: i64,
}

fn parse_slice_pattern(value: &str, count: i64, path: &Path) -> Result<PatternSpec> {
    let words: Vec<&str> = value.split_ascii_whitespace().collect();
    if words.is_empty() {
        return Err(corrupt(path, "the slice pattern is empty"));
    }
    let (pattern, numbers): (String, Vec<&str>) = if words.len() >= 5 {
        let first_number = words.len() - 3;
        (
            words[..first_number].join(" "),
            words[first_number..].to_vec(),
        )
    } else {
        (words[0].to_string(), words[1..].to_vec())
    };
    if numbers.len() > 3 {
        return Err(corrupt(
            path,
            format!("the slice pattern has more than three numbers: {value}"),
        ));
    }
    let parse = |token: &str| -> Result<i64> {
        token.parse::<i64>().map_err(|_| {
            corrupt(
                path,
                format!("the slice pattern number is invalid: {token}"),
            )
        })
    };
    let min = match numbers.first() {
        Some(token) => parse(token)?,
        None => 1,
    };
    let max = match numbers.get(1) {
        Some(token) => parse(token)?,
        None => min + (count - 1),
    };
    let step = match numbers.get(2) {
        Some(token) => parse(token)?,
        None => ((max - min) / count.max(1)).max(1),
    };
    if step <= 0 {
        return Err(corrupt(
            path,
            format!("the slice pattern step is not positive: {step}"),
        ));
    }
    if min + (count - 1) * step > max {
        return Err(corrupt(
            path,
            "the slice pattern range is shorter than the image",
        ));
    }
    Ok(PatternSpec { pattern, min, step })
}

fn pattern_conversion(conversion: char) -> Result<()> {
    match conversion {
        'd' | 'i' | 'o' | 'u' | 'x' | 'X' | 'c' => Ok(()),
        _ => Err(Error::corrupt(
            FORMAT_ID,
            format!("unsupported slice pattern conversion %{conversion}"),
        )),
    }
}

fn format_slice_name(pattern: &str, value: i64) -> Result<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut output = String::new();
    let mut index = 0usize;
    let mut conversions = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        index += 1;
        if ch != '%' {
            output.push(ch);
            continue;
        }
        if index < chars.len() && chars[index] == '%' {
            output.push('%');
            index += 1;
            continue;
        }
        let mut left = false;
        let mut plus = false;
        let mut space = false;
        let mut alternate = false;
        let mut zero = false;
        while index < chars.len() {
            match chars[index] {
                '-' => left = true,
                '+' => plus = true,
                ' ' => space = true,
                '#' => alternate = true,
                '0' => zero = true,
                _ => break,
            }
            index += 1;
        }
        let mut width = 0usize;
        let mut width_digits = 0usize;
        while index < chars.len() && chars[index].is_ascii_digit() {
            width_digits += 1;
            if width_digits > 3 {
                return Err(Error::corrupt(FORMAT_ID, "slice pattern width is too wide"));
            }
            width = width * 10 + chars[index].to_digit(10).unwrap_or(0) as usize;
            index += 1;
        }
        let mut precision = None;
        if index < chars.len() && chars[index] == '.' {
            index += 1;
            let mut digits = 0usize;
            let mut precision_digits = 0usize;
            while index < chars.len() && chars[index].is_ascii_digit() {
                precision_digits += 1;
                if precision_digits > 3 {
                    return Err(Error::corrupt(
                        FORMAT_ID,
                        "slice pattern precision is too wide",
                    ));
                }
                digits = digits * 10 + chars[index].to_digit(10).unwrap_or(0) as usize;
                index += 1;
            }
            precision = Some(digits);
        }
        while index < chars.len() && matches!(chars[index], 'h' | 'l' | 'L' | 'q' | 'j' | 'z' | 't')
        {
            index += 1;
        }
        let Some(&conversion) = chars.get(index) else {
            return Err(Error::corrupt(
                FORMAT_ID,
                "the slice pattern ends inside a conversion",
            ));
        };
        index += 1;
        pattern_conversion(conversion)?;
        conversions += 1;
        if conversions > 1 {
            return Err(Error::corrupt(
                FORMAT_ID,
                "the slice pattern has more than one conversion",
            ));
        }
        let magnitude: u64 = match conversion {
            'd' | 'i' => value.unsigned_abs(),
            'u' => value as u64,
            'o' => value as u64,
            'x' | 'X' => value as u64,
            'c' => value as u64,
            _ => unreachable!("the conversion was validated"),
        };
        let mut digits = match conversion {
            'd' | 'i' | 'u' => magnitude.to_string(),
            'o' => format!("{magnitude:o}"),
            'x' => format!("{magnitude:x}"),
            'X' => format!("{magnitude:X}"),
            'c' => char::from_u32(value as u32).unwrap_or('?').to_string(),
            _ => unreachable!("the conversion was validated"),
        };
        if conversion != 'c'
            && let Some(precision) = precision
        {
            if precision == 0 && magnitude == 0 {
                digits.clear();
            } else if digits.len() < precision {
                digits = format!("{}{}", "0".repeat(precision - digits.len()), digits);
            }
            zero = false;
        }
        let sign = match conversion {
            'd' | 'i' if value < 0 => "-",
            'd' | 'i' if plus => "+",
            'd' | 'i' if space => " ",
            _ => "",
        };
        let prefix = match conversion {
            'o' if alternate && !digits.starts_with('0') => "0".to_string(),
            'x' if alternate && magnitude != 0 => "0x".to_string(),
            'X' if alternate && magnitude != 0 => "0X".to_string(),
            _ => String::new(),
        };
        let core = format!("{sign}{prefix}{digits}");
        let pad = width.saturating_sub(core.chars().count());
        if left {
            output.push_str(&core);
            output.push_str(&" ".repeat(pad));
        } else if zero && precision.is_none() && conversion != 'c' {
            output.push_str(sign);
            output.push_str(&prefix);
            output.push_str(&"0".repeat(pad));
            output.push_str(&digits);
        } else {
            output.push_str(&" ".repeat(pad));
            output.push_str(&core);
        }
    }
    if conversions != 1 {
        return Err(Error::corrupt(
            FORMAT_ID,
            format!("the slice pattern needs exactly one conversion: {pattern}"),
        ));
    }
    Ok(output)
}

fn ascii_float(token: &str, path: &Path, index: usize) -> Result<f64> {
    let lower = token.to_ascii_lowercase();
    if lower.starts_with("nan") || lower == "+nan" || lower == "-nan" {
        return Ok(f64::NAN);
    }
    if matches!(lower.as_str(), "inf" | "+inf" | "infinity" | "+infinity") {
        return Ok(f64::INFINITY);
    }
    if matches!(lower.as_str(), "-inf" | "-infinity") {
        return Ok(f64::NEG_INFINITY);
    }
    token.parse::<f64>().map_err(|_| {
        corrupt(
            path,
            format!("ASCII value {index} is not a number: {token}"),
        )
    })
}

fn encode_ascii_value(
    token: &str,
    pixel_type: PixelType,
    path: &Path,
    index: usize,
    output: &mut Vec<u8>,
) -> Result<()> {
    match pixel_type {
        PixelType::Int8 => {
            let value = match token.parse::<i64>() {
                Ok(value) => value as i8,
                Err(_) => ascii_float(token, path, index)? as i8,
            };
            output.extend_from_slice(&value.to_le_bytes());
        }
        PixelType::Int16 => {
            let value = match token.parse::<i64>() {
                Ok(value) => value as i16,
                Err(_) => ascii_float(token, path, index)? as i16,
            };
            output.extend_from_slice(&value.to_le_bytes());
        }
        PixelType::Int32 => {
            let value = match token.parse::<i64>() {
                Ok(value) => value as i32,
                Err(_) => ascii_float(token, path, index)? as i32,
            };
            output.extend_from_slice(&value.to_le_bytes());
        }
        PixelType::Int64 => {
            let value = match token.parse::<i64>() {
                Ok(value) => value,
                Err(_) => ascii_float(token, path, index)? as i64,
            };
            output.extend_from_slice(&value.to_le_bytes());
        }
        PixelType::Uint8 => {
            let value = match token.parse::<u64>() {
                Ok(value) => value as u8,
                Err(_) => ascii_float(token, path, index)? as u8,
            };
            output.push(value);
        }
        PixelType::Uint16 => {
            let value = match token.parse::<u64>() {
                Ok(value) => value as u16,
                Err(_) => ascii_float(token, path, index)? as u16,
            };
            output.extend_from_slice(&value.to_le_bytes());
        }
        PixelType::Uint32 => {
            let value = match token.parse::<u64>() {
                Ok(value) => value as u32,
                Err(_) => ascii_float(token, path, index)? as u32,
            };
            output.extend_from_slice(&value.to_le_bytes());
        }
        PixelType::Uint64 => {
            let value = match token.parse::<u64>() {
                Ok(value) => value,
                Err(_) => ascii_float(token, path, index)? as u64,
            };
            output.extend_from_slice(&value.to_le_bytes());
        }
        PixelType::Float => {
            let value = match token.parse::<f32>() {
                Ok(value) => value,
                Err(_) => ascii_float(token, path, index)? as f32,
            };
            output.extend_from_slice(&value.to_le_bytes());
        }
        PixelType::Double => {
            let value = ascii_float(token, path, index)?;
            output.extend_from_slice(&value.to_le_bytes());
        }
        _ => {
            return Err(Error::corrupt(
                FORMAT_ID,
                format!(
                    "{}: ASCII data of type {pixel_type:?} cannot be converted",
                    path.display()
                ),
            ));
        }
    }
    Ok(())
}

fn decode_ascii(
    text: &[u8],
    pixel_type: PixelType,
    element_bytes: usize,
    expected: usize,
    path: &Path,
) -> Result<Vec<u8>> {
    let text = std::str::from_utf8(text)
        .map_err(|_| corrupt(path, "the ASCII element data is not UTF-8 text"))?;
    let values = expected / element_bytes;
    let mut output = Vec::with_capacity(expected);
    let mut tokens = text
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|token| !token.is_empty());
    for index in 0..values {
        let token = tokens.next().ok_or_else(|| {
            corrupt(
                path,
                format!("the ASCII payload holds {index} values; the geometry declares {values}"),
            )
        })?;
        encode_ascii_value(token, pixel_type, path, index, &mut output)?;
    }
    Ok(output)
}

fn read_source_bytes(
    source: &SourceFile,
    segment: &Segment,
    offset: u64,
    len: usize,
    path: &Path,
) -> Result<Vec<u8>> {
    let end = offset
        .checked_add(len as u64)
        .ok_or_else(|| corrupt(path, "the payload offset overflows"))?;
    if end > segment.raw_len {
        return Err(Error::corrupt_at(
            FORMAT_ID,
            segment.offset + segment.raw_len,
            format!(
                "{}: bytes {offset}..{end} are wanted but only {} payload bytes exist (truncated?)",
                segment.path.display(),
                segment.raw_len
            ),
        ));
    }
    let mut buffer = vec![0u8; len];
    source
        .read_exact_at(segment.offset + offset, &mut buffer)
        .map_err(|error| Error::io(&segment.path, error))?;
    Ok(buffer)
}

fn read_segment_bytes(
    fs: &Fs,
    segment: &Segment,
    offset: u64,
    len: usize,
    path: &Path,
) -> Result<Vec<u8>> {
    let end = offset
        .checked_add(len as u64)
        .ok_or_else(|| corrupt(path, "the payload offset overflows"))?;
    if end > segment.raw_len {
        return Err(Error::corrupt_at(
            FORMAT_ID,
            segment.offset + segment.raw_len,
            format!(
                "{}: bytes {offset}..{end} are wanted but only {} payload bytes exist (truncated?)",
                segment.path.display(),
                segment.raw_len
            ),
        ));
    }
    let file = open_file(fs, &segment.path)?;
    let mut buffer = vec![0u8; len];
    file.read_exact_at(segment.offset + offset, &mut buffer)
        .map_err(|error| Error::io(&segment.path, error))?;
    Ok(buffer)
}

impl MetaDataset {
    fn open_input(input: &Input) -> Result<Self> {
        let path = input.path().to_path_buf();
        let fs = input.fs().clone();
        let mut source = open_file(&fs, &path)?;
        let file_len = source
            .metadata()
            .map_err(|error| Error::io(&path, error))?
            .len();
        let (header_bytes, header_end) = read_header_bytes(&mut source, &path)?;
        let mut header = parse_header(&header_bytes, &path)?;
        let voxel_bytes = header.element_bytes * header.samples as usize;
        let mut segments = Vec::new();
        let segment_bytes;
        let mut header_len = header_end;
        let mut main_source = None;

        match header.data_file.clone() {
            DataFile::Local => {
                main_source = Some(source);
                segments.push(Segment {
                    path: path.clone(),
                    offset: header_end,
                    raw_len: file_len.saturating_sub(header_end),
                    expected: header.expected_bytes as usize,
                });
                segment_bytes = header.expected_bytes;
            }
            DataFile::External(name) => {
                let resolved = resolve_payload(&path, &name);
                let (resolved, raw_len) = match fs.metadata(&resolved) {
                    Ok(meta) => (resolved, meta.len()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        let mut gz_name = resolved.as_os_str().to_os_string();
                        gz_name.push(".gz");
                        let gz_path = PathBuf::from(gz_name);
                        match fs.metadata(&gz_path) {
                            Ok(meta) => {
                                header.compressed = true;
                                header.binary = true;
                                (gz_path, meta.len())
                            }
                            Err(_) => {
                                return Err(Error::corrupt(
                                    FORMAT_ID,
                                    format!("data file {} {MISSING_MEMBER}", resolved.display()),
                                ));
                            }
                        }
                    }
                    Err(error) => {
                        return Err(corrupt(
                            &path,
                            format!("cannot read data file {}: {error}", resolved.display()),
                        ));
                    }
                };
                segments.push(Segment {
                    path: resolved,
                    offset: 0,
                    raw_len,
                    expected: header.expected_bytes as usize,
                });
                segment_bytes = header.expected_bytes;
            }
            DataFile::List { file_dim } => {
                let elements_per_file: u64 = header.dims[..file_dim]
                    .iter()
                    .map(|&value| u64::from(value))
                    .product();
                let files: u64 = header.dims[file_dim..header.ndims as usize]
                    .iter()
                    .map(|&value| u64::from(value))
                    .product();
                let label = header.data_file_label();
                if files == 0 {
                    return Err(corrupt(&path, format!("{label} payload holds no slabs")));
                }
                let count = usize::try_from(files)
                    .map_err(|_| corrupt(&path, "the number of slab files overflows"))?;
                let (names, header_stop) = read_text_lines(&source, header_end, count, &path)?;
                header_len = header_stop;
                let bytes = elements_per_file * voxel_bytes as u64;
                let bytes = usize::try_from(bytes)
                    .map_err(|_| corrupt(&path, "the slab size overflows"))?;
                segment_bytes = elements_per_file * voxel_bytes as u64;
                for (index, name) in names.iter().enumerate() {
                    let resolved = resolve_payload(&path, name);
                    let raw_len =
                        fs.metadata(&resolved)
                            .map(|meta| meta.len())
                            .map_err(|error| {
                                corrupt(
                                    &path,
                                    format!(
                                        "data file {} {MISSING_MEMBER} (slab {}): {error}",
                                        resolved.display(),
                                        index + 1
                                    ),
                                )
                            })?;
                    segments.push(Segment {
                        path: resolved,
                        offset: 0,
                        raw_len,
                        expected: bytes,
                    });
                }
            }
            DataFile::Pattern(spec) => {
                let count_axis = *header
                    .dims
                    .get(header.ndims as usize - 1)
                    .expect("the dimension count is valid");
                let count = i64::from(count_axis);
                let parsed = parse_slice_pattern(&spec, count, &path)?;
                let slice_bytes = header.expected_bytes / u64::from(count_axis);
                let bytes = usize::try_from(slice_bytes)
                    .map_err(|_| corrupt(&path, "the slice size overflows"))?;
                segment_bytes = slice_bytes;
                for index in 0..count {
                    let value = parsed.min + index * parsed.step;
                    let name = format_slice_name(&parsed.pattern, value)?;
                    let resolved = resolve_payload(&path, &name);
                    let raw_len =
                        fs.metadata(&resolved)
                            .map(|meta| meta.len())
                            .map_err(|error| {
                                corrupt(
                                    &path,
                                    format!(
                                        "slice file {} {MISSING_MEMBER} (slice {value}): {error}",
                                        resolved.display()
                                    ),
                                )
                            })?;
                    segments.push(Segment {
                        path: resolved,
                        offset: 0,
                        raw_len,
                        expected: bytes,
                    });
                }
            }
        }
        let decoded = vec![None; segments.len()];
        Ok(Self {
            path,
            file_len,
            header_len,
            header,
            fs,
            main_source,
            segments,
            segment_bytes,
            decoded,
        })
    }

    fn decode_segment(&mut self, index: usize) -> Result<Arc<Vec<u8>>> {
        if let Some(buffer) = self.decoded.get(index).and_then(Option::as_ref) {
            return Ok(Arc::clone(buffer));
        }
        let segment = self
            .segments
            .get(index)
            .ok_or_else(|| {
                corrupt(
                    &self.path,
                    format!("payload segment {index} does not exist"),
                )
            })?
            .clone();
        let header = &self.header;
        let fs = self.fs.clone();
        let main_path = self.path.clone();
        let compressed = header.compressed;
        let binary = header.binary;
        let compressed_size = header.compressed_size;
        let pixel_type = header.pixel_type;
        let element_bytes = header.element_bytes;
        let expected = segment.expected;
        let key = (segment.path.clone(), segment.offset, expected);
        let buffer = crate::core::cache::decoded(key, || {
            if binary {
                if compressed {
                    let compressed_len = compressed_size.unwrap_or(segment.raw_len);
                    if compressed_len == 0 || compressed_len > segment.raw_len {
                        return Err(Error::corrupt(
                            FORMAT_ID,
                            format!(
                                "{}: the compressed payload declares {compressed_len} bytes but {} are present (truncated?)",
                                segment.path.display(),
                                segment.raw_len
                            ),
                        ));
                    }
                    let length = usize::try_from(compressed_len).map_err(|_| {
                        corrupt(&main_path, "the compressed payload size overflows")
                    })?;
                    let raw = read_segment_bytes(&fs, &segment, 0, length, &main_path)?;
                    crate::core::cache::inflate(
                        Cursor::new(raw),
                        &segment.path,
                        FORMAT_ID,
                        expected,
                    )
                } else {
                    read_segment_bytes(&fs, &segment, 0, expected, &main_path)
                }
            } else {
                let raw =
                    read_segment_bytes(&fs, &segment, 0, segment.raw_len as usize, &main_path)?;
                decode_ascii(&raw, pixel_type, element_bytes, expected, &segment.path)
            }
        })?;
        self.decoded[index] = Some(Arc::clone(&buffer));
        Ok(buffer)
    }

    fn read_expected(&mut self, offset: u64, len: usize) -> Result<Vec<u8>> {
        let end = offset
            .checked_add(len as u64)
            .ok_or_else(|| corrupt(&self.path, "the payload offset overflows"))?;
        if end > self.header.expected_bytes {
            return Err(Error::corrupt_at(
                FORMAT_ID,
                self.header.expected_bytes,
                format!(
                    "plane bytes {offset}..{end} lie past the {} bytes the geometry declares",
                    self.header.expected_bytes
                ),
            ));
        }
        let segment_bytes = self.segment_bytes.max(1);
        let encoded = self.header.encoded();
        let mut output = Vec::with_capacity(len);
        let mut at = offset;
        while at < end {
            let index = (at / segment_bytes) as usize;
            let local = at % segment_bytes;
            let take = (end - at).min(segment_bytes - local) as usize;
            if encoded {
                let buffer = self.decode_segment(index)?;
                let start = usize::try_from(local)
                    .map_err(|_| corrupt(&self.path, "the segment offset overflows"))?;
                let stop = start
                    .checked_add(take)
                    .filter(|stop| *stop <= buffer.len())
                    .ok_or_else(|| {
                        Error::corrupt_at(
                            FORMAT_ID,
                            self.segments[index].offset + self.segments[index].raw_len,
                            format!(
                                "{}: a plane lies past the decoded payload",
                                self.segments[index].path.display()
                            ),
                        )
                    })?;
                output.extend_from_slice(&buffer[start..stop]);
            } else {
                let segment = self.segments[index].clone();
                let buffer = match (&self.main_source, segment.path == self.path) {
                    (Some(source), true) => {
                        read_source_bytes(source, &segment, local, take, &self.path)?
                    }
                    _ => read_segment_bytes(&self.fs, &segment, local, take, &self.path)?,
                };
                output.extend_from_slice(&buffer);
            }
            at += take as u64;
        }
        Ok(output)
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
            .insert("binary_data".into(), Value::from(h.binary));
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
        if self.segments.len() > 1 {
            image
                .extra
                .insert("data_files".into(), Value::from(self.segments.len()));
        }
        image
            .extra
            .insert("data_file_kind".into(), Value::from(h.data_file_label()));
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

    fn payload_notes(&self) -> Vec<String> {
        let h = &self.header;
        let mut notes = Vec::new();
        if !h.binary {
            notes.push(format!(
                "ASCII element data (BinaryData = False): {} values are parsed from text",
                h.expected_bytes as usize / h.element_bytes
            ));
        }
        if h.compressed && h.binary {
            if self.segments.len() == 1 {
                notes.push(format!(
                    "compressed payload: {} bytes of zlib/gzip decompress to {} bytes",
                    h.compressed_len(self.segments[0].raw_len),
                    h.expected_bytes
                ));
            } else {
                notes.push(format!(
                    "compressed payload: {} files hold one compressed stream each, {} bytes decompressed in total",
                    self.segments.len(),
                    h.expected_bytes
                ));
            }
        }
        match &h.data_file {
            DataFile::List { .. } => notes.push(format!(
                "payload split across a list of {} files",
                self.segments.len()
            )),
            DataFile::Pattern(_) => notes.push(format!(
                "payload split across {} files named by a slice pattern",
                self.segments.len()
            )),
            _ => {}
        }
        if h.msb && h.binary && h.element_bytes > 1 {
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
        let mut truncated = 0usize;
        for segment in &self.segments {
            let needed = if !h.binary {
                0
            } else if h.compressed {
                h.compressed_len(segment.raw_len)
            } else {
                segment.expected as u64
            };
            if h.binary && segment.raw_len < needed {
                truncated += 1;
            }
        }
        if truncated > 0 {
            if self.segments.len() == 1 {
                notes.push(format!(
                    "payload is short: {} bytes are present but more are needed (run `grana validate`)",
                    self.segments[0].raw_len
                ));
            } else {
                notes.push(format!(
                    "{truncated} of {} payload files are shorter than the geometry needs (run `grana validate`)",
                    self.segments.len()
                ));
            }
        }
        notes
    }
}

impl Dataset for MetaDataset {
    fn info(&self) -> Result<FileInfo> {
        let h = &self.header;
        let image = self.image_info();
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
            notes: self.payload_notes(),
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
            "images[].extra.binary_data",
            "images[].extra.binary_data_byte_order_msb",
            "images[].extra.data_file_kind",
        ] {
            map.insert(key.into(), Source::Spec);
        }
        map
    }

    fn entries(&self) -> Result<Vec<LsEntry>> {
        let h = &self.header;
        let payload_size = if h.binary && h.compressed {
            self.segments
                .iter()
                .map(|segment| h.compressed_len(segment.raw_len))
                .sum()
        } else if h.binary {
            self.segments
                .iter()
                .map(|segment| segment.expected as u64)
                .sum()
        } else {
            self.segments.iter().map(|segment| segment.raw_len).sum()
        };
        let mut payload = json!({
            "compressed": h.compressed,
            "binary": h.binary,
            "dims": [h.x, h.y, h.z, h.t],
            "samples_per_pixel": h.samples,
            "element_type": h.element_type,
            "data_file": h.data_file_label(),
            "files": self.segments.len(),
        });
        if self.segments.len() == 1 && self.segments[0].path != self.path {
            payload["file"] = Value::from(self.segments[0].path.display().to_string());
        }
        Ok(vec![
            LsEntry {
                kind: "header".into(),
                name: "MetaImage header".into(),
                offset: Some(0),
                size: Some(self.header_len),
                image: None,
                details: json!({ "tags": h.tags.len(), "ndims": h.ndims }),
            },
            LsEntry {
                kind: "image".into(),
                name: "pixels".into(),
                offset: Some(self.segments.first().map_or(0, |segment| segment.offset)),
                size: Some(payload_size),
                image: Some(0),
                details: payload,
            },
        ])
    }

    fn member_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for segment in &self.segments {
            if segment.path != self.path && !files.contains(&segment.path) {
                files.push(segment.path.clone());
            }
        }
        files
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
        let swap = h.binary && h.msb && h.element_bytes > 1;
        let element_bytes = h.element_bytes;
        let width = h.x;
        let height = h.y;
        let mut data = self.read_expected(start, len)?;
        if swap {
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
        let h = self.header.clone();
        let count = self.segments.len();
        if h.compressed && h.binary {
            report.performed(if count == 1 {
                "zlib/gzip payload decompresses to the declared sample count".into()
            } else {
                format!("{count} compressed payload streams each decompress to their declared slab")
            });
        } else if !h.binary {
            report.performed("ASCII element text parses to the declared sample count");
        }
        for index in 0..count {
            let segment = self.segments[index].clone();
            let label = if count == 1 {
                String::new()
            } else {
                format!(" (segment {}/{})", index + 1, count)
            };
            if h.binary && !h.compressed {
                if segment.raw_len < segment.expected as u64 {
                    report.push(
                        Finding::error(
                            "truncated",
                            format!(
                                "{}{label} holds {} bytes but the geometry declares {}",
                                segment.path.display(),
                                segment.raw_len,
                                segment.expected
                            ),
                        )
                        .at(segment.offset + segment.raw_len),
                    );
                } else if segment.raw_len > segment.expected as u64 {
                    report.push(Finding::info(
                        "trailing_bytes",
                        format!(
                            "{}{label}: {} bytes follow the declared samples",
                            segment.path.display(),
                            segment.raw_len - segment.expected as u64
                        ),
                    ));
                }
            } else {
                if h.binary && h.compressed {
                    let compressed_len = h.compressed_len(segment.raw_len);
                    if compressed_len == 0 || compressed_len > segment.raw_len {
                        report.push(
                            Finding::error(
                                "truncated",
                                format!(
                                    "{}{label}: compressed payload declares {compressed_len} bytes but {} are present",
                                    segment.path.display(),
                                    segment.raw_len
                                ),
                            )
                            .at(segment.offset + segment.raw_len),
                        );
                        continue;
                    }
                }
                if let Err(error) = self.decode_segment(index) {
                    let code = if h.binary { "decompress" } else { "ascii" };
                    report.push(Finding::error(code, error.to_string()));
                }
            }
        }
        Ok(report)
    }

    fn check_headers(&mut self) -> Result<CheckReport> {
        let mut report = CheckReport::new(self.path.display().to_string(), FORMAT_ID);
        report.performed("MetaImage header tags and geometry");
        report.performed("declared payload length of every file against its size on disk");
        let h = self.header.clone();
        let count = self.segments.len();
        for (index, segment) in self.segments.iter().enumerate() {
            let label = if count == 1 {
                String::new()
            } else {
                format!(" (segment {}/{})", index + 1, count)
            };
            if !h.binary {
                if segment.raw_len == 0 {
                    report.push(Finding::error(
                        "truncated",
                        format!(
                            "{}{label} is empty but ASCII samples are declared",
                            segment.path.display()
                        ),
                    ));
                }
                continue;
            }
            let needed = if h.compressed {
                h.compressed_len(segment.raw_len)
            } else {
                segment.expected as u64
            };
            if segment.raw_len < needed {
                report.push(
                    Finding::error(
                        "truncated",
                        format!(
                            "{}{label} holds {} bytes but {needed} are needed",
                            segment.path.display(),
                            segment.raw_len
                        ),
                    )
                    .at(segment.offset + segment.raw_len),
                );
            }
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
                "Binary and ASCII payloads, single external files (also `.gz`), `ElementDataFile LIST` and printf slice patterns are read; each compressed slab is one zlib or gzip stream".into(),
                "Scalar samples and 3-channel RGB are exposed; other ElementNumberOfChannels values are refused".into(),
                "ObjectType Mesh and Tensor files are refused".into(),
                "ElementSpacing is converted from millimetres to micrometres as the MetaIO specification defines; 1 1 1 is often uncalibrated placeholder spacing".into(),
                "MetaImage writing is not provided".into(),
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

    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn reads_compressed_big_endian_and_external_payloads() {
        let values: Vec<i16> = (0..24).map(|v| v * 7 - 30).collect();
        let big: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect();
        let compressed = zlib(&big);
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

    #[test]
    fn reads_ascii_list_pattern_and_gzip_slabs() {
        let values: Vec<u16> = (0..24).map(|v| v * 11).collect();
        let ascii = values
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(" \n");
        let ascii_path = temp("ascii.mha");
        let header = "ObjectType = Image\nNDims = 3\nBinaryData = False\nDimSize = 4 3 2\nElementType = MET_USHORT\nElementDataFile = LOCAL\n";
        std::fs::write(&ascii_path, format!("{header}{ascii}\n")).unwrap();
        let mut dataset = MetaImageReader.open(&ascii_path).unwrap();
        assert!(dataset.check().unwrap().ok);
        let plane = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 0, t: 0 })
            .unwrap();
        let got: Vec<u16> = plane
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        assert_eq!(got, values[..12]);
        std::fs::remove_file(&ascii_path).unwrap();

        let list_dir =
            std::env::temp_dir().join(format!("grana-metaimage-{}-list", std::process::id()));
        std::fs::create_dir_all(&list_dir).unwrap();
        let raw_bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(list_dir.join("slab0.bin"), &raw_bytes[..24]).unwrap();
        std::fs::write(list_dir.join("slab1.bin"), &raw_bytes[24..]).unwrap();
        let list_mhd = list_dir.join("list.mhd");
        std::fs::write(
            &list_mhd,
            "ObjectType = Image\nNDims = 3\nBinaryData = True\nDimSize = 4 3 2\nElementType = MET_USHORT\nElementDataFile = LIST\nslab0.bin\nslab1.bin\n",
        )
        .unwrap();
        let mut dataset = MetaImageReader.open(&list_mhd).unwrap();
        assert!(dataset.check().unwrap().ok);
        let plane = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 1, t: 0 })
            .unwrap();
        assert_eq!(plane.data, raw_bytes[24..]);
        assert_eq!(dataset.member_files().len(), 2);
        std::fs::remove_file(&list_mhd).unwrap();

        let compressed_slabs = [
            ("slice_001.zraw", gzip(&raw_bytes[..24])),
            ("slice_002.zraw", zlib(&raw_bytes[24..])),
        ];
        for (name, bytes) in &compressed_slabs {
            std::fs::write(list_dir.join(name), bytes).unwrap();
        }
        let pattern_mhd = list_dir.join("pattern.mhd");
        std::fs::write(
            &pattern_mhd,
            "ObjectType = Image\nNDims = 3\nBinaryData = True\nCompressedData = True\nDimSize = 4 3 2\nElementType = MET_USHORT\nElementDataFile = slice_%03d.zraw 1 2 1\n",
        )
        .unwrap();
        let mut dataset = MetaImageReader.open(&pattern_mhd).unwrap();
        assert!(dataset.check().unwrap().ok);
        let plane = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 1, t: 0 })
            .unwrap();
        assert_eq!(plane.data, raw_bytes[24..]);
        let first = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 0, t: 0 })
            .unwrap();
        assert_eq!(first.data, raw_bytes[..24]);
        std::fs::remove_file(&pattern_mhd).unwrap();

        let external_gz = list_dir.join("payload.raw.gz");
        std::fs::write(&external_gz, gzip(&raw_bytes)).unwrap();
        let gz_mhd = list_dir.join("gz.mhd");
        std::fs::write(
            &gz_mhd,
            "ObjectType = Image\nNDims = 3\nBinaryData = True\nDimSize = 4 3 2\nElementType = MET_USHORT\nElementDataFile = payload.raw\n",
        )
        .unwrap();
        let mut dataset = MetaImageReader.open(&gz_mhd).unwrap();
        assert!(dataset.check().unwrap().ok);
        let plane = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 1, t: 0 })
            .unwrap();
        assert_eq!(plane.data, raw_bytes[24..]);
        std::fs::remove_file(&gz_mhd).unwrap();
        std::fs::remove_file(&external_gz).unwrap();
        std::fs::remove_dir_all(&list_dir).unwrap();
    }

    #[test]
    fn formats_slice_patterns_and_rejects_bad_ones() {
        assert_eq!(
            format_slice_name("slice_%03d.zraw", 7).unwrap(),
            "slice_007.zraw"
        );
        assert_eq!(format_slice_name("s%x.raw", 255).unwrap(), "sff.raw");
        assert_eq!(format_slice_name("s%-4d.raw", 3).unwrap(), "s3   .raw");
        assert!(format_slice_name("s%d_%d.raw", 1).is_err());
        let path = Path::new("x.mhd");
        let spec = parse_slice_pattern("slice_%03d.zraw 1 4 2", 2, path).unwrap();
        assert_eq!((spec.min, spec.step), (1, 2));
        assert!(parse_slice_pattern("slice_%03d.zraw 1 2 1", 3, path).is_err());
        assert!(parse_slice_pattern("slice_%03d.zraw 1 5 0", 2, path).is_err());
    }
}
