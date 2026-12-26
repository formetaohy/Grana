use std::collections::HashMap;

use foldhash::fast::RandomState;

use crate::error::Error;
use crate::mask::{Mask, MaskSource};

const BLOCK_VOXELS: u64 = 8 * 1024 * 1024;
const TILE_WIDTH: u32 = 2048;

type FastMap<K, V> = HashMap<K, V, RandomState>;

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
    check_threshold(iou_threshold)?;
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
        let stats = FrameStats::from_pair(expected.labels(), predicted.labels());
        let score = frame_metrics(stats, Some(index as u32), f64::from(iou_threshold));
        total.add(&score);
        frames.push(score);
    }
    let summary = total.finish(None);
    Ok(MaskEvaluation { frames, summary })
}

pub fn evaluate_sources(
    prediction: &mut MaskSource,
    truth: &mut MaskSource,
    iou_threshold: f32,
) -> Result<MaskEvaluation, Error> {
    check_threshold(iou_threshold)?;
    if prediction.frames() != truth.frames() {
        return Err(Error::Invalid {
            detail: format!(
                "the prediction holds {} frames and the truth holds {}",
                prediction.frames(),
                truth.frames()
            ),
        });
    }
    if truth.frames() == 0 {
        return Err(Error::Invalid {
            detail: "the evaluation holds no frame".to_string(),
        });
    }
    let truth_extent = truth.extent();
    let prediction_extent = prediction.extent();
    if prediction_extent != truth_extent {
        return Err(Error::Invalid {
            detail: format!(
                "frame 0 has extent {prediction_extent:?} in the prediction and {truth_extent:?} in the truth"
            ),
        });
    }
    let layout = blocks(truth_extent);
    let threshold = f64::from(iou_threshold);
    let mut frames = Vec::with_capacity(truth.frames() as usize);
    let mut total = Accumulator::default();
    for frame in 0..truth.frames() {
        let mut stats = FrameStats::default();
        for &(origin, size) in &layout {
            let expected = truth.read_block(frame, origin, size)?;
            let predicted = prediction.read_block(frame, origin, size)?;
            stats.add_block(&expected, &predicted);
        }
        let score = frame_metrics(stats, Some(frame), threshold);
        total.add(&score);
        frames.push(score);
    }
    let summary = total.finish(None);
    Ok(MaskEvaluation { frames, summary })
}

fn check_threshold(iou_threshold: f32) -> Result<(), Error> {
    if iou_threshold.is_finite() && (0.0..=1.0).contains(&iou_threshold) {
        Ok(())
    } else {
        Err(Error::Invalid {
            detail: "the IoU threshold is a finite number between 0 and 1".to_string(),
        })
    }
}

pub(crate) fn blocks(extent: [u32; 3]) -> Vec<([u32; 3], [u32; 3])> {
    let [width, height, depth] = extent;
    if width == 0 || height == 0 || depth == 0 {
        return Vec::new();
    }
    let plane = u64::from(width) * u64::from(height);
    let mut out = Vec::new();
    if plane <= BLOCK_VOXELS {
        let step = (BLOCK_VOXELS / plane).max(1).min(u64::from(depth)) as u32;
        let mut z = 0;
        while z < depth {
            let span = step.min(depth - z);
            out.push(([0, 0, z], [width, height, span]));
            z += span;
        }
    } else {
        let tile_width = TILE_WIDTH.min(width);
        let tile_height = ((BLOCK_VOXELS / u64::from(tile_width)).max(1) as u32).min(height);
        for z in 0..depth {
            let mut y = 0;
            while y < height {
                let span_y = tile_height.min(height - y);
                let mut x = 0;
                while x < width {
                    let span_x = tile_width.min(width - x);
                    out.push(([x, y, z], [span_x, span_y, 1]));
                    x += span_x;
                }
                y += span_y;
            }
        }
    }
    out
}

fn safe_ratio(numerator: f64, denominator: f64) -> f64 {
    match denominator > 0.0 {
        true => numerator / denominator,
        false => 0.0,
    }
}

#[derive(Default)]
struct FrameStats {
    truth_areas: FastMap<u32, u64>,
    predicted_areas: FastMap<u32, u64>,
    overlap: FastMap<(u32, u32), u64>,
    truth_pixels: u64,
    predicted_pixels: u64,
    intersection_pixels: u64,
}

impl FrameStats {
    fn from_pair(truth: &[u32], prediction: &[u32]) -> Self {
        let mut stats = Self::default();
        stats.add_block(truth, prediction);
        stats
    }

    fn add_block(&mut self, truth: &[u32], prediction: &[u32]) {
        assert_eq!(
            truth.len(),
            prediction.len(),
            "a mask block pair holds the same voxels"
        );
        for (&expected, &predicted) in truth.iter().zip(prediction) {
            if expected != 0 {
                self.truth_pixels += 1;
                *self.truth_areas.entry(expected).or_insert(0) += 1;
            }
            if predicted != 0 {
                self.predicted_pixels += 1;
                *self.predicted_areas.entry(predicted).or_insert(0) += 1;
            }
            if expected != 0 && predicted != 0 {
                self.intersection_pixels += 1;
                *self.overlap.entry((expected, predicted)).or_insert(0) += 1;
            }
        }
    }
}

fn frame_metrics(stats: FrameStats, frame: Option<u32>, threshold: f64) -> MaskMetrics {
    let FrameStats {
        truth_areas,
        predicted_areas,
        overlap,
        truth_pixels,
        predicted_pixels,
        intersection_pixels,
    } = stats;
    let truth_objects = truth_areas.len() as u64;
    let predicted_objects = predicted_areas.len() as u64;
    let dice = match truth_pixels + predicted_pixels {
        0 => 1.0,
        total => 2.0 * intersection_pixels as f64 / total as f64,
    };
    let iou = match truth_pixels + predicted_pixels - intersection_pixels {
        0 => 1.0,
        union => intersection_pixels as f64 / union as f64,
    };

    let mut seg_contributions: FastMap<u32, f64> = FastMap::with_hasher(RandomState::default());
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
    let mut truth_matched = FastMap::with_hasher(RandomState::default());
    let mut predicted_matched = FastMap::with_hasher(RandomState::default());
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
        frame,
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

    #[test]
    fn blocks_partition_the_extent() {
        for extent in [[4, 4, 1], [300, 200, 5], [2049, 4100, 1]] {
            let mut covered = 0u64;
            for (origin, size) in blocks(extent) {
                for axis in 0..3 {
                    assert!(origin[axis] + size[axis] <= extent[axis]);
                }
                covered += u64::from(size[0]) * u64::from(size[1]) * u64::from(size[2]);
            }
            let total = extent.iter().map(|side| u64::from(*side)).product::<u64>();
            assert_eq!(covered, total);
        }
    }
}
