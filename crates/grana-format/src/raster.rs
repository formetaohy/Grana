use std::io::BufReader;
use std::path::{Path, PathBuf};

use crate::core::model::{
    ChannelInfo, CheckReport, FileInfo, Finding, ImageInfo, LsEntry, PhysicalSize,
};
use crate::core::provenance::{Confidence, ProvenanceMap};
use crate::core::reader::{Dataset, Detection, FormatReader, PlaneIndex};
use crate::core::{Error, PixelType, Plane, Result};
use serde_json::{Value, json};

pub const FORMAT_ID: &str = "png";
const EXTENSIONS: [&str; 1] = ["png"];
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

#[derive(Debug, Default, Clone, Copy)]
pub struct PngReader;

struct Header {
    width: u32,
    height: u32,
    bit_depth: png::BitDepth,
    color_type: png::ColorType,
    interlaced: bool,
    pixel_dims: Option<png::PixelDimensions>,
    channels: u32,
    pixel_type: PixelType,
}

struct Decoded {
    color_type: png::ColorType,
    bit_depth: png::BitDepth,
    buffer: Vec<u8>,
}

struct PngDataset {
    path: PathBuf,
    size_bytes: u64,
    header: Header,
    decoded: Option<Decoded>,
}

fn open_header(path: &Path) -> std::result::Result<Header, png::DecodingError> {
    let file = std::fs::File::open(path)?;
    let decoder = png::Decoder::new(BufReader::new(file));
    let reader = decoder.read_info()?;
    let info = reader.info();
    let channels = match info.color_type {
        png::ColorType::Grayscale | png::ColorType::GrayscaleAlpha => 1,
        png::ColorType::Rgb | png::ColorType::Rgba | png::ColorType::Indexed => 3,
    };
    let pixel_type = match info.bit_depth {
        png::BitDepth::Sixteen => PixelType::Uint16,
        _ => PixelType::Uint8,
    };
    let header = Header {
        width: info.width,
        height: info.height,
        bit_depth: info.bit_depth,
        color_type: info.color_type,
        interlaced: info.interlaced,
        pixel_dims: info.pixel_dims,
        channels,
        pixel_type,
    };
    Ok(header)
}

fn decode(path: &Path) -> std::result::Result<Decoded, png::DecodingError> {
    let file = std::fs::File::open(path)?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info()?;
    let mut buffer = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or(png::DecodingError::LimitsExceeded)?
    ];
    let frame = reader.next_frame(&mut buffer)?;
    buffer.truncate(frame.buffer_size());
    Ok(Decoded {
        color_type: frame.color_type,
        bit_depth: frame.bit_depth,
        buffer,
    })
}

fn corrupt(path: &Path, error: impl std::fmt::Display) -> Error {
    Error::Corrupt {
        format: FORMAT_ID,
        detail: format!("{}: {error}", path.display()),
        offset: None,
    }
}

fn channel(decoded: &Decoded, index: u32) -> Vec<u8> {
    let samples = match decoded.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => 1,
    };
    let depth = decoded.bit_depth as usize / 8;
    let count = decoded.buffer.len() / (samples * depth);
    let mut out = Vec::with_capacity(count * depth);
    if depth == 2 {
        for pixel in 0..count {
            let at = (pixel * samples + index as usize) * 2;
            let value = u16::from_be_bytes([decoded.buffer[at], decoded.buffer[at + 1]]);
            out.extend_from_slice(&value.to_ne_bytes());
        }
    } else {
        for pixel in 0..count {
            out.push(decoded.buffer[pixel * samples + index as usize]);
        }
    }
    out
}

fn channel_info(index: u32, color: png::ColorType) -> ChannelInfo {
    let (name, tint) = match (color, index) {
        (png::ColorType::Grayscale | png::ColorType::GrayscaleAlpha, _) => ("Luminance", None),
        (_, 0) => ("Red", Some("#ff0000")),
        (_, 1) => ("Green", Some("#00ff00")),
        (_, _) => ("Blue", Some("#0000ff")),
    };
    ChannelInfo {
        index,
        name: Some(name.into()),
        color: tint.map(String::from),
        ..ChannelInfo::default()
    }
}

impl PngDataset {
    fn image_info(&self) -> ImageInfo {
        let header = &self.header;
        let mut image = ImageInfo::new(0, header.width, header.height, header.pixel_type);
        image.size_c = header.channels;
        image.channels = (0..header.channels)
            .map(|index| channel_info(index, header.color_type))
            .collect();
        if let Some(dims) = header.pixel_dims
            && dims.unit == png::Unit::Meter
        {
            let um = |value: u32| (value > 0).then(|| 1.0e6 / f64::from(value));
            image.physical_size = PhysicalSize::micrometres(um(dims.xppu), um(dims.yppu), None);
        }
        image.extra.insert(
            "color_type".into(),
            Value::from(format!("{:?}", header.color_type)),
        );
        image
            .extra
            .insert("bit_depth".into(), Value::from(header.bit_depth as u8));
        image
            .extra
            .insert("interlaced".into(), Value::Bool(header.interlaced));
        image
    }

    fn decoded(&mut self) -> Result<&Decoded> {
        if self.decoded.is_none() {
            self.decoded =
                Some(decode(&self.path).map_err(|failure| corrupt(&self.path, failure))?);
        }
        Ok(self.decoded.as_ref().expect("the decoded frame is cached"))
    }
}

impl Dataset for PngDataset {
    fn info(&self) -> Result<FileInfo> {
        let image = self.image_info();
        let mut notes = Vec::new();
        if self.header.color_type == png::ColorType::Rgba
            || self.header.color_type == png::ColorType::GrayscaleAlpha
        {
            notes.push("transparency is not exposed: the alpha sample is dropped".into());
        }
        if self.header.interlaced {
            notes.push("Adam7 interlacing is decoded to the full frame".into());
        }
        Ok(FileInfo {
            path: self.path.display().to_string(),
            size_bytes: self.size_bytes,
            format: PngReader.descriptor(),
            format_version: None,
            images: vec![image],
            tables: Vec::new(),
            spectra: Vec::new(),
            traces: Vec::new(),
            plane_count: u64::from(self.header.channels),
            notes,
        })
    }

    fn vendor_metadata(&self) -> Result<Value> {
        Ok(json!({
            "ihdr": {
                "width": self.header.width,
                "height": self.header.height,
                "bit_depth": self.header.bit_depth as u8,
                "color_type": format!("{:?}", self.header.color_type),
                "interlaced": self.header.interlaced,
            },
            "pixel_dimensions": self.header.pixel_dims.map(|dims| json!({
                "x_ppu": dims.xppu,
                "y_ppu": dims.yppu,
                "unit": match dims.unit { png::Unit::Meter => "meter", png::Unit::Unspecified => "unspecified" },
            })),
        }))
    }

    fn provenance(&self) -> ProvenanceMap {
        ProvenanceMap::new()
    }

    fn entries(&self) -> Result<Vec<LsEntry>> {
        Ok(vec![LsEntry {
            kind: "image".into(),
            name: "pixels".into(),
            offset: Some(8),
            size: Some(self.size_bytes),
            image: Some(0),
            details: json!({
                "width": self.header.width,
                "height": self.header.height,
                "color_type": format!("{:?}", self.header.color_type),
            }),
        }])
    }

    fn read_plane(&mut self, image: u32, index: PlaneIndex) -> Result<Plane> {
        if image != 0 || index.z != 0 || index.t != 0 || index.c >= self.header.channels {
            return Err(Error::Usage(format!(
                "image {image}, channel {}, z {} and frame {} lie outside this PNG",
                index.c, index.z, index.t
            )));
        }
        let width = self.header.width;
        let height = self.header.height;
        let pixel_type = self.header.pixel_type;
        let decoded = self.decoded()?;
        Ok(Plane {
            width,
            height,
            pixel_type,
            samples_per_pixel: 1,
            data: channel(decoded, index.c),
        })
    }

    fn check(&mut self) -> Result<CheckReport> {
        let mut report = CheckReport::new(self.path.display().to_string(), FORMAT_ID);
        report.performed("PNG signature, chunk layout and CRC");
        report.performed("every scanline inflates and filters to the declared width and height");
        match decode(&self.path) {
            Ok(decoded) => {
                let bytes = decoded.buffer.len();
                let expected = self.header.width as usize
                    * self.header.height as usize
                    * match decoded.color_type {
                        png::ColorType::Grayscale => 1,
                        png::ColorType::GrayscaleAlpha => 2,
                        png::ColorType::Rgb => 3,
                        png::ColorType::Rgba => 4,
                        png::ColorType::Indexed => 1,
                    }
                    * (decoded.bit_depth as usize / 8);
                if bytes != expected {
                    report.push(Finding::error(
                        "pixel_count",
                        format!("decoded {bytes} bytes, expected {expected}"),
                    ));
                }
            }
            Err(failure) => report.push(Finding::error("decode", failure.to_string())),
        }
        Ok(report)
    }
}

impl FormatReader for PngReader {
    fn descriptor(&self) -> crate::core::model::FormatDescriptor {
        crate::core::model::FormatDescriptor {
            id: FORMAT_ID.into(),
            name: "PNG (Portable Network Graphics)".into(),
            vendor: "PNG Development Group (open standard)".into(),
            extensions: EXTENSIONS.map(String::from).to_vec(),
            family: "image".into(),
            can_read: true,
            can_write: false,
            confidence: Confidence::High,
            known_gaps: vec![
                "8-bit grayscale, palette, RGB, RGBA and 16-bit grayscale/RGB samples are read; 16-bit samples are returned as unsigned 16-bit integers in host byte order".into(),
                "Animated PNG (APNG) files expose the IDAT frame only".into(),
            ],
        }
    }

    fn sniff(&self, head: &[u8], _path: &Path) -> Option<Detection> {
        head.starts_with(&SIGNATURE).then_some(Detection {
            format_id: FORMAT_ID,
            confidence: crate::core::model::DetectConfidence::Definite,
            note: None,
        })
    }

    fn open(&self, path: &Path) -> Result<Box<dyn Dataset>> {
        let metadata = std::fs::metadata(path).map_err(|error| Error::Io {
            path: path.to_path_buf(),
            source: error,
        })?;
        let header = open_header(path).map_err(|failure| corrupt(path, failure))?;
        Ok(Box::new(PngDataset {
            path: path.to_path_buf(),
            size_bytes: metadata.len(),
            header,
            decoded: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::reader::FormatReader;

    fn write_png(name: &str, color: png::ColorType, depth: png::BitDepth, bytes: &[u8]) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("grana-png-{}-{name}.png", std::process::id()));
        let mut encoded = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut encoded, 2, 1);
            encoder.set_color(color);
            encoder.set_depth(depth);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(bytes).unwrap();
        }
        std::fs::write(&path, encoded).unwrap();
        path
    }

    #[test]
    fn reads_rgba_and_sixteen_bit_samples() {
        let rgba = write_png(
            "rgba",
            png::ColorType::Rgba,
            png::BitDepth::Eight,
            &[10, 20, 30, 255, 40, 50, 60, 255],
        );
        let mut dataset = PngReader.open(&rgba).unwrap();
        let info = dataset.info().unwrap();
        assert_eq!(info.images[0].size_c, 3);
        assert_eq!(info.images[0].pixel_type, crate::core::PixelType::Uint8);
        let plane = dataset
            .read_plane(0, PlaneIndex { c: 1, z: 0, t: 0 })
            .unwrap();
        assert_eq!(plane.data, vec![20, 50]);
        std::fs::remove_file(&rgba).unwrap();

        let gray = (7u16.to_be_bytes().into_iter().chain(9u16.to_be_bytes())).collect::<Vec<_>>();
        let path = write_png(
            "gray16",
            png::ColorType::Grayscale,
            png::BitDepth::Sixteen,
            &gray,
        );
        let mut dataset = PngReader.open(&path).unwrap();
        let info = dataset.info().unwrap();
        assert_eq!(info.images[0].size_c, 1);
        assert_eq!(info.images[0].pixel_type, crate::core::PixelType::Uint16);
        let plane = dataset.read_plane(0, PlaneIndex::default()).unwrap();
        assert_eq!(
            plane.data,
            [7u16.to_ne_bytes(), 9u16.to_ne_bytes()].concat()
        );
        std::fs::remove_file(&path).unwrap();
    }
}
