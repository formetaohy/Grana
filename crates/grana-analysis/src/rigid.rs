use std::ops::Range;

use glam::{Mat3, Vec3};
use grana_volume::Level;
use grana_warp::{Warp, symmetric_eigen};

const AXIS_RATIO: f64 = 1.1;
const GAIN: f32 = 0.04;
const OVERLAP: f32 = 0.5;
const SPREAD_FLOOR: f32 = 1.0e-9;
const MINIMUM_COUNT: usize = 8;
const MINIMUM_DEGREES: f32 = 0.05;
const SIGNS: [[f32; 3]; 4] = [
    [1.0, 1.0, 1.0],
    [1.0, -1.0, -1.0],
    [-1.0, 1.0, -1.0],
    [-1.0, -1.0, 1.0],
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rigid {
    rotation: Mat3,
    offset: Vec3,
    gain: f32,
}

impl Rigid {
    pub fn warp(self) -> Warp {
        let rotation = self.rotation.transpose();
        let columns = rotation.to_cols_array_2d();
        let matrix = [0, 1, 2].map(|row| [columns[0][row], columns[1][row], columns[2][row]]);
        Warp::rigid(matrix, (-(rotation * self.offset)).to_array())
    }

    pub fn gain(self) -> f32 {
        self.gain
    }

    pub fn turned_degrees(self) -> f32 {
        degrees(self.rotation)
    }
}

struct Moment {
    centroid: Vec3,
    axes: [Vec3; 3],
    values: [f64; 3],
}

struct Geometry {
    origin: Vec3,
    basis: Mat3,
    inverse: Mat3,
    pivot: Vec3,
}

pub fn estimate(
    reference: &[f32],
    moving: &[f32],
    dims: [usize; 3],
    level: Level,
    ranges: &[Range<u32>; 3],
) -> Option<Rigid> {
    assert_eq!(
        reference.len(),
        moving.len(),
        "a rigid estimate pairs two windows of one shape"
    );
    assert_eq!(
        reference.len(),
        dims[0] * dims[1] * dims[2],
        "a rigid estimate reads a window of its stated dimensions"
    );
    if dims.iter().any(|axis| *axis < 4) {
        return None;
    }
    let geometry = Geometry::of(level, ranges, dims);
    let reference_moment = moment(reference, dims, &geometry)?;
    let moving_moment = moment(moving, dims, &geometry)?;
    if reference_moment.values[0] / reference_moment.values[2] < AXIS_RATIO
        || moving_moment.values[0] / moving_moment.values[2] < AXIS_RATIO
    {
        return None;
    }
    let reference_centroid = reference_moment.centroid;
    let baseline = aligned(
        reference,
        moving,
        dims,
        &geometry,
        Mat3::IDENTITY,
        reference_centroid,
    )?
    .0;
    let mut best = None;
    for rotation in rotations(&reference_moment, &moving_moment) {
        let Some((held, translation)) = aligned(
            reference,
            moving,
            dims,
            &geometry,
            rotation,
            reference_centroid,
        ) else {
            continue;
        };
        if best.is_none_or(|(score, _, _): (f32, Mat3, Vec3)| held > score) {
            best = Some((held, rotation, translation));
        }
    }
    let (agreement, rotation, translation) = best?;
    let gain = agreement - baseline;
    (gain >= GAIN).then(|| Rigid {
        rotation,
        offset: geometry.pivot - rotation * geometry.pivot + translation,
        gain,
    })
}

fn aligned(
    reference: &[f32],
    moving: &[f32],
    dims: [usize; 3],
    geometry: &Geometry,
    rotation: Mat3,
    reference_centroid: Vec3,
) -> Option<(f32, Vec3)> {
    let turned = turn(moving, dims, geometry, rotation, Vec3::ZERO);
    let turned_centroid = moment(&turned, dims, geometry)?.centroid;
    let translation = reference_centroid - turned_centroid;
    let placed = turn(moving, dims, geometry, rotation, translation);
    agreement(reference, &placed).map(|score| (score, translation))
}

impl Geometry {
    fn of(level: Level, ranges: &[Range<u32>; 3], dims: [usize; 3]) -> Self {
        let basis = level.basis().matrix();
        let origin = Vec3::from(level.corner([
            ranges[0].start as f32,
            ranges[1].start as f32,
            ranges[2].start as f32,
        ]));
        let center = Vec3::new(
            (dims[0] - 1) as f32 / 2.0,
            (dims[1] - 1) as f32 / 2.0,
            (dims[2] - 1) as f32 / 2.0,
        );
        Self {
            origin,
            basis,
            inverse: basis.inverse(),
            pivot: origin + basis * center,
        }
    }

    fn point(&self, index: [usize; 3]) -> Vec3 {
        self.origin + self.basis * Vec3::new(index[0] as f32, index[1] as f32, index[2] as f32)
    }
}

fn moment(values: &[f32], dims: [usize; 3], geometry: &Geometry) -> Option<Moment> {
    let mut count = 0usize;
    let mut sum = 0.0f64;
    let mut squares = 0.0f64;
    for value in values.iter().filter(|value| value.is_finite()) {
        count += 1;
        sum += f64::from(*value);
        squares += f64::from(*value) * f64::from(*value);
    }
    if count < MINIMUM_COUNT {
        return None;
    }
    let count = count as f64;
    let mean = sum / count;
    let deviation = (squares / count - mean * mean).max(0.0).sqrt() as f32;
    if !(deviation.is_finite() && deviation > SPREAD_FLOOR) {
        return None;
    }
    let floor = (mean as f32) + 0.5 * deviation;
    let mut weight = 0.0f64;
    let mut centroid = Vec3::ZERO;
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                let value = values[x + dims[0] * (y + dims[1] * z)];
                if !value.is_finite() {
                    continue;
                }
                let taken = f64::from((value - floor).max(0.0));
                if taken <= 0.0 {
                    continue;
                }
                weight += taken;
                centroid += geometry.point([x, y, z]) * taken as f32;
            }
        }
    }
    if !(weight.is_finite() && weight > 0.0) {
        return None;
    }
    let centroid = centroid / weight as f32;
    let mut covariance = [[0.0f64; 3]; 3];
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                let value = values[x + dims[0] * (y + dims[1] * z)];
                if !value.is_finite() {
                    continue;
                }
                let taken = f64::from((value - floor).max(0.0));
                if taken <= 0.0 {
                    continue;
                }
                let offset = geometry.point([x, y, z]) - centroid;
                let column = [
                    f64::from(offset.x),
                    f64::from(offset.y),
                    f64::from(offset.z),
                ];
                for row in 0..3 {
                    for other in 0..3 {
                        covariance[row][other] += taken * column[row] * column[other];
                    }
                }
            }
        }
    }
    let scaled = covariance.map(|row| row.map(|value| value / weight));
    let (eigenvalues, eigenvectors) = symmetric_eigen(scaled);
    let mut order = [0usize, 1, 2];
    order.sort_by(|&left, &right| eigenvalues[right].total_cmp(&eigenvalues[left]));
    let values = order.map(|slot| eigenvalues[slot].max(0.0));
    if !(values.iter().all(|value| value.is_finite()) && values[2] > f64::from(SPREAD_FLOOR)) {
        return None;
    }
    let mut axes = order.map(|slot| {
        Vec3::new(
            eigenvectors[0][slot] as f32,
            eigenvectors[1][slot] as f32,
            eigenvectors[2][slot] as f32,
        )
        .normalize()
    });
    if axes[0].cross(axes[1]).dot(axes[2]) < 0.0 {
        axes[2] = -axes[2];
    }
    Some(Moment {
        centroid,
        axes,
        values,
    })
}

fn rotations(reference: &Moment, moving: &Moment) -> Vec<Mat3> {
    let reference_axes = Mat3::from_cols(reference.axes[0], reference.axes[1], reference.axes[2]);
    let mut candidates = Vec::with_capacity(SIGNS.len() * 2);
    for signs in SIGNS {
        let turned = Mat3::from_cols(
            moving.axes[0] * signs[0],
            moving.axes[1] * signs[1],
            moving.axes[2] * signs[2],
        );
        let rotation = reference_axes * turned.transpose();
        for candidate in [rotation, rotation.transpose()] {
            if degrees(candidate) < MINIMUM_DEGREES {
                continue;
            }
            if candidates
                .iter()
                .any(|held: &Mat3| degrees(held.transpose() * candidate) < MINIMUM_DEGREES)
            {
                continue;
            }
            candidates.push(candidate);
        }
    }
    candidates
}

fn degrees(rotation: Mat3) -> f32 {
    let diagonal = rotation.x_axis.x + rotation.y_axis.y + rotation.z_axis.z;
    ((diagonal - 1.0) / 2.0)
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees()
}

fn agreement(reference: &[f32], moving: &[f32]) -> Option<f32> {
    let mut count = 0u64;
    let mut left = 0.0f64;
    let mut right = 0.0f64;
    for (held, other) in reference.iter().zip(moving) {
        if held.is_finite() && other.is_finite() {
            count += 1;
            left += f64::from(*held);
            right += f64::from(*other);
        }
    }
    if (count as f32) < OVERLAP * moving.len() as f32 || count == 0 {
        return None;
    }
    let taken = count as f64;
    let left_mean = left / taken;
    let right_mean = right / taken;
    let mut product = 0.0f64;
    let mut left_power = 0.0f64;
    let mut right_power = 0.0f64;
    for (held, other) in reference.iter().zip(moving) {
        if !(held.is_finite() && other.is_finite()) {
            continue;
        }
        let first = f64::from(*held) - left_mean;
        let second = f64::from(*other) - right_mean;
        product += first * second;
        left_power += first * first;
        right_power += second * second;
    }
    let denominator = (left_power * right_power).sqrt();
    (denominator.is_finite() && denominator > 0.0).then(|| (product / denominator) as f32)
}

fn turn(
    values: &[f32],
    dims: [usize; 3],
    geometry: &Geometry,
    rotation: Mat3,
    translation: Vec3,
) -> Vec<f32> {
    let inverse = rotation.transpose();
    let mut turned = vec![f32::NAN; values.len()];
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                let target = geometry.point([x, y, z]);
                let source = geometry.pivot + inverse * (target - geometry.pivot - translation);
                let index = geometry.inverse * (source - geometry.origin);
                if let Some(value) = sample(values, dims, index) {
                    turned[x + dims[0] * (y + dims[1] * z)] = value;
                }
            }
        }
    }
    turned
}

fn sample(values: &[f32], dims: [usize; 3], index: Vec3) -> Option<f32> {
    let base = [index.x.floor(), index.y.floor(), index.z.floor()];
    let fraction = [index.x - base[0], index.y - base[1], index.z - base[2]];
    let mut total = 0.0f32;
    let mut weight = 0.0f32;
    for corner in 0..8usize {
        let mut at = [0isize; 3];
        let mut share = 1.0f32;
        for axis in 0..3 {
            let step = f32::from(((corner >> axis) as u8) & 1);
            at[axis] = base[axis] as isize + step as isize;
            share *= if step > 0.0 {
                fraction[axis]
            } else {
                1.0 - fraction[axis]
            };
        }
        if (0..3).any(|axis| at[axis] < 0 || at[axis] >= dims[axis] as isize) {
            continue;
        }
        let value = values[at[0] as usize + dims[0] * (at[1] as usize + dims[1] * at[2] as usize)];
        if !value.is_finite() {
            continue;
        }
        total += value * share;
        weight += share;
    }
    (weight > 0.0).then_some(total / weight)
}
