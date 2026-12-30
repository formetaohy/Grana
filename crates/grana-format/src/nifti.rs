//! NIfTI-1 (`.nii`, `.nii.gz`) reader: the open Neuroimaging Informatics Technology
//! Initiative format also used for 3D light-sheet microscopy patches and volumes.
//!
//! A NIfTI-1 file is a 348-byte header followed by a 4-byte extender and (when
//! `vox_offset` moves past it) optional extensions, then voxels stored x-fastest.
//! Datatypes, scaling (`scl_slope`, `scl_inter`) and orientation (`qform`/`sform`)
//! follow the NIfTI-1 specification.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::core::bytes::{Endian, be_i32, le_i32, until_nul};
use crate::core::error::{Error, Result};
use crate::core::gzip::GzipSource;
use crate::core::model::{
    ChannelInfo, CheckReport, DetectConfidence, FileInfo, Finding, FormatDescriptor, ImageInfo,
    LsEntry, PhysicalSize,
};
use crate::core::pixel::{MAX_PLANE_BYTES, PixelType, Plane};
use crate::core::provenance::{Confidence, ProvenanceMap, Source};
use crate::core::reader::{Dataset, Detection, FormatReader, PlaneIndex, has_extension};
use crate::core::source::{ByteSource, Fs, Input, SourceFile};

/// Format id used on the command line and in JSON.
pub const FORMAT_ID: &str = "nifti";
const EXTENSIONS: [&str; 2] = ["nii", "nii.gz"];
const NAME: &str = "NIfTI-1 (Neuroimaging Informatics Technology Initiative)";
const HEADER_LEN: usize = 348;
const MIN_DATA_OFFSET: u64 = 352;
const MAGIC_SINGLE: &[u8; 4] = b"n+1\0";
const MAGIC_PAIR: &[u8; 4] = b"ni1\0";
const MAGIC_V2: &[u8; 4] = b"n+2\0";

/// The NIfTI-1 reader.
#[derive(Debug, Default, Clone, Copy)]
pub struct NiftiReader;

#[derive(Debug, Clone)]
struct NiftiHeader {
    ndims: u32,
    x: u32,
    y: u32,
    z: u32,
    t: u32,
    samples: u32,
    raw_type: PixelType,
    pixel_type: PixelType,
    element_bytes: usize,
    msb: bool,
    scaled: bool,
    slope: f64,
    inter: f64,
    scaling_ignored: bool,
    spacing_um: [Option<f64>; 3],
    time_increment_s: Option<f64>,
    time_unit_assumed_s: bool,
    spatial_unit_assumed_mm: bool,
    vox_offset: u64,
    declared_vox_offset: f64,
    datatype_code: i16,
    bitpix: i16,
    expected_bitpix: i16,
    qform_code: i16,
    sform_code: i16,
    sform: Option<[f64; 12]>,
    quatern: Option<[f64; 6]>,
    bad_transform: bool,
    pixdim: [f64; 8],
    xyzt_units: u8,
    intent_code: i16,
    intent_name: Option<String>,
    description: Option<String>,
    aux_file: Option<String>,
    plane_bytes: usize,
    expected_bytes: u64,
}

struct NiftiDataset {
    path: PathBuf,
    file_len: u64,
    gzip: bool,
    header: NiftiHeader,
    source: SourceFile,
    decoded_gzip: Option<Box<GzipSource>>,
}

fn corrupt(path: &Path, detail: impl Into<String>) -> Error {
    Error::corrupt(FORMAT_ID, format!("{}: {}", path.display(), detail.into()))
}

fn corrupt_at(path: &Path, offset: u64, detail: impl Into<String>) -> Error {
    Error::corrupt_at(
        FORMAT_ID,
        offset,
        format!("{}: {}", path.display(), detail.into()),
    )
}

fn text_field(bytes: &[u8]) -> Option<String> {
    let trimmed = std::str::from_utf8(until_nul(bytes)).ok()?.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn positive_mm(value: f64) -> Option<f64> {
    (value.is_finite() && value.abs() > 0.0).then(|| value.abs())
}

fn datatype(code: i16) -> Option<(PixelType, usize, u32)> {
    Some(match code {
        2 => (PixelType::Uint8, 1, 1),
        4 => (PixelType::Int16, 2, 1),
        8 => (PixelType::Int32, 4, 1),
        16 => (PixelType::Float, 4, 1),
        64 => (PixelType::Double, 8, 1),
        128 => (PixelType::Uint8, 1, 3),
        256 => (PixelType::Int8, 1, 1),
        512 => (PixelType::Uint16, 2, 1),
        768 => (PixelType::Uint32, 4, 1),
        1024 => (PixelType::Int64, 8, 1),
        1280 => (PixelType::Uint64, 8, 1),
        _ => return None,
    })
}

fn parse_header(bytes: &[u8], path: &Path) -> Result<NiftiHeader> {
    if bytes.len() < HEADER_LEN {
        return Err(corrupt(
            path,
            format!(
                "the header holds {} bytes; NIfTI-1 needs {HEADER_LEN}",
                bytes.len()
            ),
        ));
    }
    let endian = if le_i32(bytes, 0) == Some(540) || be_i32(bytes, 0) == Some(540) {
        return Err(Error::unsupported(
            FORMAT_ID,
            "NIfTI-2 headers (sizeof_hdr 540)",
            "Convert the file to single-file NIfTI-1 (.nii or .nii.gz).",
        ));
    } else if le_i32(bytes, 0) == Some(348) {
        Endian::Little
    } else if be_i32(bytes, 0) == Some(348) {
        Endian::Big
    } else {
        let raw = le_i32(bytes, 0).unwrap_or_default();
        return Err(corrupt(
            path,
            format!("sizeof_hdr is {raw} rather than 348; this is not a NIfTI-1 header"),
        ));
    };
    let magic = &bytes[344..348];
    if magic == MAGIC_V2 {
        return Err(Error::unsupported(
            FORMAT_ID,
            "NIfTI-2 headers",
            "Convert the file to single-file NIfTI-1 (.nii or .nii.gz).",
        ));
    }
    if magic == MAGIC_PAIR {
        return Err(Error::unsupported(
            FORMAT_ID,
            "two-file NIfTI-1 (.hdr/.img) pairs",
            "Convert the pair to a single-file .nii or .nii.gz (for example with nibabel or dcm2niix).",
        ));
    }
    if magic != MAGIC_SINGLE {
        return Err(corrupt(
            path,
            "the magic is neither n+1 (single-file NIfTI-1) nor ni1 (paired NIfTI-1)",
        ));
    }

    let i16_at = |at: usize| -> i16 {
        endian
            .i16(bytes, at)
            .expect("the header slice covers all 348 bytes")
    };
    let f32_at = |at: usize| -> f64 {
        f64::from(
            endian
                .f32(bytes, at)
                .expect("the header slice covers all 348 bytes"),
        )
    };

    let dim: [i16; 8] = [40, 42, 44, 46, 48, 50, 52, 54].map(i16_at);
    let ndims = dim[0];
    if !(2..=4).contains(&ndims) {
        return Err(Error::unsupported(
            FORMAT_ID,
            format!("NDims={ndims}"),
            "NIfTI files with 2, 3 or 4 dimensions (X Y Z T) are read.",
        ));
    }
    let ndims = ndims as u32;
    let sizes: Vec<u32> = dim[1..=ndims as usize]
        .iter()
        .map(|&value| u32::try_from(value).unwrap_or(0))
        .collect();
    if sizes.contains(&0) {
        return Err(corrupt(
            path,
            format!("DimSize {sizes:?} has an empty or negative axis"),
        ));
    }
    let x = sizes[0];
    let y = sizes[1];
    let z = sizes.get(2).copied().unwrap_or(1);
    let t = sizes.get(3).copied().unwrap_or(1);

    let datatype_code = i16_at(70);
    let (raw_type, element_bytes, samples) = datatype(datatype_code).ok_or_else(|| {
        Error::unsupported(
            FORMAT_ID,
            format!("datatype code {datatype_code}"),
            "Unsigned and signed 8/16/32/64-bit integers, float32, float64 and RGB24 are read.",
        )
    })?;
    let bitpix = i16_at(72);
    let expected_bitpix = i16::try_from(raw_pixel_bits(element_bytes, samples))
        .expect("NIfTI element sizes fit an i16 bit count");

    let raw_plane_bytes = u64::from(x)
        .checked_mul(u64::from(y))
        .and_then(|v| v.checked_mul(u64::from(samples)))
        .and_then(|v| v.checked_mul(element_bytes as u64))
        .ok_or_else(|| corrupt(path, "the plane size overflows"))?;
    if raw_plane_bytes > MAX_PLANE_BYTES {
        return Err(Error::unsupported(
            FORMAT_ID,
            format!("planes of {raw_plane_bytes} bytes"),
            "Planes larger than 4 GiB are not assembled in memory.",
        ));
    }
    let plane_bytes = usize::try_from(raw_plane_bytes)
        .map_err(|_| corrupt(path, "the plane size exceeds the address space"))?;
    let expected_bytes = raw_plane_bytes
        .checked_mul(u64::from(z))
        .and_then(|v| v.checked_mul(u64::from(t)))
        .ok_or_else(|| corrupt(path, "the volume size overflows"))?;

    let declared_vox_offset = f32_at(108);
    if !declared_vox_offset.is_finite() || declared_vox_offset < 0.0 {
        return Err(corrupt(
            path,
            format!("vox_offset holds {declared_vox_offset}"),
        ));
    }
    let vox_offset = if declared_vox_offset < MIN_DATA_OFFSET as f64 {
        MIN_DATA_OFFSET
    } else {
        declared_vox_offset.floor() as u64
    };

    let slope_raw = f32_at(112);
    let inter_raw = f32_at(116);
    let slope = if slope_raw.is_finite() && slope_raw != 0.0 {
        slope_raw
    } else {
        1.0
    };
    let inter = if inter_raw.is_finite() {
        inter_raw
    } else {
        0.0
    };
    let scaling_requested = slope != 1.0 || inter != 0.0;
    let scaled = samples == 1 && scaling_requested;
    let scaling_ignored = samples > 1 && scaling_requested;
    let pixel_type = if scaled { PixelType::Float } else { raw_type };

    let pixdim: [f64; 8] = std::array::from_fn(|axis| f32_at(76 + axis * 4));
    let xyzt_units = bytes[123];
    let space_code = xyzt_units & 0x07;
    let (space_factor, spatial_unit_assumed_mm) = match space_code {
        1 => (1.0e6, false),
        2 => (1.0e3, false),
        3 => (1.0, false),
        0 => (1.0e3, true),
        _ => (1.0e3, true),
    };
    let spacing_um = [
        positive_mm(pixdim[1]).map(|value| value * space_factor),
        positive_mm(pixdim[2]).map(|value| value * space_factor),
        if ndims >= 3 {
            positive_mm(pixdim[3]).map(|value| value * space_factor)
        } else {
            None
        },
    ];
    let time_code = (xyzt_units >> 3) & 0x07;
    let mut time_increment_s = None;
    let mut time_unit_assumed_s = false;
    if t > 1 {
        let period = positive_mm(pixdim[4]);
        match (period, time_code) {
            (Some(value), 0) => {
                time_increment_s = Some(value);
                time_unit_assumed_s = true;
            }
            (Some(value), 8) => time_increment_s = Some(value),
            (Some(value), 16) => time_increment_s = Some(value * 1.0e-3),
            (Some(value), 24) => time_increment_s = Some(value * 1.0e-6),
            (Some(value), 32) if value > 0.0 => time_increment_s = Some(1.0 / value),
            _ => {}
        }
    }

    let qform_code = i16_at(252);
    let sform_code = i16_at(254);
    let reading_q = qform_code > 0;
    let reading_s = sform_code > 0;
    let quatern_values: [f64; 6] = std::array::from_fn(|index| f32_at(256 + index * 4));
    let sform_values: [f64; 12] = std::array::from_fn(|index| f32_at(280 + index * 4));
    let mut bad_transform = false;
    let quatern = if reading_q {
        if quatern_values.iter().all(|value| value.is_finite()) {
            Some(quatern_values)
        } else {
            bad_transform = true;
            None
        }
    } else {
        None
    };
    let sform = if reading_s {
        if sform_values.iter().all(|value| value.is_finite()) {
            Some(sform_values)
        } else {
            bad_transform = true;
            None
        }
    } else {
        None
    };

    Ok(NiftiHeader {
        ndims,
        x,
        y,
        z,
        t,
        samples,
        raw_type,
        pixel_type,
        element_bytes,
        msb: endian == Endian::Big,
        scaled,
        slope,
        inter,
        scaling_ignored,
        spacing_um,
        time_increment_s,
        time_unit_assumed_s,
        spatial_unit_assumed_mm,
        vox_offset,
        declared_vox_offset,
        datatype_code,
        bitpix,
        expected_bitpix,
        qform_code,
        sform_code,
        sform,
        quatern,
        bad_transform,
        pixdim,
        xyzt_units,
        intent_code: i16_at(68),
        intent_name: text_field(&bytes[328..344]),
        description: text_field(&bytes[148..228]),
        aux_file: text_field(&bytes[228..252]),
        plane_bytes,
        expected_bytes,
    })
}

fn raw_pixel_bits(element_bytes: usize, samples: u32) -> usize {
    element_bytes * 8 * samples as usize
}

impl NiftiHeader {
    fn physical_size(&self) -> PhysicalSize {
        PhysicalSize::micrometres(self.spacing_um[0], self.spacing_um[1], self.spacing_um[2])
    }

    fn plane_offset(&self, z: u32, t: u32) -> u64 {
        (u64::from(t) * u64::from(self.z) + u64::from(z)) * self.plane_bytes as u64
    }

    fn total_bytes(&self) -> u64 {
        self.vox_offset.saturating_add(self.expected_bytes)
    }

    fn json_numbers(&self, values: &[f64]) -> Value {
        Value::Array(values.iter().map(|value| Value::from(*value)).collect())
    }
}

impl NiftiDataset {
    fn open_input(input: &Input) -> Result<Self> {
        let path = input.path().to_path_buf();
        let fs: Fs = input.fs().clone();
        let source = fs.open(&path).map_err(|error| Error::io(&path, error))?;
        let file_len = source
            .metadata()
            .map_err(|error| Error::io(&path, error))?
            .len();
        let mut raw_head = vec![0u8; (file_len.min(64 * 1024)) as usize];
        if !raw_head.is_empty() {
            source
                .read_exact_at(0, &mut raw_head)
                .map_err(|error| Error::io(&path, error))?;
        }
        let gzip = raw_head.len() >= 3 && raw_head[0] == 0x1f && raw_head[1] == 0x8b;
        let header_bytes = if gzip {
            let inflated = crate::core::gzip::peek(&raw_head, MIN_DATA_OFFSET as usize)
                .ok_or_else(|| corrupt(&path, "the gzip member header is incomplete or damaged"))?;
            if inflated.len() < HEADER_LEN {
                return Err(corrupt(
                    &path,
                    format!(
                        "the gzip stream decodes to {} bytes; a NIfTI-1 header needs {HEADER_LEN}",
                        inflated.len()
                    ),
                ));
            }
            inflated
        } else {
            if raw_head.len() < HEADER_LEN {
                return Err(corrupt(
                    &path,
                    format!("the file holds {file_len} bytes; a NIfTI-1 header needs {HEADER_LEN}"),
                ));
            }
            raw_head
        };
        let header = parse_header(&header_bytes[..HEADER_LEN], &path)?;
        Ok(Self {
            path,
            file_len,
            gzip,
            header,
            source,
            decoded_gzip: None,
        })
    }

    fn ensure_gzip(&mut self) -> Result<&GzipSource> {
        if self.decoded_gzip.is_none() {
            let name = self
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "image.nii.gz".into());
            let source = self.source.source().clone();
            let gz = GzipSource::open(source, name, FORMAT_ID)?;
            self.decoded_gzip = Some(Box::new(gz));
        }
        Ok(self
            .decoded_gzip
            .as_deref()
            .expect("the gzip source was opened"))
    }

    fn read_raw_plane(&mut self, z: u32, t: u32) -> Result<Vec<u8>> {
        let len = self.header.plane_bytes;
        let offset = self
            .header
            .vox_offset
            .checked_add(self.header.plane_offset(z, t))
            .ok_or_else(|| corrupt(&self.path, "the plane offset overflows"))?;
        let mut data = vec![0u8; len];
        if self.gzip {
            let path = self.path.clone();
            let gz = self.ensure_gzip()?;
            let mut filled = 0usize;
            while filled < len {
                let count = gz
                    .read_at(offset + filled as u64, &mut data[filled..])
                    .map_err(|error| Error::io(&path, error))?;
                if count == 0 {
                    return Err(corrupt_at(
                        &path,
                        offset + filled as u64,
                        format!(
                            "the decompressed gzip stream ends after {} bytes; plane z={z} t={t} needs bytes {offset}..{}",
                            gz.size().unwrap_or(0),
                            offset + len as u64
                        ),
                    ));
                }
                filled += count;
            }
        } else {
            let end = offset.saturating_add(len as u64);
            if end > self.file_len {
                return Err(corrupt_at(
                    &self.path,
                    end,
                    format!(
                        "plane z={z} t={t} needs bytes {offset}..{end}, but the file holds {} bytes (truncated?)",
                        self.file_len
                    ),
                ));
            }
            self.source
                .read_exact_at(offset, &mut data)
                .map_err(|error| Error::io(&self.path, error))?;
        }
        Ok(data)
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
        image.time_increment_s = h.time_increment_s;
        image.channels = vec![ChannelInfo::default()];
        image.extra.insert("ndims".into(), Value::from(h.ndims));
        image
            .extra
            .insert("datatype_code".into(), Value::from(h.datatype_code));
        image
            .extra
            .insert("sform_code".into(), Value::from(h.sform_code));
        image
            .extra
            .insert("qform_code".into(), Value::from(h.qform_code));
        image
            .extra
            .insert("pixdim".into(), h.json_numbers(&h.pixdim));
        image
            .extra
            .insert("xyzt_units".into(), Value::from(h.xyzt_units));
        if h.scaled {
            image.extra.insert("scl_slope".into(), Value::from(h.slope));
            image.extra.insert("scl_inter".into(), Value::from(h.inter));
        }
        if let Some(sform) = &h.sform {
            image.extra.insert("sform".into(), h.json_numbers(sform));
        }
        if let Some(quatern) = &h.quatern {
            image
                .extra
                .insert("quatern".into(), h.json_numbers(quatern));
        }
        if h.intent_code != 0 {
            image
                .extra
                .insert("intent_code".into(), Value::from(h.intent_code));
        }
        if let Some(name) = &h.intent_name {
            image
                .extra
                .insert("intent_name".into(), Value::from(name.clone()));
        }
        if let Some(description) = &h.description {
            image
                .extra
                .insert("description".into(), Value::from(description.clone()));
        }
        if let Some(aux) = &h.aux_file {
            image
                .extra
                .insert("aux_file".into(), Value::from(aux.clone()));
        }
        image.finish()
    }

    fn notes(&self) -> Vec<String> {
        let h = &self.header;
        let mut notes = Vec::new();
        if self.gzip {
            notes.push(
                "gzip-compressed NIfTI: planes are read through decompression restart points"
                    .into(),
            );
        }
        if h.msb && h.element_bytes > 1 {
            notes.push("big-endian samples are converted to little-endian when read".into());
        }
        if h.scaled {
            notes.push(format!(
                "scl_slope {} and scl_inter {} are applied: samples are returned as float32",
                h.slope, h.inter
            ));
        }
        if h.scaling_ignored {
            notes.push(format!(
                "scl_slope {} and scl_inter {} are ignored for RGB data",
                h.slope, h.inter
            ));
        }
        if h.samples > 1 {
            notes.push(format!(
                "datatype code {}: {} interleaved colour samples per voxel",
                h.datatype_code, h.samples
            ));
        }
        if h.ndims == 4 {
            notes.push("NDims=4: the fourth dimension is exposed as time frames".into());
        }
        if h.declared_vox_offset != h.vox_offset as f64 {
            notes.push(format!(
                "vox_offset {} is below the {MIN_DATA_OFFSET}-byte single-file header block; pixels are read from offset {}",
                h.declared_vox_offset, h.vox_offset
            ));
        }
        if h.spatial_unit_assumed_mm {
            notes.push(
                "xyzt_units does not declare a spatial unit: pixdim is taken in millimetres".into(),
            );
        }
        if h.time_unit_assumed_s {
            notes.push(
                "xyzt_units does not declare a time unit: pixdim[4] is taken in seconds".into(),
            );
        }
        if h.bad_transform {
            notes.push("a qform or sform with a non-zero code holds non-finite values".into());
        }
        if h.bitpix != h.expected_bitpix {
            notes.push(format!(
                "bitpix {} differs from the {} bits datatype code {} implies",
                h.bitpix, h.expected_bitpix, h.datatype_code
            ));
        }
        if h.sform.is_some() || h.quatern.is_some() {
            notes.push(
                "qform/sform orientation is reported in `extra`; planes are returned in file axis order without reorientation".into(),
            );
        }
        notes
    }
}

impl Dataset for NiftiDataset {
    fn info(&self) -> Result<FileInfo> {
        let h = &self.header;
        Ok(FileInfo {
            path: self.path.display().to_string(),
            size_bytes: self.file_len,
            format: NiftiReader.descriptor(),
            format_version: Some("NIfTI-1".into()),
            images: vec![self.image_info()],
            tables: Vec::new(),
            spectra: Vec::new(),
            traces: Vec::new(),
            plane_count: u64::from(h.z) * u64::from(h.t),
            notes: self.notes(),
        })
    }

    fn vendor_metadata(&self) -> Result<Value> {
        let h = &self.header;
        let mut map = Map::new();
        map.insert("sizeof_hdr".into(), json!(348));
        map.insert("dim".into(), json!([h.ndims, h.x, h.y, h.z, h.t]));
        map.insert("datatype".into(), json!(h.datatype_code));
        map.insert("bitpix".into(), json!(h.bitpix));
        map.insert("pixdim".into(), json!(h.pixdim));
        map.insert("vox_offset".into(), json!(h.declared_vox_offset));
        map.insert("scl_slope".into(), json!(h.slope));
        map.insert("scl_inter".into(), json!(h.inter));
        map.insert("xyzt_units".into(), json!(h.xyzt_units));
        map.insert("qform_code".into(), json!(h.qform_code));
        map.insert("sform_code".into(), json!(h.sform_code));
        if let Some(quatern) = &h.quatern {
            map.insert(
                "quatern".into(),
                json!({
                    "b": quatern[0],
                    "c": quatern[1],
                    "d": quatern[2],
                    "qoffset_x": quatern[3],
                    "qoffset_y": quatern[4],
                    "qoffset_z": quatern[5],
                }),
            );
        }
        if let Some(sform) = &h.sform {
            map.insert("srow_x".into(), json!(sform[0..4]));
            map.insert("srow_y".into(), json!(sform[4..8]));
            map.insert("srow_z".into(), json!(sform[8..12]));
        }
        if h.intent_code != 0 {
            map.insert("intent_code".into(), json!(h.intent_code));
        }
        if let Some(name) = &h.intent_name {
            map.insert("intent_name".into(), json!(name));
        }
        if let Some(description) = &h.description {
            map.insert("descrip".into(), json!(description));
        }
        if let Some(aux) = &h.aux_file {
            map.insert("aux_file".into(), json!(aux));
        }
        map.insert("magic".into(), json!("n+1"));
        Ok(Value::Object(map))
    }

    fn provenance(&self) -> ProvenanceMap {
        let h = &self.header;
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
            "images[].extra.datatype_code",
            "images[].extra.pixdim",
            "images[].extra.xyzt_units",
            "images[].extra.qform_code",
            "images[].extra.sform_code",
        ] {
            map.insert(key.into(), Source::Spec);
        }
        if h.time_increment_s.is_some() {
            map.insert("images[].time_increment_s".into(), Source::Spec);
        }
        if h.scaled {
            map.insert("images[].extra.scl_slope".into(), Source::Spec);
            map.insert("images[].extra.scl_inter".into(), Source::Spec);
        }
        if h.sform.is_some() {
            map.insert("images[].extra.sform".into(), Source::Spec);
        }
        if h.quatern.is_some() {
            map.insert("images[].extra.quatern".into(), Source::Spec);
        }
        map
    }

    fn entries(&self) -> Result<Vec<LsEntry>> {
        let h = &self.header;
        let details = json!({
            "compressed": self.gzip,
            "dims": [h.x, h.y, h.z, h.t],
            "samples_per_pixel": h.samples,
            "datatype_code": h.datatype_code,
            "vox_offset": h.vox_offset,
            "scaled": h.scaled,
        });
        Ok(vec![
            LsEntry {
                kind: "header".into(),
                name: "NIfTI-1 header".into(),
                offset: Some(0),
                size: Some(HEADER_LEN as u64),
                image: None,
                details: json!({ "ndims": h.ndims, "qform_code": h.qform_code, "sform_code": h.sform_code }),
            },
            LsEntry {
                kind: "image".into(),
                name: "pixels".into(),
                offset: Some(h.vox_offset),
                size: Some(h.expected_bytes),
                image: Some(0),
                details,
            },
        ])
    }

    fn read_plane(&mut self, image: u32, index: PlaneIndex) -> Result<Plane> {
        let h = &self.header;
        if image != 0 || index.c != 0 || index.z >= h.z || index.t >= h.t {
            return Err(Error::Usage(format!(
                "image {image}, channel {}, z {} and frame {} lie outside this NIfTI image (one image, 1 channel, {} z, {} frames)",
                index.c, index.z, index.t, h.z, h.t
            )));
        }
        let width = h.x;
        let height = h.y;
        let raw_type = h.raw_type;
        let samples = h.samples;
        let msb = h.msb;
        let element_bytes = h.element_bytes;
        let scaled = h.scaled;
        let slope = h.slope;
        let inter = h.inter;
        let output_type = h.pixel_type;
        let mut data = self.read_raw_plane(index.z, index.t)?;
        if msb && element_bytes > 1 {
            for sample in data.chunks_exact_mut(element_bytes) {
                sample.reverse();
            }
        }
        if scaled {
            let converted = raw_type
                .samples_f64(&data)
                .map(|value| (value * slope + inter) as f32)
                .flat_map(f32::to_le_bytes)
                .collect();
            data = converted;
        }
        Ok(Plane {
            width,
            height,
            pixel_type: output_type,
            samples_per_pixel: samples,
            data,
        })
    }

    fn check(&mut self) -> Result<CheckReport> {
        let mut report = CheckReport::new(self.path.display().to_string(), FORMAT_ID);
        report.performed("NIfTI-1 header fields and geometry");
        report.performed("payload length against the declared dimensions and datatype");
        let h = self.header.clone();
        if h.bitpix != h.expected_bitpix {
            report.push(Finding::warning(
                "bitpix_mismatch",
                format!(
                    "bitpix {} differs from the {} bits datatype code {} implies",
                    h.bitpix, h.expected_bitpix, h.datatype_code
                ),
            ));
        }
        if h.declared_vox_offset < MIN_DATA_OFFSET as f64 {
            report.push(Finding::info(
                "vox_offset_adjusted",
                format!(
                    "vox_offset {} is below {MIN_DATA_OFFSET}; pixels were read from offset {}",
                    h.declared_vox_offset, h.vox_offset
                ),
            ));
        }
        if h.bad_transform {
            report.push(Finding::warning(
                "transform_non_finite",
                "a qform or sform with a non-zero code holds non-finite values",
            ));
        }
        let needed = h.total_bytes();
        if self.gzip {
            report.performed("gzip members, CRC-32 and decompressed length");
            match self.ensure_gzip() {
                Ok(gz) => {
                    if let Some(problem) = gz.problem() {
                        report.push(Finding::error("gzip", problem.to_string()));
                    }
                    if let Ok(length) = gz.size() {
                        if length < needed {
                            report.push(
                                Finding::error(
                                    "truncated",
                                    format!(
                                        "the decompressed payload holds {length} bytes but the header needs {needed}"
                                    ),
                                )
                                .at(length),
                            );
                        } else if length > needed {
                            report.push(Finding::info(
                                "trailing_bytes",
                                format!("{} bytes follow the declared samples", length - needed),
                            ));
                        }
                    }
                }
                Err(error) => report.push(Finding::error("decompress", error.to_string())),
            }
        } else if self.file_len < needed {
            report.push(
                Finding::error(
                    "truncated",
                    format!(
                        "the file holds {} bytes but the header needs {needed}",
                        self.file_len
                    ),
                )
                .at(self.file_len),
            );
        } else if self.file_len > needed {
            report.push(Finding::info(
                "trailing_bytes",
                format!(
                    "{} bytes follow the declared samples",
                    self.file_len - needed
                ),
            ));
        }
        Ok(report)
    }

    fn check_headers(&mut self) -> Result<CheckReport> {
        let mut report = CheckReport::new(self.path.display().to_string(), FORMAT_ID);
        report.performed("NIfTI-1 header fields and geometry");
        let h = self.header.clone();
        if h.bitpix != h.expected_bitpix {
            report.push(Finding::warning(
                "bitpix_mismatch",
                format!(
                    "bitpix {} differs from the {} bits datatype code {} implies",
                    h.bitpix, h.expected_bitpix, h.datatype_code
                ),
            ));
        }
        if self.gzip {
            report.performed("gzip member header and NIfTI header geometry");
            if self.file_len < 18 {
                report.push(Finding::error(
                    "truncated",
                    format!(
                        "the gzip file holds {} bytes, less than a member header and trailer",
                        self.file_len
                    ),
                ));
            }
        } else {
            report.performed("declared payload offset and length against the file size");
            let needed = h.total_bytes();
            if self.file_len < needed {
                report.push(
                    Finding::error(
                        "truncated",
                        format!(
                            "the file holds {} bytes but the header needs {needed}",
                            self.file_len
                        ),
                    )
                    .at(self.file_len),
                );
            }
        }
        Ok(report)
    }
}

fn nii_gz_name(path: &Path) -> bool {
    path.file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
        .ends_with(".nii.gz")
}

fn looks_like_nifti(header: &[u8]) -> bool {
    header.len() >= HEADER_LEN
        && (le_i32(header, 0) == Some(348) || be_i32(header, 0) == Some(348))
        && &header[344..348] == MAGIC_SINGLE
}

impl FormatReader for NiftiReader {
    fn descriptor(&self) -> FormatDescriptor {
        FormatDescriptor {
            id: FORMAT_ID.into(),
            name: NAME.into(),
            vendor: "NIfTI-1 open standard (neuroimaging and 3D light-sheet microscopy)".into(),
            extensions: EXTENSIONS.map(String::from).to_vec(),
            family: "microscopy".into(),
            can_read: true,
            can_write: false,
            confidence: Confidence::Medium,
            known_gaps: vec![
                "Single-file NIfTI-1 (.nii and gzip-compressed .nii.gz) is read; two-file .hdr/.img pairs and NIfTI-2 headers are refused".into(),
                "2D, 3D and 4D scalar volumes and RGB24 images are read; RGBA32, binary, complex and 128/256-bit datatypes are refused".into(),
                "qform/sform orientation is reported in `extra`; voxels are returned in file axis order without reorientation".into(),
                "scl_slope and scl_inter are applied to scalar data (returned as float32) but ignored for RGB24".into(),
            ],
        }
    }

    fn sniff(&self, head: &[u8], path: &Path) -> Option<Detection> {
        if crate::core::gzip::is_gzip(head) {
            if let Some(inflated) = crate::core::gzip::peek(head, MIN_DATA_OFFSET as usize) {
                if looks_like_nifti(&inflated) {
                    return Some(Detection {
                        format_id: FORMAT_ID,
                        confidence: DetectConfidence::Definite,
                        note: Some("gzip-compressed single-file NIfTI-1".into()),
                    });
                }
                if inflated.len() >= HEADER_LEN
                    && (le_i32(&inflated, 0) == Some(348) || be_i32(&inflated, 0) == Some(348))
                    && &inflated[344..348] == MAGIC_PAIR
                {
                    return Some(Detection {
                        format_id: FORMAT_ID,
                        confidence: DetectConfidence::Definite,
                        note: Some(
                            "gzip-compressed NIfTI-1 header; .hdr/.img pairs are not read".into(),
                        ),
                    });
                }
            }
            if nii_gz_name(path) {
                return Some(Detection {
                    format_id: FORMAT_ID,
                    confidence: DetectConfidence::ExtensionOnly,
                    note: Some(
                        "gzip file named .nii.gz, but its header does not look like NIfTI-1".into(),
                    ),
                });
            }
            return None;
        }
        if looks_like_nifti(head) {
            return Some(Detection {
                format_id: FORMAT_ID,
                confidence: DetectConfidence::Definite,
                note: None,
            });
        }
        if head.len() >= HEADER_LEN
            && (le_i32(head, 0) == Some(348) || be_i32(head, 0) == Some(348))
            && &head[344..348] == MAGIC_PAIR
        {
            return Some(Detection {
                format_id: FORMAT_ID,
                confidence: DetectConfidence::Definite,
                note: Some("NIfTI-1 .hdr/.img pair header; pairs are not read".into()),
            });
        }
        if has_extension(path, &EXTENSIONS) || nii_gz_name(path) {
            return Some(Detection {
                format_id: FORMAT_ID,
                confidence: DetectConfidence::ExtensionOnly,
                note: Some(
                    "NIfTI extension, but the header does not look like single-file NIfTI-1".into(),
                ),
            });
        }
        None
    }

    fn open(&self, path: &Path) -> Result<Box<dyn Dataset>> {
        self.open_input(&Input::local(path))
    }

    fn open_input(&self, input: &Input) -> Result<Box<dyn Dataset>> {
        Ok(Box::new(NiftiDataset::open_input(input)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct Spec {
        endian: Endian,
        datatype: i16,
        bitpix: i16,
        dims: [i16; 5],
        pixdim: [f32; 8],
        vox_offset: f32,
        slope: f32,
        inter: f32,
        units: u8,
    }

    fn header_bytes(spec: &Spec) -> Vec<u8> {
        let mut b = vec![0u8; 352];
        let put_i16 = |b: &mut Vec<u8>, at: usize, v: i16| {
            let bytes = match spec.endian {
                Endian::Little => v.to_le_bytes(),
                Endian::Big => v.to_be_bytes(),
            };
            b[at..at + 2].copy_from_slice(&bytes);
        };
        let put_f32 = |b: &mut Vec<u8>, at: usize, v: f32| {
            let bytes = match spec.endian {
                Endian::Little => v.to_le_bytes(),
                Endian::Big => v.to_be_bytes(),
            };
            b[at..at + 4].copy_from_slice(&bytes);
        };
        let size = match spec.endian {
            Endian::Little => 348i32.to_le_bytes(),
            Endian::Big => 348i32.to_be_bytes(),
        };
        b[0..4].copy_from_slice(&size);
        for (axis, value) in spec.dims.iter().enumerate() {
            put_i16(&mut b, 40 + axis * 2, *value);
        }
        put_i16(&mut b, 70, spec.datatype);
        put_i16(&mut b, 72, spec.bitpix);
        for (axis, value) in spec.pixdim.iter().enumerate() {
            put_f32(&mut b, 76 + axis * 4, *value);
        }
        put_f32(&mut b, 108, spec.vox_offset);
        put_f32(&mut b, 112, spec.slope);
        put_f32(&mut b, 116, spec.inter);
        b[123] = spec.units;
        b[344..348].copy_from_slice(MAGIC_SINGLE);
        b
    }

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("grana-nifti-{}-{name}", std::process::id()))
    }

    #[test]
    fn reads_little_and_big_endian_scaled_and_compressed() {
        let values: Vec<i16> = (0..24).map(|v| v * 5 - 20).collect();
        let little: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let big: Vec<u8> = values.iter().flat_map(|v| v.to_be_bytes()).collect();
        let header = header_bytes(&Spec {
            endian: Endian::Little,
            datatype: 4,
            bitpix: 16,
            dims: [3, 4, 3, 2, 1],
            pixdim: [1.0, 0.5, 0.25, 2.0, 0.0, 0.0, 0.0, 0.0],
            vox_offset: 352.0,
            slope: 1.0,
            inter: 0.0,
            units: 3,
        });
        let path = temp("little.nii");
        let mut bytes = header.clone();
        bytes.extend_from_slice(&little);
        std::fs::write(&path, &bytes).unwrap();
        let mut ds = NiftiReader.open(&path).unwrap();
        let info = ds.info().unwrap();
        let image = &info.images[0];
        assert_eq!((image.size_x, image.size_y, image.size_z), (4, 3, 2));
        assert_eq!(image.pixel_type, PixelType::Int16);
        assert_eq!(image.physical_size.x, Some(0.5));
        assert_eq!(image.physical_size.y, Some(0.25));
        assert_eq!(image.physical_size.z, Some(2.0));
        assert!(ds.check().unwrap().ok);
        let plane = ds.read_plane(0, PlaneIndex { c: 0, z: 1, t: 0 }).unwrap();
        assert_eq!(plane.data, little[24..]);
        let gz_path = temp("little.nii.gz");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&bytes).unwrap();
        std::fs::write(&gz_path, encoder.finish().unwrap()).unwrap();
        let gz_bytes = std::fs::read(&gz_path).unwrap();
        let sniff_len = gz_bytes.len().min(64 * 1024);
        assert!(
            NiftiReader
                .sniff(&gz_bytes[..sniff_len], &gz_path)
                .is_some()
        );
        let mut gz = NiftiReader.open(&gz_path).unwrap();
        assert!(gz.check().unwrap().ok);
        let plane_gz = gz.read_plane(0, PlaneIndex { c: 0, z: 1, t: 0 }).unwrap();
        assert_eq!(plane_gz.data, little[24..]);
        std::fs::remove_file(&gz_path).unwrap();

        let scaled = header_bytes(&Spec {
            endian: Endian::Big,
            datatype: 4,
            bitpix: 16,
            dims: [3, 4, 3, 2, 1],
            pixdim: [1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0],
            vox_offset: 352.0,
            slope: 2.0,
            inter: -1.0,
            units: 0,
        });
        let scaled_path = temp("scaled.nii");
        let mut scaled_bytes = scaled;
        scaled_bytes.extend_from_slice(&big);
        std::fs::write(&scaled_path, scaled_bytes).unwrap();
        let mut ds = NiftiReader.open(&scaled_path).unwrap();
        let info = ds.info().unwrap();
        assert_eq!(info.images[0].pixel_type, PixelType::Float);
        let plane = ds.read_plane(0, PlaneIndex { c: 0, z: 0, t: 0 }).unwrap();
        let got: Vec<f32> = plane
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        let want: Vec<f32> = values[..12]
            .iter()
            .map(|&v| (f64::from(v) * 2.0 - 1.0) as f32)
            .collect();
        assert_eq!(got, want);
        std::fs::remove_file(&scaled_path).unwrap();
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn rejects_paired_and_truncated_payloads() {
        let mut header = header_bytes(&Spec {
            endian: Endian::Little,
            datatype: 2,
            bitpix: 8,
            dims: [3, 2, 2, 1, 1],
            pixdim: [1.0; 8],
            vox_offset: 352.0,
            slope: 1.0,
            inter: 0.0,
            units: 0,
        });
        let path = temp("truncated.nii");
        header[344..348].copy_from_slice(MAGIC_PAIR);
        std::fs::write(&path, &header).unwrap();
        assert!(matches!(
            NiftiReader.open(&path),
            Err(Error::Unsupported { .. })
        ));
        header[344..348].copy_from_slice(MAGIC_SINGLE);
        std::fs::write(&path, &header).unwrap();
        let mut truncated = NiftiReader.open(&path).unwrap();
        let report = truncated.check().unwrap();
        assert!(!report.ok);
        assert!(report.findings.iter().any(|f| f.code == "truncated"));
        let mut complete = header;
        complete.extend_from_slice(&[0u8; 4]);
        std::fs::write(&path, complete).unwrap();
        let mut ds = NiftiReader.open(&path).unwrap();
        assert!(ds.check().unwrap().ok);
        std::fs::remove_file(&path).unwrap();
    }
}
