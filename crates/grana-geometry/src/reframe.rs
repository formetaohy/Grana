use glam::{Mat3, Vec3};

use crate::bounds::Bounds;

const PROBE_SHARE: f32 = 1024.0;

#[derive(Clone, Copy)]
pub enum Reframe<'a> {
    Shift([f32; 3]),
    Warp(&'a dyn Fn([f32; 3]) -> [f32; 3]),
}

impl<'a> Reframe<'a> {
    pub fn point(&self, point: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Shift(delta) => [0, 1, 2].map(|axis| point[axis] + delta[axis]),
            Self::Warp(warp) => warp(point),
        }
    }

    pub fn shift(&self) -> Option<[f32; 3]> {
        match self {
            Self::Shift(delta) => Some(*delta),
            Self::Warp(_) => None,
        }
    }

    pub fn bounds(&self, bounds: Bounds) -> Bounds {
        let (low, high) = (bounds.min(), bounds.max());
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for corner in 0..8u8 {
            let point = [0, 1, 2].map(|axis| {
                if corner & (1 << axis) == 0 {
                    low[axis]
                } else {
                    high[axis]
                }
            });
            let moved = self.point(point);
            for axis in 0..3 {
                min[axis] = min[axis].min(moved[axis]);
                max[axis] = max[axis].max(moved[axis]);
            }
        }
        Bounds::new(min, max)
    }

    pub fn normal(&self, point: [f32; 3], normal: [f32; 3], probe: f32) -> [f32; 3] {
        let Self::Warp(_) = self else {
            return normal;
        };
        let mut columns = [[0.0f32; 3]; 3];
        for (axis, column) in columns.iter_mut().enumerate() {
            let mut high = point;
            high[axis] += probe;
            let mut low = point;
            low[axis] -= probe;
            let high = self.point(high);
            let low = self.point(low);
            for row in 0..3 {
                column[row] = (high[row] - low[row]) / (2.0 * probe);
            }
        }
        let jacobian = Mat3::from_cols_array_2d(&columns);
        let determinant = jacobian.determinant();
        if !determinant.is_finite() || determinant.abs() <= 1.0e-12 {
            return normal;
        }
        let carried = jacobian.inverse().transpose() * Vec3::from(normal);
        match carried.is_finite() && carried.length_squared() > 1.0e-12 {
            true => (carried.normalize()).to_array(),
            false => normal,
        }
    }
}

pub fn normal_probe(extent: [f32; 3]) -> f32 {
    extent.into_iter().fold(0.0, f32::max) / PROBE_SHARE
}
