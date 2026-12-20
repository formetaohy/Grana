use std::path::Path;

use grana_format::bdv::SpimData;
use grana_image::Source;
use grana_optics::Psf;
use grana_volume::{Extent, Spacing};

use crate::{Channel, Dataset, Error, View};

pub fn load_bdv(
    path: &Path,
    timepoint: usize,
    channels: &[u32],
    psf: &dyn Fn(u32) -> Psf,
) -> Result<Dataset, Error> {
    let data =
        grana_format::bdv::xml::parse(path).map_err(|error| Error::new(error.to_string()))?;
    load(path, &data, timepoint, channels, psf)
}

pub fn load(
    path: &Path,
    data: &SpimData,
    timepoint: usize,
    channels: &[u32],
    psf: &dyn Fn(u32) -> Psf,
) -> Result<Dataset, Error> {
    if channels.is_empty() {
        return Err(Error::new("at least one channel must be selected"));
    }
    for (index, channel) in channels.iter().enumerate() {
        if channels[..index].contains(channel) {
            return Err(Error::new(format!(
                "channel {channel} is selected more than once"
            )));
        }
    }
    let mut available = data
        .setups
        .iter()
        .map(|setup| setup.channel_id())
        .collect::<Vec<_>>();
    available.sort_unstable();
    available.dedup();
    let list = available
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    for &channel in channels {
        if !available.contains(&channel) {
            return Err(Error::new(format!(
                "the dataset holds channels {list} and channel {channel} was requested"
            )));
        }
    }
    let selected = data
        .setups
        .iter()
        .enumerate()
        .filter(|(_, setup)| channels.contains(&setup.channel_id()))
        .collect::<Vec<_>>();
    let mut units: Vec<&str> = Vec::new();
    for (_, setup) in &selected {
        if let Some(unit) = setup.unit.as_deref()
            && !units.contains(&unit)
        {
            units.push(unit);
        }
    }
    if units.len() > 1 {
        return Err(Error::new(format!(
            "the view setups name different voxel units ({})",
            units.join(", ")
        )));
    }
    let timepoint_id = data.timepoints.get(timepoint).copied().ok_or_else(|| {
        Error::new(format!(
            "the dataset holds {} timepoints and timepoint {} was requested",
            data.timepoints.len(),
            timepoint + 1
        ))
    })?;
    let reference = selected[0].1.voxel.unwrap_or([1.0, 1.0, 1.0]);
    if reference.iter().any(|value| {
        !(value.is_finite() && *value > 0.0)
            || (*value as f32) == 0.0
            || !(*value as f32).is_finite()
    }) {
        return Err(Error::new(
            "the reference voxel size lies outside the representable range",
        ));
    }
    let mut views = Vec::with_capacity(selected.len());
    let mut grouped: Vec<(u32, Vec<usize>)> = channels
        .iter()
        .map(|&channel| (channel, Vec::new()))
        .collect();
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for &(ordinal, setup) in &selected {
        let registration = data
            .registrations
            .iter()
            .find(|held| held.timepoint == timepoint_id && held.setup == setup.id)
            .ok_or_else(|| {
                Error::new(format!(
                    "the view at timepoint {timepoint_id} setup {} carries no registration",
                    setup.id
                ))
            })?;
        let image = grana_image::Image::open_stored_with_cache(
            &Source::file_series(path.to_path_buf(), ordinal),
            None,
        )
        .map_err(|error| Error::new(error.to_string()))?;
        let extent = image.pyramid().level(0).extent();
        let voxel = setup.voxel.unwrap_or([1.0, 1.0, 1.0]);
        let physical = registration.physical(voxel, reference);
        let warp = registration.warp(voxel, reference).ok_or_else(|| {
            Error::new(format!(
                "the registration of the view at timepoint {timepoint_id} setup {} is not invertible",
                setup.id
            ))
        })?;
        let far = [0, 1, 2]
            .map(|axis| f64::from([extent.x(), extent.y(), extent.z()][axis]) * voxel[axis]);
        for corner in 0..8usize {
            let point = [0, 1, 2].map(|axis| {
                if (corner >> axis) & 1 == 1 {
                    far[axis]
                } else {
                    0.0
                }
            });
            let placed = physical.apply(point);
            for axis in 0..3 {
                low[axis] = low[axis].min(placed[axis]);
                high[axis] = high[axis].max(placed[axis]);
            }
        }
        let group = setup.channel_id();
        let index = views.len();
        views.push(View::new(
            Source::file_series(path.to_path_buf(), ordinal),
            ordinal,
            0,
            group,
            warp,
            psf(group),
        ));
        grouped
            .iter_mut()
            .find(|(channel, _)| *channel == group)
            .expect("a selected setup belongs to a selected channel")
            .1
            .push(index);
    }
    let origin = low.map(|value| value.floor());
    let mut extent = [0u32; 3];
    for axis in 0..3 {
        let span = (high[axis] - origin[axis]) / reference[axis];
        if !span.is_finite() || span <= 0.0 || span > f64::from(u32::MAX) {
            return Err(Error::new(
                "the registered views span an extent grana cannot hold",
            ));
        }
        extent[axis] = span.ceil() as u32;
    }
    let channels = grouped
        .into_iter()
        .map(|(id, indices)| {
            let name = data
                .channel_name(id)
                .map(str::to_string)
                .unwrap_or_else(|| format!("channel {id}"));
            Channel::new(id, name, indices)
        })
        .collect();
    Ok(Dataset::new(
        views,
        channels,
        Extent::new(extent[0], extent[1], extent[2]),
        Spacing::new(
            reference[0] as f32,
            reference[1] as f32,
            reference[2] as f32,
        ),
        origin.map(|value| value as f32),
    ))
}
