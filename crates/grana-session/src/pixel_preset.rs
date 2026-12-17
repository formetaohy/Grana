use std::path::Path;

use grana_i18n::Fault;
use grana_scene::{
    PixelClassifierSpec, PixelModel, PixelModelState, PixelStroke, PixelStrokeClass,
};
use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PixelPreset {
    version: u32,
    channels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sigma: Option<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    strokes: Vec<PresetStroke>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<PresetModel>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetStroke {
    frame: u32,
    class: PresetClass,
    radius: f32,
    points: Vec<[f32; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum PresetClass {
    Foreground,
    Background,
    Erase,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetModel {
    mean: Vec<f64>,
    scale: Vec<f64>,
    weights: Vec<f64>,
    bias: f64,
    positives: usize,
    negatives: usize,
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
                class: match stroke.class() {
                    PixelStrokeClass::Foreground => PresetClass::Foreground,
                    PixelStrokeClass::Background => PresetClass::Background,
                    PixelStrokeClass::Erase => PresetClass::Erase,
                },
                radius: stroke.radius(),
                points: stroke.points().to_vec(),
            })
            .collect();
        let model = spec.model().map(|model| PresetModel {
            mean: model.mean().to_vec(),
            scale: model.scale().to_vec(),
            weights: model.weights().to_vec(),
            bias: model.bias(),
            positives: model.positives(),
            negatives: model.negatives(),
            accuracy: model.accuracy(),
        });
        Ok(Self {
            version: VERSION,
            channels,
            sigma: spec.sigma(),
            strokes,
            model,
        })
    }

    pub(crate) fn spec(
        &self,
        channel_names: &[String],
        target: usize,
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
            if index >= target {
                return Err(Fault::DerivedReadsForward {
                    name: channel_names.get(target).cloned().unwrap_or_default(),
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
                PresetClass::Foreground => PixelStrokeClass::Foreground,
                PresetClass::Background => PixelStrokeClass::Background,
                PresetClass::Erase => PixelStrokeClass::Erase,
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
                    PixelModelState {
                        mean: model.mean.clone(),
                        scale: model.scale.clone(),
                        weights: model.weights.clone(),
                        bias: model.bias,
                        positives: model.positives,
                        negatives: model.negatives,
                        accuracy: model.accuracy,
                    },
                )
            })
            .transpose()?;
        PixelClassifierSpec::new(channels, self.sigma, strokes, model)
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

#[cfg(test)]
mod tests {
    use super::PixelPreset;
    use grana_scene::{
        PixelClassifierSpec, PixelModel, PixelModelState, PixelStroke, PixelStrokeClass,
    };

    #[test]
    fn preset_maps_channels_by_name_and_keeps_model() {
        let model = PixelModel::restore(
            1,
            PixelModelState {
                mean: vec![10.0],
                scale: vec![2.0],
                weights: vec![1.5],
                bias: -0.5,
                positives: 4,
                negatives: 6,
                accuracy: 0.75,
            },
        )
        .expect("the model is valid");
        let stroke = PixelStroke::new(0, PixelStrokeClass::Foreground, 1.5, vec![[1.0, 2.0, 3.0]])
            .expect("the stroke is valid");
        let spec = PixelClassifierSpec::new(vec![1], None, vec![stroke], Some(model.clone()))
            .expect("the classifier is valid");
        let preset =
            PixelPreset::of(&spec, &["DAPI".to_string(), "GFP".to_string()]).expect("the preset");
        let text = preset.to_toml().expect("the preset serializes");
        let restored = PixelPreset::from_toml(&text).expect("the preset reads");
        let mapped = restored
            .spec(
                &[
                    "GFP".to_string(),
                    "DAPI".to_string(),
                    "classifier".to_string(),
                ],
                2,
                2,
            )
            .expect("the preset maps onto the target channels");
        assert_eq!(mapped.channels(), &[0]);
        assert_eq!(mapped.strokes(), spec.strokes());
        assert_eq!(mapped.model(), Some(&model));
    }

    #[test]
    fn preset_rejects_missing_channels_and_frames() {
        let spec = PixelClassifierSpec::new(vec![0], None, Vec::new(), None)
            .expect("the classifier is valid");
        let preset =
            PixelPreset::of(&spec, &["DAPI".to_string()]).expect("the preset is described");
        assert!(
            preset
                .spec(&["GFP".to_string(), "classifier".to_string()], 1, 1)
                .is_err()
        );
        let stroke = PixelStroke::new(3, PixelStrokeClass::Background, 1.0, vec![[0.0, 0.0, 0.0]])
            .expect("the stroke is valid");
        let spec = PixelClassifierSpec::new(vec![0], None, vec![stroke], None)
            .expect("the classifier is valid");
        let preset =
            PixelPreset::of(&spec, &["DAPI".to_string()]).expect("the preset is described");
        assert!(
            preset
                .spec(&["DAPI".to_string(), "classifier".to_string()], 1, 2)
                .is_err()
        );
    }
}
