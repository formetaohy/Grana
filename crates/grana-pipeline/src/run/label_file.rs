use std::path::{Path, PathBuf};

use grana_analysis::{LabelBuilder, LabelSlab};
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
    let masks =
        grana_image::mask::open(path, None).map_err(|error| Fault::external(error.to_string()))?;
    let first = masks
        .first()
        .ok_or_else(|| Fault::external(format!("{} holds no label frame", path.display())))?;
    let [width, height, depth] = first.extent();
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
    let file_frames = masks.len() as u32;
    let full_labels_path: PathBuf = path.to_path_buf();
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
        let label_map = masks[file_time as usize].labels();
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
            labels: label_map,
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
                label_map,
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
