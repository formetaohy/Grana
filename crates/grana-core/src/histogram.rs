use std::sync::OnceLock;

use crate::Intensity;

pub(crate) const BINS: usize = 4096;
const SATURATION_GAP: f64 = 0.01;
const SATURATION_SHARE: f64 = 0.002;

#[derive(Clone, Debug)]
pub struct Histogram {
    range: Intensity,
    counts: Vec<u64>,
    cumulative: OnceLock<Vec<u64>>,
    digest: OnceLock<u64>,
}

impl PartialEq for Histogram {
    fn eq(&self, other: &Self) -> bool {
        self.range == other.range && self.counts == other.counts
    }
}

impl Histogram {
    pub(crate) fn over(range: Intensity) -> Self {
        Self {
            range,
            counts: vec![0; BINS],
            cumulative: OnceLock::new(),
            digest: OnceLock::new(),
        }
    }

    pub fn new(range: Intensity) -> Self {
        Self::over(range)
    }

    pub fn insert(&mut self, value: f32) {
        if !value.is_finite() {
            return;
        }
        let span = f64::from(self.range.span());
        if span <= 0.0 {
            return;
        }
        let scaled = (f64::from(value) - f64::from(self.range.min())) / span * BINS as f64;
        let bin = (scaled.floor().clamp(0.0, (BINS - 1) as f64)) as usize;
        self.counts[bin] += 1;
        self.cumulative = OnceLock::new();
        self.digest = OnceLock::new();
    }

    pub(crate) fn add(&mut self, value: f64) {
        let span = f64::from(self.range.span());
        if span <= 0.0 || !value.is_finite() {
            return;
        }
        let scaled = (value - f64::from(self.range.min())) / span * BINS as f64;
        let bin = (scaled.floor().clamp(0.0, (BINS - 1) as f64)) as usize;
        self.counts[bin] += 1;
        self.cumulative = OnceLock::new();
        self.digest = OnceLock::new();
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        assert_eq!(
            self.range, other.range,
            "a histogram merges the range it was built over"
        );
        for (held, added) in self.counts.iter_mut().zip(&other.counts) {
            *held += *added;
        }
        self.cumulative = OnceLock::new();
        self.digest = OnceLock::new();
    }

    pub fn digest(&self) -> u64 {
        *self.digest.get_or_init(|| {
            let mut value = 0x6a09_e667_f3bc_c909u64;
            let mut mix = |word: u64| {
                value = (value ^ word)
                    .wrapping_mul(0x0000_0100_0000_01b3)
                    .rotate_left(23);
            };
            mix(u64::from(self.range.min().to_bits()));
            mix(u64::from(self.range.max().to_bits()));
            for count in &self.counts {
                mix(*count);
            }
            value ^ (value >> 31)
        })
    }

    fn prefix(&self) -> &[u64] {
        let counts = &self.counts;
        self.cumulative.get_or_init(|| {
            let mut prefix = vec![0u64; BINS + 1];
            for (bin, count) in counts.iter().enumerate() {
                prefix[bin + 1] = prefix[bin] + *count;
            }
            prefix
        })
    }

    pub fn background(&self) -> f32 {
        self.center(self.mode())
    }

    pub fn background_above(&self, value: f32) -> f32 {
        let start = (self.bin(value) + 1).min(BINS);
        match self.counts[start..]
            .iter()
            .enumerate()
            .max_by_key(|(_, count)| **count)
            .filter(|(_, count)| **count > 0)
        {
            Some((offset, _)) => self.center(start + offset),
            None => self.background(),
        }
    }

    pub fn background_below(&self, value: f32) -> f32 {
        let end = self.bin(value).min(BINS);
        match self.counts[..end]
            .iter()
            .enumerate()
            .max_by_key(|(_, count)| **count)
            .filter(|(_, count)| **count > 0)
        {
            Some((bin, _)) => self.center(bin),
            None => self.background(),
        }
    }

    pub fn ceiling(&self, value: f32, fraction: f32) -> f32 {
        self.reach(value, fraction, true)
    }

    pub fn floor(&self, value: f32, fraction: f32) -> f32 {
        self.reach(value, fraction, false)
    }

    fn reach(&self, value: f32, fraction: f32, above: bool) -> f32 {
        assert!(
            (0.0..=1.0).contains(&fraction),
            "a trimmed fraction lies in the unit interval"
        );
        let held = self.bin(value);
        let prefix = self.prefix();
        let count = if above { BINS - held - 1 } else { held };
        let mass = if above {
            prefix[BINS] - prefix[held + 1]
        } else {
            prefix[held]
        };
        if mass == 0 {
            return if above {
                self.range.max()
            } else {
                self.range.min()
            };
        }
        let kept = ((f64::from(fraction) * mass as f64).round() as u64).min(mass);
        let mut seen = 0u64;
        for step in 0..count {
            let bin = if above { BINS - 1 - step } else { step };
            seen += self.counts[bin];
            if seen > kept {
                return self.center(bin);
            }
        }
        if above {
            self.range.min()
        } else {
            self.range.max()
        }
    }

    fn mode(&self) -> usize {
        let mut best = 0usize;
        let mut best_count = 0u64;
        for (bin, count) in self.counts.iter().enumerate() {
            if *count > best_count {
                best = bin;
                best_count = *count;
            }
        }
        best
    }

    fn bin(&self, value: f32) -> usize {
        let span = self.range.span();
        if span <= 0.0 {
            return 0;
        }
        let scaled = (value - self.range.min()) / span * BINS as f32;
        (scaled.floor() as isize).clamp(0, (BINS - 1) as isize) as usize
    }

    fn center(&self, bin: usize) -> f32 {
        let width = f64::from(self.range.span()) / BINS as f64;
        let center = f64::from(self.range.min()) + (bin as f64 + 0.5) * width;
        center.clamp(f64::from(self.range.min()), f64::from(self.range.max())) as f32
    }

    pub fn range(&self) -> Intensity {
        self.range
    }

    pub fn bins(&self) -> &[u64] {
        &self.counts
    }

    pub fn peak(&self) -> u64 {
        self.counts.iter().copied().max().unwrap_or(0)
    }

    pub fn above(&self, value: f32) -> f32 {
        let prefix = self.prefix();
        let total = prefix[BINS];
        if total == 0 {
            return 0.0;
        }
        let held = self.bin(value);
        let above = total - prefix[held + 1];
        above as f32 / total as f32
    }

    pub fn cdf(&self, value: f32) -> f64 {
        let prefix = self.prefix();
        let total = prefix[BINS];
        if total == 0 || value <= self.range.min() {
            return 0.0;
        }
        if value >= self.range.max() {
            return 1.0;
        }
        let bin = self.bin(value);
        let span = f64::from(self.range.span());
        let inner = ((f64::from(value - self.range.min()) / span) * BINS as f64 - bin as f64)
            .clamp(0.0, 1.0);
        let below = prefix[bin];
        (below as f64 + self.counts[bin] as f64 * inner) / total as f64
    }

    pub fn otsu(&self) -> Option<f32> {
        let total: u64 = self.counts.iter().sum();
        let ceiling = self.counts[BINS - 1];
        let below = self.counts[..BINS - 1]
            .iter()
            .filter(|count| **count > 0)
            .count();
        if below >= 2
            && total > 0
            && ceiling as f64 >= SATURATION_SHARE * total as f64
            && let Some(threshold) = self.split(&self.counts[..BINS - 1], 0)
        {
            return Some(threshold);
        }
        let mut occupied = self.counts.iter().filter(|count| **count > 0);
        occupied.next()?;
        occupied.next()?;
        let limit = self.signal_limit();
        let merged = self.counts[limit..].iter().sum::<u64>();
        self.split(&self.counts[..limit], merged)
    }

    fn split(&self, counts: &[u64], merged: u64) -> Option<f32> {
        let total = counts.iter().map(|count| *count as f64).sum::<f64>() + merged as f64;
        let weighted = counts
            .iter()
            .enumerate()
            .map(|(bin, count)| (bin as f64 + 0.5) * (*count as f64))
            .sum::<f64>()
            + (counts.len() as f64 + 0.5) * merged as f64;
        let mut weight = 0.0f64;
        let mut sum = 0.0f64;
        let mut best = -1.0f64;
        let mut split = None;
        for (bin, count) in counts
            .iter()
            .copied()
            .chain(std::iter::once(merged))
            .enumerate()
        {
            weight += count as f64;
            sum += (bin as f64 + 0.5) * (count as f64);
            let remaining = total - weight;
            if weight <= 0.0 || remaining <= 0.0 {
                continue;
            }
            let difference = sum / weight - (weighted - sum) / remaining;
            let between = weight * remaining * difference * difference;
            if between > best {
                best = between;
                split = Some((bin, bin));
            } else if between == best
                && let Some((_, last)) = &mut split
            {
                *last = bin;
            }
        }
        let (first, last) = split?;
        let width = f64::from(self.range.span()) / BINS as f64;
        let split = 0.5 * (first + last) as f64;
        let threshold = f64::from(self.range.min()) + (split + 1.0) * width;
        Some(threshold.clamp(f64::from(self.range.min()), f64::from(self.range.max())) as f32)
    }

    fn signal_limit(&self) -> usize {
        let mut occupied = self
            .counts
            .iter()
            .enumerate()
            .filter(|(_, count)| **count > 0);
        let Some((top, _)) = occupied.next_back() else {
            return BINS;
        };
        let Some((previous, _)) = occupied.next_back() else {
            return BINS;
        };
        let detached = top == BINS - 1 && (top - previous) as f64 >= SATURATION_GAP * BINS as f64;
        match detached {
            true => self.bin(self.quantile(0.99)).min(previous),
            false => BINS,
        }
    }

    pub fn quantile(&self, fraction: f32) -> f32 {
        assert!(
            (0.0..=1.0).contains(&fraction),
            "a quantile fraction lies in the unit interval"
        );
        let prefix = self.prefix();
        let total = prefix[BINS];
        if total == 0 || fraction <= 0.0 {
            return self.range.min();
        }
        let target = f64::from(fraction) * total as f64;
        let width = self.range.span() / BINS as f32;
        let bin = prefix.partition_point(|held| (*held as f64) < target) - 1;
        debug_assert!(
            bin < BINS && self.counts[bin] > 0,
            "a quantile target falls inside a held bin"
        );
        let count = self.counts[bin];
        let seen = prefix[bin];
        let inner = ((target - seen as f64) / count as f64).clamp(0.0, 1.0) as f32;
        (self.range.min() + (bin as f32 + inner) * width).clamp(self.range.min(), self.range.max())
    }

    pub fn profiled(&self, range: Intensity, columns: usize) -> Vec<u32> {
        assert!(columns > 0, "a histogram profile holds a column");
        let mut profile = vec![0u32; columns];
        let span = range.span();
        let width = self.range.span() / BINS as f32;
        if span <= 0.0 || width <= 0.0 {
            return profile;
        }
        for (bin, count) in self.counts.iter().enumerate() {
            if *count == 0 {
                continue;
            }
            let value = self.range.min() + (bin as f32 + 0.5) * width;
            let fraction = (value - range.min()) / span;
            if !(0.0..1.0).contains(&fraction) {
                continue;
            }
            let column = ((fraction * columns as f32) as usize).min(columns - 1);
            profile[column] =
                profile[column].saturating_add((*count).min(u64::from(u32::MAX)) as u32);
        }
        profile
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn otsu_splits_two_modes() {
        let mut histogram = Histogram::over(Intensity::new(0.0, 100.0));
        for _ in 0..100 {
            histogram.add(20.0);
        }
        for _ in 0..20 {
            histogram.add(80.0);
        }
        let threshold = histogram.otsu().expect("two modes have a threshold");
        assert!((threshold - 50.0).abs() < 0.1, "{threshold}");
    }

    #[test]
    fn otsu_ignores_saturated_outlier_cluster() {
        let mut histogram = Histogram::over(Intensity::new(0.0, 4095.0));
        for _ in 0..78_000 {
            histogram.add(150.0);
        }
        for step in 0..21_700 {
            histogram.add(300.0 + (step % 700) as f64);
        }
        for _ in 0..300 {
            histogram.add(4095.0);
        }
        let threshold = histogram.otsu().expect("two modes have a threshold");
        assert!(
            threshold > 200.0 && threshold < 900.0,
            "threshold {threshold} stays between background and nuclei"
        );
    }

    #[test]
    fn otsu_ignores_saturated_ceiling_cluster() {
        let mut histogram = Histogram::over(Intensity::new(0.0, 255.0));
        for _ in 0..85_000 {
            histogram.add(5.0);
        }
        for _ in 0..13_800 {
            histogram.add(57.0);
        }
        for _ in 0..1_200 {
            histogram.add(255.0);
        }
        let threshold = histogram.otsu().expect("two modes have a threshold");
        assert!(
            threshold > 5.0 && threshold < 57.0,
            "threshold {threshold} falls between background and dim nuclei"
        );
    }

    #[test]
    fn otsu_splits_sparse_bright_objects() {
        let mut histogram = Histogram::over(Intensity::new(0.0, 255.0));
        for _ in 0..65_000 {
            histogram.add(12.0);
        }
        for _ in 0..500 {
            histogram.add(120.0);
        }
        let threshold = histogram.otsu().expect("two modes have a threshold");
        assert!(
            threshold > 50.0 && threshold < 90.0,
            "threshold {threshold} stays above the background and below the objects"
        );
    }

    #[test]
    fn uniform_histogram_background_uses_first_mode_on_ties() {
        let mut histogram = Histogram::over(Intensity::new(10.0, 30.0));
        for value in 0..=2000 {
            histogram.add(10.0 + 20.0 * value as f64 / 2000.0);
        }
        let background = histogram.background();
        assert!((background - 10.0).abs() < 0.05, "{background}");
    }
}
