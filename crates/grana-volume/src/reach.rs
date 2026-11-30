use crate::{Spacing, Stretch};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    xy: f32,
    z: f32,
}

impl Reach {
    pub fn new(xy: f32, z: f32) -> Self {
        assert!(
            xy.is_finite() && xy >= 0.0 && z.is_finite() && z >= 0.0,
            "a reach is a non-negative length on every axis"
        );
        Self { xy, z }
    }

    pub fn uniform(length: f32) -> Self {
        Self::new(length, length)
    }

    pub fn voxels(spacing: Spacing, count: f32) -> Self {
        assert!(
            count.is_finite() && count >= 0.0,
            "a reach spans a non-negative number of voxels"
        );
        Self::new(count * spacing.x().max(spacing.y()), count * spacing.z())
    }

    pub fn xy(self) -> f32 {
        self.xy
    }

    pub fn z(self) -> f32 {
        self.z
    }

    pub fn along(self, axis: usize) -> f32 {
        match axis {
            0 | 1 => self.xy,
            _ => self.z,
        }
    }

    pub fn axes(self) -> [f32; 3] {
        [self.xy, self.xy, self.z]
    }

    pub fn scaled_xy(self, xy: f32) -> Self {
        let z = match self.xy > 0.0 {
            true => self.z * (xy / self.xy),
            false => self.z.max(xy),
        };
        Self::new(xy, z)
    }

    pub fn with_z(self, z: f32) -> Self {
        Self::new(self.xy, z)
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        Self::new(self.xy * stretch.mean_length(), self.z * stretch.z())
    }

    pub fn is_uniform(self) -> bool {
        self.xy == self.z
    }
}
