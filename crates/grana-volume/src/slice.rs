use glam::Vec3;

use crate::{Basis, Directions, Level, Orientation, Pyramid};

const ORTHOGONAL_TOLERANCE: f32 = 1.0e-4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliceFrame {
    right: [f32; 3],
    up: [f32; 3],
    half_width: f32,
    half_height: f32,
    step: f32,
    count: u32,
}

fn dimension(extent: crate::Extent, axis: usize) -> u32 {
    match axis {
        0 => extent.x(),
        1 => extent.y(),
        _ => extent.z(),
    }
}

impl Level {
    pub fn slice_frame(self, axis: usize) -> SliceFrame {
        assert!(axis < 3, "a slice follows one of three voxel axes");
        let basis = self.basis();
        let raw = basis.inverse().row(axis);
        let normal = raw.normalize() * if axis == 0 { 1.0 } else { -1.0 };
        let reference = match axis {
            2 => -Vec3::from(basis.column(1)),
            _ => Vec3::from(basis.column(2)),
        };
        let mut up = reference;
        up -= normal * up.dot(normal);
        if up.length() < ORTHOGONAL_TOLERANCE {
            up = normal.any_orthonormal_vector();
        }
        let up = up.normalize();
        let right = up.cross(normal).normalize();
        let step = 1.0 / raw.length();
        let center = Vec3::from(self.center());
        let extent = self.extent();
        let (mut half_width, mut half_height) = (0.0f32, 0.0f32);
        for corner in 0..8u32 {
            let point = Vec3::from(self.corner([
                (corner & 1) as f32 * extent.x() as f32,
                ((corner >> 1) & 1) as f32 * extent.y() as f32,
                ((corner >> 2) & 1) as f32 * extent.z() as f32,
            ])) - center;
            half_width = half_width.max(point.dot(right).abs());
            half_height = half_height.max(point.dot(up).abs());
        }
        SliceFrame {
            right: right.to_array(),
            up: up.to_array(),
            half_width,
            half_height,
            step,
            count: dimension(extent, axis),
        }
    }

    pub fn slice_center(self, axis: usize, index: u32) -> [f32; 3] {
        assert!(axis < 3, "a slice follows one of three voxel axes");
        let extent = self.extent();
        assert!(
            index < dimension(extent, axis),
            "a slice lies inside its voxel axis"
        );
        let mut point = [0.0f32; 3];
        for (along, value) in point.iter_mut().enumerate() {
            *value = if along == axis {
                index as f32 + 0.5
            } else {
                0.5 * dimension(extent, along) as f32
            };
        }
        self.corner(point)
    }

    pub fn slice_index(self, axis: usize, point: [f32; 3]) -> u32 {
        let coordinate = self.voxel_of(point)[axis].floor();
        (coordinate.max(0.0) as u32).min(dimension(self.extent(), axis) - 1)
    }
}

impl Pyramid {
    pub fn slice_frame(&self, axis: usize) -> SliceFrame {
        let level = self.level(0);
        let frame = level.slice_frame(axis);
        let orientations = self.orientations();
        if orientations.iter().all(Option::is_none) {
            return frame;
        }
        let basis = level.basis();
        let Some((horizontal, horizontal_sign)) = aligned_axis(&basis, Vec3::from(frame.right))
        else {
            return frame;
        };
        let Some((vertical, vertical_sign)) = aligned_axis(&basis, Vec3::from(frame.up)) else {
            return frame;
        };
        if horizontal == vertical {
            return frame;
        }
        let (right_target, up_target) = targets(orientations[horizontal], orientations[vertical]);
        let right_flipped = match (orientations[horizontal], right_target) {
            (Some(orientation), Some(target)) => {
                (orientation.vector() * horizontal_sign).dot(target) < 0.0
            }
            _ => false,
        };
        let up_flipped = match (orientations[vertical], up_target) {
            (Some(orientation), Some(target)) => {
                (orientation.vector() * vertical_sign).dot(target) < 0.0
            }
            _ => false,
        };
        let right = Vec3::from(frame.right);
        let up = Vec3::from(frame.up);
        SliceFrame {
            right: if right_flipped { -right } else { right }.to_array(),
            up: if up_flipped { -up } else { up }.to_array(),
            ..frame
        }
    }

    pub fn slice_directions(&self, right: [f32; 3], up: [f32; 3]) -> Directions {
        let basis = self.level(0).basis();
        let orientations = self.orientations();
        let mut directions = Directions::default();
        if let Some((axis, sign)) = aligned_axis(&basis, Vec3::from(right))
            && let Some(orientation) = orientations[axis]
        {
            let (negative, positive) = if sign > 0.0 {
                (orientation.source_label(), orientation.target_label())
            } else {
                (orientation.target_label(), orientation.source_label())
            };
            directions.left = Some(negative);
            directions.right = Some(positive);
        }
        if let Some((axis, sign)) = aligned_axis(&basis, Vec3::from(up))
            && let Some(orientation) = orientations[axis]
        {
            let (negative, positive) = if sign > 0.0 {
                (orientation.source_label(), orientation.target_label())
            } else {
                (orientation.target_label(), orientation.source_label())
            };
            directions.down = Some(negative);
            directions.up = Some(positive);
        }
        directions
    }
}

fn aligned_axis(basis: &Basis, direction: Vec3) -> Option<(usize, f32)> {
    let mut best: Option<(usize, f32)> = None;
    for axis in 0..3 {
        let column = Vec3::from(basis.column(axis));
        let length = column.length();
        if length <= 0.0 {
            continue;
        }
        let dot = direction.dot(column / length);
        if dot.abs() < 0.5 {
            continue;
        }
        if best.is_none_or(|(_, held)| dot.abs() > held.abs()) {
            best = Some((axis, dot));
        }
    }
    best.map(|(axis, dot)| (axis, if dot >= 0.0 { 1.0 } else { -1.0 }))
}

fn targets(
    horizontal: Option<Orientation>,
    vertical: Option<Orientation>,
) -> (Option<Vec3>, Option<Vec3>) {
    if let (Some(horizontal), Some(vertical)) = (horizontal, vertical) {
        let first = horizontal.vector();
        let second = vertical.vector();
        if first.dot(second).abs() < 0.1 {
            let normal = first.cross(second).normalize();
            let right = plane_target(Vec3::X, normal).or_else(|| plane_target(-Vec3::Y, normal));
            let up = plane_target(Vec3::Z, normal).or_else(|| plane_target(Vec3::Y, normal));
            let up = match (right, up) {
                (Some(right), Some(up)) => {
                    let orthogonal = up - right * up.dot(right);
                    Some(if orthogonal.length() > 0.5 {
                        orthogonal.normalize()
                    } else {
                        up
                    })
                }
                (_, up) => up,
            };
            return (right, up);
        }
    }
    (
        horizontal.and_then(|orientation| horizontal_target(orientation.vector())),
        vertical.and_then(|orientation| vertical_target(orientation.vector())),
    )
}

fn plane_target(candidate: Vec3, normal: Vec3) -> Option<Vec3> {
    let projected = candidate - normal * candidate.dot(normal);
    (projected.length() > 0.5).then(|| projected.normalize())
}

fn horizontal_target(direction: Vec3) -> Option<Vec3> {
    if direction.x.abs() > 0.5 {
        Some(Vec3::X)
    } else if direction.y.abs() > 0.5 {
        Some(-Vec3::Y)
    } else {
        None
    }
}

fn vertical_target(direction: Vec3) -> Option<Vec3> {
    if direction.z.abs() > 0.5 {
        Some(Vec3::Z)
    } else if direction.y.abs() > 0.5 {
        Some(Vec3::Y)
    } else {
        None
    }
}

impl SliceFrame {
    pub fn right(self) -> [f32; 3] {
        self.right
    }

    pub fn up(self) -> [f32; 3] {
        self.up
    }

    pub fn half_width(self) -> f32 {
        self.half_width
    }

    pub fn half_height(self) -> f32 {
        self.half_height
    }

    pub fn step(self) -> f32 {
        self.step
    }

    pub fn count(self) -> u32 {
        self.count
    }
}
