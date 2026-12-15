use std::sync::Arc;

use grana_volume::Stretch;
use serde::{Deserialize, Serialize};

const LIMIT: f32 = 1_048_576.0;
const SINC_TAPS: [i64; 6] = [-2, -1, 0, 1, 2, 3];
const SINC_RADIUS: f32 = 3.0;
const SINC_BOUND: f32 = 4.0;
const DIGEST: u64 = 0xcbf2_9ce4_8422_2325;
const DIGEST_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Interpolation {
    #[default]
    Linear,
    Nearest,
    #[serde(rename = "bspline-cubic")]
    CubicBspline,
    #[serde(rename = "windowed-sinc")]
    WindowedSinc,
}

impl Interpolation {
    pub fn code(self) -> u8 {
        match self {
            Self::Linear => 0,
            Self::Nearest => 1,
            Self::CubicBspline => 2,
            Self::WindowedSinc => 3,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Linear),
            1 => Some(Self::Nearest),
            2 => Some(Self::CubicBspline),
            3 => Some(Self::WindowedSinc),
            _ => None,
        }
    }

    pub fn is_linear(&self) -> bool {
        *self == Self::Linear
    }
}

#[derive(Clone, Debug)]
pub struct Grid {
    dims: [u32; 3],
    origin: [f32; 3],
    step: [f32; 3],
    values: Arc<[[f32; 3]]>,
    coefficients: Option<Arc<[[f32; 3]]>>,
    interpolation: Interpolation,
}

impl Grid {
    pub fn new(dims: [u32; 3], origin: [f32; 3], step: [f32; 3], values: Vec<[f32; 3]>) -> Self {
        assert!(
            dims.iter().all(|axis| *axis > 0),
            "a displacement grid spans at least one node per axis"
        );
        assert!(
            origin
                .iter()
                .all(|value| value.is_finite() && value.abs() <= LIMIT),
            "a displacement grid starts at a finite world point"
        );
        assert!(
            step.iter().all(|value| value.is_finite() && *value != 0.0),
            "a displacement grid steps by a nonzero world distance"
        );
        assert_eq!(
            values.len(),
            (dims[0] * dims[1] * dims[2]) as usize,
            "a displacement grid holds one offset per node"
        );
        assert!(
            values
                .iter()
                .flatten()
                .all(|value| value.is_finite() && value.abs() <= LIMIT),
            "a displacement grid holds finite offsets"
        );
        Self {
            dims,
            origin,
            step,
            values: values.into(),
            coefficients: None,
            interpolation: Interpolation::Linear,
        }
    }

    pub fn interpolation(&self) -> Interpolation {
        self.interpolation
    }

    pub fn interpolated(mut self, interpolation: Interpolation) -> Self {
        self.coefficients = match interpolation {
            Interpolation::CubicBspline => Some(Arc::from(prefilter(self.dims, &self.values))),
            _ => None,
        };
        self.interpolation = interpolation;
        self
    }

    pub fn sampled(
        dims: [u32; 3],
        origin: [f32; 3],
        step: [f32; 3],
        sample: impl Fn([f32; 3]) -> [f32; 3],
    ) -> Self {
        let mut values = Vec::with_capacity((dims[0] * dims[1] * dims[2]) as usize);
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    values.push(sample([
                        origin[0] + x as f32 * step[0],
                        origin[1] + y as f32 * step[1],
                        origin[2] + z as f32 * step[2],
                    ]));
                }
            }
        }
        Self::new(dims, origin, step, values)
    }

    pub fn dims(&self) -> [u32; 3] {
        self.dims
    }

    pub fn origin(&self) -> [f32; 3] {
        self.origin
    }

    pub fn step(&self) -> [f32; 3] {
        self.step
    }

    pub fn values(&self) -> &[[f32; 3]] {
        &self.values
    }

    pub fn sample(&self, point: [f32; 3]) -> [f32; 3] {
        let local = [0, 1, 2].map(|axis| {
            let position = (point[axis] - self.origin[axis]) / self.step[axis];
            position.clamp(0.0, (self.dims[axis] - 1) as f32)
        });
        if self.interpolation == Interpolation::Nearest {
            let index = [0, 1, 2]
                .map(|axis| local[axis].round().clamp(0.0, (self.dims[axis] - 1) as f32) as u32);
            return self.values
                [(index[0] + self.dims[0] * (index[1] + self.dims[1] * index[2])) as usize];
        }
        if self.interpolation == Interpolation::CubicBspline {
            let coefficients = self
                .coefficients
                .as_ref()
                .expect("a cubic grid carries its prefiltered coefficients");
            let taps = [0, 1, 2].map(|axis| {
                let base = local[axis].floor() as i64;
                let t = local[axis] - base as f32;
                let t2 = t * t;
                let t3 = t2 * t;
                let one_minus = 1.0 - t;
                let weights = [
                    one_minus * one_minus * one_minus / 6.0,
                    (3.0 * t3 - 6.0 * t2 + 4.0) / 6.0,
                    (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0) / 6.0,
                    t3 / 6.0,
                ];
                (base, weights)
            });
            let mut sum = [0.0f32; 3];
            for corner in 0..64usize {
                let mut factor = 1.0f32;
                let mut index = [0u32; 3];
                for axis in 0..3 {
                    let tap = (corner >> (2 * axis)) & 3;
                    factor *= taps[axis].1[tap];
                    index[axis] = mirrored(taps[axis].0 + tap as i64 - 1, self.dims[axis]);
                }
                if factor == 0.0 {
                    continue;
                }
                let value = coefficients
                    [(index[0] + self.dims[0] * (index[1] + self.dims[1] * index[2])) as usize];
                for (slot, component) in sum.iter_mut().zip(value) {
                    *slot += component * factor;
                }
            }
            return sum;
        }
        if self.interpolation == Interpolation::WindowedSinc {
            let taps = [0, 1, 2].map(|axis| {
                let base = local[axis].floor() as i64;
                let weights = SINC_TAPS.map(|tap| lanczos(local[axis] - (base + tap) as f32));
                (base, weights)
            });
            let norm = taps
                .iter()
                .map(|(_, weights)| weights.iter().sum::<f32>())
                .product::<f32>();
            let mut sum = [0.0f32; 3];
            for corner in 0..216usize {
                let mut factor = 1.0f32;
                let mut index = [0u32; 3];
                for axis in 0..3 {
                    let tap = (corner / 6usize.pow(axis as u32)) % 6;
                    factor *= taps[axis].1[tap];
                    index[axis] = mirrored(taps[axis].0 + SINC_TAPS[tap], self.dims[axis]);
                }
                if factor == 0.0 {
                    continue;
                }
                let value = self.values
                    [(index[0] + self.dims[0] * (index[1] + self.dims[1] * index[2])) as usize];
                for (slot, component) in sum.iter_mut().zip(value) {
                    *slot += component * factor;
                }
            }
            return sum.map(|value| value / norm);
        }
        let low = local.map(|value| value.floor() as u32);
        let high = [0, 1, 2].map(|axis| (low[axis] + 1).min(self.dims[axis] - 1));
        let weight = [0, 1, 2].map(|axis| local[axis] - low[axis] as f32);
        let node = |corner: usize| {
            [
                if corner & 1 == 0 { low[0] } else { high[0] },
                if corner & 2 == 0 { low[1] } else { high[1] },
                if corner & 4 == 0 { low[2] } else { high[2] },
            ]
        };
        let mut sum = [0.0f32; 3];
        for corner in 0..8usize {
            let mut factor = 1.0f32;
            for (axis, component) in weight.iter().enumerate() {
                factor *= if (corner >> axis) & 1 == 1 {
                    *component
                } else {
                    1.0 - *component
                };
            }
            if factor == 0.0 {
                continue;
            }
            let index = node(corner);
            let value = self.values
                [(index[0] + self.dims[0] * (index[1] + self.dims[1] * index[2])) as usize];
            for (sum, component) in sum.iter_mut().zip(value) {
                *sum += component * factor;
            }
        }
        sum
    }

    pub fn magnitude(&self) -> f32 {
        let values: &[[f32; 3]] = match self.interpolation {
            Interpolation::CubicBspline => self
                .coefficients
                .as_ref()
                .expect("a cubic grid carries its prefiltered coefficients"),
            Interpolation::Linear | Interpolation::Nearest | Interpolation::WindowedSinc => {
                &self.values
            }
        };
        let peak = values
            .iter()
            .flatten()
            .map(|value| value.abs())
            .fold(0.0, f32::max);
        if self.interpolation == Interpolation::WindowedSinc {
            peak * SINC_BOUND
        } else {
            peak
        }
    }

    pub fn translation(&self) -> [f32; 3] {
        let count = self.values.len() as f64;
        let mut sum = [0.0f64; 3];
        for value in self.values.iter() {
            for axis in 0..3 {
                sum[axis] += f64::from(value[axis]);
            }
        }
        sum.map(|value| (value / count) as f32)
    }

    pub fn offset(&self, delta: [f32; 3]) -> Self {
        let values = self
            .values
            .iter()
            .map(|value| [0, 1, 2].map(|axis| value[axis] + delta[axis]))
            .collect();
        Self::new(self.dims, self.origin, self.step, values).interpolated(self.interpolation)
    }

    pub fn map(&self, transform: impl Fn([f32; 3]) -> [f32; 3]) -> Self {
        let values = self.values.iter().map(|value| transform(*value)).collect();
        Self::new(self.dims, self.origin, self.step, values).interpolated(self.interpolation)
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        Self::new(
            self.dims,
            stretch.dot(self.origin),
            stretch.dot(self.step),
            self.values
                .iter()
                .map(|value| stretch.dot(*value))
                .collect(),
        )
        .interpolated(self.interpolation)
    }

    pub fn combine(&self, other: &Self, blend: impl Fn([f32; 3], [f32; 3]) -> [f32; 3]) -> Self {
        assert!(
            self.same_lattice(other),
            "a displacement grid combines with a grid of its own lattice"
        );
        assert_eq!(
            self.interpolation, other.interpolation,
            "a displacement grid combines with a grid of its own interpolation"
        );
        let values = self
            .values
            .iter()
            .zip(other.values.iter())
            .map(|(left, right)| blend(*left, *right))
            .collect();
        Self::new(self.dims, self.origin, self.step, values).interpolated(self.interpolation)
    }

    pub fn same_lattice(&self, other: &Self) -> bool {
        self.dims == other.dims
            && self.origin == other.origin
            && self.step == other.step
            && self.interpolation == other.interpolation
    }

    pub fn digest(&self) -> u64 {
        let mut digest = DIGEST;
        if self.interpolation != Interpolation::Linear {
            digest = mix(digest, u64::from(self.interpolation.code()));
        }
        for axis in 0..3 {
            digest = mix(digest, u64::from(self.dims[axis]));
            digest = mix(digest, u64::from(self.origin[axis].to_bits()));
            digest = mix(digest, u64::from(self.step[axis].to_bits()));
        }
        for value in self.values.iter() {
            for component in value {
                digest = mix(digest, u64::from(component.to_bits()));
            }
        }
        digest
    }
}

impl PartialEq for Grid {
    fn eq(&self, other: &Self) -> bool {
        self.dims == other.dims
            && self.origin == other.origin
            && self.step == other.step
            && self.values == other.values
            && self.interpolation == other.interpolation
    }
}

fn lanczos(distance: f32) -> f32 {
    if distance.abs() >= SINC_RADIUS {
        return 0.0;
    }
    if distance == 0.0 {
        return 1.0;
    }
    let scaled = std::f32::consts::PI * distance;
    let reduced = scaled / SINC_RADIUS;
    (scaled.sin() / scaled) * (reduced.sin() / reduced)
}

fn mirrored(index: i64, extent: u32) -> u32 {
    let extent = i64::from(extent);
    if extent <= 1 {
        return 0;
    }
    if (0..extent).contains(&index) {
        return u32::try_from(index).expect("an in-range index fits the grid");
    }
    let period = 2 * extent - 2;
    let folded = index.rem_euclid(period);
    u32::try_from(if folded >= extent {
        period - folded
    } else {
        folded
    })
    .expect("a mirrored index stays inside the grid")
}

fn prefilter(dims: [u32; 3], values: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let mut coefficients: Vec<[f64; 3]> = values.iter().map(|value| value.map(f64::from)).collect();
    for axis in 0..3 {
        let extent = dims[axis] as usize;
        if extent <= 1 {
            continue;
        }
        let stride = [1usize, dims[0] as usize, (dims[0] * dims[1]) as usize][axis];
        let lines = coefficients.len() / extent;
        for line in 0..lines {
            let start = (line / stride) * stride * extent + (line % stride);
            for component in 0..3 {
                let samples: Vec<f64> = (0..extent)
                    .map(|at| coefficients[start + at * stride][component])
                    .collect();
                let solved = solve_bspline(&samples);
                for (at, value) in solved.iter().enumerate() {
                    coefficients[start + at * stride][component] = *value;
                }
            }
        }
    }
    coefficients
        .into_iter()
        .map(|value| value.map(|component| component as f32))
        .collect()
}

fn solve_bspline(samples: &[f64]) -> Vec<f64> {
    let extent = samples.len();
    if extent == 1 {
        return samples.to_vec();
    }
    let mut upper = vec![0.0f64; extent];
    let mut diagonal = vec![4.0f64; extent];
    let mut lower = vec![0.0f64; extent];
    let mut right: Vec<f64> = samples.iter().map(|value| 6.0 * value).collect();
    upper[0] = 2.0;
    for at in 1..extent {
        lower[at] = 1.0;
        upper[at] = 1.0;
    }
    lower[extent - 1] = 2.0;
    upper[extent - 1] = 0.0;
    for at in 1..extent {
        let factor = lower[at] / diagonal[at - 1];
        diagonal[at] -= factor * upper[at - 1];
        right[at] -= factor * right[at - 1];
    }
    let mut solved = vec![0.0f64; extent];
    solved[extent - 1] = right[extent - 1] / diagonal[extent - 1];
    for at in (0..extent - 1).rev() {
        solved[at] = (right[at] - upper[at] * solved[at + 1]) / diagonal[at];
    }
    solved
}

pub(crate) fn mix(digest: u64, value: u64) -> u64 {
    (digest ^ value).wrapping_mul(DIGEST_PRIME)
}

pub(crate) const DIGEST_BASIS: u64 = DIGEST;

#[cfg(test)]
mod tests {
    use super::{Grid, Interpolation};

    fn ramp() -> Grid {
        Grid::new(
            [2, 1, 1],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
        )
    }

    #[test]
    fn a_linear_grid_blends_between_its_nodes() {
        assert_eq!(ramp().sample([0.5, 0.0, 0.0]), [5.0, 0.0, 0.0]);
    }

    #[test]
    fn a_nearest_grid_reads_the_closest_node() {
        let grid = ramp().interpolated(Interpolation::Nearest);
        assert_eq!(grid.sample([0.49, 0.0, 0.0]), [0.0, 0.0, 0.0]);
        assert_eq!(grid.sample([0.5, 0.0, 0.0]), [10.0, 0.0, 0.0]);
        assert_eq!(grid.sample([9.0, 0.0, 0.0]), [10.0, 0.0, 0.0]);
    }

    #[test]
    fn interpolation_participates_in_equality_and_digest() {
        let linear = ramp();
        let nearest = ramp().interpolated(Interpolation::Nearest);
        assert_ne!(linear, nearest);
        assert_ne!(linear.digest(), nearest.digest());
        assert_eq!(
            nearest.offset([1.0, 0.0, 0.0]).interpolation(),
            Interpolation::Nearest
        );
        assert_eq!(Interpolation::from_code(1), Some(Interpolation::Nearest));
        assert_eq!(
            Interpolation::from_code(2),
            Some(Interpolation::CubicBspline)
        );
        assert_eq!(
            Interpolation::from_code(3),
            Some(Interpolation::WindowedSinc)
        );
        assert_eq!(Interpolation::from_code(4), None);
    }

    fn dense_bspline(samples: &[f64], at: f64) -> f64 {
        let extent = samples.len();
        let mut matrix = vec![vec![0.0f64; extent + 1]; extent];
        let mirror = |index: i64, extent: usize| -> usize {
            if extent <= 1 {
                return 0;
            }
            let period = 2 * extent as i64 - 2;
            let folded = index.rem_euclid(period);
            usize::try_from(if folded >= extent as i64 {
                period - folded
            } else {
                folded
            })
            .expect("an in-range index")
        };
        for row in 0..extent {
            for tap in -1i64..=2 {
                let index = row as i64 + tap;
                matrix[row][mirror(index, extent)] +=
                    [1.0, 4.0, 1.0, 0.0][(tap + 1) as usize] / 6.0;
            }
            matrix[row][extent] = samples[row];
        }
        for column in 0..extent {
            let pivot = (column..extent)
                .max_by(|left, right| {
                    matrix[*left][column]
                        .abs()
                        .total_cmp(&matrix[*right][column].abs())
                })
                .expect("a pivot row");
            matrix.swap(column, pivot);
            let scale = matrix[column][column];
            for row in 0..extent {
                if row == column {
                    continue;
                }
                let factor = matrix[row][column] / scale;
                for slot in column..=extent {
                    let held = matrix[column][slot];
                    matrix[row][slot] -= factor * held;
                }
            }
        }
        let coefficients: Vec<f64> = (0..extent)
            .map(|row| matrix[row][extent] / matrix[row][row])
            .collect();
        let base = at.floor() as i64;
        let t = at - base as f64;
        let weights = [
            (1.0 - t).powi(3) / 6.0,
            (3.0 * t.powi(3) - 6.0 * t.powi(2) + 4.0) / 6.0,
            (-3.0 * t.powi(3) + 3.0 * t.powi(2) + 3.0 * t + 1.0) / 6.0,
            t.powi(3) / 6.0,
        ];
        (0..4)
            .map(|tap| coefficients[mirror(base + tap as i64 - 1, extent)] * weights[tap])
            .sum()
    }

    #[test]
    fn a_cubic_bspline_grid_passes_through_its_nodes() {
        let samples = [0.0f32, 2.0, -1.0, 5.0, 3.0];
        let values: Vec<[f32; 3]> = samples.iter().map(|value| [*value, 0.0, 0.0]).collect();
        let grid = Grid::new([5, 1, 1], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], values)
            .interpolated(Interpolation::CubicBspline);
        for (index, value) in samples.iter().enumerate() {
            let read = grid.sample([index as f32, 0.0, 0.0]);
            assert!(
                (read[0] - value).abs() < 1.0e-4,
                "node {index} reads {} instead of {value}",
                read[0]
            );
        }
        for at in [0.25f32, 1.5, 2.75, 3.4] {
            let expected = dense_bspline(
                &samples
                    .iter()
                    .map(|value| f64::from(*value))
                    .collect::<Vec<_>>(),
                f64::from(at),
            );
            let read = grid.sample([at, 0.0, 0.0])[0];
            assert!(
                (f64::from(read) - expected).abs() < 1.0e-4,
                "position {at} reads {read} instead of {expected}"
            );
        }
    }

    #[test]
    fn a_cubic_magnitude_bounds_every_sampled_value() {
        let samples = [1.0f32, -1.0, 1.0, -1.0, 1.0];
        let values: Vec<[f32; 3]> = samples.iter().map(|value| [*value, 0.0, 0.0]).collect();
        let grid = Grid::new([5, 1, 1], [0.0; 3], [1.0; 3], values)
            .interpolated(Interpolation::CubicBspline);
        assert!(grid.magnitude() > 1.0, "coefficients outgrow the nodes");
        for step in 0..=400 {
            let at = step as f32 / 100.0;
            let read = grid.sample([at, 0.0, 0.0])[0].abs();
            assert!(
                read <= grid.magnitude(),
                "sample {read} at {at} escapes the bound {}",
                grid.magnitude()
            );
        }
    }

    fn dense_sinc(samples: &[f64], at: f64) -> f64 {
        let kernel = |distance: f64| {
            if distance.abs() >= 3.0 {
                0.0
            } else if distance == 0.0 {
                1.0
            } else {
                let scaled = std::f64::consts::PI * distance;
                let reduced = scaled / 3.0;
                (scaled.sin() / scaled) * (reduced.sin() / reduced)
            }
        };
        let mut total = 0.0f64;
        let mut norm = 0.0f64;
        for (index, value) in samples.iter().enumerate() {
            let weight = kernel(at - index as f64);
            total += weight * value;
            norm += weight;
        }
        total / norm
    }

    #[test]
    fn a_windowed_sinc_grid_passes_through_its_nodes() {
        let samples = [0.0f32, 2.0, -1.0, 5.0, 3.0, -2.0, 4.0, 1.0];
        let values: Vec<[f32; 3]> = samples.iter().map(|value| [*value, 0.0, 0.0]).collect();
        let grid = Grid::new([8, 1, 1], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], values)
            .interpolated(Interpolation::WindowedSinc);
        for (index, value) in samples.iter().enumerate() {
            let read = grid.sample([index as f32, 0.0, 0.0]);
            assert!(
                (read[0] - value).abs() < 1.0e-4,
                "node {index} reads {} instead of {value}",
                read[0]
            );
        }
        for at in [3.25f32, 3.5, 3.75, 4.3] {
            let expected = dense_sinc(
                &samples
                    .iter()
                    .map(|value| f64::from(*value))
                    .collect::<Vec<_>>(),
                f64::from(at),
            );
            let read = grid.sample([at, 0.0, 0.0])[0];
            assert!(
                (f64::from(read) - expected).abs() < 1.0e-4,
                "position {at} reads {read} instead of {expected}"
            );
        }
    }

    #[test]
    fn a_windowed_sinc_grid_reproduces_a_constant_field() {
        let grid = Grid::new(
            [4, 3, 2],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            vec![[7.0, -3.0, 2.0]; 24],
        )
        .interpolated(Interpolation::WindowedSinc);
        for z in [0.0f32, 0.37, 1.0] {
            for y in [0.0f32, 1.61, 2.0] {
                for x in [0.0f32, 0.83, 3.0] {
                    let read = grid.sample([x, y, z]);
                    for (held, wanted) in read.iter().zip([7.0, -3.0, 2.0]) {
                        assert!(
                            (held - wanted).abs() < 1.0e-4,
                            "a constant field reads {read:?} at {x},{y},{z}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_windowed_sinc_magnitude_bounds_every_sampled_value() {
        let samples = [1.0f32, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0];
        let values: Vec<[f32; 3]> = samples.iter().map(|value| [*value, 0.0, 0.0]).collect();
        let grid = Grid::new([8, 1, 1], [0.0; 3], [1.0; 3], values)
            .interpolated(Interpolation::WindowedSinc);
        assert!(
            grid.magnitude() > 1.0,
            "the sinc kernel can overshoot its nodes"
        );
        for step in 0..=700 {
            let at = step as f32 / 100.0;
            let read = grid.sample([at, 0.0, 0.0])[0].abs();
            assert!(
                read <= grid.magnitude(),
                "sample {read} at {at} escapes the bound {}",
                grid.magnitude()
            );
        }
    }

    #[test]
    fn a_cubic_bspline_grid_of_one_node_is_constant() {
        let grid = Grid::new(
            [1, 1, 1],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            vec![[7.0, 0.0, 0.0]],
        )
        .interpolated(Interpolation::CubicBspline);
        let read = grid.sample([0.5, 0.0, 0.0]);
        assert!(
            (read[0] - 7.0).abs() < 1.0e-5,
            "a single node reads {} everywhere",
            read[0]
        );
    }
}
