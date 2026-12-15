use std::path::Path;

use grana_format::bdv::{Affine, SpimData};
use grana_image::Source;
use grana_optics::Psf;
use grana_volume::{Extent, Spacing};
use grana_warp::Warp;

use crate::{Dataset, Error, View};

pub fn load_bdv(path: &Path, timepoint: usize, psf: &dyn Fn(u32) -> Psf) -> Result<Dataset, Error> {
    let data =
        grana_format::bdv::xml::parse(path).map_err(|error| Error::new(error.to_string()))?;
    load(path, &data, timepoint, psf)
}

pub fn load(
    path: &Path,
    data: &SpimData,
    timepoint: usize,
    psf: &dyn Fn(u32) -> Psf,
) -> Result<Dataset, Error> {
    let mut units: Vec<&str> = Vec::new();
    for setup in &data.setups {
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
    let reference = data.setups[0].voxel.unwrap_or([1.0, 1.0, 1.0]);
    if reference.iter().any(|value| {
        !(value.is_finite() && *value > 0.0)
            || (*value as f32) == 0.0
            || !(*value as f32).is_finite()
    }) {
        return Err(Error::new(
            "the reference voxel size lies outside the representable range",
        ));
    }
    let mut views = Vec::with_capacity(data.setups.len());
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for (ordinal, setup) in data.setups.iter().enumerate() {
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
        let image = grana_image::Image::open_with_cache(
            &Source::file_series(path.to_path_buf(), ordinal),
            None,
        )
        .map_err(|error| Error::new(error.to_string()))?;
        let extent = image.pyramid().level(0).extent();
        let voxel = setup.voxel.unwrap_or([1.0, 1.0, 1.0]);
        let physical = physical_of(&registration.composed(), voxel, reference);
        let warp = warp_of(&physical).ok_or_else(|| {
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
        views.push(View::new(
            Source::file_series(path.to_path_buf(), ordinal),
            ordinal,
            warp,
            psf(setup.id),
        ));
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
    Ok(Dataset::new(
        views,
        Extent::new(extent[0], extent[1], extent[2]),
        Spacing::new(
            reference[0] as f32,
            reference[1] as f32,
            reference[2] as f32,
        ),
        origin.map(|value| value as f32),
    ))
}

fn physical_of(registration: &Affine, voxel: [f64; 3], reference: [f64; 3]) -> Affine {
    let inward = Affine {
        matrix: [
            [1.0 / voxel[0], 0.0, 0.0],
            [0.0, 1.0 / voxel[1], 0.0],
            [0.0, 0.0, 1.0 / voxel[2]],
        ],
        offset: [-0.5, -0.5, -0.5],
    };
    let outward = Affine {
        matrix: [
            [reference[0], 0.0, 0.0],
            [0.0, reference[1], 0.0],
            [0.0, 0.0, reference[2]],
        ],
        offset: [0.5 * reference[0], 0.5 * reference[1], 0.5 * reference[2]],
    };
    outward.compose(&registration.compose(&inward))
}

fn warp_of(physical: &Affine) -> Option<Warp> {
    let matrix = physical.matrix.map(|row| row.map(|value| value as f32));
    let offset = physical.offset.map(|value| value as f32);
    if matrix.iter().flatten().any(|value| !value.is_finite())
        || offset.iter().any(|value| !value.is_finite())
    {
        return None;
    }
    Warp::affine(matrix, offset).inverted()
}
