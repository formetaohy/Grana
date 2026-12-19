use std::sync::Arc;

use grana_i18n::Fault;

use crate::column::{Column, Unit};
use crate::measured::Measured;
use crate::table::Table;

pub const CLASS_KEY: &str = "classifier_class";
pub const CLASS_LABEL: &str = "classifier class";
pub const PROBABILITY_KEY: &str = "classifier_probability";
pub const PROBABILITY_LABEL: &str = "classifier probability";
const MINIMUM_SAMPLES: usize = 2;

#[derive(Clone, Debug, PartialEq)]
pub struct Classifier {
    features: Vec<String>,
    classes: Vec<String>,
    mean: Vec<f64>,
    scale: Vec<f64>,
    weights: Vec<Vec<f64>>,
    bias: Vec<f64>,
    counts: Vec<usize>,
    accuracy: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassifierState {
    pub features: Vec<String>,
    pub classes: Vec<String>,
    pub mean: Vec<f64>,
    pub scale: Vec<f64>,
    pub weights: Vec<Vec<f64>>,
    pub bias: Vec<f64>,
    pub counts: Vec<usize>,
    pub accuracy: f32,
}

impl Classifier {
    pub fn train(table: &Table, features: &[String], positives: &[u32]) -> Result<Self, Fault> {
        let columns = feature_columns(table, features)?;
        let rows = table.rows();
        if rows == 0 {
            return Err(Fault::ClassifierMeasurements);
        }
        let mut positive = vec![false; rows];
        for row in positives {
            let row = usize::try_from(*row).map_err(|_| Fault::ClassifierRows)?;
            if row >= rows {
                return Err(Fault::ClassifierRows);
            }
            positive[row] = true;
        }
        let mut samples = Vec::with_capacity(rows);
        let mut labels = Vec::with_capacity(rows);
        let mut counts = [0usize; 2];
        for (row, kept) in positive.iter().enumerate() {
            let Some(sample) = row_sample(&columns, row) else {
                continue;
            };
            samples.push(sample);
            let label = usize::from(*kept);
            labels.push(label);
            counts[label] += 1;
        }
        if counts.iter().any(|count| *count < MINIMUM_SAMPLES) {
            return Err(Fault::ClassifierSamples {
                minimum: MINIMUM_SAMPLES,
                classes: counts.iter().filter(|count| **count > 0).count(),
                rows: labels.len(),
            });
        }
        Self::fit(
            features.to_vec(),
            vec!["Other".to_string(), "Target".to_string()],
            samples,
            labels,
            counts.to_vec(),
        )
    }

    pub fn train_labelled(
        table: &Table,
        features: &[String],
        labels: &[Option<u32>],
        names: &[String],
    ) -> Result<Self, Fault> {
        let columns = feature_columns(table, features)?;
        if labels.len() != table.rows() {
            return Err(Fault::ClassifierRows);
        }
        if labels
            .iter()
            .flatten()
            .any(|code| *code as usize >= names.len())
        {
            return Err(Fault::ClassifierRows);
        }
        let used = names
            .iter()
            .enumerate()
            .filter(|(code, _)| labels.iter().flatten().any(|held| *held as usize == *code))
            .map(|(code, name)| (code as u32, name.clone()))
            .collect::<Vec<_>>();
        let classes = used
            .iter()
            .map(|(_, name)| name.clone())
            .collect::<Vec<_>>();
        if classes.len() < 2 {
            return Err(Fault::ClassifierSamples {
                minimum: MINIMUM_SAMPLES,
                classes: classes.len(),
                rows: labels.iter().flatten().count(),
            });
        }
        let mut samples = Vec::new();
        let mut compact = Vec::new();
        let mut counts = vec![0usize; classes.len()];
        for (row, label) in labels.iter().enumerate() {
            let Some(code) = label else {
                continue;
            };
            let Some(sample) = row_sample(&columns, row) else {
                continue;
            };
            let slot = used
                .iter()
                .position(|(candidate, _)| candidate == code)
                .expect("a used label names a listed class");
            samples.push(sample);
            compact.push(slot);
            counts[slot] += 1;
        }
        if counts.iter().any(|count| *count < MINIMUM_SAMPLES) {
            return Err(Fault::ClassifierSamples {
                minimum: MINIMUM_SAMPLES,
                classes: counts.iter().filter(|count| **count > 0).count(),
                rows: samples.len(),
            });
        }
        Self::fit(features.to_vec(), classes, samples, compact, counts)
    }

    fn fit(
        features: Vec<String>,
        classes: Vec<String>,
        samples: Vec<Vec<f64>>,
        labels: Vec<usize>,
        counts: Vec<usize>,
    ) -> Result<Self, Fault> {
        let model = crate::train_softmax(&samples, &labels, classes.len())
            .expect("a gated classifier holds every class with enough finite samples");
        Self::restore(ClassifierState {
            features,
            classes,
            mean: model.mean,
            scale: model.scale,
            weights: model.weights,
            bias: model.bias,
            counts,
            accuracy: model.accuracy,
        })
    }

    pub fn features(&self) -> &[String] {
        &self.features
    }

    pub fn classes(&self) -> &[String] {
        &self.classes
    }

    pub fn counts(&self) -> &[usize] {
        &self.counts
    }

    pub fn samples(&self) -> usize {
        self.counts.iter().sum()
    }

    pub fn accuracy(&self) -> f32 {
        self.accuracy
    }

    pub fn class_column(&self) -> Column {
        Column::categorical(CLASS_LABEL, CLASS_KEY, self.classes.clone())
    }

    pub fn probability_column(&self) -> Column {
        Column::new(PROBABILITY_LABEL, PROBABILITY_KEY, Unit::Count, 3)
    }

    pub fn aggregate_column(&self, aggregate: crate::table::Aggregate) -> Column {
        Column::new(
            format!("{PROBABILITY_LABEL} {}", aggregate.name()),
            format!("{PROBABILITY_KEY}_{}", aggregate.key()),
            Unit::Count,
            3,
        )
    }

    fn probabilities_from_values(&self, values: &[f64]) -> Option<Vec<f64>> {
        if values.iter().any(|value| !value.is_finite()) {
            return None;
        }
        let mut logits = self
            .weights
            .iter()
            .zip(&self.bias)
            .map(|(weights, bias)| {
                weights
                    .iter()
                    .zip(&self.mean)
                    .zip(&self.scale)
                    .zip(values)
                    .fold(*bias, |total, (((weight, mean), scale), value)| {
                        total + weight * (value - mean) / scale
                    })
            })
            .collect::<Vec<_>>();
        crate::softmax_into(&mut logits);
        Some(logits)
    }

    fn classify_values(&self, values: &[f64]) -> Option<(u32, f64)> {
        let probabilities = self.probabilities_from_values(values)?;
        let mut best = 0usize;
        let mut probability = f64::NEG_INFINITY;
        for (class, value) in probabilities.into_iter().enumerate() {
            if value > probability {
                probability = value;
                best = class;
            }
        }
        Some((best as u32, probability))
    }

    pub fn validate(&self, table: &Table) -> Result<(), Fault> {
        feature_columns(table, &self.features).map(|_| ())
    }

    pub fn scores(&self, table: &Table) -> Vec<Measured> {
        let Ok(columns) = feature_columns(table, &self.features) else {
            return vec![Measured::ABSENT; table.rows()];
        };
        (0..table.rows())
            .map(|row| {
                let Some(sample) = row_sample(&columns, row) else {
                    return Measured::ABSENT;
                };
                self.classify_values(&sample)
                    .map_or(Measured::ABSENT, |(_, probability)| {
                        Measured::new(probability, 1)
                    })
            })
            .collect()
    }

    pub fn class_codes(&self, table: &Table) -> Vec<Measured> {
        let Ok(columns) = feature_columns(table, &self.features) else {
            return vec![Measured::ABSENT; table.rows()];
        };
        (0..table.rows())
            .map(|row| {
                let Some(sample) = row_sample(&columns, row) else {
                    return Measured::ABSENT;
                };
                self.classify_values(&sample)
                    .map_or(Measured::ABSENT, |(code, _)| {
                        Measured::new(f64::from(code), 1)
                    })
            })
            .collect()
    }

    pub fn state(&self) -> ClassifierState {
        ClassifierState {
            features: self.features.clone(),
            classes: self.classes.clone(),
            mean: self.mean.clone(),
            scale: self.scale.clone(),
            weights: self.weights.clone(),
            bias: self.bias.clone(),
            counts: self.counts.clone(),
            accuracy: self.accuracy,
        }
    }

    pub fn restore(state: ClassifierState) -> Result<Self, Fault> {
        let ClassifierState {
            features,
            classes,
            mean,
            scale,
            weights,
            bias,
            counts,
            accuracy,
        } = state;
        if features.is_empty() {
            return Err(Fault::ClassifierKeepFeatures);
        }
        if features
            .iter()
            .any(|key| key.trim().is_empty() || key == CLASS_KEY || key == PROBABILITY_KEY)
            || features
                .iter()
                .enumerate()
                .any(|(index, key)| features[..index].contains(key))
        {
            return Err(Fault::ClassifierFeatureSet);
        }
        if classes.len() < 2
            || classes.iter().any(|name| name.trim().is_empty())
            || classes
                .iter()
                .enumerate()
                .any(|(index, name)| classes[..index].contains(name))
        {
            return Err(Fault::ClassifierClasses);
        }
        if mean.len() != features.len()
            || scale.len() != features.len()
            || weights.len() != classes.len()
            || weights.iter().any(|row| row.len() != features.len())
            || bias.len() != classes.len()
            || counts.len() != classes.len()
        {
            return Err(Fault::ClassifierWeights);
        }
        if !mean
            .iter()
            .chain(&scale)
            .chain(weights.iter().flatten())
            .chain(&bias)
            .all(|value| value.is_finite())
        {
            return Err(Fault::ClassifierFinite);
        }
        if scale.iter().any(|value| *value <= 0.0) {
            return Err(Fault::ClassifierPositiveScale);
        }
        if accuracy.is_finite() {
            Ok(Self {
                features,
                classes,
                mean,
                scale,
                weights,
                bias,
                counts,
                accuracy,
            })
        } else {
            Err(Fault::ClassifierAccuracy)
        }
    }
}

fn feature_columns(table: &Table, features: &[String]) -> Result<Vec<Arc<Vec<Measured>>>, Fault> {
    if features.is_empty() {
        return Err(Fault::ClassifierFeatures);
    }
    features
        .iter()
        .map(|key| {
            let column = table
                .column(key)
                .ok_or_else(|| Fault::ClassifierMeasurement { key: key.clone() })?;
            if table.columns()[column].is_categorical() {
                return Err(Fault::ClassifierFeatureSet);
            }
            Ok(table.materialize(column))
        })
        .collect()
}

fn row_sample(columns: &[Arc<Vec<Measured>>], row: usize) -> Option<Vec<f64>> {
    if row >= columns.first()?.len() {
        return None;
    }
    columns
        .iter()
        .map(|column| column[row].present())
        .collect::<Option<Vec<_>>>()
}
