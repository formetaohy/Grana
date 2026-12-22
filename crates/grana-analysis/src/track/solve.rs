use glam::Vec3;
use grana_base::sync::Cancel;
use grana_object::TrackParams;

use super::calibration::{self, Choice, Hypothesis};
use super::candidate;
use super::chain::Chains;
use super::detection::Detections;
use super::motion::Motion;

const PASSES: usize = 4;

pub(super) fn solve(
    detections: &Detections,
    params: TrackParams,
    cancel: &Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Option<Chains> {
    let frames = detections.frame_count();
    let total = frames * PASSES;
    let slots = detections.len() * 3;
    let mut motion = Motion::initial(detections.len());
    let mut signature: Option<Vec<(u8, u32, u32, u32)>> = None;
    let mut chains = Chains::new();
    for pass in 0..PASSES {
        if cancel.cancelled() {
            return None;
        }
        let base = pass * frames;
        let hypotheses = candidate::build(detections, &motion, params, cancel, &mut |frame| {
            progress(base + frame.min(frames), total);
        })?;
        let selected = calibration::resolve(&hypotheses, slots, cancel)?;
        let built = rebuild(detections, &hypotheses, &selected);
        let next = pattern(&hypotheses, &selected);
        progress(base + frames, total);
        let stable = signature.as_ref() == Some(&next);
        signature = Some(next);
        motion = Motion::of(&built, detections);
        chains = built;
        if stable {
            break;
        }
    }
    progress(total, total);
    Some(chains)
}

fn pattern(hypotheses: &[Hypothesis], selected: &[(usize, f64)]) -> Vec<(u8, u32, u32, u32)> {
    let mut keys = Vec::with_capacity(selected.len());
    for &(index, _) in selected {
        let key = match hypotheses[index].choice {
            Choice::Link { source, target } => (0, node(source), node(target), 0),
            Choice::Divide {
                source,
                first,
                second,
            } => {
                let (left, right) = ordered(node(first), node(second));
                (1, node(source), left, right)
            }
            Choice::Merge {
                first,
                second,
                target,
            } => {
                let (left, right) = ordered(node(first), node(second));
                (2, left, right, node(target))
            }
        };
        keys.push(key);
    }
    keys.sort_unstable();
    keys
}

fn ordered(left: u32, right: u32) -> (u32, u32) {
    if left <= right {
        (left, right)
    } else {
        (right, left)
    }
}

fn node(index: usize) -> u32 {
    u32::try_from(index).expect("a track boundary holds fewer than 2^32 detections")
}

fn rebuild(
    detections: &Detections,
    hypotheses: &[Hypothesis],
    selected: &[(usize, f64)],
) -> Chains {
    let count = detections.len();
    let mut incoming = vec![None::<(usize, f64)>; count];
    for &(index, confidence) in selected {
        match hypotheses[index].choice {
            Choice::Link { target, .. } => incoming[target] = Some((index, confidence)),
            Choice::Divide { first, second, .. } => {
                incoming[first] = Some((index, confidence));
                incoming[second] = Some((index, confidence));
            }
            Choice::Merge { target, .. } => incoming[target] = Some((index, confidence)),
        }
    }
    let mut chains = Chains::new();
    let mut chain_of = vec![usize::MAX; count];
    for frame in 0..detections.frame_count() {
        for point in detections.span(frame) {
            let time = detections.frame(point);
            let Some((index, confidence)) = incoming[point] else {
                chain_of[point] = chains.push(point, time, Vec3::ZERO);
                continue;
            };
            match hypotheses[index].choice {
                Choice::Link { source, .. } => {
                    let elapsed = f32::max((time - detections.frame(source)) as f32, 1.0e-6);
                    let velocity =
                        (detections.centroid(point) - detections.centroid(source)) / elapsed;
                    let parent = chain_of[source];
                    if time == detections.frame(source) + 1 {
                        chains.extend(parent, point, time, velocity);
                        chain_of[point] = parent;
                    } else {
                        let child = chains.push(point, time, velocity);
                        chains.attach(parent, child, confidence);
                        chain_of[point] = child;
                    }
                }
                Choice::Divide { source, .. } => {
                    let elapsed = f32::max((time - detections.frame(source)) as f32, 1.0e-6);
                    let velocity =
                        (detections.centroid(point) - detections.centroid(source)) / elapsed;
                    let child = chains.push(point, time, velocity);
                    chains.attach(chain_of[source], child, confidence);
                    chain_of[point] = child;
                }
                Choice::Merge { first, second, .. } => {
                    let middle = (detections.centroid(first) + detections.centroid(second)) * 0.5;
                    let elapsed = f32::max((time - detections.frame(first)) as f32, 1.0e-6);
                    let velocity = (detections.centroid(point) - middle) / elapsed;
                    let child = chains.push(point, time, velocity);
                    chains.attach(chain_of[first], child, confidence);
                    chains.attach(chain_of[second], child, confidence);
                    chain_of[point] = child;
                }
            }
        }
    }
    chains
}
