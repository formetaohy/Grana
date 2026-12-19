use std::path::Path;

use grana_volume::Spacing;
use serde::{Deserialize, Serialize};

use crate::{Kernel, MeasuredPsf, Psf, PsfParams};

const THEORETICAL: &str = "theoretical";
const MEASURED: &str = "measured";
const DIMENSION_LIMIT: u32 = 63;
const LAYER_LIMIT: usize = 16;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theoretical: Option<Theoretical>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    measured: Option<Measured>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Theoretical {
    numerical_aperture: f32,
    wavelength: f32,
    immersion: f32,
    sample: f32,
    depth: f32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Measured {
    spacing: [f32; 3],
    dims: [u32; 3],
    values: Vec<f32>,
}

impl Psf {
    pub fn to_toml(&self) -> Result<String, String> {
        let document = match self {
            Self::Theoretical(params) => Document {
                model: THEORETICAL.to_string(),
                theoretical: Some(Theoretical {
                    numerical_aperture: params.numerical_aperture(),
                    wavelength: params.wavelength(),
                    immersion: params.immersion(),
                    sample: params.sample(),
                    depth: params.depth(),
                }),
                measured: None,
            },
            Self::Measured(psf) => {
                let mut values = Vec::new();
                for kernel in psf.kernels() {
                    values.extend_from_slice(kernel.values());
                }
                let spacing = psf.spacing();
                Document {
                    model: MEASURED.to_string(),
                    theoretical: None,
                    measured: Some(Measured {
                        spacing: [spacing.x(), spacing.y(), spacing.z()],
                        dims: psf.dims(),
                        values,
                    }),
                }
            }
        };
        toml::to_string_pretty(&document).map_err(|error| error.to_string())
    }

    pub fn from_toml(text: &str) -> Result<Self, String> {
        let document: Document = toml::from_str(text).map_err(|error| error.to_string())?;
        match document.model.as_str() {
            THEORETICAL => {
                if document.measured.is_some() {
                    return Err(
                        "a theoretical point spread function carries no measured data".to_string(),
                    );
                }
                let theoretical = document.theoretical.ok_or_else(|| {
                    "a theoretical point spread function names its optics".to_string()
                })?;
                let params = PsfParams::checked(
                    theoretical.numerical_aperture,
                    theoretical.wavelength,
                    theoretical.immersion,
                    theoretical.sample,
                    theoretical.depth,
                )
                .ok_or_else(|| {
                    "the optical parameters lie outside their physical ranges".to_string()
                })?;
                Ok(Self::theoretical(params))
            }
            MEASURED => {
                if document.theoretical.is_some() {
                    return Err(
                        "a measured point spread function carries no optical model".to_string()
                    );
                }
                let measured = document.measured.ok_or_else(|| {
                    "a measured point spread function names its voxels".to_string()
                })?;
                measured_psf(measured)
            }
            other => Err(format!(
                "the point spread function names the unknown model {other}"
            )),
        }
    }

    pub fn write_file(&self, path: &Path) -> Result<(), String> {
        std::fs::write(path, self.to_toml()?).map_err(|error| error.to_string())
    }

    pub fn read_file(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
        Self::from_toml(&text)
    }
}

fn measured_psf(measured: Measured) -> Result<Psf, String> {
    if measured
        .spacing
        .iter()
        .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return Err("the measured point spread function spacing is not positive".to_string());
    }
    if measured
        .dims
        .iter()
        .any(|extent| *extent == 0 || *extent % 2 == 0 || *extent > DIMENSION_LIMIT)
    {
        return Err("the measured point spread function extent is not odd and bounded".to_string());
    }
    let voxels = measured.dims[0] as usize * measured.dims[1] as usize * measured.dims[2] as usize;
    if !measured.values.len().is_multiple_of(voxels) || measured.values.is_empty() {
        return Err("the measured point spread function values do not fill its layers".to_string());
    }
    let layers = measured.values.len() / voxels;
    if !(1..=LAYER_LIMIT).contains(&layers) {
        return Err("the measured point spread function holds one to sixteen layers".to_string());
    }
    if measured
        .values
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0)
    {
        return Err(
            "the measured point spread function carries finite non-negative values".to_string(),
        );
    }
    let kernels = measured
        .values
        .chunks(voxels)
        .map(|values| {
            if !values.iter().sum::<f32>().is_finite() || values.iter().sum::<f32>() <= 0.0 {
                return Err("every measured point spread function layer carries energy".to_string());
            }
            Ok(Kernel::from_values(measured.dims, values.to_vec()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Psf::measured(MeasuredPsf::new(
        Spacing::new(
            measured.spacing[0],
            measured.spacing[1],
            measured.spacing[2],
        ),
        kernels,
    )))
}

#[cfg(test)]
mod tests {
    use grana_volume::Spacing;

    use super::*;

    #[test]
    fn theoretical_and_measured_psf_round_trip_through_toml() {
        let theoretical = Psf::theoretical(PsfParams::new(1.4, 0.52, 1.515, 1.33, 2.5));
        assert_eq!(
            Psf::from_toml(&theoretical.to_toml().unwrap()).unwrap(),
            theoretical
        );
        let mut values = vec![0.0f32; 9];
        values[4] = 1.0;
        let kernel = Kernel::from_values([3, 3, 1], values.clone());
        let measured = Psf::measured(MeasuredPsf::new(
            Spacing::new(0.1, 0.1, 0.2),
            vec![kernel.clone(), kernel],
        ));
        let parsed = Psf::from_toml(&measured.to_toml().unwrap()).unwrap();
        assert_eq!(parsed.digest(), measured.digest());
    }
}
