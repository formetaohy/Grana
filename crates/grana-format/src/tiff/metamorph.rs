use std::path::Path;

use crate::tiff::directory::{Directory, u32_at};
use crate::tiff::error::Error;
use crate::tiff::store::Store;
use crate::tiff::tag::TAG_METAMORPH_SETTINGS;

pub(crate) struct Settings {
    pub(crate) name: Option<String>,
    pub(crate) pixel_size_um: (Option<f64>, Option<f64>),
}

pub(crate) fn parse(
    directory: &Directory,
    store: &Store,
    path: &Path,
) -> Result<Option<Settings>, Error> {
    if !directory.has(TAG_METAMORPH_SETTINGS) {
        return Ok(None);
    }
    let pairs = directory
        .integers(store, TAG_METAMORPH_SETTINGS, path)
        .map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Tiff,
                path,
                "the MetaMorph settings tag does not hold its documented pairs",
            )
        })?;
    if pairs.len() < 2 {
        return Ok(None);
    }
    let big = directory.big_endian();
    let mut calibrated = false;
    let mut x_calibration = None;
    let mut y_calibration = None;
    let mut units = None;
    let mut name = None;
    for pair in pairs.as_chunks::<2>().0 {
        let (id, at) = (pair[0], pair[1]);
        match id {
            3 => calibrated = at != 0,
            4 | 5 => {
                let value = store.read(at, 8).ok().and_then(|raw| {
                    let numerator = u32_at(&raw[0..4], big);
                    let denominator = u32_at(&raw[4..8], big);
                    (denominator != 0)
                        .then(|| f64::from(numerator) / f64::from(denominator))
                        .filter(|value| value.is_finite() && *value > 0.0)
                });
                if id == 4 {
                    x_calibration = value;
                } else {
                    y_calibration = value;
                }
            }
            6 | 7 => {
                let text = store
                    .read(at, 4)
                    .ok()
                    .and_then(|head| {
                        let len = u32_at(&head, big) as u64;
                        (len > 0 && len < 1024)
                            .then(|| store.read(at + 4, len as usize).ok())
                            .flatten()
                    })
                    .map(|text| {
                        text.iter()
                            .take_while(|byte| **byte != 0)
                            .map(|byte| char::from(*byte))
                            .collect::<String>()
                    })
                    .map(|text| text.trim().to_string())
                    .filter(|text| !text.is_empty());
                if id == 6 {
                    units = text;
                } else {
                    name = text;
                }
            }
            _ => {}
        }
    }
    let factor = units.as_deref().and_then(unit_um);
    let pixel = |value: Option<f64>| {
        calibrated
            .then_some(value)
            .flatten()
            .and_then(|value| factor.map(|factor| value * factor))
    };
    Ok(Some(Settings {
        name,
        pixel_size_um: (pixel(x_calibration), pixel(y_calibration)),
    }))
}

fn unit_um(unit: &str) -> Option<f64> {
    match unit.trim().to_ascii_lowercase().as_str() {
        "um" | "µm" | "μm" | "micron" | "microns" | "micrometer" => Some(1.0),
        "nm" | "nanometer" => Some(1.0e-3),
        "mm" | "millimeter" => Some(1.0e3),
        "cm" => Some(1.0e4),
        "m" => Some(1.0e6),
        _ => None,
    }
}
