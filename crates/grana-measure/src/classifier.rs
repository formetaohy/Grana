use std::sync::Arc;

use grana_base::fault::Fault;
use grana_object::ObjectId;

use crate::column::{Column, Unit};
use crate::measured::Measured;
use crate::table::Table;

pub const CLASS_KEY: &str = "classifier_class";
pub const CLASS_LABEL: &str = "classifier class";
pub const PROBABILITY_KEY: &str = "classifier_probability";
pub const PROBABILITY_LABEL: &str = "classifier probability";
const MINIMUM_SAMPLES: usize = 2;
const CORRECTION_WEIGHT: f64 = 6.0;
const PSEUDO_CONFIDENCE: f64 = 0.85;

pub fn is_classifier_key(key: &str) -> bool {
    key == CLASS_KEY || key.starts_with(PROBABILITY_KEY)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Classification {
    pub classes: Vec<Measured>,
    pub scores: Vec<Measured>,
    pub probabilities: Vec<Vec<Measured>>,
}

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
    corrections: Vec<(ObjectId, u32)>,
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
    pub corrections: Vec<(ObjectId, u32)>,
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
            corrections: Vec::new(),
        })
    }

    pub fn increment(&self, table: &Table) -> Result<Self, Fault> {
        let columns = feature_columns(table, &self.features)?;
        if table.rows() == 0 {
            return Err(Fault::ClassifierMeasurements);
        }
        let classes = self.classes.len();
        let mut samples = Vec::new();
        let mut labels = Vec::new();
        let mut weights = Vec::new();
        let mut counts = vec![0usize; classes];
        for row in 0..table.rows() {
            let Some(sample) = row_sample(&columns, row) else {
                continue;
            };
            let corrected = table
                .observation(row)
                .object()
                .and_then(|object| self.correction(object));
            let (label, weight) = match corrected {
                Some(code) => (code as usize, CORRECTION_WEIGHT),
                None => {
                    let Some((code, probability)) = self.classify_values(&sample) else {
                        continue;
                    };
                    if probability < PSEUDO_CONFIDENCE {
                        continue;
                    }
                    (code as usize, 1.0)
                }
            };
            if label >= classes {
                return Err(Fault::ClassifierClasses);
            }
            counts[label] += 1;
            samples.push(sample);
            labels.push(label);
            weights.push(weight);
        }
        let fault = || Fault::ClassifierSamples {
            minimum: 1,
            classes,
            rows: samples.len(),
        };
        if counts.contains(&0) {
            return Err(fault());
        }
        let prior = crate::SoftmaxRegression {
            mean: self.mean.clone(),
            scale: self.scale.clone(),
            weights: self.weights.clone(),
            bias: self.bias.clone(),
            accuracy: self.accuracy,
        };
        let model =
            crate::train_softmax_weighted(&samples, &labels, classes, &weights, Some(&prior))
                .ok_or_else(fault)?;
        Self::restore(ClassifierState {
            features: self.features.clone(),
            classes: self.classes.clone(),
            mean: model.mean,
            scale: model.scale,
            weights: model.weights,
            bias: model.bias,
            counts,
            accuracy: model.accuracy,
            corrections: self.corrections.clone(),
        })
    }

    pub fn corrections(&self) -> &[(ObjectId, u32)] {
        &self.corrections
    }

    pub fn correction(&self, object: ObjectId) -> Option<u32> {
        self.corrections
            .binary_search_by_key(&object, |(held, _)| *held)
            .ok()
            .map(|index| self.corrections[index].1)
    }

    pub fn corrected(&self, objects: &[ObjectId], class: Option<u32>) -> Result<Self, Fault> {
        if let Some(code) = class
            && code as usize >= self.classes.len()
        {
            return Err(Fault::ClassifierClasses);
        }
        let mut corrections = self.corrections.clone();
        for object in objects {
            match (
                corrections.binary_search_by_key(object, |(held, _)| *held),
                class,
            ) {
                (Ok(index), Some(code)) => corrections[index].1 = code,
                (Ok(index), None) => {
                    corrections.remove(index);
                }
                (Err(index), Some(code)) => corrections.insert(index, (*object, code)),
                (Err(_), None) => {}
            }
        }
        Ok(Self {
            corrections,
            ..self.clone()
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

    fn class_probability_key(&self, class: usize) -> String {
        assert!(
            class < self.classes.len(),
            "a class probability names a class of its classifier"
        );
        format!("{PROBABILITY_KEY}_{class}")
    }

    pub fn class_probability_columns(&self) -> Vec<Column> {
        self.classes
            .iter()
            .enumerate()
            .map(|(class, name)| {
                Column::new(
                    format!("{PROBABILITY_LABEL} · {name}"),
                    self.class_probability_key(class),
                    Unit::Count,
                    3,
                )
            })
            .collect()
    }

    pub fn class_probability_aggregate_columns(
        &self,
        aggregate: crate::table::Aggregate,
    ) -> Vec<Column> {
        self.classes
            .iter()
            .enumerate()
            .map(|(class, name)| {
                Column::new(
                    format!("{PROBABILITY_LABEL} {} · {name}", aggregate.name()),
                    format!("{}_{}", self.class_probability_key(class), aggregate.key()),
                    Unit::Count,
                    3,
                )
            })
            .collect()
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

    pub fn classify(&self, table: &Table) -> Classification {
        let rows = table.rows();
        let absent = || Classification {
            classes: vec![Measured::ABSENT; rows],
            scores: vec![Measured::ABSENT; rows],
            probabilities: vec![vec![Measured::ABSENT; rows]; self.classes.len()],
        };
        let Ok(columns) = feature_columns(table, &self.features) else {
            return absent();
        };
        let mut classification = absent();
        for row in 0..rows {
            if let Some(code) = table
                .observation(row)
                .object()
                .and_then(|object| self.correction(object))
            {
                classification.classes[row] = Measured::new(f64::from(code), 1);
                classification.scores[row] = Measured::new(1.0, 1);
                for (class, values) in classification.probabilities.iter_mut().enumerate() {
                    values[row] = Measured::new(f64::from(u8::from(class as u32 == code)), 1);
                }
                continue;
            }
            let Some(sample) = row_sample(&columns, row) else {
                continue;
            };
            let Some(probabilities) = self.probabilities_from_values(&sample) else {
                continue;
            };
            let mut best = 0usize;
            let mut score = f64::NEG_INFINITY;
            for (class, probability) in probabilities.iter().enumerate() {
                if *probability > score {
                    score = *probability;
                    best = class;
                }
                classification.probabilities[class][row] = Measured::new(*probability, 1);
            }
            classification.classes[row] = Measured::new(best as f64, 1);
            classification.scores[row] = Measured::new(score, 1);
        }
        classification
    }

    pub fn scores(&self, table: &Table) -> Vec<Measured> {
        self.classify(table).scores
    }

    pub fn class_codes(&self, table: &Table) -> Vec<Measured> {
        self.classify(table).classes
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
            corrections: self.corrections.clone(),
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
            corrections,
        } = state;
        if features.is_empty() {
            return Err(Fault::ClassifierKeepFeatures);
        }
        if features
            .iter()
            .any(|key| key.trim().is_empty() || is_classifier_key(key))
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
        if corrections
            .iter()
            .any(|(_, code)| *code as usize >= classes.len())
        {
            return Err(Fault::ClassifierClasses);
        }
        let mut corrections = corrections;
        corrections.sort_unstable_by_key(|(object, _)| *object);
        if corrections.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(Fault::ClassifierRows);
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
                corrections,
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
