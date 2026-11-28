use glam::Vec3;

use crate::ClodBounds;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodView {
    eye: [f32; 3],
    scale: f32,
    orthographic: bool,
}

impl LodView {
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

    pub fn error(self, bounds: ClodBounds) -> f32 {
        if self.orthographic {
            return bounds.error * self.scale;
        }
        let distance = (Vec3::from(bounds.center) - Vec3::from(self.eye)).length() - bounds.radius;
        bounds.error * self.scale / distance.max(1.0e-6)
    }
}
