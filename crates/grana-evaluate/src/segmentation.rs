use std::collections::HashMap;

use crate::error::Error;
use crate::mask::Mask;

#[derive(Clone, Debug)]
pub struct MaskMetrics {
    pub frame: Option<u32>,
    pub truth_objects: u64,
    pub predicted_objects: u64,
    pub matched: u64,
    pub false_positive: u64,
    pub false_negative: u64,
    pub precision: f64,
    pub recall: f64,
    pub f1: f64,
    pub dice: f64,
    pub iou: f64,
    pub seg: f64,
    pub matched_iou: f64,
    pub matched_dice: f64,
    pub truth_pixels: u64,
    pub predicted_pixels: u64,
    pub intersection_pixels: u64,
    pub seg_sum: f64,
    pub matched_iou_sum: f64,
    pub matched_dice_sum: f64,
}

pub struct MaskEvaluation {
    pub frames: Vec<MaskMetrics>,
    pub summary: MaskMetrics,
}

impl MaskEvaluation {
    pub fn summary(&self) -> &MaskMetrics {
        &self.summary
    }
}

pub fn evaluate_masks(
    prediction: &[Mask],
    truth: &[Mask],
    iou_threshold: f32,
) -> Result<MaskEvaluation, Error> {
    if !(iou_threshold.is_finite() && (0.0..=1.0).contains(&iou_threshold)) {
        return Err(Error::Invalid {
            detail: "the IoU threshold is a finite number between 0 and 1".to_string(),
        });
    }
    if prediction.len() != truth.len() {
        return Err(Error::Invalid {
            detail: format!(
                "the prediction holds {} frames and the truth holds {}",
                prediction.len(),
                truth.len()
            ),
        });
    }
    if truth.is_empty() {
        return Err(Error::Invalid {
            detail: "the evaluation holds no frame".to_string(),
        });
    }
    let mut frames = Vec::with_capacity(truth.len());
    let mut total = Accumulator::default();
    for (index, (predicted, expected)) in prediction.iter().zip(truth).enumerate() {
        if predicted.extent() != expected.extent() {
            return Err(Error::Invalid {
                detail: format!(
                    "frame {index} has extent {:?} in the prediction and {:?} in the truth",
                    predicted.extent(),
                    expected.extent()
                ),
            });
        }
        let score = frame_metrics(predicted, expected, f64::from(iou_threshold));
        total.add(&score);
        frames.push(MaskMetrics {
            frame: Some(index as u32),
            ..score
        });
    }
    let summary = total.finish(None);
    Ok(MaskEvaluation { frames, summary })
}

fn safe_ratio(numerator: f64, denominator: f64) -> f64 {
    match denominator > 0.0 {
        true => numerator / denominator,
        false => 0.0,
    }
}

fn frame_metrics(predicted: &Mask, expected: &Mask, threshold: f64) -> MaskMetrics {
    let truth_areas = expected.areas();
    let predicted_areas = predicted.areas();
    let truth_objects = truth_areas.len() as u64;
    let predicted_objects = predicted_areas.len() as u64;
    let mut truth_pixels = 0u64;
    let mut predicted_pixels = 0u64;
    let mut intersection_pixels = 0u64;
    let mut overlap: HashMap<(u32, u32), u64> = HashMap::new();
    for (&truth, &prediction) in expected.labels().iter().zip(predicted.labels()) {
        if truth != 0 {
            truth_pixels += 1;
        }
        if prediction != 0 {
            predicted_pixels += 1;
        }
        if truth != 0 && prediction != 0 {
            intersection_pixels += 1;
            *overlap.entry((truth, prediction)).or_insert(0) += 1;
        }
    }
    let dice = match truth_pixels + predicted_pixels {
        0 => 1.0,
        total => 2.0 * intersection_pixels as f64 / total as f64,
    };
    let iou = match truth_pixels + predicted_pixels - intersection_pixels {
        0 => 1.0,
        union => intersection_pixels as f64 / union as f64,
    };

    let mut seg_contributions: HashMap<u32, f64> = HashMap::new();
    for (&(truth_label, prediction_label), &intersection) in &overlap {
        let truth_area = truth_areas[&truth_label] as f64;
        let predicted_area = predicted_areas[&prediction_label] as f64;
        if intersection as f64 > 0.5 * truth_area {
            let union = truth_area + predicted_area - intersection as f64;
            let jaccard = intersection as f64 / union;
            seg_contributions
                .entry(truth_label)
                .and_modify(|held| *held = held.max(jaccard))
                .or_insert(jaccard);
        }
    }
    let seg_sum: f64 = seg_contributions.values().sum();
    let seg = match truth_objects {
        0 if predicted_objects == 0 => 1.0,
        0 => 0.0,
        count => seg_sum / count as f64,
    };

    let mut candidates = Vec::new();
    for (&(truth_label, prediction_label), &intersection) in &overlap {
        let truth_area = truth_areas[&truth_label] as f64;
        let predicted_area = predicted_areas[&prediction_label] as f64;
        let union = truth_area + predicted_area - intersection as f64;
        let score = intersection as f64 / union;
        if score >= threshold {
            candidates.push((truth_label, prediction_label, score, intersection as f64));
        }
    }
    candidates.sort_by(|left, right| {
        right
            .2
            .total_cmp(&left.2)
            .then_with(|| left.0.cmp(&right.0))
            .then_with(|| left.1.cmp(&right.1))
    });
    let mut truth_matched = HashMap::new();
    let mut predicted_matched = HashMap::new();
    let mut matched_iou_sum = 0.0;
    let mut matched_dice_sum = 0.0;
    for (truth_label, prediction_label, score, intersection) in candidates {
        if truth_matched.contains_key(&truth_label)
            || predicted_matched.contains_key(&prediction_label)
        {
            continue;
        }
        truth_matched.insert(truth_label, prediction_label);
        predicted_matched.insert(prediction_label, truth_label);
        matched_iou_sum += score;
        let truth_area = truth_areas[&truth_label] as f64;
        let predicted_area = predicted_areas[&prediction_label] as f64;
        matched_dice_sum += 2.0 * intersection / (truth_area + predicted_area);
    }
    let matched = truth_matched.len() as u64;
    let false_positive = predicted_objects - matched;
    let false_negative = truth_objects - matched;
    let precision = match predicted_objects {
        0 if truth_objects == 0 => 1.0,
        0 => 0.0,
        _ => matched as f64 / predicted_objects as f64,
    };
    let recall = match truth_objects {
        0 if predicted_objects == 0 => 1.0,
        0 => 0.0,
        _ => matched as f64 / truth_objects as f64,
    };
    let f1 = match precision + recall {
        0.0 => 0.0,
        total => 2.0 * precision * recall / total,
    };
    MaskMetrics {
        frame: None,
        truth_objects,
        predicted_objects,
        matched,
        false_positive,
        false_negative,
        precision,
        recall,
        f1,
        dice,
        iou,
        seg,
        matched_iou: safe_ratio(matched_iou_sum, matched as f64),
        matched_dice: safe_ratio(matched_dice_sum, matched as f64),
        truth_pixels,
        predicted_pixels,
        intersection_pixels,
        seg_sum,
        matched_iou_sum,
        matched_dice_sum,
    }
}

#[derive(Default)]
struct Accumulator {
    frames: u64,
    truth_objects: u64,
    predicted_objects: u64,
    matched: u64,
    false_positive: u64,
    false_negative: u64,
    truth_pixels: u64,
    predicted_pixels: u64,
    intersection_pixels: u64,
    seg_sum: f64,
    matched_iou_sum: f64,
    matched_dice_sum: f64,
    seg_truth_objects: u64,
}

impl Accumulator {
    fn add(&mut self, score: &MaskMetrics) {
        self.frames += 1;
        self.truth_objects += score.truth_objects;
        self.predicted_objects += score.predicted_objects;
        self.matched += score.matched;
        self.false_positive += score.false_positive;
        self.false_negative += score.false_negative;
        self.truth_pixels += score.truth_pixels;
        self.predicted_pixels += score.predicted_pixels;
        self.intersection_pixels += score.intersection_pixels;
        self.seg_sum += score.seg * score.truth_objects as f64;
        self.seg_truth_objects += score.truth_objects;
        self.matched_iou_sum += score.matched_iou_sum;
        self.matched_dice_sum += score.matched_dice_sum;
    }

    fn finish(self, frame: Option<u32>) -> MaskMetrics {
        let precision = match self.predicted_objects {
            0 if self.truth_objects == 0 => 1.0,
            0 => 0.0,
            count => self.matched as f64 / count as f64,
        };
        let recall = match self.truth_objects {
            0 if self.predicted_objects == 0 => 1.0,
            0 => 0.0,
            count => self.matched as f64 / count as f64,
        };
        let f1 = match precision + recall {
            0.0 => 0.0,
            total => 2.0 * precision * recall / total,
        };
        let dice = match self.truth_pixels + self.predicted_pixels {
            0 => 1.0,
            total => 2.0 * self.intersection_pixels as f64 / total as f64,
        };
        let iou = match self.truth_pixels + self.predicted_pixels - self.intersection_pixels {
            0 => 1.0,
            union => self.intersection_pixels as f64 / union as f64,
        };
        let seg = match self.seg_truth_objects {
            0 => 1.0,
            count => self.seg_sum / count as f64,
        };
        let matched_iou = safe_ratio(self.matched_iou_sum, self.matched as f64);
        let matched_dice = safe_ratio(self.matched_dice_sum, self.matched as f64);
        MaskMetrics {
            frame,
            truth_objects: self.truth_objects,
            predicted_objects: self.predicted_objects,
            matched: self.matched,
            false_positive: self.false_positive,
            false_negative: self.false_negative,
            precision,
            recall,
            f1,
            dice,
            iou,
            seg,
            matched_iou,
            matched_dice,
            truth_pixels: self.truth_pixels,
            predicted_pixels: self.predicted_pixels,
            intersection_pixels: self.intersection_pixels,
            seg_sum: self.seg_sum,
            matched_iou_sum: self.matched_iou_sum,
            matched_dice_sum: self.matched_dice_sum,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_masks_report_detection_and_segmentation_scores() {
        let mut truth = vec![0u32; 16];
        truth[0] = 1;
        truth[1] = 1;
        truth[10] = 2;
        truth[11] = 2;
        let mut predicted = vec![0u32; 16];
        predicted[0] = 1;
        predicted[1] = 1;
        predicted[8] = 3;
        predicted[9] = 3;
        let evaluation = evaluate_masks(
            &[Mask::new([4, 4, 1], predicted)],
            &[Mask::new([4, 4, 1], truth)],
            0.5,
        )
        .unwrap();
        let summary = evaluation.summary();
        assert_eq!(summary.truth_objects, 2);
        assert_eq!(summary.predicted_objects, 2);
        assert_eq!(summary.matched, 1);
        assert_eq!(summary.false_positive, 1);
        assert_eq!(summary.false_negative, 1);
        assert!((summary.dice - 0.5).abs() < 1e-12);
        assert!((summary.iou - 1.0 / 3.0).abs() < 1e-12);
        assert!((summary.f1 - 0.5).abs() < 1e-12);
        assert!((summary.seg - 0.5).abs() < 1e-12);
    }
}
