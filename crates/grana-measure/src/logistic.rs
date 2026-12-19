const REGULARIZATION: f64 = 0.05;
const ITERATIONS: usize = 32;
const FOLDS: usize = 5;
const SCALE_FLOOR: f64 = 1.0e-6;
const MULTINOMIAL_ITERATIONS: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct LogisticRegression {
    pub mean: Vec<f64>,
    pub scale: Vec<f64>,
    pub weights: Vec<f64>,
    pub bias: f64,
    pub accuracy: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SoftmaxRegression {
    pub mean: Vec<f64>,
    pub scale: Vec<f64>,
    pub weights: Vec<Vec<f64>>,
    pub bias: Vec<f64>,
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

pub fn train_softmax(
    samples: &[Vec<f64>],
    labels: &[usize],
    classes: usize,
) -> Option<SoftmaxRegression> {
    let weights = vec![1.0; samples.len()];
    train_softmax_weighted(samples, labels, classes, &weights, None)
}

pub fn train_softmax_weighted(
    samples: &[Vec<f64>],
    labels: &[usize],
    classes: usize,
    sample_weights: &[f64],
    prior: Option<&SoftmaxRegression>,
) -> Option<SoftmaxRegression> {
    if classes < 2
        || samples.is_empty()
        || samples.len() != labels.len()
        || samples.len() != sample_weights.len()
    {
        return None;
    }
    let width = samples[0].len();
    if width == 0
        || samples.iter().any(|sample| sample.len() != width)
        || labels.iter().any(|label| *label >= classes)
        || sample_weights
            .iter()
            .any(|weight| !(weight.is_finite() && *weight >= 0.0))
        || sample_weights.iter().sum::<f64>() <= 0.0
    {
        return None;
    }
    if let Some(prior) = prior
        && (prior.mean.len() != width
            || prior.scale.len() != width
            || prior.weights.len() != classes
            || prior.weights.iter().any(|row| row.len() != width)
            || prior.bias.len() != classes
            || !prior
                .mean
                .iter()
                .chain(&prior.scale)
                .chain(prior.weights.iter().flatten())
                .chain(&prior.bias)
                .all(|value| value.is_finite())
            || prior.scale.iter().any(|value| *value <= 0.0))
    {
        return None;
    }
    let mut counts = vec![0usize; classes];
    for label in labels {
        counts[*label] += 1;
    }
    if counts.contains(&0) {
        return None;
    }
    let fit = fit_softmax_weighted(samples, labels, classes, sample_weights, prior)?;
    let accuracy = cross_validated_softmax(samples, labels, classes, &counts);
    Some(SoftmaxRegression {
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

pub fn softmax(logits: &[f64]) -> Vec<f64> {
    let mut values = logits.to_vec();
    softmax_into(&mut values);
    values
}

pub fn softmax_into(values: &mut [f64]) {
    let Some(maximum) = values.iter().copied().reduce(f64::max) else {
        return;
    };
    let mut total = 0.0;
    for value in values.iter_mut() {
        *value = (*value - maximum).exp();
        total += *value;
    }
    if total > 0.0 && total.is_finite() {
        for value in values.iter_mut() {
            *value /= total;
        }
    }
}

struct Fit {
    mean: Vec<f64>,
    scale: Vec<f64>,
    weights: Vec<f64>,
    bias: f64,
}

struct SoftmaxFit {
    mean: Vec<f64>,
    scale: Vec<f64>,
    weights: Vec<Vec<f64>>,
    bias: Vec<f64>,
}

fn standardize(samples: &[Vec<f64>]) -> (Vec<f64>, Vec<f64>) {
    let count = samples.len();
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
    (mean, scale)
}

fn design(samples: &[Vec<f64>], mean: &[f64], scale: &[f64]) -> Vec<Vec<f64>> {
    samples
        .iter()
        .map(|sample| {
            let mut row = Vec::with_capacity(sample.len() + 1);
            row.push(1.0f64);
            for (slot, value) in sample.iter().enumerate() {
                row.push((value - mean[slot]) / scale[slot]);
            }
            row
        })
        .collect()
}

fn fit(samples: &[Vec<f64>], labels: &[bool]) -> Option<Fit> {
    let count = samples.len();
    let positives = labels.iter().filter(|label| **label).count();
    let negatives = count.checked_sub(positives)?;
    if positives == 0 || negatives == 0 || count == 0 {
        return None;
    }
    let width = samples[0].len();
    let (mean, scale) = standardize(samples);
    let design = design(samples, &mean, &scale);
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

fn fit_softmax_weighted(
    samples: &[Vec<f64>],
    labels: &[usize],
    classes: usize,
    sample_weights: &[f64],
    prior: Option<&SoftmaxRegression>,
) -> Option<SoftmaxFit> {
    let (mean, scale) = match prior {
        Some(prior) => (prior.mean.clone(), prior.scale.clone()),
        None => standardize(samples),
    };
    let design = design(samples, &mean, &scale);
    let initial = prior.map(|prior| prior_coefficients(prior, classes, design[0].len()));
    let (weights, bias) = fit_multinomial(&design, labels, classes, sample_weights, initial)?;
    Some(SoftmaxFit {
        mean,
        scale,
        weights,
        bias,
    })
}

fn prior_coefficients(prior: &SoftmaxRegression, classes: usize, width: usize) -> Vec<f64> {
    let free = classes - 1;
    let mut coefficients = vec![0.0f64; free * width];
    for class in 0..free {
        let base = class * width;
        coefficients[base] = prior.bias[class] - prior.bias[classes - 1];
        for slot in 0..width - 1 {
            coefficients[base + 1 + slot] =
                prior.weights[class][slot] - prior.weights[classes - 1][slot];
        }
    }
    coefficients
}

fn fit_multinomial(
    design: &[Vec<f64>],
    labels: &[usize],
    classes: usize,
    sample_weights: &[f64],
    initial: Option<Vec<f64>>,
) -> Option<(Vec<Vec<f64>>, Vec<f64>)> {
    let count = design.len();
    if count == 0 || labels.len() != count || sample_weights.len() != count || classes < 2 {
        return None;
    }
    let width = design[0].len();
    if width == 0 || design.iter().any(|row| row.len() != width) {
        return None;
    }
    let mut counts = vec![0usize; classes];
    for label in labels {
        if *label >= classes {
            return None;
        }
        counts[*label] += 1;
    }
    if counts.contains(&0) {
        return None;
    }
    let total = count as f64;
    let class_weights = counts
        .iter()
        .map(|held| total / (classes as f64 * *held as f64))
        .collect::<Vec<_>>();
    let weight_total = design
        .iter()
        .zip(labels)
        .zip(sample_weights)
        .map(|((_, label), sample)| class_weights[*label] * sample)
        .sum::<f64>();
    if weight_total <= 0.0 {
        return None;
    }
    let free = classes - 1;
    let size = free * width;
    let mut coefficients = initial.unwrap_or_else(|| vec![0.0f64; size]);
    if coefficients.len() != size {
        return None;
    }
    let mut probabilities = vec![0.0f64; classes];
    let mut logits = vec![0.0f64; classes];
    let mut loss = multinomial_loss(
        design,
        labels,
        classes,
        &coefficients,
        &class_weights,
        sample_weights,
        weight_total,
    );
    for _ in 0..MULTINOMIAL_ITERATIONS {
        let mut gradient = vec![0.0f64; size];
        let mut hessian = vec![vec![0.0f64; size]; size];
        for ((row, label), sample_weight) in design.iter().zip(labels).zip(sample_weights) {
            logits.fill(0.0);
            for (class, logit) in logits.iter_mut().enumerate().take(free) {
                let base = class * width;
                *logit = coefficients[base..base + width]
                    .iter()
                    .zip(row)
                    .map(|(coefficient, value)| coefficient * value)
                    .sum();
            }
            probabilities.copy_from_slice(&logits);
            softmax_into(&mut probabilities);
            let weight = class_weights[*label] * sample_weight / weight_total;
            for (class, probability) in probabilities.iter().enumerate().take(free) {
                let residual = weight * (probability - f64::from(class == *label));
                let base = class * width;
                for (slot, value) in row.iter().enumerate() {
                    gradient[base + slot] += residual * value;
                }
            }
            for first in 0..free {
                let first_base = first * width;
                let first_probability = probabilities[first];
                for (second, second_probability) in probabilities.iter().enumerate().take(first + 1)
                {
                    let second_base = second * width;
                    let pair = if first == second {
                        first_probability * (1.0 - first_probability)
                    } else {
                        -first_probability * second_probability
                    };
                    let curvature = weight * pair;
                    for (a, left) in row.iter().enumerate() {
                        for (b, right) in row.iter().enumerate() {
                            hessian[first_base + a][second_base + b] += curvature * left * right;
                        }
                    }
                }
            }
        }
        for class in 0..free {
            let base = class * width;
            for slot in 1..width {
                gradient[base + slot] += REGULARIZATION * coefficients[base + slot];
                hessian[base + slot][base + slot] += REGULARIZATION;
            }
        }
        for row_block in 0..free {
            for column_block in (row_block + 1)..free {
                let row_base = row_block * width;
                let column_base = column_block * width;
                for a in 0..width {
                    for b in 0..width {
                        let value = hessian[column_base + b][row_base + a];
                        hessian[row_base + a][column_base + b] = value;
                    }
                }
            }
        }
        let Some(step) = solve(&hessian, &gradient) else {
            break;
        };
        let mut scale = 1.0;
        let mut accepted = false;
        for _ in 0..8 {
            let next = coefficients
                .iter()
                .zip(&step)
                .map(|(coefficient, delta)| coefficient - scale * delta)
                .collect::<Vec<_>>();
            let next_loss = multinomial_loss(
                design,
                labels,
                classes,
                &next,
                &class_weights,
                sample_weights,
                weight_total,
            );
            if next_loss <= loss {
                coefficients = next;
                loss = next_loss;
                accepted = true;
                break;
            }
            scale *= 0.5;
        }
        if !accepted {
            break;
        }
        if step.iter().all(|delta| scale * delta.abs() < 1.0e-8) {
            break;
        }
    }
    let mut weights = vec![vec![0.0f64; width - 1]; classes];
    let mut bias = vec![0.0f64; classes];
    for class in 0..free {
        let base = class * width;
        bias[class] = coefficients[base];
        weights[class].copy_from_slice(&coefficients[base + 1..base + width]);
    }
    Some((weights, bias))
}

fn multinomial_loss(
    design: &[Vec<f64>],
    labels: &[usize],
    classes: usize,
    coefficients: &[f64],
    class_weights: &[f64],
    sample_weights: &[f64],
    weight_total: f64,
) -> f64 {
    let width = design[0].len();
    let free = classes - 1;
    let mut logits = vec![0.0f64; classes];
    let mut probabilities = vec![0.0f64; classes];
    let mut loss = 0.0;
    for ((row, label), sample_weight) in design.iter().zip(labels).zip(sample_weights) {
        logits.fill(0.0);
        for (class, logit) in logits.iter_mut().enumerate().take(free) {
            let base = class * width;
            *logit = coefficients[base..base + width]
                .iter()
                .zip(row)
                .map(|(coefficient, value)| coefficient * value)
                .sum();
        }
        probabilities.copy_from_slice(&logits);
        softmax_into(&mut probabilities);
        loss -= class_weights[*label] * sample_weight * probabilities[*label].max(1.0e-300).ln();
    }
    loss /= weight_total;
    let mut penalty = 0.0;
    for class in 0..free {
        let base = class * width;
        for coefficient in &coefficients[base + 1..base + width] {
            penalty += coefficient * coefficient;
        }
    }
    loss + 0.5 * REGULARIZATION * penalty
}

fn cross_validated_softmax(
    samples: &[Vec<f64>],
    labels: &[usize],
    classes: usize,
    counts: &[usize],
) -> f32 {
    let folds = FOLDS.min(counts.iter().copied().min().unwrap_or(1)).max(1);
    let unit = vec![1.0; samples.len()];
    if folds < 2 {
        let Some(fit) = fit_softmax_weighted(samples, labels, classes, &unit, None) else {
            return 0.0;
        };
        let total = samples.len() as f32;
        let correct = samples
            .iter()
            .zip(labels)
            .filter(|(sample, label)| {
                let prediction =
                    predict_softmax(sample, &fit.mean, &fit.scale, &fit.weights, &fit.bias);
                prediction == **label
            })
            .count() as f32;
        return correct / total;
    }
    let mut held = vec![0usize; samples.len()];
    let mut assigned = vec![0usize; classes];
    for (row, label) in labels.iter().enumerate() {
        held[row] = assigned[*label] % folds;
        assigned[*label] += 1;
    }
    let mut recall = vec![0.0f32; classes];
    let mut evaluated = 0usize;
    for fold in 0..folds {
        let mut training = Vec::new();
        let mut training_labels = Vec::new();
        for row in 0..samples.len() {
            if held[row] != fold {
                training.push(samples[row].clone());
                training_labels.push(labels[row]);
            }
        }
        let training_weights = vec![1.0; training.len()];
        let Some(fit) = fit_softmax_weighted(
            &training,
            &training_labels,
            classes,
            &training_weights,
            None,
        ) else {
            continue;
        };
        let mut correct = vec![0usize; classes];
        let mut totals = vec![0usize; classes];
        for row in 0..samples.len() {
            if held[row] != fold {
                continue;
            }
            totals[labels[row]] += 1;
            let prediction = predict_softmax(
                &samples[row],
                &fit.mean,
                &fit.scale,
                &fit.weights,
                &fit.bias,
            );
            if prediction == labels[row] {
                correct[labels[row]] += 1;
            }
        }
        for class in 0..classes {
            if totals[class] > 0 {
                recall[class] += correct[class] as f32 / totals[class] as f32;
            }
        }
        evaluated += 1;
    }
    if evaluated == 0 {
        return 0.0;
    }
    let evaluated = evaluated as f32;
    recall.iter().map(|value| value / evaluated).sum::<f32>() / classes as f32
}

fn predict_softmax(
    sample: &[f64],
    mean: &[f64],
    scale: &[f64],
    weights: &[Vec<f64>],
    bias: &[f64],
) -> usize {
    let mut best = 0usize;
    let mut best_logit = f64::NEG_INFINITY;
    for (class, weights) in weights.iter().enumerate() {
        let mut logit = bias[class];
        for (slot, value) in sample.iter().enumerate() {
            logit += weights[slot] * (value - mean[slot]) / scale[slot];
        }
        if logit > best_logit {
            best_logit = logit;
            best = class;
        }
    }
    best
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
