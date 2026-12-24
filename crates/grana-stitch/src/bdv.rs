use std::path::Path;

use grana_core::{Extent, Spacing};
use grana_format::bdv::SpimData;
use grana_image::Source;
use grana_optics::Psf;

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
    let timepoint_id = data.timepoints.get(timepoint).copied().ok_or_else(|| {
        Error::new(format!(
            "the dataset holds {} timepoints and timepoint {} was requested",
            data.timepoints.len(),
            timepoint + 1
        ))
    })?;
    let selected = data
        .setups
        .iter()
        .enumerate()
        .filter(|(_, setup)| {
            channels.contains(&setup.channel_id()) && !data.is_missing(timepoint_id, setup.id)
        })
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return Err(Error::new(format!(
            "none of the requested channels has a present view at timepoint {timepoint_id}"
        )));
    }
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
    let mut prepared_views = Vec::with_capacity(selected.len());
    let mut low_w = [f64::INFINITY; 3];
    let mut high_w = [f64::NEG_INFINITY; 3];
    let mut log_scales = Vec::with_capacity(selected.len() * 3);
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
        let voxel_um = setup.voxel_um();
        let model = registration.composed();
        let mut view_min = [f64::INFINITY; 3];
        let mut view_max = [f64::NEG_INFINITY; 3];
        for column in 0..3 {
            let norm = (0..3)
                .map(|row| model.matrix[row][column] * model.matrix[row][column])
                .sum::<f64>()
                .sqrt();
            if norm <= 0.0 || !norm.is_finite() {
                return Err(Error::new(format!(
                    "the registration of setup {} has a singular axis",
                    setup.id
                )));
            }
            log_scales.push((voxel_um[column] / norm).ln());
        }
        for corner in 0..8usize {
            let index = [0, 1, 2].map(|axis| {
                let size = [extent.x(), extent.y(), extent.z()][axis] as f64;
                if (corner >> axis) & 1 == 1 {
                    size - 0.5
                } else {
                    -0.5
                }
            });
            let placed = model.apply(index);
            for axis in 0..3 {
                view_min[axis] = view_min[axis].min(placed[axis]);
                view_max[axis] = view_max[axis].max(placed[axis]);
            }
        }
        for axis in 0..3 {
            low_w[axis] = low_w[axis].min(view_min[axis]);
            high_w[axis] = high_w[axis].max(view_max[axis]);
        }
        prepared_views.push((
            ordinal,
            setup,
            registration,
            voxel_um,
            image.pyramid().level(0).spacing(),
            extent.z(),
        ));
    }

    let scale = (log_scales.iter().sum::<f64>() / log_scales.len() as f64).exp();
    if !scale.is_finite() || scale <= 0.0 || (scale as f32) <= 0.0 {
        return Err(Error::new(
            "the registered views imply a world unit scale outside the physical range",
        ));
    }
    let mut log_steps = [0.0f64; 3];
    for (_, _, registration, _, _, _) in &prepared_views {
        let model = registration.composed();
        for (column, log_step) in log_steps.iter_mut().enumerate() {
            let norm = (0..3)
                .map(|row| model.matrix[row][column] * model.matrix[row][column])
                .sum::<f64>()
                .sqrt();
            *log_step += (norm * scale).ln();
        }
    }
    let mut step_um = [0.0f64; 3];
    for (step, log_step) in step_um.iter_mut().zip(log_steps) {
        *step = (log_step / prepared_views.len() as f64).exp();
    }
    let mut origin_um = [0.0f32; 3];
    let mut extent = [0u32; 3];
    for axis in 0..3 {
        let span_um = (high_w[axis] - low_w[axis]) * scale;
        let o = low_w[axis] * scale;
        if !span_um.is_finite()
            || span_um <= 0.0
            || !step_um[axis].is_finite()
            || step_um[axis] <= 0.0
            || span_um / step_um[axis] > f64::from(u32::MAX)
            || !o.is_finite()
            || !(o as f32).is_finite()
        {
            return Err(Error::new(
                "the registered views span an extent grana cannot hold",
            ));
        }
        origin_um[axis] = o as f32;
        extent[axis] = ((span_um / step_um[axis]) * (1.0 - 1.0e-12)).ceil() as u32;
    }

    let mut views = Vec::with_capacity(prepared_views.len());
    let mut grouped: Vec<(u32, Vec<usize>)> = channels
        .iter()
        .map(|&channel| (channel, Vec::new()))
        .collect();
    for (ordinal, setup, registration, voxel_um, source_spacing, source_planes) in prepared_views {
        let warp = registration.gather_um(scale, voxel_um).ok_or_else(|| {
            Error::new(format!(
                "the registration of setup {} is not invertible",
                setup.id
            ))
        })?;
        let group = setup.channel_id();
        let index = views.len();
        views.push(
            View::new(
                Source::file_series(path.to_path_buf(), ordinal),
                ordinal,
                0,
                group,
                warp,
                psf(group),
            )
            .with_kernel_grid(source_spacing, source_planes),
        );
        grouped
            .iter_mut()
            .find(|(channel, _)| *channel == group)
            .expect("a selected setup belongs to a selected channel")
            .1
            .push(index);
    }
    if grouped.iter().any(|(_, indices)| indices.is_empty()) {
        return Err(Error::new(format!(
            "a requested channel has no present view at timepoint {timepoint_id}"
        )));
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
        Spacing::new(step_um[0] as f32, step_um[1] as f32, step_um[2] as f32),
        origin_um,
    ))
}
