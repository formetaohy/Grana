use std::path::Path;

use grana_i18n::Fault;
use grana_measure::{Classifier, ClassifierState};

use grana_object::ObjectId;
use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClassifierPreset {
    version: u32,
    features: Vec<String>,
    classes: Vec<String>,
    mean: Vec<f64>,
    scale: Vec<f64>,
    weights: Vec<Vec<f64>>,
    bias: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    counts: Vec<u32>,
    accuracy: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    corrections: Vec<PresetCorrection>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetCorrection {
    object: u32,
    class: u32,
}

impl ClassifierPreset {
    pub(crate) fn of(classifier: &Classifier) -> Self {
        let state = classifier.state();
        Self {
            version: VERSION,
            features: state.features,
            classes: state.classes,
            mean: state.mean,
            scale: state.scale,
            weights: state.weights,
            bias: state.bias,
            counts: state.counts.into_iter().map(|count| count as u32).collect(),
            accuracy: state.accuracy,
            corrections: state
                .corrections
                .into_iter()
                .map(|(object, class)| PresetCorrection {
                    object: object.raw(),
                    class,
                })
                .collect(),
        }
    }

    pub(crate) fn state(&self) -> Result<ClassifierState, Fault> {
        if self.version != VERSION {
            return Err(Fault::ClassifierPreset {
                detail: format!("unsupported version {}", self.version),
            });
        }
        let corrections = self
            .corrections
            .iter()
            .map(|correction| {
                let object = ObjectId::from_raw(correction.object).ok_or_else(|| {
                    Fault::ClassifierPreset {
                        detail: format!("object {} is zero", correction.object),
                    }
                })?;
                Ok((object, correction.class))
            })
            .collect::<Result<Vec<_>, Fault>>()?;
        Ok(ClassifierState {
            features: self.features.clone(),
            classes: self.classes.clone(),
            mean: self.mean.clone(),
            scale: self.scale.clone(),
            weights: self.weights.clone(),
            bias: self.bias.clone(),
            counts: self.counts.iter().map(|count| *count as usize).collect(),
            accuracy: self.accuracy,
            corrections,
        })
    }

    pub(crate) fn from_toml(text: &str) -> Result<Self, Fault> {
        toml::from_str(text).map_err(|error| Fault::ClassifierPreset {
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
    use super::*;

    #[test]
    fn classifier_preset_round_trips_corrections_through_toml() {
        let classifier = Classifier::restore(ClassifierState {
            features: vec!["csv_score".to_string()],
            classes: vec!["A".to_string(), "B".to_string()],
            mean: vec![0.0],
            scale: vec![1.0],
            weights: vec![vec![1.0], vec![0.0]],
            bias: vec![0.0, 0.0],
            counts: vec![2, 2],
            accuracy: 1.0,
            corrections: vec![(ObjectId::new(3), 1)],
        })
        .unwrap();
        let preset = ClassifierPreset::of(&classifier);
        let parsed = ClassifierPreset::from_toml(&preset.to_toml().unwrap()).unwrap();
        assert_eq!(parsed, preset);
        let state = parsed.state().unwrap();
        assert_eq!(state.corrections, vec![(ObjectId::new(3), 1)]);
    }
}
