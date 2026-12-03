use glam::Vec3;

use crate::camera::IMAGE_UP;

pub const AZIMUTH_LIMIT: f32 = 180.0;
pub const ELEVATION_LIMIT: f32 = 90.0;
pub const DEFAULT_AZIMUTH: f32 = -12.0;
pub const DEFAULT_ELEVATION: f32 = 48.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shading {
    pub ambient: f32,
    pub diffuse: f32,
    pub shadows: f32,
    pub azimuth: f32,
    pub elevation: f32,
}

impl Shading {
    pub fn light(&self) -> Vec3 {
        assert!(
            self.azimuth.is_finite() && self.elevation.is_finite(),
            "a key light stands at finite angles"
        );
        assert!(
            self.elevation.abs() <= 90.0,
            "a key light stands between the poles"
        );
        let (sin_azimuth, cos_azimuth) = self.azimuth.to_radians().sin_cos();
        let (sin_elevation, cos_elevation) = self.elevation.to_radians().sin_cos();
        let horizon = Vec3::X * sin_azimuth + Vec3::NEG_Z * cos_azimuth;
        (IMAGE_UP * sin_elevation + horizon * cos_elevation).normalize()
    }
}

impl Default for Shading {
    fn default() -> Self {
        Self {
            ambient: 0.35,
            diffuse: 0.75,
            shadows: 0.0,
            azimuth: DEFAULT_AZIMUTH,
            elevation: DEFAULT_ELEVATION,
        }
    }
}
