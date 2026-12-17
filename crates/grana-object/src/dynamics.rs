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

#[cfg(test)]
mod tests {
    use super::Dynamics;

    const INTERVAL: f64 = 0.5;

    fn steps(seed: u64, count: usize, scale: f64) -> Vec<[f32; 3]> {
        let mut state = seed | 1;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut gaussian = move || {
            let first = next().max(f64::MIN_POSITIVE);
            let second = next();
            (-2.0 * first.ln()).sqrt() * (std::f64::consts::TAU * second).cos()
        };
        let mut positions = Vec::with_capacity(count);
        let mut position = [0.0f64; 3];
        positions.push(position.map(|value| value as f32));
        for _ in 1..count {
            for value in position.iter_mut() {
                *value += scale * gaussian();
            }
            positions.push(position.map(|value| value as f32));
        }
        positions
    }

    fn diffusion_of(scale: f64) -> f64 {
        scale * scale / (2.0 * INTERVAL)
    }

    #[test]
    fn a_still_track_carries_no_diffusion() {
        let positions = vec![[4.0f32, 5.0, 6.0]; 12];
        let dynamics = Dynamics::of(&positions, INTERVAL);
        assert_eq!(dynamics.gyration(), 0.0);
        assert_eq!(dynamics.diffusion(), None);
        assert_eq!(dynamics.anomalous(), None);
    }

    #[test]
    fn a_short_track_carries_no_diffusion() {
        let positions = vec![[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0]];
        let dynamics = Dynamics::of(&positions, INTERVAL);
        assert!(dynamics.gyration() > 0.0);
        assert_eq!(dynamics.diffusion(), None);
        assert_eq!(dynamics.anomalous(), None);
    }

    #[test]
    fn a_directed_track_is_ballistic() {
        let positions = (0..40)
            .map(|step| [0.2f64 * step as f64, 0.0f64, 0.0f64])
            .map(|position| position.map(|value| value as f32))
            .collect::<Vec<_>>();
        let dynamics = Dynamics::of(&positions, INTERVAL);
        let anomalous = dynamics.anomalous().expect("a directed track is ballistic");
        assert!(
            (anomalous - 2.0).abs() < 1.0e-6,
            "a directed track holds a slope of two, found {anomalous}"
        );
        assert!(dynamics.diffusion().expect("a directed track spreads") > 0.0);
    }

    #[test]
    fn a_brownian_population_recovers_its_diffusion() {
        let scale = 0.35;
        let expected = diffusion_of(scale);
        let mut estimates = (0..129)
            .map(|seed| {
                let positions = steps(seed as u64 * 2 + 1, 120, scale);
                Dynamics::of(&positions, INTERVAL)
                    .diffusion()
                    .expect("a brownian track spreads")
            })
            .collect::<Vec<_>>();
        estimates.sort_by(f64::total_cmp);
        let median = estimates[estimates.len() / 2];
        assert!(
            (median / expected - 1.0).abs() < 0.08,
            "the diffusion of {expected} is recovered as {median}"
        );
    }

    #[test]
    fn a_brownian_population_is_ordinary() {
        let mut slopes = (0..129)
            .map(|seed| {
                let positions = steps(seed as u64 * 2 + 1, 120, 0.35);
                Dynamics::of(&positions, INTERVAL)
                    .anomalous()
                    .expect("a brownian track holds a slope")
            })
            .collect::<Vec<_>>();
        slopes.sort_by(f64::total_cmp);
        let median = slopes[slopes.len() / 2];
        assert!(
            (median - 1.0).abs() < 0.06,
            "an ordinary diffusion holds a slope of one, found {median}"
        );
    }

    #[test]
    fn a_confined_track_is_subdiffusive() {
        let positions = steps(7, 160, 1.2)
            .into_iter()
            .scan([0.0f32, 0.0, 0.0], |position, step| {
                for axis in 0..3 {
                    position[axis] = (position[axis] + step[axis]).clamp(-0.8, 0.8);
                }
                Some(*position)
            })
            .collect::<Vec<_>>();
        let dynamics = Dynamics::of(&positions, INTERVAL);
        let anomalous = dynamics
            .anomalous()
            .expect("a confined track holds a slope");
        assert!(
            anomalous < 0.8,
            "a confined track is subdiffusive, found {anomalous}"
        );
        assert!(
            dynamics.gyration() < 1.0,
            "a confined track stays inside its wall, found {}",
            dynamics.gyration()
        );
    }

    #[test]
    fn the_gyration_of_a_symmetric_track_is_its_reach() {
        let positions = vec![
            [-1.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
        ];
        let dynamics = Dynamics::of(&positions, INTERVAL);
        assert!((dynamics.gyration() - 1.0).abs() < 1.0e-6);
    }

    #[test]
    #[should_panic(expected = "positive frame interval")]
    fn a_zero_interval_is_refused() {
        Dynamics::of(&[[0.0f32, 0.0, 0.0]], 0.0);
    }
}
