const DIFFUSION_DIMENSIONS: f64 = 6.0;
const LAG_MINIMUM: usize = 2;
const LAG_DIVISOR: usize = 4;
const LAG_CEILING: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dynamics {
    gyration: f64,
    diffusion: Option<f64>,
    anomalous: Option<f64>,
    peak_speed: Option<f64>,
    acceleration: Option<f64>,
}

impl Dynamics {
    pub fn of(positions: &[[f32; 3]], interval: f64) -> Self {
        assert!(
            interval.is_finite() && interval > 0.0,
            "the dynamics of a track read a positive frame interval"
        );
        let gyration = Self::gyration_of(positions);
        let velocities = Self::velocities(positions, interval);
        let peak_speed = (!velocities.is_empty()).then(|| {
            velocities
                .iter()
                .map(|velocity| Self::norm(*velocity))
                .fold(0.0, f64::max)
        });
        let acceleration = (velocities.len() >= 2).then(|| {
            let count = (velocities.len() - 1) as f64;
            velocities
                .windows(2)
                .map(|pair| {
                    let change = Self::difference(pair[1], pair[0]);
                    Self::norm(change) / interval
                })
                .sum::<f64>()
                / count
        });
        let Some(squares) = Self::mean_squared(positions) else {
            return Self {
                gyration,
                diffusion: None,
                anomalous: None,
                peak_speed,
                acceleration,
            };
        };
        let Some((diffusion, anomalous)) = Self::fit(&squares, interval) else {
            return Self {
                gyration,
                diffusion: None,
                anomalous: None,
                peak_speed,
                acceleration,
            };
        };
        Self {
            gyration,
            diffusion: Some(diffusion),
            anomalous: Some(anomalous),
            peak_speed,
            acceleration,
        }
    }

    pub fn gyration(self) -> f64 {
        self.gyration
    }

    pub fn diffusion(self) -> Option<f64> {
        self.diffusion
    }

    pub fn anomalous(self) -> Option<f64> {
        self.anomalous
    }

    pub fn peak_speed(self) -> Option<f64> {
        self.peak_speed
    }

    pub fn acceleration(self) -> Option<f64> {
        self.acceleration
    }

    pub fn mean_squared_displacement(positions: &[[f32; 3]], interval: f64) -> Vec<(f64, f64)> {
        assert!(
            interval.is_finite() && interval > 0.0,
            "the displacement curve of a track reads a positive frame interval"
        );
        let Some(maximum) = Self::lag_maximum(positions.len()) else {
            return Vec::new();
        };
        let count = positions.len();
        (1..=maximum)
            .map(|lag| {
                let mut total = 0.0f64;
                for index in 0..count - lag {
                    total += Self::squared(positions[index], positions[index + lag]);
                }
                (lag as f64 * interval, total / (count - lag) as f64)
            })
            .collect()
    }

    fn velocities(positions: &[[f32; 3]], interval: f64) -> Vec<[f64; 3]> {
        positions
            .windows(2)
            .map(|pair| {
                [0, 1, 2]
                    .map(|axis| (f64::from(pair[1][axis]) - f64::from(pair[0][axis])) / interval)
            })
            .collect()
    }

    fn difference(second: [f64; 3], first: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|axis| second[axis] - first[axis])
    }

    fn norm(vector: [f64; 3]) -> f64 {
        vector.iter().map(|value| value * value).sum::<f64>().sqrt()
    }

    fn gyration_of(positions: &[[f32; 3]]) -> f64 {
        if positions.is_empty() {
            return 0.0;
        }
        let count = positions.len() as f64;
        let mean = positions.iter().fold([0.0f64; 3], |sum, position| {
            [0, 1, 2].map(|axis| sum[axis] + f64::from(position[axis]))
        });
        let mean = mean.map(|sum| sum / count);
        let spread = positions
            .iter()
            .map(|position| {
                [0, 1, 2]
                    .map(|axis| {
                        let offset = f64::from(position[axis]) - mean[axis];
                        offset * offset
                    })
                    .into_iter()
                    .sum::<f64>()
            })
            .sum::<f64>()
            / count;
        spread.max(0.0).sqrt()
    }

    fn mean_squared(positions: &[[f32; 3]]) -> Option<Vec<f64>> {
        let maximum = Self::lag_maximum(positions.len())?;
        let count = positions.len();
        let mut squares = Vec::with_capacity(maximum);
        for lag in 1..=maximum {
            let mut total = 0.0f64;
            for index in 0..count - lag {
                total += Self::squared(positions[index], positions[index + lag]);
            }
            let mean = total / (count - lag) as f64;
            if !(mean.is_finite() && mean > 0.0) {
                return None;
            }
            squares.push(mean);
        }
        Some(squares)
    }

    fn lag_maximum(count: usize) -> Option<usize> {
        let maximum = count
            .saturating_sub(1)
            .min((count / LAG_DIVISOR).clamp(LAG_MINIMUM, LAG_CEILING));
        (maximum >= LAG_MINIMUM).then_some(maximum)
    }

    fn squared(first: [f32; 3], second: [f32; 3]) -> f64 {
        [0, 1, 2]
            .map(|axis| {
                let offset = f64::from(second[axis]) - f64::from(first[axis]);
                offset * offset
            })
            .into_iter()
            .sum()
    }

    fn fit(squares: &[f64], interval: f64) -> Option<(f64, f64)> {
        let durations = (1..=squares.len())
            .map(|lag| lag as f64 * interval)
            .collect::<Vec<_>>();
        let cross = durations
            .iter()
            .zip(squares)
            .map(|(duration, square)| duration * square)
            .sum::<f64>();
        let squared = durations
            .iter()
            .map(|duration| duration * duration)
            .sum::<f64>();
        let diffusion = cross / (DIFFUSION_DIMENSIONS * squared);
        let count = durations.len() as f64;
        let mean_duration = durations.iter().map(|d| d.ln()).sum::<f64>() / count;
        let mean_square = squares.iter().map(|s| s.ln()).sum::<f64>() / count;
        let mut covariance = 0.0f64;
        let mut variance = 0.0f64;
        for (duration, square) in durations.iter().zip(squares) {
            let offset = duration.ln() - mean_duration;
            covariance += offset * (square.ln() - mean_square);
            variance += offset * offset;
        }
        if variance <= 0.0 {
            return None;
        }
        let anomalous = covariance / variance;
        (diffusion.is_finite() && diffusion > 0.0 && anomalous.is_finite())
            .then_some((diffusion, anomalous))
    }
}
