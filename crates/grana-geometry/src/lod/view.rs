use glam::Vec3;

use crate::lod::clod::ClodBounds;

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

    pub(crate) fn error(self, bounds: ClodBounds) -> f32 {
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
