mod invert;
mod resample;

use std::path::{Path, PathBuf};

use grana_base::sync::Cancel;
use grana_core::{Extent, Intensity, Level, NoData, Spacing};
use grana_format::archive::{Block, Channel, Fill, ImageSpec};
use grana_format::zarr::ArraySpec;
use grana_image::Image;

use crate::invert::Inversion;

pub use resample::{scaled_extent, scaled_index};

#[derive(Debug, thiserror::Error)]
#[error("{detail}")]
pub struct Error {
    detail: String,
}

impl Error {
    fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
        }
    }
}

pub struct Request<'a> {
    pub output: &'a Path,
    pub scale: [f64; 3],
    pub invert_slices_above: Option<f64>,
    pub array: bool,
}

pub struct Summary {
    output: PathBuf,
    extent: Extent,
    channels: usize,
    frames: u32,
    levels: usize,
    bytes: u64,
}

impl Summary {
    pub fn output(&self) -> &Path {
        &self.output
    }

    pub fn extent(&self) -> Extent {
        self.extent
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn levels(&self) -> usize {
        self.levels
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

pub fn transform(
    image: &Image,
    request: &Request<'_>,
    cancel: &Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Summary, Error> {
    assert!(
        request
            .scale
            .iter()
            .all(|value| value.is_finite() && *value > 0.0),
        "a transform scale is positive and finite on every axis"
    );
    let pyramid = image.pyramid();
    let out_extent = scaled_extent(pyramid.level(0).extent(), request.scale);
    let inverted = match request.invert_slices_above {
        Some(threshold) => Some(
            Inversion::measure(image, threshold, cancel)
                .map_err(|error| Error::new(error.to_string()))?,
        ),
        None => None,
    };
    let fill = |block: Block| -> Result<grana_core::VoxelData, String> {
        if cancel.cancelled() {
            return Err("the write was cancelled".to_string());
        }
        resample::block(image, request.scale, inverted.as_ref(), block)
    };
    if request.array {
        return array_output(image, request, out_extent, &fill, cancel, progress);
    }
    let sample = pyramid.channels()[0].format();
    if pyramid
        .channels()
        .iter()
        .any(|channel| channel.format() != sample)
    {
        return Err(Error::new(
            "an ome-zarr image holds one voxel format across its channels".to_string(),
        ));
    }
    let spacing = pyramid.level(0).spacing();
    let out_spacing = Spacing::new(
        spacing.x() / request.scale[0] as f32,
        spacing.y() / request.scale[1] as f32,
        spacing.z() / request.scale[2] as f32,
    );
    let mut levels = vec![Level::new(out_extent, out_spacing)];
    while levels
        .last()
        .expect("a pyramid holds a level")
        .extent()
        .max_dimension()
        > 32
    {
        let last = *levels.last().expect("a pyramid holds a level");
        levels.push(last.coarser());
    }
    let channels = pyramid
        .channels()
        .iter()
        .map(|info| {
            let data = info.intensity();
            let window = info.display();
            let window = match window.span() > 0.0 {
                true => window,
                false => match data.span() > 0.0 {
                    true => data,
                    false => Intensity::new(data.min(), data.min() + 1.0),
                },
            };
            Channel {
                name: info.name(),
                tint: info.tint(),
                data,
                window,
                background: info.statistics().background().clamp(data.min(), data.max()),
                color_table: info.color_table(),
                illumination: info.illumination(),
                appearance: info.appearance(),
                no_data: info.fill(),
                semantics: info.semantics(),
            }
        })
        .collect::<Vec<_>>();
    let frames = pyramid.frame_count();
    let interval = pyramid.frame_interval();
    let interval = match interval.is_finite() && interval > 0.0 {
        true => interval,
        false => 1.0,
    };
    let mut spec = ImageSpec {
        name: image.resolved_name(),
        channels: &channels,
        levels: &levels,
        placement: pyramid.placement(),
        frames,
        interval: Some(interval),
        sample,
        calibration: pyramid.calibration(),
        orientations: pyramid.orientations(),
        fill: Fill::FinestLevel(&fill),
        cancel,
        progress,
        sidecar: None,
        metadata: &[],
    };
    let written = grana_format::zarr::write_image_budgeted(request.output, &mut spec, None)
        .map_err(|error| Error::new(error.to_string()))?;
    Ok(Summary {
        output: request.output.to_path_buf(),
        extent: out_extent,
        channels: channels.len(),
        frames,
        levels: levels.len(),
        bytes: written.bytes(),
    })
}

fn array_output(
    image: &Image,
    request: &Request<'_>,
    extent: Extent,
    fill: &grana_format::archive::Filler<'_>,
    cancel: &Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Summary, Error> {
    let pyramid = image.pyramid();
    let channels = pyramid.channel_count();
    let frames = pyramid.frame_count();
    if channels != 1 || frames != 1 {
        return Err(Error::new(
            "a bare zyx array holds one channel and one frame; write an ome-zarr folder instead"
                .to_string(),
        ));
    }
    let sample = pyramid.channels()[0].format();
    let mut spec = ArraySpec {
        extent,
        sample,
        no_data: NoData::zero(sample),
        fill,
        cancel,
        progress,
    };
    let bytes = grana_format::zarr::write_array(request.output, &mut spec)
        .map_err(|error| Error::new(error.to_string()))?;
    Ok(Summary {
        output: request.output.to_path_buf(),
        extent,
        channels,
        frames,
        levels: 1,
        bytes,
    })
}
