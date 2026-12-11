use glam::Vec3;

use crate::{Basis, Extent, Spacing, Stretch};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    extent: Extent,
    basis: Basis,
    origin: [f32; 3],
}

impl Level {
    pub fn new(extent: Extent, spacing: Spacing) -> Self {
        Self::of(extent, Basis::diagonal(spacing))
    }

    pub fn of(extent: Extent, basis: Basis) -> Self {
        let reach = Vec3::new(extent.x() as f32, extent.y() as f32, extent.z() as f32);
        let origin = basis.matrix() * (-0.5 * reach);
        Self::placed(extent, basis, origin.to_array())
    }

    pub fn placed(extent: Extent, basis: Basis, origin: [f32; 3]) -> Self {
        assert!(
            origin.iter().all(|value| value.is_finite()),
            "a level origin is finite"
        );
        Self {
            extent,
            basis,
            origin,
        }
    }

    pub fn digest(self) -> u64 {
        let mut value = 0x6a09_e667_f3bc_c909u64;
        let mut mix = |word: u64| {
            value = (value ^ word)
                .wrapping_mul(0x0000_0100_0000_01b3)
                .rotate_left(23);
        };
        mix(u64::from(self.extent.x()));
        mix(u64::from(self.extent.y()));
        mix(u64::from(self.extent.z()));
        for axis in 0..3 {
            for component in self.basis.column(axis) {
                mix(u64::from(component.to_bits()));
            }
        }
        for component in self.origin {
            mix(u64::from(component.to_bits()));
        }
        value ^ (value >> 31)
    }

    pub fn extent(self) -> Extent {
        self.extent
    }

    pub fn basis(self) -> Basis {
        self.basis
    }

    pub fn spacing(self) -> Spacing {
        self.basis.spacing()
    }

    pub fn origin(self) -> [f32; 3] {
        self.origin
    }

    pub fn center(self) -> [f32; 3] {
        let reach = Vec3::new(
            self.extent.x() as f32,
            self.extent.y() as f32,
            self.extent.z() as f32,
        );
        (Vec3::from(self.origin) + self.basis.matrix() * (0.5 * reach)).to_array()
    }

    pub fn bounds(self) -> ([f32; 3], [f32; 3]) {
        let (low, high) = self.basis.extent(self.extent);
        (
            (Vec3::from(self.origin) + low).to_array(),
            (Vec3::from(self.origin) + high).to_array(),
        )
    }

    pub fn world_extent(self) -> [f32; 3] {
        let (low, high) = self.bounds();
        [high[0] - low[0], high[1] - low[1], high[2] - low[2]]
    }

    pub fn voxel(self) -> [f32; 3] {
        [self.basis.step(0), self.basis.step(1), self.basis.step(2)]
    }

    pub fn corner(self, index: [f32; 3]) -> [f32; 3] {
        (Vec3::from(self.origin) + self.basis.matrix() * Vec3::from(index)).to_array()
    }

    pub fn voxel_center(self, index: [f32; 3]) -> [f32; 3] {
        self.corner((Vec3::from(index) + Vec3::splat(0.5)).to_array())
    }

    pub fn cell_bounds(self, low: [u32; 3], high: [u32; 3]) -> ([f32; 3], [f32; 3]) {
        let mut minimum = [f32::INFINITY; 3];
        let mut maximum = [f32::NEG_INFINITY; 3];
        for corner in 0..8 {
            let index = [0, 1, 2].map(|axis| {
                if corner & (1 << axis) == 0 {
                    low[axis] as f32
                } else {
                    high[axis] as f32
                }
            });
            let point = self.corner(index);
            for (axis, value) in point.into_iter().enumerate() {
                minimum[axis] = minimum[axis].min(value);
                maximum[axis] = maximum[axis].max(value);
            }
        }
        (minimum, maximum)
    }

    pub fn voxel_of(self, point: [f32; 3]) -> [f32; 3] {
        (self.basis.inverse() * (Vec3::from(point) - Vec3::from(self.origin))).to_array()
    }

    pub fn interval(self, origin: [f32; 3], direction: [f32; 3]) -> Option<(f32, f32)> {
        let local_origin = self.basis.inverse() * (Vec3::from(origin) - Vec3::from(self.origin));
        let local_direction = self.basis.inverse() * Vec3::from(direction);
        let dims = Vec3::new(
            self.extent.x() as f32,
            self.extent.y() as f32,
            self.extent.z() as f32,
        );
        let mut entry = f32::NEG_INFINITY;
        let mut exit = f32::INFINITY;
        for axis in 0..3 {
            let step = local_direction[axis];
            let start = local_origin[axis];
            if step.abs() < 1.0e-9 {
                if start < 0.0 || start > dims[axis] {
                    return None;
                }
                continue;
            }
            let inverse = 1.0 / step;
            let first = -start * inverse;
            let second = (dims[axis] - start) * inverse;
            entry = entry.max(first.min(second));
            exit = exit.min(first.max(second));
        }
        (entry <= exit && exit >= 0.0).then_some((entry, exit))
    }

    pub fn coarser(self) -> Self {
        let matrix = self.basis.matrix();
        let extent = [self.extent.x(), self.extent.y(), self.extent.z()];
        let steps = [self.basis.step(0), self.basis.step(1), self.basis.step(2)];
        let finest = (0..3)
            .filter(|&axis| extent[axis] > 1)
            .map(|axis| steps[axis])
            .fold(f32::INFINITY, f32::min);
        let threshold = finest * 1.5;
        let halve = [0, 1, 2].map(|axis| extent[axis] > 1 && steps[axis] <= threshold);
        let basis = Basis::new(std::array::from_fn(|axis| {
            let scale = if halve[axis] { 2.0 } else { 1.0 };
            (scale * matrix.col(axis)).to_array()
        }));
        let coarser = |axis: usize| {
            if halve[axis] {
                extent[axis].div_ceil(2)
            } else {
                extent[axis]
            }
        };
        Self::placed(
            Extent::new(coarser(0), coarser(1), coarser(2)),
            basis,
            self.origin,
        )
    }

    pub fn shifted(self, delta: [f32; 3]) -> Self {
        Self::placed(
            self.extent,
            self.basis,
            [0, 1, 2].map(|axis| self.origin[axis] + delta[axis]),
        )
    }

    pub fn rescaled(self, stretch: Stretch) -> Self {
        let factor = stretch.axes();
        let columns = std::array::from_fn(|axis| {
            let column = self.basis.column(axis);
            [
                column[0] * factor[axis],
                column[1] * factor[axis],
                column[2] * factor[axis],
            ]
        });
        let basis = Basis::new(columns);
        let reach = Vec3::new(
            self.extent.x() as f32,
            self.extent.y() as f32,
            self.extent.z() as f32,
        );
        let center = Vec3::from(self.center());
        let origin = center - basis.matrix() * (0.5 * reach);
        Self::placed(self.extent, basis, origin.to_array())
    }
}
