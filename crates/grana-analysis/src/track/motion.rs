use glam::Vec3;

use super::chain::Chains;
use super::detection::Detections;

pub(super) struct Motion {
    velocity: Vec<Vec3>,
    steadiness: Vec<f64>,
}

impl Motion {
    pub(super) fn initial(count: usize) -> Self {
        Self {
            velocity: vec![Vec3::ZERO; count],
            steadiness: vec![1.0; count],
        }
    }

    pub(super) fn of(chains: &Chains, detections: &Detections) -> Self {
        let count = detections.len();
        let mut velocity = vec![Vec3::ZERO; count];
        let mut steadiness = vec![1.0; count];
        for index in 0..chains.len() {
            let points = chains.points(index);
            let velocities = chains.velocities(index);
            for (position, &point) in points.iter().enumerate() {
                velocity[point] = velocities[position];
                if position >= 2 {
                    steadiness[point] = measure(detections, &points[position - 2..=position]);
                }
            }
        }
        Self {
            velocity,
            steadiness,
        }
    }

    pub(super) fn velocity(&self, point: usize) -> Vec3 {
        self.velocity[point]
    }

    pub(super) fn steadiness(&self, point: usize) -> f64 {
        self.steadiness[point]
    }
}

fn measure(detections: &Detections, points: &[usize]) -> f64 {
    let count = points.len();
    assert_eq!(count, 3, "steadiness reads three consecutive points");
    let first = points[0];
    let middle = points[1];
    let last = points[2];
    let span = |from: usize, to: usize| {
        f32::max(
            (detections.frame(to) - detections.frame(from)) as f32,
            1.0e-6,
        )
    };
    let leaving = detections.voxels(detections.centroid(middle) - detections.centroid(first))
        / span(first, middle);
    let arriving = detections.voxels(detections.centroid(last) - detections.centroid(middle))
        / span(middle, last);
    let speed = 0.5 * (leaving.length() + arriving.length());
    if speed <= 1.0e-6 {
        return 1.0;
    }
    let jerk = (arriving - leaving).length();
    f64::from(1.0 / (1.0 + jerk / speed))
}
