#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SampleStatistics {
    mean: f64,
    minimum: f64,
    maximum: f64,
    deviation: f64,
    sum: f64,
}

impl SampleStatistics {
    pub fn new(mean: f64, minimum: f64, maximum: f64, deviation: f64, sum: f64) -> Self {
        assert!(
            [mean, minimum, maximum, deviation]
                .iter()
                .all(|value| value.is_finite()),
            "intensity statistics are finite"
        );
        assert!(
            minimum <= mean && mean <= maximum,
            "intensity statistics are ordered"
        );
        assert!(deviation >= 0.0, "an intensity deviation is non negative");
        assert!(sum.is_finite(), "an intensity sum is finite");
        Self {
            mean,
            minimum,
            maximum,
            deviation,
            sum,
        }
    }

    pub fn mean(self) -> f64 {
        self.mean
    }

    pub fn minimum(self) -> f64 {
        self.minimum
    }

    pub fn maximum(self) -> f64 {
        self.maximum
    }

    pub fn deviation(self) -> f64 {
        self.deviation
    }

    pub fn sum(self) -> f64 {
        self.sum
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SampleAccumulator {
    count: u64,
    mean: f64,
    squared: f64,
    minimum: f64,
    maximum: f64,
    sum: f64,
}

impl SampleAccumulator {
    pub fn new() -> Self {
        Self {
            count: 0,
            mean: 0.0,
            squared: 0.0,
            minimum: f64::INFINITY,
            maximum: f64::NEG_INFINITY,
            sum: 0.0,
        }
    }

    pub fn push(&mut self, value: f64) {
        if !value.is_finite() {
            return;
        }
        self.count += 1;
        self.sum += value;
        self.minimum = self.minimum.min(value);
        self.maximum = self.maximum.max(value);
        let delta = value - self.mean;
        self.mean += delta / self.count as f64;
        self.squared += delta * (value - self.mean);
    }

    pub fn merge(&mut self, other: &Self) {
        if other.count == 0 {
            return;
        }
        if self.count == 0 {
            *self = *other;
            return;
        }
        let total = self.count + other.count;
        let delta = other.mean - self.mean;
        self.mean += delta * other.count as f64 / total as f64;
        self.squared +=
            other.squared + delta * delta * (self.count as f64 * other.count as f64 / total as f64);
        self.count = total;
        self.sum += other.sum;
        self.minimum = self.minimum.min(other.minimum);
        self.maximum = self.maximum.max(other.maximum);
    }

    pub fn statistics(self) -> Option<SampleStatistics> {
        self.build(0)
    }

    pub fn sample_statistics(self) -> Option<SampleStatistics> {
        self.build(1)
    }

    fn build(self, excluded: u64) -> Option<SampleStatistics> {
        if self.count == 0 {
            return None;
        }
        let minimum = self.minimum;
        let maximum = self.maximum;
        let mean = self.mean.clamp(self.minimum, self.maximum);
        let spread = self.count.saturating_sub(excluded).max(1) as f64;
        let deviation = (self.squared / spread).max(0.0).sqrt();
        Some(SampleStatistics::new(
            mean, minimum, maximum, deviation, self.sum,
        ))
    }

    pub(crate) fn parts(self) -> AccumulatorParts {
        AccumulatorParts {
            count: self.count,
            mean: self.mean,
            squared: self.squared,
            minimum: self.minimum,
            maximum: self.maximum,
            sum: self.sum,
        }
    }

    pub(crate) fn restore(parts: AccumulatorParts) -> Option<Self> {
        if parts.count == 0 {
            return parts.admissible().then(Self::new);
        }
        parts.admissible().then_some(Self {
            count: parts.count,
            mean: parts.mean,
            squared: parts.squared,
            minimum: parts.minimum,
            maximum: parts.maximum,
            sum: parts.sum,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AccumulatorParts {
    pub(crate) count: u64,
    pub(crate) mean: f64,
    pub(crate) squared: f64,
    pub(crate) minimum: f64,
    pub(crate) maximum: f64,
    pub(crate) sum: f64,
}

impl AccumulatorParts {
    pub(crate) fn admissible(self) -> bool {
        let empty = self.count == 0
            && self.mean == 0.0
            && self.squared == 0.0
            && self.sum == 0.0
            && self.minimum == f64::INFINITY
            && self.maximum == f64::NEG_INFINITY;
        let ordered = self.count != 0
            && self.minimum <= self.mean
            && self.mean <= self.maximum
            && self.mean.is_finite()
            && self.squared.is_finite()
            && self.squared >= 0.0
            && self.sum.is_finite()
            && self.minimum.is_finite()
            && self.maximum.is_finite();
        empty || ordered
    }
}

impl Default for SampleAccumulator {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct IntensityTable {
    channels: usize,
    values: Vec<Option<SampleStatistics>>,
}

impl IntensityTable {
    pub fn new(channels: usize, values: Vec<Option<SampleStatistics>>) -> Self {
        assert!(
            channels > 0,
            "an intensity table measures at least one channel"
        );
        assert_eq!(
            values.len() % channels,
            0,
            "every object is measured in every channel"
        );
        Self { channels, values }
    }

    pub fn empty(channels: usize) -> Self {
        Self::new(channels, Vec::new())
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn objects(&self) -> usize {
        self.values.len() / self.channels
    }

    pub fn values(&self) -> &[Option<SampleStatistics>] {
        &self.values
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn bytes(&self) -> u64 {
        (self.values.len() * size_of::<Option<SampleStatistics>>()) as u64
    }

    pub fn object(&self, object: usize, channel: usize) -> Option<SampleStatistics> {
        assert!(
            object < self.objects() && channel < self.channels,
            "the measured object lies inside the intensity table"
        );
        self.values[object * self.channels + channel]
    }

    pub fn without(&self, object: usize) -> Self {
        assert!(
            object < self.objects(),
            "the removed object is measured by the intensity table"
        );
        let mut values = self.values.clone();
        values.drain(object * self.channels..(object + 1) * self.channels);
        Self::new(self.channels, values)
    }

    pub fn retain(&self, keep: &[bool]) -> Self {
        assert_eq!(
            keep.len(),
            self.objects(),
            "the kept objects are measured by the intensity table"
        );
        let mut values =
            Vec::with_capacity(keep.iter().filter(|kept| **kept).count() * self.channels);
        for (object, kept) in keep.iter().enumerate() {
            if *kept {
                values.extend_from_slice(
                    &self.values[object * self.channels..(object + 1) * self.channels],
                );
            }
        }
        Self::new(self.channels, values)
    }

    pub fn merge(&self, other: &Self) -> Self {
        assert_eq!(
            self.channels, other.channels,
            "a merged intensity table measures one set of channels"
        );
        let mut values = self.values.clone();
        values.extend_from_slice(&other.values);
        Self::new(self.channels, values)
    }
}
