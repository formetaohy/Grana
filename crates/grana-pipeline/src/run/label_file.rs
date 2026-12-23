use std::path::{Path, PathBuf};

use grana_analysis::{LabelBuilder, LabelSlab};
use grana_format::bmp::BmpReader;
use grana_format::core::reader::{Dataset, FormatReader, PlaneIndex};
use grana_format::core::{PixelType, Plane};
use grana_format::raster::PngReader;
use grana_format::sequence::SequenceReader;
use grana_format::tiff::family::TiffReader;
use grana_object::VoxelLabels;
use grana_scene::ObjectFrame;

use super::import::ImportRequest;
use crate::channels::Channels;
use crate::event::Event;
use grana_base::fault::Fault;
use grana_base::sync::Cancel;

pub(super) fn import(
    reader: &Channels,
    path: &Path,
    request: &ImportRequest,
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let mut dataset: Box<dyn Dataset> = if path.is_dir() {
        SequenceReader
            .open(path)
            .map_err(|error| Fault::external(error.to_string()))?
    } else {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match extension.as_str() {
            "png" => PngReader.open(path),
            "bmp" => BmpReader.open(path),
            _ => TiffReader.open(path),
        }
        .map_err(|error| Fault::external(error.to_string()))?
    };
    let info = dataset
        .info()
        .map_err(|error| Fault::external(error.to_string()))?;
    let image = info
        .images
        .first()
        .ok_or_else(|| Fault::external(format!("{} holds no image", path.display())))?;
    let [width, height, depth] = [image.size_x, image.size_y, image.size_z];
    if image.size_c != 1 || image.samples_per_pixel != 1 {
        return Err(Fault::external(format!(
            "{} holds {} samples per voxel; a label image is single-channel",
            path.display(),
            image.samples_per_pixel
        )));
    }
    let pyramid = reader.pyramid();
    let image_level = (0..pyramid.level_count())
        .find(|&index| {
            let extent = pyramid.level(index).extent();
            extent.x() == width && extent.y() == height && extent.z() == depth
        })
        .ok_or_else(|| {
            Fault::external(format!(
                "label volume {} is {width}x{height}x{depth}, which matches no pyramid level of the dataset",
                path.display()
            ))
        })?;
    let level_info = pyramid.level(image_level);
    let channels_count = pyramid.channel_count();
    let frames = pyramid.frame_count();
    let file_frames = image.size_t;
    let volume = (width as usize)
        .checked_mul(height as usize)
        .and_then(|value| value.checked_mul(depth as usize))
        .ok_or_else(|| Fault::external("label volume dimensions overflow"))?;
    let full_labels_path: PathBuf = path.to_path_buf();
    let mut label_map = vec![0u32; volume];
    sink(Event::Progress {
        time: 0,
        done: 0,
        total: frames as usize,
    });
    for time in 0..frames {
        if cancel.cancelled() {
            return Ok(());
        }
        let file_time = if file_frames == 1 {
            0
        } else if time < file_frames {
            time
        } else {
            return Err(Fault::external(format!(
                "{} holds {file_frames} label frames, fewer than the dataset's {frames} frames",
                full_labels_path.display()
            )));
        };
        for z in 0..depth {
            let plane = dataset
                .read_plane(
                    0,
                    PlaneIndex {
                        c: 0,
                        z,
                        t: file_time,
                    },
                )
                .map_err(|error| Fault::external(error.to_string()))?;
            let start = z as usize * width as usize * height as usize;
            let target = &mut label_map[start..start + width as usize * height as usize];
            fill_labels(&plane, target)?;
        }
        let ranges = [0..width, 0..height, 0..depth];
        let warps = request.drifts.warps(time, channels_count);
        let mut channels = Vec::with_capacity(channels_count);
        for channel in 0..channels_count {
            let values = reader
                .read_region(time, image_level, channel, &ranges, &warps, cancel)
                .map_err(|error| Fault::external(error.to_string()))?;
            channels.push(values);
        }
        let mut builder = LabelBuilder::new(image_level, level_info, &reader.no_data());
        builder.push(LabelSlab {
            origin: [0, 0, 0],
            shift: [0, 0, 0],
            core: [width, height, depth],
            extent: [width, height, depth],
            labels: &label_map,
            channels: &channels,
            truncated: &[],
        });
        if let Some(set) = builder.finish() {
            let maximum = label_map.iter().copied().max().unwrap_or(0) as usize;
            let mut slot_of = vec![0u32; maximum + 1];
            for (slot, source) in set.sources().iter().enumerate() {
                slot_of[*source as usize] = (slot + 1) as u32;
            }
            let map = VoxelLabels::from_labels(
                image_level,
                [0, 0, 0],
                [width, height, depth],
                &label_map,
                set.object_count() as u32,
                &slot_of,
            );
            let set = set.with_label_map(std::sync::Arc::new(map));
            sink(Event::Frame {
                time,
                frame: ObjectFrame::Surfaces(set).committed(&request.ids),
            });
        }
        sink(Event::Progress {
            time,
            done: time as usize + 1,
            total: frames as usize,
        });
    }
    sink(Event::Done);
    Ok(())
}

fn fill_labels(plane: &Plane, target: &mut [u32]) -> Result<(), Fault> {
    if plane.width as usize * plane.height as usize != target.len() || plane.samples_per_pixel != 1
    {
        return Err(Fault::external(
            "label plane dimensions disagree with the label volume",
        ));
    }
    match plane.pixel_type {
        PixelType::Uint8 => {
            for (value, byte) in target.iter_mut().zip(&plane.data) {
                *value = u32::from(*byte);
            }
        }
        PixelType::Uint16 => {
            for (value, pair) in target.iter_mut().zip(plane.data.as_chunks::<2>().0.iter()) {
                *value = u32::from(u16::from_le_bytes([pair[0], pair[1]]));
            }
        }
        PixelType::Uint32 | PixelType::Int32 => {
            for (value, quad) in target.iter_mut().zip(plane.data.as_chunks::<4>().0.iter()) {
                *value = u32::from_le_bytes([quad[0], quad[1], quad[2], quad[3]]);
            }
        }
        other => {
            return Err(Fault::external(format!(
                "label plane has unsupported sample type {other:?}; expected unsigned or 32-bit integer labels"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_label_planes_keep_raw_label_values() {
        let mut plane = Plane {
            width: 2,
            height: 2,
            pixel_type: PixelType::Uint16,
            samples_per_pixel: 1,
            data: Vec::new(),
        };
        for value in [0u16, 7, 300, 4096] {
            plane.data.extend_from_slice(&value.to_le_bytes());
        }
        let mut target = [0u32; 4];
        fill_labels(&plane, &mut target).unwrap();
        assert_eq!(target, [0, 7, 300, 4096]);
    }
}
