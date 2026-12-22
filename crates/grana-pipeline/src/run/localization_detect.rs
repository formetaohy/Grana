use std::sync::Arc;

use grana_base::sync::Cancel;
use grana_object::{LocalizationParams, ObjectIdSource, SpotSet};
use grana_scene::{Alignment, ObjectFrame};

use super::localization::{SAMPLE_LEVEL, intensities};
use crate::channels::Channels;
use crate::event::Event;
use grana_base::fault::Fault;

pub struct DetectLocalizationRequest {
    channel: usize,
    params: LocalizationParams,
    alignment: Alignment,
    ids: ObjectIdSource,
}

impl DetectLocalizationRequest {
    pub fn new(
        channel: usize,
        params: LocalizationParams,
        alignment: Alignment,
        ids: ObjectIdSource,
    ) -> Self {
        Self {
            channel,
            params,
            alignment,
            ids,
        }
    }
}

pub fn detect_localization(
    reader: &Channels,
    request: DetectLocalizationRequest,
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let DetectLocalizationRequest {
        channel,
        params,
        alignment,
        ids,
    } = request;
    let pyramid = reader.pyramid();
    if channel >= pyramid.channel_count() {
        return Err(Fault::ChannelRequested {
            channels: pyramid.channel_count(),
            channel,
        });
    }
    if pyramid.channels()[channel].intensity().span() <= 0.0 {
        return Err(Fault::DetectIntensity);
    }
    let level_index = SAMPLE_LEVEL;
    let level = pyramid.level(level_index);
    let extent = level.extent();
    let pixel = level.voxel()[0] * 1000.0;
    if !(pixel.is_finite() && pixel > 0.0) {
        return Err(Fault::LocalizationCamera);
    }
    let frames = pyramid.frame_count();
    let channels = pyramid.channel_count();
    let no_data = pyramid.channels()[channel].no_data();
    let ranges = [0..extent.x(), 0..extent.y(), 0..extent.z()];
    sink(Event::Localization {
        pixel,
        width: extent.x(),
        height: extent.y(),
        volume: extent.z() > 1,
        photons: true,
        alignment: alignment.clone(),
    });
    sink(Event::Progress {
        time: 0,
        done: 0,
        total: frames as usize,
    });
    for time in 0..frames {
        if cancel.cancelled() {
            return Ok(());
        }
        let warps = alignment.sampling(time, channels);
        let data = reader
            .read_region(time, level_index, channel, &ranges, &warps, cancel)
            .map_err(Fault::from)?;
        let mut values = vec![0.0f32; data.voxel_count()];
        data.write_values_absent_as_nan(no_data, &mut values);
        let spots = grana_analysis::localization::detect_frame(level, &values, params);
        if !spots.is_empty() {
            let sampling = alignment.sampling(time, channels);
            let table = intensities(reader, time, &spots, &sampling, cancel)?;
            let set = SpotSet::new(level_index, ids.commit(spots.len()), spots, table);
            sink(Event::Frame {
                time,
                frame: ObjectFrame::Spots(Arc::new(set)),
            });
        }
        sink(Event::Progress {
            time,
            done: time as usize + 1,
            total: frames as usize,
        });
    }
    if cancel.cancelled() {
        return Ok(());
    }
    sink(Event::Done);
    Ok(())
}
