use crate::Extent;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    x: f32,
    y: f32,
    z: f32,
}

impl Spacing {
    pub const EDITABLE: std::ops::RangeInclusive<f32> = 1.0e-6..=1.0e6;

    pub fn new(x: f32, y: f32, z: f32) -> Self {
        for value in [x, y, z] {
            assert!(
                value.is_finite() && value > 0.0,
                "spacing must be finite and positive"
            );
        }
        Self { x, y, z }
    }

    pub fn x(self) -> f32 {
        self.x
    }

    pub fn y(self) -> f32 {
        self.y
    }

    pub fn z(self) -> f32 {
        self.z
    }

    pub fn along(self, axis: usize) -> f32 {
        match axis {
            0 => self.x,
            1 => self.y,
            _ => self.z,
        }
    }

    pub fn axes(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }

    pub fn min_element(self) -> f32 {
        self.x.min(self.y).min(self.z)
    }

    pub fn max_element(self) -> f32 {
        self.x.max(self.y).max(self.z)
    }

    pub fn volume(self) -> f32 {
        self.x * self.y * self.z
    }

    pub fn voxels(self, delta: [f32; 3]) -> [f32; 3] {
        [delta[0] / self.x, delta[1] / self.y, delta[2] / self.z]
    }

    pub fn length(self, delta: [f32; 3]) -> f32 {
        let measured = self.voxels(delta);
        (measured[0] * measured[0] + measured[1] * measured[1] + measured[2] * measured[2]).sqrt()
    }

    pub fn world(self, voxels: [f32; 3]) -> [f32; 3] {
        [voxels[0] * self.x, voxels[1] * self.y, voxels[2] * self.z]
    }

    pub fn world_extent(self, extent: Extent) -> [f32; 3] {
        [
            extent.x() as f32 * self.x,
            extent.y() as f32 * self.y,
            extent.z() as f32 * self.z,
        ]
    }
}
