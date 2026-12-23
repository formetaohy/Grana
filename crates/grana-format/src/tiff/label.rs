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

pub fn write_label_pages(
    path: &Path,
    width: u32,
    height: u32,
    depth: u32,
    labels: &[u16],
) -> Result<(), TiffError> {
    if width == 0 || height == 0 || depth == 0 {
        return Err(fail(
            path,
            "a label TIFF page has positive width, height and depth",
        ));
    }
    let plane = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| fail(path, "label page dimensions overflow the address space"))?;
    let total = plane
        .checked_mul(depth as usize)
        .ok_or_else(|| fail(path, "label stack dimensions overflow the address space"))?;
    if labels.len() != total {
        return Err(fail(
            path,
            format!("expected {total} label voxels, found {}", labels.len()),
        ));
    }
    let rows_per_strip = (65_536u64 / (u64::from(width) * 2))
        .max(1)
        .min(u64::from(height)) as u32;
    let strips = (height.div_ceil(rows_per_strip)) as usize;
    let offsets_pos_size = (strips * 4) as u64;
    let mut cursor = 8u64;
    let mut layout = Vec::with_capacity(depth as usize);
    for _ in 0..depth {
        let ifd = cursor;
        let arrays = align4(ifd + IFD_BYTES);
        let offsets_at = arrays;
        let counts_at = arrays + offsets_pos_size;
        let data = align4(counts_at + offsets_pos_size);
        let next = align4(data + (plane * 2) as u64);
        layout.push((ifd, offsets_at, counts_at, data, next));
        cursor = next;
    }
    if cursor > u64::from(u32::MAX) {
        return Err(fail(
            path,
            "a CTC label page stack exceeds the 4 GB classic TIFF limit",
        ));
    }
    let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
    if let Some(parent) = parent {
        std::fs::create_dir_all(parent)
            .map_err(|error| fail(path, format!("cannot create label TIFF directory: {error}")))?;
    }
    let atomic = grana_file::Atomic::file(path)
        .map_err(|error| fail(path, format!("cannot create atomic label TIFF: {error}")))?;
    {
        let file = File::create(atomic.staging()).map_err(|error| {
            fail(
                path,
                format!("cannot create label TIFF staging file: {error}"),
            )
        })?;
        let mut writer = BufWriter::new(file);
        let write = |writer: &mut BufWriter<File>, bytes: &[u8]| -> Result<(), TiffError> {
            writer
                .write_all(bytes)
                .map_err(|error| fail(path, format!("label TIFF write failed: {error}")))
        };
        write(&mut writer, b"II")?;
        write(&mut writer, &42u16.to_le_bytes())?;
        write(&mut writer, &8u32.to_le_bytes())?;
        let mut strip_bytes = vec![0u8; rows_per_strip as usize * width as usize * 2];
        for (z, &(ifd, offsets_at, counts_at, data, next)) in layout.iter().enumerate() {
            writer
                .seek(SeekFrom::Start(ifd))
                .map_err(|error| fail(path, format!("label TIFF seek failed: {error}")))?;
            write(&mut writer, &IFD_TAGS.to_le_bytes())?;
            let strip_offsets_value = if strips == 1 {
                data as u32
            } else {
                offsets_at as u32
            };
            let strip_counts_value = if strips == 1 {
                (plane * 2) as u32
            } else {
                counts_at as u32
            };
            let entries = [
                entry(256, LONG, 1, width),
                entry(257, LONG, 1, height),
                entry(258, SHORT, 1, 16),
                entry(259, SHORT, 1, 1),
                entry(262, SHORT, 1, 1),
                entry(273, LONG, strips as u32, strip_offsets_value),
                entry(277, SHORT, 1, 1),
                entry(278, LONG, 1, rows_per_strip),
                entry(279, LONG, strips as u32, strip_counts_value),
                entry(284, SHORT, 1, 1),
                entry(339, SHORT, 1, 1),
            ];
            for item in entries {
                write(&mut writer, &item)?;
            }
            let next_ifd = if z + 1 < layout.len() { next as u32 } else { 0 };
            write(&mut writer, &next_ifd.to_le_bytes())?;
            writer
                .seek(SeekFrom::Start(offsets_at))
                .map_err(|error| fail(path, format!("label TIFF seek failed: {error}")))?;
            let mut strip_offset = data;
            for strip in 0..strips {
                write(&mut writer, &(strip_offset as u32).to_le_bytes())?;
                let rows = rows_per_strip.min(height - strip as u32 * rows_per_strip) as u64;
                strip_offset += rows * u64::from(width) * 2;
            }
            writer
                .seek(SeekFrom::Start(counts_at))
                .map_err(|error| fail(path, format!("label TIFF seek failed: {error}")))?;
            for strip in 0..strips {
                let rows = rows_per_strip.min(height - strip as u32 * rows_per_strip) as usize;
                write(
                    &mut writer,
                    &((rows * width as usize * 2) as u32).to_le_bytes(),
                )?;
            }
            writer
                .seek(SeekFrom::Start(data))
                .map_err(|error| fail(path, format!("label TIFF seek failed: {error}")))?;
            let page = &labels[z * plane..(z + 1) * plane];
            for strip in 0..strips {
                let rows = rows_per_strip.min(height - strip as u32 * rows_per_strip) as usize;
                let first = strip * rows_per_strip as usize * width as usize;
                let last = first + rows * width as usize;
                let bytes = &mut strip_bytes[..(last - first) * 2];
                for (value, slot) in page[first..last].iter().zip(bytes.as_chunks_mut::<2>().0) {
                    slot.copy_from_slice(&value.to_le_bytes());
                }
                write(&mut writer, bytes)?;
            }
        }
        writer
            .flush()
            .map_err(|error| fail(path, format!("label TIFF flush failed: {error}")))?;
    }
    atomic
        .commit()
        .map_err(|error| fail(path, format!("label TIFF commit failed: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::PlaneIndex;
    use crate::core::reader::FormatReader;

    #[test]
    fn strip_label_pages_roundtrip_through_tiff_reader() {
        let path =
            std::env::temp_dir().join(format!("grana-label-pages-{}.tif", std::process::id()));
        let labels: Vec<u16> = (0..2 * 3 * 5).map(|v| (v % 4) as u16).collect();
        write_label_pages(&path, 5, 3, 2, &labels).unwrap();
        let mut dataset = crate::tiff::family::TiffReader.open(&path).unwrap();
        let info = dataset.info().unwrap();
        assert_eq!(info.images[0].size_z, 2);
        let second = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 1, t: 0 })
            .unwrap();
        let expected: Vec<u8> = labels[15..]
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect();
        assert_eq!(second.data, expected);
        std::fs::remove_file(&path).unwrap();
    }
}
