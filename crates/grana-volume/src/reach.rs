use crate::{Spacing, Stretch};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    axes: [f32; 3],
}

impl Reach {
    pub fn of(axes: [f32; 3]) -> Self {
        assert!(
            axes.iter().all(|value| value.is_finite() && *value >= 0.0),
            "a reach is a non-negative length on every axis"
        );
        Self { axes }
    }

    pub fn new(lateral: f32, depth: f32) -> Self {
        Self::of([lateral, lateral, depth])
    }

    pub fn uniform(length: f32) -> Self {
        Self::of([length; 3])
    }

    pub fn voxels(spacing: Spacing, count: f32) -> Self {
        assert!(
            count.is_finite() && count >= 0.0,
            "a reach spans a non-negative number of voxels"
        );
        Self::of([0, 1, 2].map(|axis| count * spacing.along(axis)))
    }

    pub fn x(self) -> f32 {
        self.axes[0]
    }

    pub fn y(self) -> f32 {
        self.axes[1]
    }

    pub fn z(self) -> f32 {
        self.axes[2]
    }

    pub fn axes(self) -> [f32; 3] {
        self.axes
    }

    pub fn along(self, axis: usize) -> f32 {
        self.axes[axis]
    }

    pub fn positive(self) -> bool {
        self.axes.iter().all(|value| *value > 0.0)
    }

    pub fn with_axis(self, axis: usize, value: f32) -> Self {
        let mut axes = self.axes;
        axes[axis] = value;
        Self::of(axes)
    }

    pub fn with_lateral(self, lateral: f32) -> Self {
        Self::of([lateral, lateral, self.axes[2]])
    }

    pub fn with_z(self, z: f32) -> Self {
        Self::of([self.axes[0], self.axes[1], z])
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        Self::of([0, 1, 2].map(|axis| self.axes[axis] * stretch.along(axis)))
    }

    pub fn is_uniform(self) -> bool {
        self.axes[0] == self.axes[1] && self.axes[1] == self.axes[2]
    }

    pub fn normalized(self, offset: [f32; 3]) -> f32 {
        let mut total = 0.0f32;
        for axis in 0..3 {
            let reach = self.axes[axis];
            let offset = offset[axis];
            if reach == 0.0 {
                if offset != 0.0 {
                    return f32::INFINITY;
                }
                continue;
            }
            total += (offset / reach) * (offset / reach);
        }
        total.sqrt()
    }

    pub fn holds(self, offset: [f32; 3]) -> bool {
        self.normalized(offset) <= 1.0
    }
}
