use glam::{Mat3, Vec3};

use crate::Spacing;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stretch {
    factor: Vec3,
}

impl Stretch {
    pub const UNITY: Self = Self { factor: Vec3::ONE };

    pub fn new(x: f32, y: f32, z: f32) -> Self {
        Self::of([x, y, z])
    }

    pub fn of(factor: [f32; 3]) -> Self {
        for value in factor {
            assert!(
                value.is_finite() && value > 0.0,
                "a stretch is a positive finite ratio"
            );
        }
        Self {
            factor: Vec3::from(factor),
        }
    }

    pub fn uniform(factor: f32) -> Self {
        Self::new(factor, factor, factor)
    }

    pub fn between(spacing: Spacing, base: Spacing) -> Self {
        Self::new(
            spacing.x() / base.x(),
            spacing.y() / base.y(),
            spacing.z() / base.z(),
        )
    }

    pub fn x(self) -> f32 {
        self.factor.x
    }

    pub fn y(self) -> f32 {
        self.factor.y
    }

    pub fn z(self) -> f32 {
        self.factor.z
    }

    pub fn along(self, axis: usize) -> f32 {
        self.factor[axis]
    }

    pub fn matrix(self) -> Mat3 {
        Mat3::from_diagonal(self.factor)
    }

    pub fn gradient(self) -> Mat3 {
        Mat3::from_diagonal(self.factor.recip())
    }

    pub fn inverse(self) -> Self {
        Self {
            factor: self.factor.recip(),
        }
    }

    pub fn dot(self, vector: [f32; 3]) -> [f32; 3] {
        (self.factor * Vec3::from(vector)).to_array()
    }

    pub fn is_uniform(self) -> bool {
        self.factor.x == self.factor.y && self.factor.y == self.factor.z
    }

    pub fn lateral(self) -> f32 {
        self.factor.x.max(self.factor.y)
    }

    pub fn mean_length(self) -> f32 {
        (self.factor.x + self.factor.y + self.factor.z) / 3.0
    }

    pub fn mean_area(self) -> f32 {
        let [x, y, z] = self.factor.to_array();
        (x * y + y * z + z * x) / 3.0
    }

    pub fn volume(self) -> f32 {
        let [x, y, z] = self.factor.to_array();
        x * y * z
    }

    pub fn stretched_length(self, direction: [f32; 3]) -> f32 {
        (self.factor * Vec3::from(direction)).length()
    }
}

impl From<Stretch> for Vec3 {
    fn from(stretch: Stretch) -> Self {
        stretch.factor
    }
}
