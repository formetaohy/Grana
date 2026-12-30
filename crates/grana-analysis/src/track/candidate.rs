use std::collections::BTreeMap;

use glam::Vec3;
use grana_base::sync::Cancel;
use grana_core::Reach;
use grana_geometry::Ellipsoid;
use grana_object::TrackParams;

use super::calibration::Hypothesis;
use super::detection::{Detections, Grid};
use super::motion::Motion;

const DIVISION_SEPARATION: f64 = 1.0;
const DIVISION_SPREAD: f64 = 0.9;
const DIVISION_VOLUME_SPREAD: f64 = 1.0;
const MERGE_OVERLAP: f64 = 0.3;
const MERGE_SPREAD: f64 = 0.3;
const MERGE_VOLUME_SPREAD: f64 = 0.6;
const GAP_SHARE: f64 = 0.5;
const LINK_ZONE: f64 = 1.0;
const PAIRS: usize = 24;
const EVENT_FLOOR: f64 = 0.2;
const SCORE_CEILING: f64 = 1.0 - 1.0e-6;
const RADIUS_FLOOR: f32 = 1.0e-6;

pub(super) fn build(
    detections: &Detections,
    motion: &Motion,
    params: TrackParams,
    cancel: &Cancel,
    progress: &mut dyn FnMut(usize),
) -> Option<Vec<Hypothesis>> {
    let frames = detections.frame_count();
    let step = params.max_step();
    let span = params.max_gap() + 1;
    let mut generator = Generator {
        detections,
        motion,
        params,
        found: Vec::new(),
    };
    for frame in 0..frames {
        progress(frame);
        if cancel.cancelled() {
            return None;
        }
        if frame == 0 {
            continue;
        }
        let grid = detections.grid(frame, step);
        let mut reachable = BTreeMap::<usize, Vec<(usize, f32)>>::new();
        let first = frame.saturating_sub(span as usize);
        for source_frame in first..frame {
            let reach = (frame - source_frame) as u32;
            for source in detections.span(source_frame) {
                let steadiness = motion.steadiness(source);
                let base = detections.centroid(source);
                let predicted = base + motion.velocity(source) * (reach as f32 * steadiness as f32);
                let gate = detections.gate(source, reach, step);
                let mut candidates = BTreeMap::<usize, f32>::new();
                grid.near(base, gate, |target, distance| {
                    let entry = candidates.entry(target).or_insert(f32::INFINITY);
                    *entry = entry.min(distance);
                });
                if predicted != base {
                    grid.near(predicted, gate, |target, distance| {
                        let entry = candidates.entry(target).or_insert(f32::INFINITY);
                        *entry = entry.min(distance);
                    });
                }
                let found = &mut generator.found;
                for (target, distance) in candidates {
                    reachable
                        .entry(target)
                        .or_default()
                        .push((source, distance));
                    let score = link_score(distance);
                    if score > 0.0 {
                        found.push(Hypothesis::link(
                            source,
                            target,
                            score.min(SCORE_CEILING),
                            gap_share(reach).ln(),
                        ));
                    }
                }
                if params.events().division() && reach == 1 {
                    generator.divisions(&grid, source, reach, predicted);
                }
            }
        }
        if params.events().merge() {
            generator.merges(&reachable);
        }
    }
    progress(frames);
    Some(generator.found)
}

struct Generator<'a> {
    detections: &'a Detections,
    motion: &'a Motion,
    params: TrackParams,
    found: Vec<Hypothesis>,
}

impl Generator<'_> {
    fn divisions(&mut self, grid: &Grid<'_>, source: usize, reach: u32, predicted: Vec3) {
        let detections = self.detections;
        let step = self.params.max_step();
        let range = self.params.events().division_range();
        let position = predicted;
        let gate = detections.gate(source, reach, step) + Vec3::from(range.axes());
        let mut nearby = Vec::new();
        grid.near(predicted, gate, |target, distance| {
            nearby.push((distance, target))
        });
        nearby
            .sort_unstable_by(|left, right| left.0.total_cmp(&right.0).then(left.1.cmp(&right.1)));
        nearby.truncate(PAIRS);
        let nearby = nearby
            .into_iter()
            .map(|(_, target)| target)
            .collect::<Vec<_>>();
        for first in 0..nearby.len() {
            for second in first + 1..nearby.len() {
                let daughter = nearby[first];
                let other = nearby[second];
                let near = detections.centroid(daughter);
                let seat = detections.centroid(other);
                if !within(near, position, range) || !within(seat, position, range) {
                    continue;
                }
                let midpoint = (near + seat) * 0.5;
                let middle = centred(position, midpoint, detections.radii(source));
                if middle <= 0.0 {
                    continue;
                }
                let offset = near - seat;
                let radii = summed_radii(detections.radii(daughter), detections.radii(other));
                let ratio = spread_ratio(offset, radii);
                if !(0.2..=1.8).contains(&ratio) {
                    continue;
                }
                let opening = separation(ratio);
                let volume = conserved(
                    volume(detections.radius(source)),
                    volume(detections.radius(daughter)) + volume(detections.radius(other)),
                    DIVISION_VOLUME_SPREAD,
                );
                let score = middle * opening * volume * reached(predicted, midpoint, range);
                if score < EVENT_FLOOR {
                    continue;
                }
                self.found.push(Hypothesis::divide(
                    source,
                    daughter,
                    other,
                    score.min(SCORE_CEILING),
                ));
            }
        }
    }

    fn merges(&mut self, reachable: &BTreeMap<usize, Vec<(usize, f32)>>) {
        let detections = self.detections;
        let overlap_gate = f64::from(self.params.events().merge_overlap());
        let range = self.params.events().merge_range();
        for (&target, sources) in reachable {
            if sources.len() < 2 {
                continue;
            }
            let mut members = sources.clone();
            members.sort_unstable_by(|left, right| {
                left.1.total_cmp(&right.1).then(left.0.cmp(&right.0))
            });
            members.truncate(PAIRS);
            let seat = detections.centroid(target);
            let radii = detections.radii(target);
            for first in 0..members.len() {
                for second in first + 1..members.len() {
                    let (left, _) = members[first];
                    let (right, _) = members[second];
                    if detections.frame(left) != detections.frame(right) {
                        continue;
                    }
                    let reach = (detections.frame(target) - detections.frame(left)) as f32;
                    if reach != 1.0 {
                        continue;
                    }
                    let left_position =
                        detections.centroid(left) + self.motion.velocity(left) * reach;
                    let right_position =
                        detections.centroid(right) + self.motion.velocity(right) * reach;
                    if !within(left_position, seat, range) || !within(right_position, seat, range) {
                        continue;
                    }
                    let overlap = overlapping(
                        left_position,
                        detections.radii(left),
                        right_position,
                        detections.radii(right),
                    );
                    if overlap < overlap_gate {
                        continue;
                    }
                    let fusion = fused(overlap);
                    if fusion <= 0.0 {
                        continue;
                    }
                    let volume = conserved(
                        volume(detections.radius(left)) + volume(detections.radius(right)),
                        volume(detections.radius(target)),
                        MERGE_VOLUME_SPREAD,
                    );
                    let middle = centred(seat, (left_position + right_position) * 0.5, radii);
                    if middle <= 0.0 {
                        continue;
                    }
                    let score = fusion * volume * middle;
                    if score < EVENT_FLOOR {
                        continue;
                    }
                    self.found.push(Hypothesis::merge(
                        left,
                        right,
                        target,
                        score.min(SCORE_CEILING),
                    ));
                }
            }
        }
    }
}

fn gap_share(reach: u32) -> f64 {
    1.0 / (1.0 + GAP_SHARE * f64::from(reach - 1))
}

fn link_score(distance: f32) -> f64 {
    let reach = f64::from(distance) / LINK_ZONE;
    (1.0 - reach * reach).clamp(0.0, 1.0)
}

fn volume(radius: f32) -> f64 {
    let radius = f64::from(radius).max(1.0e-6);
    4.0 / 3.0 * std::f64::consts::PI * radius * radius * radius
}

fn sphere(center: Vec3, radii: [f32; 3]) -> Ellipsoid {
    Ellipsoid::new(
        center.to_array(),
        radii.map(|value| value.max(RADIUS_FLOOR)),
    )
}

fn summed_radii(first: [f32; 3], second: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|axis| first[axis].max(RADIUS_FLOOR) + second[axis].max(RADIUS_FLOOR))
}

fn spread_ratio(offset: Vec3, radii: [f32; 3]) -> f32 {
    sphere(Vec3::ZERO, radii).normalized(offset.to_array())
}

fn within(position: Vec3, at: Vec3, range: Reach) -> bool {
    Ellipsoid::new(at.to_array(), range.axes()).contains(position.to_array())
}

fn centred(position: Vec3, midpoint: Vec3, radii: [f32; 3]) -> f64 {
    let ratio = f64::from(sphere(midpoint, radii).normalized(position.to_array()));
    (1.0 - ratio).clamp(0.0, 1.0)
}

fn reached(predicted: Vec3, at: Vec3, range: Reach) -> f64 {
    let ratio =
        f64::from(Ellipsoid::new(at.to_array(), range.axes()).normalized(predicted.to_array()));
    (1.0 - ratio).clamp(0.0, 1.0)
}

fn conserved(expected: f64, observed: f64, spread: f64) -> f64 {
    if expected <= 0.0 || observed <= 0.0 {
        return 0.0;
    }
    let ratio = (observed / expected).ln();
    (-0.5 * (ratio / spread).powi(2)).exp()
}

fn separation(ratio: f32) -> f64 {
    let ratio = f64::from(ratio);
    (-0.5 * ((ratio - DIVISION_SEPARATION) / DIVISION_SPREAD).powi(2)).exp()
}

fn overlapping(first: Vec3, first_radii: [f32; 3], second: Vec3, second_radii: [f32; 3]) -> f64 {
    let radii = summed_radii(first_radii, second_radii);
    let ratio = f64::from(sphere(first, radii).normalized(second.to_array()));
    (1.0 - ratio).clamp(0.0, 1.0)
}

fn fused(overlap: f64) -> f64 {
    (-0.5 * ((overlap - MERGE_OVERLAP) / MERGE_SPREAD).powi(2)).exp()
}
