use glam::Vec3;

use crate::ClodBounds;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodView {
    eye: [f32; 3],
    scale: f32,
    orthographic: bool,
}

impl LodView {
    const SCALE_FRACTION: f32 = 1.0 / 16.0;
    const ORBIT_FRACTION: f32 = 1.0 / 16.0;

    pub fn new(eye: [f32; 3], scale: f32, orthographic: bool) -> Self {
        assert!(
            eye.iter().all(|value| value.is_finite()),
            "a lod view eye is finite"
        );
        assert!(
            scale.is_finite() && scale > 0.0,
            "a lod view scale is positive"
        );
        Self {
            eye,
            scale,
            orthographic,
        }
    }

    pub fn snap(eye: [f32; 3], scale: f32, orthographic: bool, orbit: f32) -> Self {
        assert!(
            orbit.is_finite() && orbit > 0.0,
            "a snapped lod view names a positive orbit radius"
        );
        if orthographic {
            return Self::new([0.0; 3], snapped_scale(scale), true);
        }
        let cell = pow2ceil(orbit) * Self::ORBIT_FRACTION;
        Self::new(
            eye.map(|value| (value / cell).round() * cell),
            snapped_scale(scale),
            false,
        )
    }

    pub fn error(self, bounds: ClodBounds) -> f32 {
        if self.orthographic {
            return bounds.error * self.scale;
        }
        let distance = (Vec3::from(bounds.center) - Vec3::from(self.eye)).length() - bounds.radius;
        bounds.error * self.scale / distance.max(1.0e-6)
    }
}

fn snapped_scale(scale: f32) -> f32 {
    let quantum = LodView::SCALE_FRACTION;
    let octave = (scale.log2() / quantum).round() * quantum;
    octave.exp2()
}

fn pow2ceil(value: f32) -> f32 {
    value.max(1.0e-6).log2().ceil().exp2()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapped_view_stays_while_the_camera_moves_inside_its_cell() {
        let orbit = 64.0f32;
        let scale = 512.0f32;
        let yaw_at = |angle: f32| {
            LodView::snap(
                [orbit * angle.sin(), 0.0, orbit * angle.cos()],
                scale,
                false,
                orbit,
            )
        };
        let anchor = yaw_at(0.5);
        for step in 1..40 {
            let moved = yaw_at(0.5 + step as f32 * 1.0e-5);
            assert_eq!(
                moved, anchor,
                "a sub-cell camera move at step {step} resnapped the lod view"
            );
        }
        let mut previous = None;
        let mut crossing = 0usize;
        for step in 0..2000u32 {
            let view = yaw_at(step as f32 * 1.0e-5);
            if previous.is_some_and(|held| held != view) {
                crossing += 1;
            }
            previous = Some(view);
        }
        assert!(
            crossing < 40,
            "a continuous orbit resnapped the lod view {crossing} times in 2000 frames"
        );
    }

    #[test]
    fn a_snapped_view_holds_the_error_estimation_close() {
        let orbit = 100.0f32;
        let scale = 300.0f32;
        let eye = [orbit * 0.7, orbit * 0.2, orbit * 0.68];
        let exact = LodView::new(eye, scale, false);
        let snapped = LodView::snap(eye, scale, false, orbit);
        let bounds = ClodBounds {
            center: [0.0, 0.0, 0.0],
            radius: 5.0,
            error: 0.01,
        };
        let ratio = snapped.error(bounds) / exact.error(bounds);
        assert!(
            (0.85..=1.18).contains(&ratio),
            "the snapped error estimate drifted to {ratio}"
        );
    }

    #[test]
    fn an_orthographic_view_ignores_the_eye_entirely() {
        let first = LodView::snap([10.0, 0.0, 0.0], 100.0, true, 50.0);
        let second = LodView::snap([-99.0, 42.0, 7.0], 100.0, true, 50.0);
        assert_eq!(first, second, "orthographic lod views depend on the eye");
    }
}
