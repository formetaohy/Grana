use std::path::Path;

use grana_i18n::Fault;
use grana_scene::{
    PixelClassifierSpec, PixelModel, PixelModelState, PixelStroke, PixelStrokeClass,
};
use serde::{Deserialize, Serialize};

const VERSION: u32 = 2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PixelPreset {
    version: u32,
    channels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sigma: Option<f32>,
    classes: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    target: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    strokes: Vec<PresetStroke>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<PresetModel>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetStroke {
    frame: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    class: Option<u32>,
    radius: f32,
    points: Vec<[f32; 3]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetModel {
    mean: Vec<f64>,
    scale: Vec<f64>,
    weights: Vec<Vec<f64>>,
    bias: Vec<f64>,
    counts: Vec<u32>,
    accuracy: f32,
}

impl PixelPreset {
    pub(crate) fn of(spec: &PixelClassifierSpec, channel_names: &[String]) -> Result<Self, Fault> {
        let mut channels = Vec::with_capacity(spec.channels().len());
        for channel in spec.channels() {
            let Some(name) = channel_names.get(*channel) else {
                return Err(Fault::external(
                    "a pixel classifier reads a missing channel",
                ));
            };
            channels.push(name.clone());
        }
        let strokes = spec
            .strokes()
            .iter()
            .map(|stroke| PresetStroke {
                frame: stroke.frame(),
                class: stroke.class().class(),
                radius: stroke.radius(),
                points: stroke.points().to_vec(),
            })
            .collect();
        let model = spec.model().map(|model| PresetModel {
            mean: model.mean().to_vec(),
            scale: model.scale().to_vec(),
            weights: model.weights().to_vec(),
            bias: model.bias().to_vec(),
            counts: model.counts().iter().map(|count| *count as u32).collect(),
            accuracy: model.accuracy(),
        });
        Ok(Self {
            version: VERSION,
            channels,
            sigma: spec.sigma(),
            classes: spec.classes().to_vec(),
            target: spec.target(),
            strokes,
            model,
        })
    }

    pub(crate) fn spec(
        &self,
        channel_names: &[String],
        target_channel: usize,
        frames: u32,
    ) -> Result<PixelClassifierSpec, Fault> {
        if self.version != VERSION {
            return Err(Fault::PixelPreset {
                detail: format!("unsupported version {}", self.version),
            });
        }
        let mut channels = Vec::with_capacity(self.channels.len());
        for name in &self.channels {
            let Some(index) = channel_names.iter().position(|candidate| candidate == name) else {
                return Err(Fault::PixelChannelMissing { name: name.clone() });
            };
            if index >= target_channel {
                return Err(Fault::DerivedReadsForward {
                    name: channel_names
                        .get(target_channel)
                        .cloned()
                        .unwrap_or_default(),
                });
            }
            channels.push(index);
        }
        let mut strokes = Vec::with_capacity(self.strokes.len());
        for stroke in &self.strokes {
            if stroke.frame >= frames {
                return Err(Fault::PixelStrokeFrame {
                    frame: stroke.frame,
                });
            }
            let class = match stroke.class {
                Some(code) => PixelStrokeClass::Class(code),
                None => PixelStrokeClass::Erase,
            };
            strokes.push(PixelStroke::new(
                stroke.frame,
                class,
                stroke.radius,
                stroke.points.clone(),
            )?);
        }
        let features = channels.len() * if self.sigma.is_some() { 2 } else { 1 };
        let model = self
            .model
            .as_ref()
            .map(|model| {
                PixelModel::restore(
                    features,
                    self.classes.len(),
                    PixelModelState {
                        mean: model.mean.clone(),
                        scale: model.scale.clone(),
                        weights: model.weights.clone(),
                        bias: model.bias.clone(),
                        counts: model.counts.iter().map(|count| *count as usize).collect(),
                        accuracy: model.accuracy,
                    },
                )
            })
            .transpose()?;
        PixelClassifierSpec::new(
            channels,
            self.sigma,
            self.classes.clone(),
            self.target,
            strokes,
            model,
        )
    }

    pub(crate) fn from_toml(text: &str) -> Result<Self, Fault> {
        toml::from_str(text).map_err(|error| Fault::PixelPreset {
            detail: error.to_string(),
        })
    }

    pub(crate) fn to_toml(&self) -> Result<String, Fault> {
        toml::to_string_pretty(self).map_err(|error| Fault::Serialize {
            detail: error.to_string(),
        })
    }

    pub(crate) fn write(&self, path: &Path) -> Result<(), Fault> {
        let text = self.to_toml()?;
        std::fs::write(path, text).map_err(|error| Fault::Write {
            path: path.display().to_string(),
            detail: error.to_string(),
        })
    }

    pub(crate) fn read(path: &Path) -> Result<Self, Fault> {
        let text = std::fs::read_to_string(path).map_err(|error| Fault::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        Self::from_toml(&text)
    }
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}
