use std::sync::Arc;

use grana_volume::Stretch;

use crate::grid::{DIGEST_BASIS, Grid, mix};

const IDENTITY_MATRIX: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
const ORTHONORMAL_TOLERANCE: f32 = 1.0e-4;

#[derive(Clone, Debug)]
pub enum Warp {
    Shift([f32; 3]),
    Field(Arc<Grid>),
    Affine([[f32; 3]; 3], [f32; 3]),
}

impl Warp {
    pub const IDENTITY: Self = Self::Shift([0.0; 3]);

    pub fn shift(offset: [f32; 3]) -> Self {
        Self::Shift(offset)
    }

    pub fn field(grid: Grid) -> Self {
        Self::Field(Arc::new(grid))
    }

    pub fn affine(matrix: [[f32; 3]; 3], offset: [f32; 3]) -> Self {
        assert!(
            matrix.iter().flatten().all(|value| value.is_finite())
                && offset.iter().all(|value| value.is_finite()),
            "an affine warp carries finite coefficients"
        );
        if matrix == IDENTITY_MATRIX {
            return Self::Shift(offset);
        }
        Self::Affine(matrix, offset)
    }

    pub fn rotated(axis: [f32; 3], degrees: f32, translation: [f32; 3]) -> Self {
        let norm = axis.iter().map(|value| value * value).sum::<f32>().sqrt();
        assert!(
            norm.is_finite() && norm > 0.0 && degrees.is_finite(),
            "a rotation names a finite axis and angle"
        );
        let axis = axis.map(|value| value / norm);
        let radians = degrees.to_radians();
        let (sin, cos) = radians.sin_cos();
        let skew = [
            [0.0, -axis[2], axis[1]],
            [axis[2], 0.0, -axis[0]],
            [-axis[1], axis[0], 0.0],
        ];
        let matrix = [0, 1, 2].map(|row| {
            [0, 1, 2].map(|column| {
                let identity = if row == column { 1.0 } else { 0.0 };
                identity * cos + (1.0 - cos) * axis[row] * axis[column] + sin * skew[row][column]
            })
        });
        Self::rigid(matrix, translation)
    }

    pub fn inverted(&self) -> Option<Self> {
        match self {
            Self::Shift(offset) => Some(Self::Shift(offset.map(|value| -value))),
            Self::Field(_) => None,
            Self::Affine(matrix, offset) => {
                let inverse = invert3(*matrix)?;
                let mapped = apply_matrix(inverse, *offset);
                Some(Self::affine(inverse, mapped.map(|value| -value)))
            }
        }
    }

    pub fn rigid(rotation: [[f32; 3]; 3], translation: [f32; 3]) -> Self {
        assert!(
            rotation.iter().flatten().all(|value| value.is_finite()),
            "a rigid warp carries a finite rotation"
        );
        for (first, row) in rotation.iter().enumerate() {
            for (second, other) in rotation.iter().enumerate() {
                let dot: f32 = row.iter().zip(other).map(|(a, b)| a * b).sum();
                let expected = if first == second { 1.0 } else { 0.0 };
                assert!(
                    (dot - expected).abs() <= ORTHONORMAL_TOLERANCE,
                    "a rigid warp carries an orthonormal rotation"
                );
            }
        }
        let determinant = det3(rotation);
        assert!(determinant > 0.0, "a rigid warp carries a proper rotation");
        Self::affine(rotation, translation)
    }

    pub fn rigid_fit(source: &[[f32; 3]], target: &[[f32; 3]]) -> Option<Self> {
        assert_eq!(
            source.len(),
            target.len(),
            "a rigid fit pairs every source point with a target point"
        );
        if source.len() < 3 {
            return None;
        }
        if source
            .iter()
            .chain(target)
            .any(|point| point.iter().any(|value| !value.is_finite()))
        {
            return None;
        }
        let centroid = |points: &[[f32; 3]]| {
            let count = points.len() as f64;
            [0, 1, 2].map(|axis| {
                points
                    .iter()
                    .map(|point| f64::from(point[axis]))
                    .sum::<f64>()
                    / count
            })
        };
        let source_centroid = centroid(source);
        let target_centroid = centroid(target);
        let centered = |points: &[[f32; 3]], center: [f64; 3]| {
            points
                .iter()
                .map(|point| [0, 1, 2].map(|axis| f64::from(point[axis]) - center[axis]))
                .collect::<Vec<[f64; 3]>>()
        };
        let moving = centered(source, source_centroid);
        let fixed = centered(target, target_centroid);
        if !spans_volume(&moving) || !spans_volume(&fixed) {
            return None;
        }
        let mut covariance = [[0.0f64; 3]; 3];
        for (from, to) in moving.iter().zip(&fixed) {
            for row in 0..3 {
                for column in 0..3 {
                    covariance[row][column] += from[row] * to[column];
                }
            }
        }
        let horn = horn_matrix(covariance);
        let (values, vectors) = jacobi(horn);
        let axis = (0..4).max_by(|&a, &b| {
            values[a]
                .partial_cmp(&values[b])
                .expect("eigenvalues of a finite covariance are ordered")
        })?;
        let quaternion = [0, 1, 2, 3].map(|row| vectors[row][axis]);
        let norm = quaternion
            .iter()
            .map(|value| value * value)
            .sum::<f64>()
            .sqrt();
        if norm <= 0.0 {
            return None;
        }
        let q = quaternion.map(|value| (value / norm) as f32);
        let rotation = quaternion_matrix(q);
        let rotated_centroid = apply_matrix(rotation, source_centroid.map(|v| v as f32));
        let offset = [0, 1, 2].map(|axis| target_centroid[axis] as f32 - rotated_centroid[axis]);
        Some(Self::rigid(rotation, offset))
    }

    pub fn sample(&self, point: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Shift(offset) => *offset,
            Self::Field(grid) => grid.sample(point),
            Self::Affine(matrix, offset) => {
                let mapped = apply_matrix(*matrix, point);
                [0, 1, 2].map(|axis| mapped[axis] + offset[axis] - point[axis])
            }
        }
    }

    pub fn placed(&self, point: [f32; 3]) -> [f32; 3] {
        let offset = self.sample(point);
        [0, 1, 2].map(|axis| point[axis] + offset[axis])
    }

    pub fn unplaced(&self, point: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Shift(offset) => [0, 1, 2].map(|axis| point[axis] - offset[axis]),
            Self::Field(_) => {
                let offset = self.sample(point);
                [0, 1, 2].map(|axis| point[axis] - offset[axis])
            }
            Self::Affine(matrix, offset) => {
                let inverse = invert3(*matrix)
                    .expect("a placed affine warp carries an invertible linear part");
                apply_matrix(inverse, [0, 1, 2].map(|axis| point[axis] - offset[axis]))
            }
        }
    }

    pub fn translation(&self) -> [f32; 3] {
        match self {
            Self::Shift(offset) => *offset,
            Self::Field(grid) => grid.translation(),
            Self::Affine(_, offset) => *offset,
        }
    }

    pub fn magnitude(&self) -> f32 {
        match self {
            Self::Shift(offset) => offset.iter().map(|value| value.abs()).fold(0.0, f32::max),
            Self::Field(grid) => grid.magnitude(),
            Self::Affine(_, _) => self.bound([0.0; 3], [1.0; 3]),
        }
    }

    pub fn bound(&self, low: [f32; 3], high: [f32; 3]) -> f32 {
        match self {
            Self::Shift(_) | Self::Field(_) => self.magnitude(),
            Self::Affine(_, _) => {
                let mut bound = 0.0f32;
                for corner in 0..8usize {
                    let point = [0, 1, 2].map(|axis| {
                        if (corner >> axis) & 1 == 1 {
                            high[axis]
                        } else {
                            low[axis]
                        }
                    });
                    let offset = self.sample(point);
                    bound = bound.max(offset.iter().map(|value| value.abs()).fold(0.0, f32::max));
                }
                bound
            }
        }
    }

    pub fn field_grid(&self) -> Option<&Grid> {
        match self {
            Self::Shift(_) | Self::Affine(_, _) => None,
            Self::Field(grid) => Some(grid),
        }
    }

    pub fn affine_parts(&self) -> Option<([[f32; 3]; 3], [f32; 3])> {
        match self {
            Self::Affine(matrix, offset) => Some((*matrix, *offset)),
            _ => None,
        }
    }

    pub fn deformed(&self) -> bool {
        matches!(self, Self::Field(_))
    }

    pub fn identity(&self) -> bool {
        match self {
            Self::Shift(offset) => *offset == [0.0; 3],
            Self::Field(_) => false,
            Self::Affine(matrix, offset) => *matrix == IDENTITY_MATRIX && *offset == [0.0; 3],
        }
    }

    pub fn added(&self, other: &Self) -> Self {
        match (self.identity(), other.identity()) {
            (true, _) => other.clone(),
            (_, true) => self.clone(),
            (false, false) => match (self, other) {
                (Self::Shift(left), Self::Shift(right)) => {
                    Self::Shift([0, 1, 2].map(|axis| left[axis] + right[axis]))
                }
                (Self::Field(grid), Self::Shift(offset))
                | (Self::Shift(offset), Self::Field(grid)) => {
                    Self::Field(Arc::new(grid.offset(*offset)))
                }
                (Self::Field(grid), Self::Field(other))
                    if grid.same_lattice(other)
                        && grid.interpolation() == other.interpolation() =>
                {
                    Self::Field(Arc::new(grid.combine(other, |left, right| {
                        [0, 1, 2].map(|axis| left[axis] + right[axis])
                    })))
                }
                (Self::Field(grid), Self::Field(_)) => Self::Field(Arc::new(
                    Grid::sampled(grid.dims(), grid.origin(), grid.step(), |point| {
                        let left = self.sample(point);
                        let right = other.sample(point);
                        [0, 1, 2].map(|axis| left[axis] + right[axis])
                    })
                    .interpolated(grid.interpolation()),
                )),
                (Self::Field(grid), Self::Affine(_, _))
                | (Self::Affine(_, _), Self::Field(grid)) => Self::Field(Arc::new(
                    Grid::sampled(grid.dims(), grid.origin(), grid.step(), |point| {
                        let left = self.sample(point);
                        let right = other.sample(point);
                        [0, 1, 2].map(|axis| left[axis] + right[axis])
                    })
                    .interpolated(grid.interpolation()),
                )),
                _ => {
                    let (left_matrix, left_offset) = self.linear_parts();
                    let (right_matrix, right_offset) = other.linear_parts();
                    let matrix = combine(left_matrix, right_matrix, 1.0);
                    let offset = [0, 1, 2].map(|axis| left_offset[axis] + right_offset[axis]);
                    Self::affine(matrix, offset)
                }
            },
        }
    }

    pub fn translated(&self, delta: [f32; 3]) -> Self {
        match self {
            Self::Shift(offset) => Self::Shift([0, 1, 2].map(|axis| offset[axis] + delta[axis])),
            Self::Field(grid) => Self::Field(Arc::new(grid.offset(delta))),
            Self::Affine(matrix, offset) => {
                Self::affine(*matrix, [0, 1, 2].map(|axis| offset[axis] + delta[axis]))
            }
        }
    }

    pub fn anchored(&self, anchor: &Self) -> Self {
        if anchor.identity() {
            return self.clone();
        }
        if self == anchor {
            return Self::IDENTITY;
        }
        match self {
            Self::Field(grid) => Self::Field(Arc::new(
                Grid::sampled(grid.dims(), grid.origin(), grid.step(), |point| {
                    let placed = self.placed(anchor.unplaced(point));
                    [0, 1, 2].map(|axis| placed[axis] - point[axis])
                })
                .interpolated(grid.interpolation()),
            )),
            Self::Shift(_) | Self::Affine(_, _) => match anchor {
                Self::Field(_) => self.relative_to(anchor),
                Self::Shift(_) | Self::Affine(_, _) => {
                    let (matrix, offset) = self.linear_parts();
                    let (anchor_matrix, anchor_offset) = anchor.linear_parts();
                    let inverse = invert3(anchor_matrix)
                        .expect("an anchored affine warp carries an invertible matrix");
                    let combined = multiply(matrix, inverse);
                    let placed = apply_matrix(combined, anchor_offset);
                    Self::affine(combined, [0, 1, 2].map(|axis| offset[axis] - placed[axis]))
                }
            },
        }
    }

    pub fn relative_to(&self, reference: &Self) -> Self {
        match (self, reference) {
            (Self::Shift(offset), Self::Shift(anchor)) => {
                Self::Shift([0, 1, 2].map(|axis| offset[axis] - anchor[axis]))
            }
            (Self::Field(grid), Self::Shift(anchor)) => {
                Self::Field(Arc::new(grid.offset([0, 1, 2].map(|axis| -anchor[axis]))))
            }
            (Self::Shift(offset), Self::Field(anchor)) => Self::Field(Arc::new(
                anchor.map(|value| [0, 1, 2].map(|axis| offset[axis] - value[axis])),
            )),
            (Self::Field(grid), Self::Field(anchor))
                if grid.same_lattice(anchor) && grid.interpolation() == anchor.interpolation() =>
            {
                Self::Field(Arc::new(grid.combine(anchor, |value, anchored| {
                    [0, 1, 2].map(|axis| value[axis] - anchored[axis])
                })))
            }
            (Self::Field(grid), Self::Field(_)) => Self::Field(Arc::new(
                Grid::sampled(grid.dims(), grid.origin(), grid.step(), |point| {
                    let value = self.sample(point);
                    let anchored = reference.sample(point);
                    [0, 1, 2].map(|axis| value[axis] - anchored[axis])
                })
                .interpolated(grid.interpolation()),
            )),
            (Self::Field(grid), Self::Affine(_, _)) => Self::Field(Arc::new(
                Grid::sampled(grid.dims(), grid.origin(), grid.step(), |point| {
                    let value = self.sample(point);
                    let anchored = reference.sample(point);
                    [0, 1, 2].map(|axis| value[axis] - anchored[axis])
                })
                .interpolated(grid.interpolation()),
            )),
            (Self::Affine(_, _), Self::Field(anchor)) => Self::Field(Arc::new(
                Grid::sampled(anchor.dims(), anchor.origin(), anchor.step(), |point| {
                    let value = self.sample(point);
                    let anchored = reference.sample(point);
                    [0, 1, 2].map(|axis| value[axis] - anchored[axis])
                })
                .interpolated(anchor.interpolation()),
            )),
            _ => {
                let (left_matrix, left_offset) = self.linear_parts();
                let (right_matrix, right_offset) = reference.linear_parts();
                let matrix = combine(left_matrix, right_matrix, -1.0);
                let offset = [0, 1, 2].map(|axis| left_offset[axis] - right_offset[axis]);
                Self::affine(matrix, offset)
            }
        }
    }

    pub fn digest(&self) -> u64 {
        match self {
            Self::Shift(offset) => {
                let mut digest = mix(DIGEST_BASIS, 0);
                for value in offset {
                    digest = mix(digest, u64::from(value.to_bits()));
                }
                digest
            }
            Self::Field(grid) => mix(DIGEST_BASIS, grid.digest()),
            Self::Affine(matrix, offset) => {
                let mut digest = mix(DIGEST_BASIS, 2);
                for row in matrix.iter().flatten().chain(offset.iter()) {
                    digest = mix(digest, u64::from(row.to_bits()));
                }
                digest
            }
        }
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        match self {
            Self::Shift(offset) => Self::Shift(stretch.dot(*offset)),
            Self::Field(grid) => Self::Field(Arc::new(grid.scaled(stretch))),
            Self::Affine(matrix, offset) => {
                let factors = stretch.axes();
                let matrix = [0, 1, 2].map(|row| {
                    [0, 1, 2].map(|column| factors[row] * matrix[row][column] / factors[column])
                });
                Self::affine(matrix, stretch.dot(*offset))
            }
        }
    }

    fn linear_parts(&self) -> ([[f32; 3]; 3], [f32; 3]) {
        match self {
            Self::Shift(offset) => (IDENTITY_MATRIX, *offset),
            Self::Affine(matrix, offset) => (*matrix, *offset),
            Self::Field(_) => unreachable!("a displacement field carries no affine parts"),
        }
    }
}

impl PartialEq for Warp {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Shift(left), Self::Shift(right)) => left == right,
            (Self::Field(left), Self::Field(right)) => left == right,
            (Self::Affine(left_matrix, left_offset), Self::Affine(right_matrix, right_offset)) => {
                left_matrix == right_matrix && left_offset == right_offset
            }
            _ => false,
        }
    }
}

fn combine(left: [[f32; 3]; 3], right: [[f32; 3]; 3], sign: f32) -> [[f32; 3]; 3] {
    [0, 1, 2].map(|row| {
        [0, 1, 2].map(|column| {
            let identity = if row == column { sign } else { 0.0 };
            left[row][column] + sign * right[row][column] - identity
        })
    })
}

fn apply_matrix(matrix: [[f32; 3]; 3], point: [f32; 3]) -> [f32; 3] {
    matrix.map(|row| row[0] * point[0] + row[1] * point[1] + row[2] * point[2])
}

fn multiply(left: [[f32; 3]; 3], right: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    [0, 1, 2].map(|row| {
        [0, 1, 2].map(|column| {
            (0..3)
                .map(|inner| left[row][inner] * right[inner][column])
                .sum()
        })
    })
}

fn invert3(matrix: [[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let determinant = det3(matrix);
    if !determinant.is_finite() || determinant.abs() <= 1.0e-12 {
        return None;
    }
    let cofactor = |row: usize, column: usize| {
        let rows = [0, 1, 2]
            .into_iter()
            .filter(|value| *value != row)
            .collect::<Vec<_>>();
        let columns = [0, 1, 2]
            .into_iter()
            .filter(|value| *value != column)
            .collect::<Vec<_>>();
        let minor = matrix[rows[0]][columns[0]] * matrix[rows[1]][columns[1]]
            - matrix[rows[0]][columns[1]] * matrix[rows[1]][columns[0]];
        if (row + column).is_multiple_of(2) {
            minor
        } else {
            -minor
        }
    };
    let transposed = [0, 1, 2].map(|row| [0, 1, 2].map(|column| cofactor(column, row)));
    Some(transposed.map(|row| row.map(|value| value / determinant)))
}

fn det3(matrix: [[f32; 3]; 3]) -> f32 {
    matrix[0][0] * (matrix[1][1] * matrix[2][2] - matrix[1][2] * matrix[2][1])
        - matrix[0][1] * (matrix[1][0] * matrix[2][2] - matrix[1][2] * matrix[2][0])
        + matrix[0][2] * (matrix[1][0] * matrix[2][1] - matrix[1][1] * matrix[2][0])
}

fn quaternion_matrix(q: [f32; 4]) -> [[f32; 3]; 3] {
    let (w, x, y, z) = (q[0], q[1], q[2], q[3]);
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

fn horn_matrix(covariance: [[f64; 3]; 3]) -> [[f64; 4]; 4] {
    let (sxx, sxy, sxz) = (covariance[0][0], covariance[0][1], covariance[0][2]);
    let (syx, syy, syz) = (covariance[1][0], covariance[1][1], covariance[1][2]);
    let (szx, szy, szz) = (covariance[2][0], covariance[2][1], covariance[2][2]);
    [
        [sxx + syy + szz, syz - szy, szx - sxz, sxy - syx],
        [syz - szy, sxx - syy - szz, sxy + syx, szx + sxz],
        [szx - sxz, sxy + syx, -sxx + syy - szz, syz + szy],
        [sxy - syx, szx + sxz, syz + szy, -sxx - syy + szz],
    ]
}

fn spans_volume(points: &[[f64; 3]]) -> bool {
    let mut covariance = [[0.0f64; 3]; 3];
    for point in points {
        for row in 0..3 {
            for column in 0..3 {
                covariance[row][column] += point[row] * point[column];
            }
        }
    }
    let (values, _) = jacobi(covariance);
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| {
        b.partial_cmp(a)
            .expect("covariance eigenvalues are ordered")
    });
    sorted[0] > 0.0 && sorted[1] > sorted[0] * 1.0e-9
}

fn rotate_columns<const N: usize>(matrix: &mut [[f64; N]; N], p: usize, q: usize, c: f64, s: f64) {
    for row in matrix.iter_mut() {
        let akp = row[p];
        let akq = row[q];
        row[p] = c * akp - s * akq;
        row[q] = s * akp + c * akq;
    }
}

fn rotate_rows<const N: usize>(matrix: &mut [[f64; N]; N], p: usize, q: usize, c: f64, s: f64) {
    let (upper, lower) = matrix.split_at_mut(q);
    let (row_p, row_q) = (&mut upper[p], &mut lower[0]);
    for (apk, aqk) in row_p.iter_mut().zip(row_q.iter_mut()) {
        let (held_p, held_q) = (*apk, *aqk);
        *apk = c * held_p - s * held_q;
        *aqk = s * held_p + c * held_q;
    }
}

pub fn symmetric_eigen<const N: usize>(input: [[f64; N]; N]) -> ([f64; N], [[f64; N]; N]) {
    jacobi(input)
}

fn jacobi<const N: usize>(input: [[f64; N]; N]) -> ([f64; N], [[f64; N]; N]) {
    let mut matrix = input;
    let mut vectors = [[0.0f64; N]; N];
    for (slot, row) in vectors.iter_mut().enumerate() {
        row[slot] = 1.0;
    }
    for _ in 0..100 {
        let mut largest = (0.0f64, 0usize, 0usize);
        for (p, row) in matrix.iter().enumerate() {
            for (q, value) in row.iter().enumerate().skip(p + 1) {
                if value.abs() > largest.0 {
                    largest = (value.abs(), p, q);
                }
            }
        }
        if largest.0 < 1.0e-12 {
            break;
        }
        let (_, p, q) = largest;
        let app = matrix[p][p];
        let aqq = matrix[q][q];
        let apq = matrix[p][q];
        let tau = (aqq - app) / (2.0 * apq);
        let sign = if tau >= 0.0 { 1.0 } else { -1.0 };
        let t = sign / (tau.abs() + (1.0 + tau * tau).sqrt());
        let c = 1.0 / (1.0 + t * t).sqrt();
        let s = t * c;
        rotate_columns(&mut matrix, p, q, c, s);
        rotate_rows(&mut matrix, p, q, c, s);
        rotate_columns(&mut vectors, p, q, c, s);
    }
    let values = std::array::from_fn(|slot| matrix[slot][slot]);
    (values, vectors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_volume::Stretch;

    fn rotation_z(degrees: f32) -> [[f32; 3]; 3] {
        let radians = degrees.to_radians();
        let (sin, cos) = radians.sin_cos();
        [[cos, -sin, 0.0], [sin, cos, 0.0], [0.0, 0.0, 1.0]]
    }

    #[test]
    fn fields_with_different_interpolations_resample_instead_of_combining() {
        use crate::grid::Interpolation;
        let lattice = ([2, 1, 1], [0.0; 3], [1.0; 3]);
        let linear = Warp::field(
            Grid::new(lattice.0, lattice.1, lattice.2, vec![[0.0; 3], [0.0; 3]])
                .interpolated(Interpolation::Linear),
        );
        let nearest = Warp::field(
            Grid::new(
                lattice.0,
                lattice.1,
                lattice.2,
                vec![[0.0; 3], [10.0, 0.0, 0.0]],
            )
            .interpolated(Interpolation::Nearest),
        );
        let added = linear.added(&nearest);
        assert_eq!(
            added
                .field_grid()
                .expect("a resampled field")
                .interpolation(),
            Interpolation::Linear
        );
        assert_eq!(added.sample([0.0, 0.0, 0.0]), [0.0; 3]);
        assert_eq!(added.sample([1.0, 0.0, 0.0]), [10.0, 0.0, 0.0]);
        let relative = nearest.relative_to(&linear);
        assert_eq!(
            relative
                .field_grid()
                .expect("a resampled field")
                .interpolation(),
            Interpolation::Nearest
        );
        assert_eq!(relative.sample([1.0, 0.0, 0.0]), [10.0, 0.0, 0.0]);
    }

    #[test]
    fn unplaced_undoes_rotated_and_shifted_placements() {
        let rigid = Warp::rigid(rotation_z(37.0), [4.0, -5.0, 6.0]);
        let point = [10.0, -2.0, 3.5];
        let placed = rigid.placed(point);
        let back = rigid.unplaced(placed);
        assert!(
            (0..3).all(|axis| (back[axis] - point[axis]).abs() < 1.0e-4),
            "the unplaced point {back:?} lands on the source {point:?}"
        );
        let shift = Warp::shift([1.5, -2.0, 0.25]);
        let moved = shift.placed(point);
        assert_eq!(shift.unplaced(moved), point);
    }

    #[test]
    fn anchored_references_follow_rotated_frames() {
        let anchor = Warp::rigid(rotation_z(25.0), [2.0, -1.0, 0.5]);
        let shifted = Warp::rigid(rotation_z(-15.0), [-4.0, 3.0, 1.0]);
        let rebased = shifted.anchored(&anchor);
        let point = [6.0, -3.0, 2.5];
        let old = anchor.unplaced(point);
        let expected = shifted.placed(old);
        let actual = rebased.placed(point);
        assert!(
            (0..3).all(|axis| (actual[axis] - expected[axis]).abs() < 1.0e-4),
            "the anchored warp maps new reference {point:?} to {actual:?} instead of {expected:?}"
        );
        assert!(anchor.anchored(&anchor).identity());
        let shifted_back = Warp::shift([1.0, 2.0, 3.0]).anchored(&Warp::shift([0.5, -1.0, 2.0]));
        assert_eq!(shifted_back, Warp::shift([0.5, 3.0, 1.0]));
    }

    #[test]
    fn an_affine_identity_collapses_to_a_shift() {
        assert_eq!(
            Warp::affine(IDENTITY_MATRIX, [1.0, 2.0, 3.0]),
            Warp::shift([1.0, 2.0, 3.0])
        );
        assert!(Warp::rigid(IDENTITY_MATRIX, [0.0; 3]).identity());
    }

    #[test]
    #[should_panic(expected = "proper rotation")]
    fn a_reflection_is_not_a_rigid_warp() {
        Warp::rigid(
            [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [0.0; 3],
        );
    }

    #[test]
    fn an_affine_sample_places_points_by_its_matrix() {
        let warp = Warp::rigid(rotation_z(90.0), [10.0, 0.0, 0.0]);
        let placed = warp.placed([1.0, 0.0, 5.0]);
        assert!((placed[0] - 10.0).abs() < 1.0e-5, "{placed:?}");
        assert!((placed[1] - 1.0).abs() < 1.0e-5, "{placed:?}");
        assert!((placed[2] - 5.0).abs() < 1.0e-5, "{placed:?}");
    }

    #[test]
    fn affine_algebra_matches_pointwise_offsets() {
        let first = Warp::rigid(rotation_z(30.0), [1.0, 2.0, 3.0]);
        let second = Warp::affine(
            [[1.0, 0.5, 0.0], [0.0, 1.0, 0.25], [0.0, 0.0, 1.0]],
            [-2.0, 0.5, 1.0],
        );
        let point = [3.0, -4.0, 2.0];
        let added = first.added(&second);
        let expected = [0, 1, 2].map(|axis| first.sample(point)[axis] + second.sample(point)[axis]);
        let held = added.sample(point);
        for axis in 0..3 {
            assert!(
                (held[axis] - expected[axis]).abs() < 1.0e-5,
                "{held:?} {expected:?}"
            );
        }
        let relative = added.relative_to(&second);
        let held = relative.sample(point);
        let expected = first.sample(point);
        for axis in 0..3 {
            assert!(
                (held[axis] - expected[axis]).abs() < 1.0e-5,
                "{held:?} {expected:?}"
            );
        }
        let scaled = first.scaled(Stretch::new(2.0, 1.0, 0.5));
        let (matrix, offset) = scaled.affine_parts().expect("a scaled rigid stays affine");
        let placed = Warp::rigid(rotation_z(30.0), [1.0, 2.0, 3.0]).placed(point);
        let stretched = [placed[0] * 2.0, placed[1], placed[2] * 0.5];
        let unplaced = [point[0] * 2.0, point[1], point[2] * 0.5];
        let expected = [0, 1, 2].map(|axis| stretched[axis] - unplaced[axis]);
        let held = [0, 1, 2].map(|axis| {
            matrix[axis][0] * unplaced[0]
                + matrix[axis][1] * unplaced[1]
                + matrix[axis][2] * unplaced[2]
                + offset[axis]
                - unplaced[axis]
        });
        for axis in 0..3 {
            assert!(
                (held[axis] - expected[axis]).abs() < 1.0e-4,
                "{held:?} {expected:?}"
            );
        }
    }

    #[test]
    fn a_rigid_fit_recovers_a_known_rotation() {
        let source = [
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [0.0, 10.0, 0.0],
            [0.0, 0.0, 10.0],
            [5.0, 7.0, 3.0],
            [-4.0, 2.0, 8.0],
        ];
        let rotation = rotation_z(35.0);
        let target = source
            .iter()
            .map(|point| {
                let placed = apply_matrix(rotation, *point);
                [placed[0] + 3.0, placed[1] - 2.0, placed[2] + 7.5]
            })
            .collect::<Vec<_>>();
        let warp = Warp::rigid_fit(&source, &target).expect("the points span a volume");
        for (from, to) in source.iter().zip(&target) {
            let placed = warp.placed(*from);
            for axis in 0..3 {
                assert!(
                    (placed[axis] - to[axis]).abs() < 1.0e-3,
                    "{placed:?} != {to:?}"
                );
            }
        }
    }

    #[test]
    fn a_rigid_fit_refuses_collinear_points() {
        let source = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
        ];
        let target = source.map(|point| [point[0] + 5.0, point[1], point[2]]);
        assert!(Warp::rigid_fit(&source, &target).is_none());
    }

    #[test]
    fn an_inverse_round_trips_every_placed_point() {
        let warp = Warp::rotated([1.0, 2.0, 3.0], 37.0, [4.0, -5.0, 6.0]);
        let inverse = warp.inverted().expect("a rigid warp inverts");
        for point in [[0.0, 0.0, 0.0], [3.0, -4.0, 2.0], [10.5, 7.25, -1.5]] {
            let placed = warp.placed(point);
            let back = inverse.placed(placed);
            for axis in 0..3 {
                assert!(
                    (back[axis] - point[axis]).abs() < 1.0e-4,
                    "the inverse returns {point:?} from {placed:?}: got {back:?}"
                );
            }
        }
        let shifted = Warp::shift([1.0, 2.0, 3.0]);
        assert_eq!(
            shifted
                .inverted()
                .expect("a shift inverts")
                .placed([10.0, 0.0, 0.0]),
            [9.0, -2.0, -3.0]
        );
    }

    #[test]
    fn a_singular_affine_has_no_inverse() {
        let warp = Warp::affine(
            [[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            [0.0; 3],
        );
        assert!(warp.inverted().is_none(), "a flattened warp cannot invert");
    }

    #[test]
    fn a_half_turn_about_an_axis_flips_the_other_two() {
        let warp = Warp::rotated([2.0, 0.0, 0.0], 180.0, [0.0; 3]);
        let flipped = warp.placed([1.0, 2.0, 3.0]);
        assert!(
            (flipped[0] - 1.0).abs() < 1.0e-6
                && (flipped[1] + 2.0).abs() < 1.0e-6
                && (flipped[2] + 3.0).abs() < 1.0e-6,
            "a half turn about x flips y and z: {flipped:?}"
        );
        let quarter = Warp::rotated([0.0, 0.0, 5.0], 90.0, [0.0; 3]);
        let placed = quarter.placed([1.0, 0.0, 0.0]);
        assert!(
            placed[0].abs() < 1.0e-6
                && (placed[1] - 1.0).abs() < 1.0e-6
                && placed[2].abs() < 1.0e-6,
            "a quarter turn about z sends x to y: {placed:?}"
        );
    }

    #[test]
    #[should_panic(expected = "finite axis")]
    fn a_rotation_without_an_axis_is_rejected() {
        let _ = Warp::rotated([0.0, 0.0, 0.0], 45.0, [0.0; 3]);
    }

    #[test]
    fn an_affine_bound_covers_its_box_extremes() {
        let warp = Warp::rigid(rotation_z(90.0), [0.0; 3]);
        let bound = warp.bound([0.0, 0.0, 0.0], [10.0, 10.0, 10.0]);
        assert!(bound >= 10.0, "{bound}");
        assert_eq!(warp.bound([0.0; 3], [1.0; 3]), warp.magnitude());
    }
}
