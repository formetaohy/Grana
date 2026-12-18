use glam::Vec3;

use crate::camera::CameraState;

const TURN: f32 = std::f32::consts::TAU;
const FLIGHT_BASE: f32 = 0.22;
const FLIGHT_SPAN: f32 = 0.65;
const FLIGHT_LIMIT: f32 = 0.9;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flight {
    from: CameraState,
    to: CameraState,
    span: f32,
}

impl Flight {
    pub fn new(from: CameraState, to: CameraState) -> Option<Self> {
        if !to.pivot.iter().all(|value| value.is_finite())
            || !to.distance.is_finite()
            || to.distance <= 0.0
        {
            return None;
        }
        if from.pivot == to.pivot && (from.distance - to.distance).abs() < 1.0e-6 * to.distance {
            return None;
        }
        let pivot = Vec3::from(from.pivot).distance(Vec3::from(to.pivot));
        let zoom = (to.distance / from.distance.max(1.0e-6)).ln().abs();
        let span = (FLIGHT_BASE
            + FLIGHT_SPAN * (pivot / to.distance.max(1.0e-6) + zoom).min(2.0) * 0.5)
            .min(FLIGHT_LIMIT);
        Some(Self { from, to, span })
    }

    pub fn span(self) -> f32 {
        self.span
    }

    pub fn sample(self, at: f32) -> CameraState {
        let t = ease((at / self.span).clamp(0.0, 1.0));
        let mut state = self.from;
        state.pivot = Vec3::from(self.from.pivot)
            .lerp(Vec3::from(self.to.pivot), t)
            .to_array();
        let turn = turn_delta(self.from.yaw, self.to.yaw);
        state.yaw = self.from.yaw + turn * t;
        state.pitch = self.from.pitch + (self.to.pitch - self.from.pitch) * t;
        let zoom = self.from.distance.ln() + (self.to.distance.ln() - self.from.distance.ln()) * t;
        state.distance = zoom.exp();
        state.focus = self.from.focus + (self.to.focus - self.from.focus) * t;
        state
    }

    pub fn target(self) -> CameraState {
        self.to
    }
}

fn ease(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn turn_delta(from: f32, to: f32) -> f32 {
    (to - from + std::f32::consts::PI).rem_euclid(TURN) - std::f32::consts::PI
}
