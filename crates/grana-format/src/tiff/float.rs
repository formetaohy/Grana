use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use crate::error::Error;
use crate::tiff::Error as TiffError;

const IFD_TAGS: u16 = 11;
const IFD_BYTES: u64 = 2 + IFD_TAGS as u64 * 12 + 4;
const SHORT: u16 = 3;
const LONG: u16 = 4;

fn fail(path: &Path, detail: impl Into<String>) -> TiffError {
    Error::write(crate::error::Format::Tiff, path, detail)
}

fn align4(value: u64) -> u64 {
    value.div_ceil(4) * 4
}

fn entry(tag: u16, kind: u16, count: u32, value: u32) -> [u8; 12] {
    let mut bytes = [0u8; 12];
    bytes[..2].copy_from_slice(&tag.to_le_bytes());
    bytes[2..4].copy_from_slice(&kind.to_le_bytes());
    bytes[4..8].copy_from_slice(&count.to_le_bytes());
    bytes[8..12].copy_from_slice(&value.to_le_bytes());
    bytes
}

pub fn write_float_page(
    path: &Path,
    width: u32,
    height: u32,
    values: &[f32],
) -> Result<(), TiffError> {
    if width == 0 || height == 0 {
        return Err(fail(
            path,
            "a float TIFF page has positive width and height",
        ));
    }
    let count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| {
            fail(
                path,
                "float TIFF page dimensions overflow the address space",
            )
        })?;
    if values.len() != count {
        return Err(fail(
            path,
            format!("expected {count} float samples, found {}", values.len()),
        ));
    }
    let bytes = u64::from(width) * u64::from(height) * 4;
    if bytes > u64::from(u32::MAX) {
        return Err(fail(
            path,
            "a float TIFF page exceeds the 4 GB classic TIFF limit",
        ));
    }
    let ifd = 8u64;
    let data = align4(ifd + IFD_BYTES);
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|error| fail(path, format!("cannot create float TIFF directory: {error}")))?;
    }
    let atomic = grana_file::Atomic::file(path)
        .map_err(|error| fail(path, format!("cannot create atomic float TIFF: {error}")))?;
    {
        let file = File::create(atomic.staging()).map_err(|error| {
            fail(
                path,
                format!("cannot create float TIFF staging file: {error}"),
            )
        })?;
        let mut writer = BufWriter::new(file);
        let write = |writer: &mut BufWriter<File>, chunk: &[u8]| -> Result<(), TiffError> {
            writer
                .write_all(chunk)
                .map_err(|error| fail(path, format!("float TIFF write failed: {error}")))
        };
        write(&mut writer, b"II")?;
        write(&mut writer, &42u16.to_le_bytes())?;
        write(&mut writer, &(ifd as u32).to_le_bytes())?;
        write(&mut writer, &IFD_TAGS.to_le_bytes())?;
        let entries = [
            entry(256, LONG, 1, width),
            entry(257, LONG, 1, height),
            entry(258, SHORT, 1, 32),
            entry(259, SHORT, 1, 1),
            entry(262, SHORT, 1, 1),
            entry(273, LONG, 1, data as u32),
            entry(277, SHORT, 1, 1),
            entry(278, LONG, 1, height),
            entry(279, LONG, 1, bytes as u32),
            entry(284, SHORT, 1, 1),
            entry(339, SHORT, 1, 3),
        ];
        for item in entries {
            write(&mut writer, &item)?;
        }
        write(&mut writer, &0u32.to_le_bytes())?;
        if writer
            .stream_position()
            .map_err(|error| fail(path, error.to_string()))?
            != data
        {
            writer
                .seek(SeekFrom::Start(data))
                .map_err(|error| fail(path, format!("float TIFF seek failed: {error}")))?;
        }
        let mut buffer = vec![0u8; 64 * 1024];
        for chunk in values.chunks(buffer.len() / 4) {
            let encoded = &mut buffer[..chunk.len() * 4];
            for (value, slot) in chunk.iter().zip(encoded.as_chunks_mut::<4>().0) {
                slot.copy_from_slice(&value.to_le_bytes());
            }
            write(&mut writer, encoded)?;
        }
        writer
            .flush()
            .map_err(|error| fail(path, format!("float TIFF flush failed: {error}")))?;
    }
    atomic
        .commit()
        .map_err(|error| fail(path, format!("float TIFF commit failed: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::PlaneIndex;
    use crate::core::reader::FormatReader;

    #[test]
    fn float_page_roundtrips_through_tiff_reader() {
        let path =
            std::env::temp_dir().join(format!("grana-float-page-{}.tif", std::process::id()));
        let values: Vec<f32> = (0..12).map(|index| index as f32 * 0.5 - 1.0).collect();
        write_float_page(&path, 4, 3, &values).unwrap();
        let mut dataset = crate::tiff::family::TiffReader.open(&path).unwrap();
        let info = dataset.info().unwrap();
        assert_eq!((info.images[0].size_x, info.images[0].size_y), (4, 3));
        let plane = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 0, t: 0 })
            .unwrap();
        let decoded: Vec<f32> = plane
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect();
        assert_eq!(decoded, values);
        std::fs::remove_file(&path).unwrap();
    }
}
