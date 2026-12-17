use grana_i18n::Fault;

use crate::column::{Column, Unit};
use crate::measured::Measured;
use crate::metric::Measurement;
use crate::table::{Objects, Table};

pub const SCORE_KEY: &str = "classifier_score";
pub const SCORE_LABEL: &str = "classifier";
const MINIMUM_SAMPLES: usize = 2;

#[derive(Clone, Debug, PartialEq)]
pub struct Classifier {
    features: Vec<Measurement>,
    mean: Vec<f64>,
    scale: Vec<f64>,
    weights: Vec<f64>,
    bias: f64,
    positives: usize,
    negatives: usize,
    accuracy: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassifierState {
    pub features: Vec<Measurement>,
    pub mean: Vec<f64>,
    pub scale: Vec<f64>,
    pub weights: Vec<f64>,
    pub bias: f64,
    pub positives: usize,
    pub negatives: usize,
    pub accuracy: f32,
}

impl Classifier {
    pub fn train(
        table: &Table,
        keys: &[String],
        features: &[Measurement],
        positives: &[u32],
    ) -> Result<Self, Fault> {
        if features.is_empty() {
            return Err(Fault::ClassifierFeatures);
        }
        let mut columns = Vec::with_capacity(features.len());
        for feature in features {
            let key = feature.key(keys);
            let column = table
                .column(&key)
                .ok_or(Fault::ClassifierMeasurement { key })?;
            columns.push(table.materialize(column));
        }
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
        for (row, kept) in positive.iter().enumerate() {
            let mut sample = Vec::with_capacity(columns.len());
            let mut finite = true;
            for column in &columns {
                let Some(value) = column[row].present() else {
                    finite = false;
                    break;
                };
                sample.push(value);
            }
            if finite {
                samples.push(sample);
                labels.push(*kept);
            }
        }
        let positives = labels.iter().filter(|label| **label).count();
        let negatives = labels.len() - positives;
        if positives < MINIMUM_SAMPLES || negatives < MINIMUM_SAMPLES {
            return Err(Fault::ClassifierSamples {
                minimum: MINIMUM_SAMPLES,
                positives,
                rows: labels.len(),
            });
        }
        let fit =
            crate::train_logistic(&samples, &labels).expect("a gated sample holds both classes");
        Ok(Self {
            features: features.to_vec(),
            mean: fit.mean,
            scale: fit.scale,
            weights: fit.weights,
            bias: fit.bias,
            positives,
            negatives,
            accuracy: fit.accuracy,
        })
    }

    pub fn features(&self) -> &[Measurement] {
        &self.features
    }

    pub fn positives(&self) -> usize {
        self.positives
    }

    pub fn negatives(&self) -> usize {
        self.negatives
    }

    pub fn accuracy(&self) -> f32 {
        self.accuracy
    }

    pub fn column(&self) -> Column {
        Column::new(SCORE_LABEL, SCORE_KEY, Unit::Count, 3)
    }

    pub fn aggregate_column(&self, aggregate: crate::table::Aggregate) -> Column {
        Column::new(
            format!("{SCORE_LABEL} {}", aggregate.name()),
            format!("{SCORE_KEY}_{}", aggregate.key()),
            Unit::Count,
            3,
        )
    }

    pub fn score(&self, objects: Objects<'_>, object: usize, step: f32) -> f64 {
        let mut logit = self.bias;
        for (slot, feature) in self.features.iter().enumerate() {
            let value = feature.value(objects, object, step);
            if !value.is_finite() {
                return f64::NAN;
            }
            logit += self.weights[slot] * (value - self.mean[slot]) / self.scale[slot];
        }
        crate::sigmoid(logit)
    }

    pub fn scores(&self, table: &Table, keys: &[String]) -> Vec<Measured> {
        let columns = self
            .features
            .iter()
            .map(|feature| table.column(&feature.key(keys)))
            .collect::<Option<Vec<_>>>();
        let Some(columns) = columns else {
            return vec![Measured::ABSENT; table.rows()];
        };
        let values = columns
            .iter()
            .map(|column| table.materialize(*column))
            .collect::<Vec<_>>();
        (0..table.rows())
            .map(|row| {
                let mut logit = self.bias;
                for (slot, column) in values.iter().enumerate() {
                    let Some(value) = column[row].present() else {
                        return Measured::Absent;
                    };
                    logit += self.weights[slot] * (value - self.mean[slot]) / self.scale[slot];
                }
                Measured::new(crate::sigmoid(logit), 1)
            })
            .collect()
    }

    pub fn state(&self) -> ClassifierState {
        ClassifierState {
            features: self.features.clone(),
            mean: self.mean.clone(),
            scale: self.scale.clone(),
            weights: self.weights.clone(),
            bias: self.bias,
            positives: self.positives,
            negatives: self.negatives,
            accuracy: self.accuracy,
        }
    }

    pub fn restore(state: ClassifierState) -> Result<Self, Fault> {
        let ClassifierState {
            features,
            mean,
            scale,
            weights,
            bias,
            positives,
            negatives,
            accuracy,
        } = state;
        if features.is_empty() {
            return Err(Fault::ClassifierKeepFeatures);
        }
        if mean.len() != features.len()
            || scale.len() != features.len()
            || weights.len() != features.len()
        {
            return Err(Fault::ClassifierWeights);
        }
        if !mean
            .iter()
            .chain(&scale)
            .chain(&weights)
            .chain([&bias])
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
                mean,
                scale,
                weights,
                bias,
                positives,
                negatives,
                accuracy,
            })
        } else {
            Err(Fault::ClassifierAccuracy)
        }
    }
}
