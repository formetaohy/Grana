use std::path::{Path, PathBuf};

use crate::core::model::{
    ChannelInfo, CheckReport, DetectConfidence, FileInfo, FormatDescriptor, ImageInfo, LsEntry,
    PhysicalSize,
};
use crate::core::provenance::{Confidence, ProvenanceMap};
use crate::core::reader::{Dataset, Detection, FormatReader, PlaneIndex};
use crate::core::{Error, PixelType, Plane, Result};
use serde_json::{Value, json};

pub const FORMAT_ID: &str = "bmp";
const EXTENSIONS: [&str; 1] = ["bmp"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    Gray,
    Rgb,
}

struct Header {
    width: u32,
    height: u32,
    top_down: bool,
    bpp: u16,
    offset: usize,
    stride: usize,
    palette: Vec<[u8; 3]>,
    layout: Layout,
    xppm: Option<f64>,
    yppm: Option<f64>,
}

impl Header {
    fn channels(&self) -> u32 {
        match self.layout {
            Layout::Gray => 1,
            Layout::Rgb => 3,
        }
    }
}

struct BmpDataset {
    path: PathBuf,
    size_bytes: u64,
    header: Header,
    bytes: Option<Vec<u8>>,
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn corrupt(path: &Path, detail: impl Into<String>) -> Error {
    Error::Corrupt {
        format: FORMAT_ID,
        detail: format!("{}: {}", path.display(), detail.into()),
        offset: None,
    }
}

fn header_of(bytes: &[u8], path: &Path) -> Result<Header> {
    if bytes.len() < 54 || !bytes.starts_with(b"BM") {
        return Err(corrupt(
            path,
            "a BMP file starts with BM and a 54 byte header",
        ));
    }
    let offset = u32_at(bytes, 10) as usize;
    let dib = u32_at(bytes, 14) as usize;
    if dib < 40 {
        return Err(corrupt(
            path,
            format!("unsupported BMP DIB header size {dib}"),
        ));
    }
    if bytes.len() < 14 + dib {
        return Err(corrupt(path, "the BMP DIB header runs past the file"));
    }
    let width_signed = i32::from_le_bytes(bytes[18..22].try_into().expect("4 byte width"));
    let height_signed = i32::from_le_bytes(bytes[22..26].try_into().expect("4 byte height"));
    if width_signed <= 0 || height_signed == 0 {
        return Err(corrupt(
            path,
            "BMP dimensions must have positive width and non-zero height",
        ));
    }
    if u16_at(bytes, 26) != 1 {
        return Err(corrupt(path, "a BMP plane count must be one"));
    }
    let bpp = u16_at(bytes, 28);
    let compression = u32_at(bytes, 30);
    if !matches!(bpp, 8 | 24 | 32) || compression != 0 {
        return Err(Error::Unsupported {
            format: FORMAT_ID,
            feature: format!("{bpp} bpp or compression {compression} BMP"),
            hint: Some(
                "Uncompressed 8-bit palette, 24-bit BGR and 32-bit BGRA BMP files are read.".into(),
            ),
        });
    }
    let width = width_signed as u32;
    let height = height_signed.unsigned_abs();
    let stride_u64 = (u64::from(width) * u64::from(bpp)).div_ceil(32) * 4;
    let span = stride_u64 * u64::from(height);
    let end = offset as u64 + span;
    if end > bytes.len() as u64 {
        return Err(corrupt(
            path,
            "BMP pixel bytes run past the end of the file",
        ));
    }
    let stride = stride_u64 as usize;
    let (palette, layout) = if bpp == 8 {
        let used = u32_at(bytes, 46) as usize;
        let count = if used == 0 { 256 } else { used };
        if count == 0 || count > 256 {
            return Err(corrupt(path, "an 8-bit BMP palette holds 1..=256 entries"));
        }
        let start = 14 + dib;
        let palette_end = start + count * 4;
        if palette_end > bytes.len() || palette_end > offset {
            return Err(corrupt(
                path,
                "the BMP palette overlaps pixels or runs past EOF",
            ));
        }
        let palette = (0..count)
            .map(|index| {
                let at = start + index * 4;
                [bytes[at + 2], bytes[at + 1], bytes[at]]
            })
            .collect::<Vec<_>>();
        let gray = palette
            .iter()
            .all(|color| color[0] == color[1] && color[1] == color[2]);
        (palette, if gray { Layout::Gray } else { Layout::Rgb })
    } else {
        (Vec::new(), Layout::Rgb)
    };
    let positive = |value: u32| (value > 0).then(|| f64::from(value));
    let xppm = positive(u32_at(bytes, 38));
    let yppm = positive(u32_at(bytes, 42));
    Ok(Header {
        width,
        height,
        top_down: height_signed < 0,
        bpp,
        offset,
        stride,
        palette,
        layout,
        xppm: xppm.map(|v| 1.0e6 / v),
        yppm: yppm.map(|v| 1.0e6 / v),
    })
}

impl BmpDataset {
    fn ensure_bytes(&mut self) -> Result<()> {
        if self.bytes.is_none() {
            self.bytes = Some(std::fs::read(&self.path).map_err(|error| Error::Io {
                path: self.path.clone(),
                source: error,
            })?);
        }
        Ok(())
    }

    fn sample(&self, bytes: &[u8], x: usize, y: usize, channel: usize) -> u8 {
        let row = if self.header.top_down {
            y
        } else {
            self.header.height as usize - 1 - y
        };
        let start = self.header.offset + row * self.header.stride;
        match self.header.bpp {
            8 => {
                let index = bytes[start + x] as usize;
                let color = self.header.palette.get(index).copied().unwrap_or([0, 0, 0]);
                match self.header.layout {
                    Layout::Gray => color[0],
                    Layout::Rgb => color[channel],
                }
            }
            24 | 32 => {
                let at = start + x * (self.header.bpp as usize / 8);
                bytes[at + (2 - channel)]
            }
            _ => unreachable!("validated BMP bpp"),
        }
    }
}

impl Dataset for BmpDataset {
    fn info(&self) -> Result<FileInfo> {
        let mut image = ImageInfo::new(0, self.header.width, self.header.height, PixelType::Uint8);
        image.size_c = self.header.channels();
        image.channels = (0..image.size_c)
            .map(|index| {
                let (name, tint) = match self.header.layout {
                    Layout::Gray => ("Luminance", None),
                    Layout::Rgb => match index {
                        0 => ("Red", Some("#ff0000")),
                        1 => ("Green", Some("#00ff00")),
                        _ => ("Blue", Some("#0000ff")),
                    },
                };
                ChannelInfo {
                    index,
                    name: Some(name.into()),
                    color: tint.map(String::from),
                    ..ChannelInfo::default()
                }
            })
            .collect();
        if self.header.xppm.is_some() || self.header.yppm.is_some() {
            image.physical_size =
                PhysicalSize::micrometres(self.header.xppm, self.header.yppm, None);
        }
        image
            .extra
            .insert("bpp".into(), Value::from(self.header.bpp));
        Ok(FileInfo {
            path: self.path.display().to_string(),
            size_bytes: self.size_bytes,
            format: BmpReader.descriptor(),
            format_version: None,
            images: vec![image],
            tables: Vec::new(),
            spectra: Vec::new(),
            traces: Vec::new(),
            plane_count: u64::from(self.header.channels()),
            notes: Vec::new(),
        })
    }

    fn vendor_metadata(&self) -> Result<Value> {
        Ok(json!({
            "bmp": {
                "width": self.header.width,
                "height": self.header.height,
                "bpp": self.header.bpp,
                "pixel_offset": self.header.offset,
            }
        }))
    }

    fn provenance(&self) -> ProvenanceMap {
        ProvenanceMap::new()
    }

    fn entries(&self) -> Result<Vec<LsEntry>> {
        Ok(vec![LsEntry {
            kind: "image".into(),
            name: "pixels".into(),
            offset: Some(self.header.offset as u64),
            size: Some(self.size_bytes),
            image: Some(0),
            details: json!({ "width": self.header.width, "height": self.header.height, "bpp": self.header.bpp }),
        }])
    }

    fn read_plane(&mut self, image: u32, index: PlaneIndex) -> Result<Plane> {
        if image != 0 || index.z != 0 || index.t != 0 || index.c >= self.header.channels() {
            return Err(Error::Usage(format!(
                "BMP has one image with {} channels of depth 1, got image {image} channel {} z {} t {}",
                self.header.channels(),
                index.c,
                index.z,
                index.t
            )));
        }
        self.ensure_bytes()?;
        let bytes = self.bytes.as_deref().expect("BMP bytes loaded");
        let width = self.header.width as usize;
        let height = self.header.height as usize;
        let channel = index.c as usize;
        let mut data = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                data.push(self.sample(bytes, x, y, channel));
            }
        }
        Ok(Plane {
            width: self.header.width,
            height: self.header.height,
            pixel_type: PixelType::Uint8,
            samples_per_pixel: 1,
            data,
        })
    }

    fn check(&mut self) -> Result<CheckReport> {
        let mut report = self.check_headers()?;
        let decoded = self.read_plane(0, PlaneIndex::default())?;
        if decoded.data.len() == self.header.width as usize * self.header.height as usize {
            report.performed("the pixel raster decodes to the declared width and height");
        } else {
            report.push(crate::core::model::Finding::error(
                "pixel_count",
                "decoded raster length disagrees with dimensions",
            ));
        }
        Ok(report)
    }

    fn check_headers(&mut self) -> Result<CheckReport> {
        let mut report = CheckReport::new(self.path.display().to_string(), FORMAT_ID);
        report.performed("BMP file header, DIB header, palette and uncompressed pixel extent");
        Ok(report)
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct BmpReader;

impl FormatReader for BmpReader {
    fn descriptor(&self) -> FormatDescriptor {
        FormatDescriptor {
            id: FORMAT_ID.into(),
            name: "BMP (Windows bitmap)".into(),
            vendor: "Microsoft (open specification)".into(),
            extensions: EXTENSIONS.map(String::from).to_vec(),
            family: "image".into(),
            can_read: true,
            can_write: false,
            confidence: Confidence::High,
            known_gaps: vec![
                "Uncompressed 8-bit palette, 24-bit BGR and 32-bit BGRA images are read; RLE and bitfield compressions are not".into(),
            ],
        }
    }

    fn sniff(&self, head: &[u8], _path: &Path) -> Option<Detection> {
        (head.len() >= 54 && head.starts_with(b"BM")).then_some(Detection {
            format_id: FORMAT_ID,
            confidence: DetectConfidence::Definite,
            note: None,
        })
    }

    fn open(&self, path: &Path) -> Result<Box<dyn Dataset>> {
        let bytes = std::fs::read(path).map_err(|error| Error::Io {
            path: path.to_path_buf(),
            source: error,
        })?;
        let header = header_of(&bytes, path)?;
        Ok(Box::new(BmpDataset {
            path: path.to_path_buf(),
            size_bytes: bytes.len() as u64,
            header,
            bytes: Some(bytes),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_bottom_up_gray_palette_bmp() {
        let path = std::env::temp_dir().join(format!("grana-bmp-test-{}.bmp", std::process::id()));
        let mut bytes = vec![0u8; 54 + 256 * 4];
        bytes[..2].copy_from_slice(b"BM");
        let offset = (54 + 256 * 4) as u32;
        bytes[2..6].copy_from_slice(&(offset + 8).to_le_bytes());
        bytes[10..14].copy_from_slice(&offset.to_le_bytes());
        bytes[14..18].copy_from_slice(&40u32.to_le_bytes());
        bytes[18..22].copy_from_slice(&2i32.to_le_bytes());
        bytes[22..26].copy_from_slice(&2i32.to_le_bytes());
        bytes[26..28].copy_from_slice(&1u16.to_le_bytes());
        bytes[28..30].copy_from_slice(&8u16.to_le_bytes());
        bytes[46..50].copy_from_slice(&256u32.to_le_bytes());
        for index in 0..256usize {
            let value = (index * 2).min(255) as u8;
            bytes[54 + index * 4..54 + index * 4 + 3].copy_from_slice(&[value, value, value]);
        }
        bytes.extend_from_slice(&[1, 2, 0, 0, 3, 4, 0, 0]);
        std::fs::write(&path, bytes).unwrap();
        let mut dataset = BmpReader.open(&path).unwrap();
        let info = dataset.info().unwrap();
        assert_eq!(info.images[0].size_c, 1);
        let plane = dataset.read_plane(0, PlaneIndex::default()).unwrap();
        assert_eq!(plane.data, vec![6, 8, 2, 4]);
        std::fs::remove_file(&path).unwrap();
    }
}
