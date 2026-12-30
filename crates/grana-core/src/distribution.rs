use crate::{NoData, VoxelData, VoxelFormat, VoxelValue};

const BINS: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DistributionSummary {
    count: u64,
    mean: f64,
    std: f64,
    min: f64,
    max: f64,
    p01: f64,
    p50: f64,
    p99: f64,
}

impl DistributionSummary {
    pub fn count(self) -> u64 {
        self.count
    }

    pub fn mean(self) -> f64 {
        self.mean
    }

    pub fn std(self) -> f64 {
        self.std
    }

    pub fn min(self) -> f64 {
        self.min
    }

    pub fn max(self) -> f64 {
        self.max
    }

    pub fn p01(self) -> f64 {
        self.p01
    }

    pub fn p50(self) -> f64 {
        self.p50
    }

    pub fn p99(self) -> f64 {
        self.p99
    }
}

pub struct Distribution {
    format: VoxelFormat,
    histogram: Option<Vec<u64>>,
    offset: f64,
    width: f64,
    binned: bool,
    count: u64,
    mean: f64,
    m2: f64,
    min: f64,
    max: f64,
}

fn exact_range(format: VoxelFormat) -> Option<(usize, f64)> {
    match format {
        VoxelFormat::U8 => Some((256, 0.0)),
        VoxelFormat::I8 => Some((256, -128.0)),
        VoxelFormat::U16 => Some((BINS, 0.0)),
        VoxelFormat::I16 => Some((BINS, -32_768.0)),
        _ => None,
    }
}

impl Distribution {
    pub fn new(format: VoxelFormat) -> Self {
        let histogram = exact_range(format).map(|(bins, _)| vec![0; bins]);
        let offset = exact_range(format).map_or(0.0, |(_, offset)| offset);
        Self {
            format,
            histogram,
            offset,
            width: 0.0,
            binned: false,
            count: 0,
            mean: 0.0,
            m2: 0.0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
        }
    }

    pub fn needs_histogram(&self) -> bool {
        !self.binned && self.histogram.is_none() && self.count > 0
    }

    pub fn add(&mut self, data: &VoxelData, no_data: Option<NoData>) {
        assert_eq!(
            data.format(),
            self.format,
            "a distribution accumulates one voxel format"
        );
        if !self.binned
            && let Some(counts) = self.histogram.as_mut()
        {
            match (self.format, data) {
                (VoxelFormat::U8, VoxelData::U8(values)) => {
                    for &value in values {
                        if !no_data.is_some_and(|no_data| value.is_no_data(no_data)) {
                            counts[value as usize] += 1;
                            self.count += 1;
                        }
                    }
                }
                (VoxelFormat::I8, VoxelData::I8(values)) => {
                    for &value in values {
                        if !no_data.is_some_and(|no_data| value.is_no_data(no_data)) {
                            counts[(i32::from(value) + 128) as usize] += 1;
                            self.count += 1;
                        }
                    }
                }
                (VoxelFormat::U16, VoxelData::U16(values)) => {
                    for &value in values {
                        if !no_data.is_some_and(|no_data| value.is_no_data(no_data)) {
                            counts[value as usize] += 1;
                            self.count += 1;
                        }
                    }
                }
                (VoxelFormat::I16, VoxelData::I16(values)) => {
                    for &value in values {
                        if !no_data.is_some_and(|no_data| value.is_no_data(no_data)) {
                            counts[(i32::from(value) + 32_768) as usize] += 1;
                            self.count += 1;
                        }
                    }
                }
                _ => unreachable!("an exact distribution handles its integer formats"),
            }
            return;
        }
        if self.binned {
            let Some(counts) = self.histogram.as_mut() else {
                unreachable!("a binned distribution holds a histogram");
            };
            let offset = self.offset;
            let width = self.width;
            data.for_each_present_wide(no_data, |value| {
                if !value.is_finite() {
                    return;
                }
                let bin = match width > 0.0 {
                    true => (((value - offset) / width).floor() as usize).min(counts.len() - 1),
                    false => 0,
                };
                counts[bin] += 1;
            });
            return;
        }
        let (count, min, max, mean, m2) = moments(data, no_data);
        if count == 0 {
            return;
        }
        let combined = self.count + count;
        let delta = mean - self.mean;
        let left = self.count as f64;
        let right = count as f64;
        self.mean += delta * right / combined as f64;
        self.m2 += m2 + delta * delta * left * right / combined as f64;
        self.count = combined;
        self.min = self.min.min(min);
        self.max = self.max.max(max);
    }

    pub fn prepare_histogram(&mut self) {
        if !self.needs_histogram() {
            return;
        }
        self.offset = self.min;
        self.width = match BINS > 1 {
            true => (self.max - self.min) / BINS as f64,
            false => 0.0,
        };
        self.histogram = Some(vec![0; BINS]);
        self.binned = true;
    }

    pub fn summary(self) -> DistributionSummary {
        let counts = self
            .histogram
            .expect("a distribution summary needs its histogram");
        let total: u64 = counts.iter().sum();
        if total == 0 {
            return DistributionSummary {
                count: 0,
                mean: 0.0,
                std: 0.0,
                min: 0.0,
                max: 0.0,
                p01: 0.0,
                p50: 0.0,
                p99: 0.0,
            };
        }
        let (mean, m2, min, max) = if self.binned {
            assert_eq!(
                total, self.count,
                "a binned distribution counts every voxel once"
            );
            (self.mean, self.m2, self.min, self.max)
        } else {
            let offset = self.offset;
            let mut sum = 0.0f64;
            let mut squares = 0.0f64;
            let mut low = None;
            let mut high = None;
            for (bin, &count) in counts.iter().enumerate() {
                if count == 0 {
                    continue;
                }
                let value = offset + bin as f64;
                let weight = count as f64;
                sum += value * weight;
                squares += value * value * weight;
                low.get_or_insert(value);
                high = Some(value);
            }
            let mean = sum / total as f64;
            let variance = (squares / total as f64 - mean * mean).max(0.0);
            (
                mean,
                variance * total as f64,
                low.unwrap_or(0.0),
                high.unwrap_or(0.0),
            )
        };
        let quantile = |fraction: f64| {
            let h = (total - 1) as f64 * fraction;
            let low = h.floor() as u64;
            let high = h.ceil() as u64;
            let value = |rank: u64| match self.binned {
                true => {
                    rank_value_binned(&counts, self.offset, self.width, self.min, self.max, rank)
                }
                false => rank_value_exact(&counts, self.offset, rank),
            };
            let first = value(low);
            let second = value(high);
            first + (h - low as f64) * (second - first)
        };
        DistributionSummary {
            count: total,
            mean,
            std: (m2 / total as f64).max(0.0).sqrt(),
            min,
            max,
            p01: quantile(0.01),
            p50: quantile(0.5),
            p99: quantile(0.99),
        }
    }
}

fn moments(data: &VoxelData, no_data: Option<NoData>) -> (u64, f64, f64, f64, f64) {
    let mut count = 0u64;
    let mut sum = 0.0f64;
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    data.for_each_present_wide(no_data, |value| {
        if !value.is_finite() {
            return;
        }
        count += 1;
        sum += value;
        min = min.min(value);
        max = max.max(value);
    });
    if count == 0 {
        return (0, 0.0, 0.0, 0.0, 0.0);
    }
    let mean = sum / count as f64;
    let mut squares = 0.0f64;
    data.for_each_present_wide(no_data, |value| {
        if !value.is_finite() {
            return;
        }
        let difference = value - mean;
        squares += difference * difference;
    });
    (count, min, max, mean, squares)
}

fn rank_value_exact(counts: &[u64], offset: f64, rank: u64) -> f64 {
    let mut seen = 0u64;
    for (bin, &count) in counts.iter().enumerate() {
        seen += count;
        if seen > rank {
            return offset + bin as f64;
        }
    }
    offset + counts.len().saturating_sub(1) as f64
}

fn rank_value_binned(
    counts: &[u64],
    offset: f64,
    width: f64,
    min: f64,
    max: f64,
    rank: u64,
) -> f64 {
    let mut seen = 0u64;
    for (bin, &count) in counts.iter().enumerate() {
        seen += count;
        if seen > rank {
            let value = offset + (bin as f64 + 0.5) * width;
            return value.clamp(min, max);
        }
    }
    max
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_integer_distribution_matches_order_statistics() {
        let mut distribution = Distribution::new(VoxelFormat::U8);
        distribution.add(&VoxelData::U8((0..=99).collect()), None);
        let summary = distribution.summary();
        assert_eq!(summary.count(), 100);
        assert!((summary.mean() - 49.5).abs() < 1e-9);
        assert!((summary.std() - 28.866_070_047_722_12).abs() < 1e-9);
        assert_eq!(summary.min(), 0.0);
        assert_eq!(summary.max(), 99.0);
        assert!((summary.p01() - 0.99).abs() < 1e-9);
        assert!((summary.p50() - 49.5).abs() < 1e-9);
        assert!((summary.p99() - 98.01).abs() < 1e-9);
    }

    #[test]
    fn generic_distribution_bins_after_moments() {
        let data = VoxelData::F32(vec![-2.0, -1.0, 0.0, 1.0, 2.0]);
        let mut distribution = Distribution::new(VoxelFormat::F32);
        distribution.add(&data, None);
        assert!(distribution.needs_histogram());
        distribution.prepare_histogram();
        distribution.add(&data, None);
        let summary = distribution.summary();
        assert_eq!(summary.count(), 5);
        assert_eq!(summary.mean(), 0.0);
        assert_eq!(summary.min(), -2.0);
        assert_eq!(summary.max(), 2.0);
        assert!((summary.p50() - 0.0).abs() < 1e-3);
    }
}
