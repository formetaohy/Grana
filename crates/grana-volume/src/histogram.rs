use crate::Intensity;

pub const BINS: usize = 4096;

#[derive(Clone, Debug, PartialEq)]
pub struct Histogram {
    range: Intensity,
    counts: Vec<u32>,
}

impl Histogram {
    pub(crate) fn over(range: Intensity) -> Self {
        Self {
            range,
            counts: vec![0; BINS],
        }
    }

    pub(crate) fn add(&mut self, value: f64) {
        let span = f64::from(self.range.span());
        if span <= 0.0 || !value.is_finite() {
            return;
        }
        let scaled = (value - f64::from(self.range.min())) / span * BINS as f64;
        let bin = (scaled.floor().clamp(0.0, (BINS - 1) as f64)) as usize;
        self.counts[bin] += 1;
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        assert_eq!(
            self.range, other.range,
            "a histogram merges the range it was built over"
        );
        for (held, added) in self.counts.iter_mut().zip(&other.counts) {
            *held += *added;
        }
    }

    pub(crate) fn background(&self) -> f32 {
        let bin = self
            .counts
            .iter()
            .enumerate()
            .max_by_key(|(_, count)| **count)
            .map_or(0, |(bin, _)| bin);
        let width = f64::from(self.range.span()) / BINS as f64;
        let center = f64::from(self.range.min()) + (bin as f64 + 0.5) * width;
        center.clamp(f64::from(self.range.min()), f64::from(self.range.max())) as f32
    }

    pub(crate) fn rebased(&self, range: Intensity) -> Self {
        Self {
            counts: self.profiled(range, BINS),
            range,
        }
    }

    pub fn range(&self) -> Intensity {
        self.range
    }

    pub fn bins(&self) -> &[u32] {
        &self.counts
    }

    pub fn peak(&self) -> u32 {
        self.counts.iter().copied().max().unwrap_or(0)
    }

    pub fn quantile(&self, fraction: f32) -> f32 {
        assert!(
            (0.0..=1.0).contains(&fraction),
            "a quantile fraction lies in the unit interval"
        );
        let total = self
            .counts
            .iter()
            .map(|count| u64::from(*count))
            .sum::<u64>();
        if total == 0 || fraction <= 0.0 {
            return self.range.min();
        }
        let target = f64::from(fraction) * total as f64;
        let width = self.range.span() / BINS as f32;
        let mut seen = 0u64;
        for (bin, count) in self.counts.iter().enumerate() {
            let count = u64::from(*count);
            if count == 0 {
                continue;
            }
            if seen as f64 + count as f64 >= target {
                let inner = ((target - seen as f64) / count as f64).clamp(0.0, 1.0) as f32;
                return (self.range.min() + (bin as f32 + inner) * width)
                    .clamp(self.range.min(), self.range.max());
            }
            seen += count;
        }
        self.range.max()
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
            profile[column] += count;
        }
        profile
    }
}
