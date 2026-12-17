const REGULARIZATION: f64 = 0.05;
const ITERATIONS: usize = 32;
const FOLDS: usize = 5;
const SCALE_FLOOR: f64 = 1.0e-6;

#[derive(Clone, Debug, PartialEq)]
pub struct LogisticRegression {
    pub mean: Vec<f64>,
    pub scale: Vec<f64>,
    pub weights: Vec<f64>,
    pub bias: f64,
    pub accuracy: f32,
}

pub fn train_logistic(samples: &[Vec<f64>], labels: &[bool]) -> Option<LogisticRegression> {
    let positives = labels.iter().filter(|label| **label).count();
    let negatives = labels.len().checked_sub(positives)?;
    let fit = fit(samples, labels)?;
    let accuracy = cross_validated(samples, labels, positives, negatives);
    Some(LogisticRegression {
        mean: fit.mean,
        scale: fit.scale,
        weights: fit.weights,
        bias: fit.bias,
        accuracy,
    })
}

pub fn sigmoid(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exponential = value.exp();
        exponential / (1.0 + exponential)
    }
}

struct Fit {
    mean: Vec<f64>,
    scale: Vec<f64>,
    weights: Vec<f64>,
    bias: f64,
}

fn fit(samples: &[Vec<f64>], labels: &[bool]) -> Option<Fit> {
    let count = samples.len();
    let positives = labels.iter().filter(|label| **label).count();
    let negatives = count.checked_sub(positives)?;
    if positives == 0 || negatives == 0 || count == 0 {
        return None;
    }
    let width = samples[0].len();
    let mut mean = vec![0.0f64; width];
    for sample in samples {
        for (slot, value) in sample.iter().enumerate() {
            mean[slot] += value;
        }
    }
    for value in &mut mean {
        *value /= count as f64;
    }
    let mut scale = vec![0.0f64; width];
    for sample in samples {
        for (slot, value) in sample.iter().enumerate() {
            scale[slot] += (value - mean[slot]).powi(2);
        }
    }
    for value in &mut scale {
        *value = (*value / count as f64).sqrt().max(SCALE_FLOOR);
    }
    let design = samples
        .iter()
        .map(|sample| {
            let mut row = Vec::with_capacity(width + 1);
            row.push(1.0f64);
            for (slot, value) in sample.iter().enumerate() {
                row.push((value - mean[slot]) / scale[slot]);
            }
            row
        })
        .collect::<Vec<_>>();
    let weights = class_weights(labels, positives, negatives);
    let mut coefficients = vec![0.0f64; width + 1];
    for _ in 0..ITERATIONS {
        let (gradient, hessian) = derivatives(&design, labels, &weights, &coefficients);
        let Some(step) = solve(&hessian, &gradient) else {
            break;
        };
        let mut converged = true;
        for (coefficient, delta) in coefficients.iter_mut().zip(&step) {
            *coefficient -= delta;
            converged &= delta.abs() < 1.0e-8;
        }
        if converged {
            break;
        }
    }
    Some(Fit {
        mean,
        scale,
        weights: coefficients[1..].to_vec(),
        bias: coefficients[0],
    })
}

fn cross_validated(
    samples: &[Vec<f64>],
    labels: &[bool],
    positives: usize,
    negatives: usize,
) -> f32 {
    let folds = FOLDS.min(positives).min(negatives).max(1);
    let mut held = vec![0usize; samples.len()];
    let mut kept = 0usize;
    let mut excluded = 0usize;
    for (row, label) in labels.iter().enumerate() {
        if *label {
            held[row] = kept % folds;
            kept += 1;
        } else {
            held[row] = excluded % folds;
            excluded += 1;
        }
    }
    let mut sensitivity = 0.0f32;
    let mut specificity = 0.0f32;
    let mut evaluated = 0usize;
    for fold in 0..folds {
        let training = (0..samples.len())
            .filter(|row| held[*row] != fold)
            .map(|row| samples[row].clone())
            .collect::<Vec<_>>();
        let training_labels = (0..labels.len())
            .filter(|row| held[*row] != fold)
            .map(|row| labels[row])
            .collect::<Vec<_>>();
        let Some(fit) = fit(&training, &training_labels) else {
            continue;
        };
        let mut kept = (0usize, 0usize);
        let mut excluded = (0usize, 0usize);
        for (row, label) in labels.iter().enumerate() {
            if held[row] != fold {
                continue;
            }
            let predicted = logit(&fit, &samples[row]) >= 0.0;
            if *label {
                kept.1 += 1;
                kept.0 += usize::from(predicted);
            } else {
                excluded.1 += 1;
                excluded.0 += usize::from(!predicted);
            }
        }
        sensitivity += ratio(kept);
        specificity += ratio(excluded);
        evaluated += 1;
    }
    if evaluated == 0 {
        return 0.0;
    }
    let evaluated = evaluated as f32;
    0.5 * (sensitivity / evaluated + specificity / evaluated)
}

fn logit(fit: &Fit, sample: &[f64]) -> f64 {
    fit.bias
        + fit
            .weights
            .iter()
            .zip(sample)
            .enumerate()
            .map(|(slot, (weight, value))| weight * (value - fit.mean[slot]) / fit.scale[slot])
            .sum::<f64>()
}

fn ratio(counts: (usize, usize)) -> f32 {
    if counts.1 == 0 {
        0.0
    } else {
        counts.0 as f32 / counts.1 as f32
    }
}

fn class_weights(labels: &[bool], positives: usize, negatives: usize) -> Vec<f64> {
    let total = labels.len() as f64;
    let kept = total / (2.0 * positives as f64);
    let excluded = total / (2.0 * negatives as f64);
    labels
        .iter()
        .map(|label| if *label { kept } else { excluded })
        .collect()
}

fn derivatives(
    design: &[Vec<f64>],
    labels: &[bool],
    weights: &[f64],
    coefficients: &[f64],
) -> (Vec<f64>, Vec<Vec<f64>>) {
    let width = coefficients.len();
    let count = design.len() as f64;
    let mut gradient = vec![0.0f64; width];
    let mut hessian = vec![vec![0.0f64; width]; width];
    for ((row, label), weight) in design.iter().zip(labels).zip(weights) {
        let logit = row
            .iter()
            .zip(coefficients)
            .map(|(value, coefficient)| value * coefficient)
            .sum::<f64>();
        let probability = sigmoid(logit);
        let target = if *label { 1.0 } else { 0.0 };
        let residual = weight * (probability - target) / count;
        let curvature = weight * probability * (1.0 - probability) / count;
        for (slot, value) in row.iter().enumerate() {
            gradient[slot] += residual * value;
            for (other, pair) in row.iter().enumerate() {
                hessian[slot][other] += curvature * value * pair;
            }
        }
    }
    for (slot, value) in gradient.iter_mut().enumerate().skip(1) {
        *value += REGULARIZATION * coefficients[slot];
    }
    for (slot, row) in hessian.iter_mut().enumerate().skip(1) {
        row[slot] += REGULARIZATION;
    }
    (gradient, hessian)
}

fn solve(matrix: &[Vec<f64>], vector: &[f64]) -> Option<Vec<f64>> {
    let size = vector.len();
    let mut augmented = matrix
        .iter()
        .enumerate()
        .map(|(row, values)| {
            let mut line = values.clone();
            line.push(vector[row]);
            line
        })
        .collect::<Vec<_>>();
    for pivot in 0..size {
        let mut best = pivot;
        for (row, values) in augmented.iter().enumerate().skip(pivot + 1) {
            if values[pivot].abs() > augmented[best][pivot].abs() {
                best = row;
            }
        }
        if augmented[best][pivot].abs() < 1.0e-12 {
            return None;
        }
        augmented.swap(pivot, best);
        let divisor = augmented[pivot][pivot];
        for value in &mut augmented[pivot][pivot..=size] {
            *value /= divisor;
        }
        let pivot_row = augmented[pivot].clone();
        for (row, values) in augmented.iter_mut().enumerate() {
            if row == pivot {
                continue;
            }
            let factor = values[pivot];
            if factor == 0.0 {
                continue;
            }
            for (slot, value) in values[pivot..=size].iter_mut().enumerate() {
                *value -= factor * pivot_row[pivot + slot];
            }
        }
    }
    Some(augmented.iter().map(|row| row[size]).collect())
}
