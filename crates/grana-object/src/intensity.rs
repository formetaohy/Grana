use datasketches::common::SearchCriteria;
use datasketches::kll::{KllFloat, KllSketch};

const SKETCH_K: u16 = 200;
const EXACT_LIMIT: usize = 256;
const QUARTILES: [f64; 3] = [0.25, 0.5, 0.75];

#[derive(Clone, Debug)]
enum SketchState {
    Exact(Vec<f64>),
    Approximate(KllSketch<KllFloat<f64>>),
    Absent,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SampleStatistics {
    mean: f64,
    minimum: f64,
    maximum: f64,
    deviation: f64,
    sum: f64,
    lower_quartile: Option<f64>,
    median: Option<f64>,
    upper_quartile: Option<f64>,
    skewness: Option<f64>,
    kurtosis: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SampleShape {
    lower_quartile: Option<f64>,
    median: Option<f64>,
    upper_quartile: Option<f64>,
    skewness: Option<f64>,
    kurtosis: Option<f64>,
}

impl SampleShape {
    pub const ABSENT: Self = Self {
        lower_quartile: None,
        median: None,
        upper_quartile: None,
        skewness: None,
        kurtosis: None,
    };

    pub fn new(
        lower_quartile: Option<f64>,
        median: Option<f64>,
        upper_quartile: Option<f64>,
        skewness: Option<f64>,
        kurtosis: Option<f64>,
    ) -> Self {
        Self {
            lower_quartile,
            median,
            upper_quartile,
            skewness,
            kurtosis,
        }
    }

    pub fn lower_quartile(self) -> Option<f64> {
        self.lower_quartile
    }

    pub fn median(self) -> Option<f64> {
        self.median
    }

    pub fn upper_quartile(self) -> Option<f64> {
        self.upper_quartile
    }

    pub fn skewness(self) -> Option<f64> {
        self.skewness
    }

    pub fn kurtosis(self) -> Option<f64> {
        self.kurtosis
    }
}

impl SampleStatistics {
    pub fn new(mean: f64, minimum: f64, maximum: f64, deviation: f64, sum: f64) -> Self {
        Self::measured(mean, minimum, maximum, deviation, sum, SampleShape::ABSENT)
    }

    pub fn measured(
        mean: f64,
        minimum: f64,
        maximum: f64,
        deviation: f64,
        sum: f64,
        shape: SampleShape,
    ) -> Self {
        let SampleShape {
            lower_quartile,
            median,
            upper_quartile,
            skewness,
            kurtosis,
        } = shape;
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
        for value in [lower_quartile, median, upper_quartile, skewness, kurtosis]
            .into_iter()
            .flatten()
        {
            assert!(value.is_finite(), "a shaped intensity statistic is finite");
        }
        let ordered = |low: Option<f64>, high: Option<f64>| {
            low.zip(high).is_none_or(|(held, next)| held <= next)
        };
        assert!(
            lower_quartile.is_none_or(|value| minimum <= value && value <= maximum)
                && median.is_none_or(|value| minimum <= value && value <= maximum)
                && upper_quartile.is_none_or(|value| minimum <= value && value <= maximum)
                && ordered(lower_quartile, median)
                && ordered(median, upper_quartile)
                && ordered(lower_quartile, upper_quartile),
            "intensity quartiles lie inside the measured range"
        );
        Self {
            mean,
            minimum,
            maximum,
            deviation,
            sum,
            lower_quartile,
            median,
            upper_quartile,
            skewness,
            kurtosis,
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

    pub fn lower_quartile(self) -> Option<f64> {
        self.lower_quartile
    }

    pub fn median(self) -> Option<f64> {
        self.median
    }

    pub fn upper_quartile(self) -> Option<f64> {
        self.upper_quartile
    }

    pub fn skewness(self) -> Option<f64> {
        self.skewness
    }

    pub fn kurtosis(self) -> Option<f64> {
        self.kurtosis
    }
}

#[derive(Clone, Debug)]
pub struct SampleAccumulator {
    count: u64,
    mean: f64,
    squared: f64,
    cubed: f64,
    quartic: f64,
    shaped: bool,
    minimum: f64,
    maximum: f64,
    sum: f64,
    sketch: SketchState,
}

impl SampleAccumulator {
    pub fn new() -> Self {
        Self {
            count: 0,
            mean: 0.0,
            squared: 0.0,
            cubed: 0.0,
            quartic: 0.0,
            shaped: true,
            minimum: f64::INFINITY,
            maximum: f64::NEG_INFINITY,
            sum: 0.0,
            sketch: SketchState::Exact(Vec::new()),
        }
    }

    fn sketch() -> KllSketch<KllFloat<f64>> {
        KllSketch::new(SKETCH_K).expect("the sample sketch size is admissible")
    }

    fn approximate(values: &[f64]) -> KllSketch<KllFloat<f64>> {
        let mut sketch = Self::sketch();
        for value in values {
            sketch.update(KllFloat::<f64>::new(*value).expect("a held intensity is finite"));
        }
        sketch
    }

    pub fn push(&mut self, value: f64) {
        if !value.is_finite() {
            return;
        }
        self.count += 1;
        self.sum += value;
        self.minimum = self.minimum.min(value);
        self.maximum = self.maximum.max(value);
        let count = self.count as f64;
        let delta = value - self.mean;
        let delta_n = delta / count;
        let term = delta * delta_n * (count - 1.0);
        self.quartic += term * delta_n * delta_n * (count * count - 3.0 * count + 3.0)
            + 6.0 * delta_n * delta_n * self.squared
            - 4.0 * delta_n * self.cubed;
        self.cubed += term * delta_n * (count - 2.0) - 3.0 * delta_n * self.squared;
        self.squared += term;
        self.mean += delta_n;
        match &mut self.sketch {
            SketchState::Exact(held) => {
                held.push(value);
                if held.len() > EXACT_LIMIT {
                    self.sketch = SketchState::Approximate(Self::approximate(held));
                }
            }
            SketchState::Approximate(sketch) => {
                sketch.update(KllFloat::<f64>::new(value).expect("a pushed intensity is finite"));
            }
            SketchState::Absent => {}
        }
    }

    pub fn merge(&mut self, other: &Self) {
        if other.count == 0 {
            return;
        }
        if self.count == 0 {
            *self = other.clone();
            return;
        }
        let count_a = self.count as f64;
        let count_b = other.count as f64;
        let total = count_a + count_b;
        let delta = other.mean - self.mean;
        let delta2 = delta * delta;
        let delta3 = delta2 * delta;
        let delta4 = delta2 * delta2;
        let cubed = self.cubed
            + other.cubed
            + delta3 * count_a * count_b * (count_a - count_b) / (total * total)
            + 3.0 * delta * (count_a * other.squared - count_b * self.squared) / total;
        let quartic = self.quartic
            + other.quartic
            + delta4
                * count_a
                * count_b
                * (count_a * count_a - count_a * count_b + count_b * count_b)
                / (total * total * total)
            + 6.0 * delta2 * (count_a * count_a * other.squared + count_b * count_b * self.squared)
                / (total * total)
            + 4.0 * delta * (count_a * other.cubed - count_b * self.cubed) / total;
        self.mean += delta * count_b / total;
        self.squared += other.squared + delta2 * (count_a * count_b / total);
        if self.shaped && other.shaped {
            self.cubed = cubed;
            self.quartic = quartic;
        } else {
            self.shaped = false;
        }
        self.count += other.count;
        self.sum += other.sum;
        self.minimum = self.minimum.min(other.minimum);
        self.maximum = self.maximum.max(other.maximum);
        let held = std::mem::replace(&mut self.sketch, SketchState::Absent);
        self.sketch = match (held, &other.sketch) {
            (SketchState::Exact(mut values), SketchState::Exact(other_values)) => {
                values.extend(other_values.iter().copied());
                if values.len() > EXACT_LIMIT {
                    SketchState::Approximate(Self::approximate(&values))
                } else {
                    SketchState::Exact(values)
                }
            }
            (SketchState::Exact(values), SketchState::Approximate(other_sketch)) => {
                let mut sketch = Self::approximate(&values);
                sketch.merge(other_sketch);
                SketchState::Approximate(sketch)
            }
            (SketchState::Approximate(mut sketch), SketchState::Exact(other_values)) => {
                for value in other_values {
                    sketch
                        .update(KllFloat::<f64>::new(*value).expect("a held intensity is finite"));
                }
                SketchState::Approximate(sketch)
            }
            (SketchState::Approximate(mut sketch), SketchState::Approximate(other_sketch)) => {
                sketch.merge(other_sketch);
                SketchState::Approximate(sketch)
            }
            _ => SketchState::Absent,
        };
    }

    pub fn statistics(&self) -> Option<SampleStatistics> {
        self.build(0)
    }

    pub fn sample_statistics(&self) -> Option<SampleStatistics> {
        self.build(1)
    }

    fn build(&self, excluded: u64) -> Option<SampleStatistics> {
        if self.count == 0 {
            return None;
        }
        let minimum = self.minimum;
        let maximum = self.maximum;
        let mean = self.mean.clamp(self.minimum, self.maximum);
        let spread = self.count.saturating_sub(excluded).max(1) as f64;
        let deviation = (self.squared / spread).max(0.0).sqrt();
        let (lower_quartile, median, upper_quartile) = self.quartiles(minimum, maximum);
        let (skewness, kurtosis) = self.shape();
        Some(SampleStatistics::measured(
            mean,
            minimum,
            maximum,
            deviation,
            self.sum,
            SampleShape::new(lower_quartile, median, upper_quartile, skewness, kurtosis),
        ))
    }

    fn quartiles(&self, minimum: f64, maximum: f64) -> (Option<f64>, Option<f64>, Option<f64>) {
        match &self.sketch {
            SketchState::Exact(held) => {
                let mut sorted = held.clone();
                sorted.sort_by(f64::total_cmp);
                let quantile = |fraction: f64| {
                    let position = fraction * (sorted.len() - 1) as f64;
                    let lower = position.floor() as usize;
                    let upper = (lower + 1).min(sorted.len() - 1);
                    let weight = position - lower as f64;
                    (sorted[lower] * (1.0 - weight) + sorted[upper] * weight)
                        .clamp(minimum, maximum)
                };
                if sorted.is_empty() {
                    (None, None, None)
                } else {
                    (
                        Some(quantile(QUARTILES[0])),
                        Some(quantile(QUARTILES[1])),
                        Some(quantile(QUARTILES[2])),
                    )
                }
            }
            SketchState::Approximate(sketch) => {
                let held = sketch.quantiles(&QUARTILES, SearchCriteria::Inclusive);
                let values = match held {
                    Ok(Some(values)) if values.len() == QUARTILES.len() => values,
                    _ => return (None, None, None),
                };
                let mut iter = values
                    .iter()
                    .map(|value| value.into_inner().clamp(minimum, maximum));
                (iter.next(), iter.next(), iter.next())
            }
            SketchState::Absent => (None, None, None),
        }
    }

    fn shape(&self) -> (Option<f64>, Option<f64>) {
        if !self.shaped || self.squared <= 0.0 {
            return (None, None);
        }
        let count = self.count as f64;
        let m2 = self.squared / count;
        let skewness = (self.count >= 3).then(|| {
            let population = (self.cubed / count) / m2.powf(1.5);
            (count * (count - 1.0)).sqrt() / (count - 2.0) * population
        });
        let kurtosis = (self.count >= 4).then(|| {
            let excess = (self.quartic / count) / (m2 * m2) - 3.0;
            ((count - 1.0) / ((count - 2.0) * (count - 3.0))) * ((count + 1.0) * excess + 6.0)
        });
        (
            skewness.filter(|value| value.is_finite()),
            kurtosis.filter(|value| value.is_finite()),
        )
    }

    pub fn bytes(&self) -> u64 {
        let sketch = match &self.sketch {
            SketchState::Exact(held) => (held.capacity() * size_of::<f64>()) as u64,
            SketchState::Approximate(sketch) => sketch.estimated_size() as u64,
            SketchState::Absent => 0,
        };
        size_of::<Self>() as u64 + sketch
    }

    pub(crate) fn parts(&self) -> AccumulatorParts {
        let (sketch, held) = match &self.sketch {
            SketchState::Exact(values) if self.count > 0 => (None, Some(values.clone())),
            SketchState::Exact(_) => (None, None),
            SketchState::Approximate(sketch) => (Some(sketch.serialize()), None),
            SketchState::Absent => (None, None),
        };
        AccumulatorParts {
            count: self.count,
            mean: self.mean,
            squared: self.squared,
            cubed: self.shaped.then_some(self.cubed),
            quartic: self.shaped.then_some(self.quartic),
            minimum: self.minimum,
            maximum: self.maximum,
            sum: self.sum,
            sketch,
            held,
        }
    }

    pub(crate) fn restore(parts: AccumulatorParts) -> Option<Self> {
        if parts.count == 0 {
            return parts.admissible().then(|| {
                let mut accumulator = Self::new();
                if let Some(values) = &parts.held {
                    accumulator.sketch = SketchState::Exact(values.clone());
                } else if let Some(bytes) = &parts.sketch {
                    accumulator.sketch = SketchState::Approximate(
                        KllSketch::deserialize(bytes).expect("an admissible empty sketch"),
                    );
                }
                accumulator
            });
        }
        if !parts.admissible() {
            return None;
        }
        let sketch = match (&parts.held, &parts.sketch) {
            (Some(values), None) => SketchState::Exact(values.clone()),
            (None, Some(bytes)) => SketchState::Approximate(KllSketch::deserialize(bytes).ok()?),
            (None, None) => SketchState::Absent,
            (Some(_), Some(_)) => return None,
        };
        Some(Self {
            count: parts.count,
            mean: parts.mean,
            squared: parts.squared,
            cubed: parts.cubed.unwrap_or_default(),
            quartic: parts.quartic.unwrap_or_default(),
            shaped: parts.cubed.is_some(),
            minimum: parts.minimum,
            maximum: parts.maximum,
            sum: parts.sum,
            sketch,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AccumulatorParts {
    pub(crate) count: u64,
    pub(crate) mean: f64,
    pub(crate) squared: f64,
    pub(crate) cubed: Option<f64>,
    pub(crate) quartic: Option<f64>,
    pub(crate) minimum: f64,
    pub(crate) maximum: f64,
    pub(crate) sum: f64,
    pub(crate) sketch: Option<Vec<u8>>,
    pub(crate) held: Option<Vec<f64>>,
}

impl AccumulatorParts {
    pub(crate) fn admissible(&self) -> bool {
        let sketch_empty = match &self.sketch {
            None => true,
            Some(bytes) => KllSketch::<KllFloat<f64>>::deserialize(bytes)
                .is_ok_and(|sketch| sketch.total_weight() == 0),
        };
        let empty = self.count == 0
            && self.mean == 0.0
            && self.squared == 0.0
            && self.cubed.is_none_or(|value| value == 0.0)
            && self.quartic.is_none_or(|value| value == 0.0)
            && self.sum == 0.0
            && self.minimum == f64::INFINITY
            && self.maximum == f64::NEG_INFINITY
            && sketch_empty;
        let shaped = self
            .cubed
            .into_iter()
            .chain(self.quartic)
            .all(|value| value.is_finite());
        let moments = match (self.cubed, self.quartic) {
            (Some(cubed), Some(quartic)) => {
                quartic >= 0.0 && cubed * cubed <= self.squared * quartic * 1.000001 + 1.0e-300
            }
            (None, None) => true,
            _ => false,
        };
        let ordered = self.count != 0
            && self.minimum <= self.mean
            && self.mean <= self.maximum
            && self.mean.is_finite()
            && self.squared.is_finite()
            && self.squared >= 0.0
            && self.sum.is_finite()
            && self.minimum.is_finite()
            && self.maximum.is_finite();
        let sketch = match &self.sketch {
            None => true,
            Some(bytes) => match KllSketch::<KllFloat<f64>>::deserialize(bytes) {
                Ok(sketch) => {
                    sketch.k() == SKETCH_K
                        && sketch.total_weight() == self.count
                        && sketch
                            .max_item()
                            .is_none_or(|value| value.into_inner().is_finite())
                }
                Err(_) => false,
            },
        };
        let held = match &self.held {
            None => true,
            Some(values) => {
                self.sketch.is_none()
                    && values.len() == self.count as usize
                    && values.len() <= EXACT_LIMIT
                    && values.iter().all(|value| value.is_finite())
            }
        };
        (empty || ordered) && shaped && moments && sketch && held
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

#[cfg(test)]
mod tests {
    use super::SampleAccumulator;

    fn sample(values: &[f64]) -> SampleAccumulator {
        let mut accumulator = SampleAccumulator::new();
        for value in values {
            accumulator.push(*value);
        }
        accumulator
    }

    #[test]
    fn moments_match_the_naive_calculation() {
        let values: Vec<f64> = (0..500)
            .map(|index| ((index * 37) % 101) as f64 / 7.0 + 0.25)
            .collect();
        let statistics = sample(&values).statistics().expect("values measure");
        let count = values.len() as f64;
        let mean = values.iter().sum::<f64>() / count;
        let m2 = values
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f64>()
            / count;
        let m3 = values
            .iter()
            .map(|value| (value - mean).powi(3))
            .sum::<f64>()
            / count;
        let m4 = values
            .iter()
            .map(|value| (value - mean).powi(4))
            .sum::<f64>()
            / count;
        let population_skew = m3 / m2.powf(1.5);
        let expected_skew = (count * (count - 1.0)).sqrt() / (count - 2.0) * population_skew;
        let excess = m4 / (m2 * m2) - 3.0;
        let expected_kurt =
            ((count - 1.0) / ((count - 2.0) * (count - 3.0))) * ((count + 1.0) * excess + 6.0);
        assert!(
            (statistics.mean() - mean).abs() < 1.0e-9,
            "mean {}",
            statistics.mean()
        );
        assert!(
            (statistics.skewness().expect("skewness") - expected_skew).abs() < 1.0e-6,
            "skewness {} against {expected_skew}",
            statistics.skewness().expect("skewness")
        );
        assert!(
            (statistics.kurtosis().expect("kurtosis") - expected_kurt).abs() < 1.0e-6,
            "kurtosis {} against {expected_kurt}",
            statistics.kurtosis().expect("kurtosis")
        );
        let mut sorted = values.clone();
        sorted.sort_by(f64::total_cmp);
        let exact = |percent: f64| {
            let position = percent / 100.0 * (sorted.len() - 1) as f64;
            let low = position.floor() as usize;
            let high = position.ceil() as usize;
            sorted[low] + (sorted[high] - sorted[low]) * (position - low as f64)
        };
        for (measured, percent) in [
            (statistics.lower_quartile().expect("quartile"), 25.0),
            (statistics.median().expect("median"), 50.0),
            (statistics.upper_quartile().expect("quartile"), 75.0),
        ] {
            let wanted = exact(percent);
            assert!(
                (measured - wanted).abs() <= 0.05 * (statistics.maximum() - statistics.minimum()),
                "quartile {percent}% measured {measured} against exact {wanted}"
            );
        }
    }

    #[test]
    fn merged_moments_match_concatenated_values() {
        let left: Vec<f64> = (0..300).map(|index| (index % 29) as f64 * 0.3).collect();
        let right: Vec<f64> = (0..200).map(|index| 20.0 + (index % 17) as f64).collect();
        let mut merged = sample(&left);
        merged.merge(&sample(&right));
        let mut joined = left.clone();
        joined.extend_from_slice(&right);
        let whole = sample(&joined).statistics().expect("values measure");
        let merged = merged.statistics().expect("values measure");
        assert!(
            (merged.skewness().expect("skewness") - whole.skewness().expect("skewness")).abs()
                < 1.0e-6,
            "merged skewness {} against {}",
            merged.skewness().expect("skewness"),
            whole.skewness().expect("skewness")
        );
        assert!(
            (merged.kurtosis().expect("kurtosis") - whole.kurtosis().expect("kurtosis")).abs()
                < 1.0e-6,
            "merged kurtosis {} against {}",
            merged.kurtosis().expect("kurtosis"),
            whole.kurtosis().expect("kurtosis")
        );
    }

    #[test]
    fn a_constant_sample_reports_no_shape() {
        let statistics = sample(&[3.0, 3.0, 3.0, 3.0, 3.0])
            .statistics()
            .expect("values measure");
        assert_eq!(
            statistics.skewness(),
            None,
            "a constant sample has no skewness"
        );
        assert_eq!(
            statistics.kurtosis(),
            None,
            "a constant sample has no kurtosis"
        );
        assert_eq!(statistics.median(), Some(3.0));
    }

    #[test]
    fn parts_round_trip_the_accumulator() {
        let values: Vec<f64> = (0..400)
            .map(|index| ((index * 53) % 89) as f64 / 3.0)
            .collect();
        let held = sample(&values);
        let restored = SampleAccumulator::restore(held.parts()).expect("the parts restore");
        let expected = sample(&values).statistics().expect("values measure");
        let measured = restored.statistics().expect("values measure");
        assert_eq!(measured.mean(), expected.mean());
        assert_eq!(measured.skewness(), expected.skewness());
        assert_eq!(measured.kurtosis(), expected.kurtosis());
    }

    #[test]
    fn a_small_sample_reports_exact_quartiles_without_a_sketch() {
        let values: Vec<f64> = (1..=10).map(f64::from).collect();
        let statistics = sample(&values).statistics().expect("values measure");
        assert_eq!(statistics.lower_quartile(), Some(3.25));
        assert_eq!(statistics.median(), Some(5.5));
        assert_eq!(statistics.upper_quartile(), Some(7.75));
        let empty = SampleAccumulator::new();
        assert_eq!(
            empty.bytes(),
            size_of::<SampleAccumulator>() as u64,
            "an untouched accumulator holds no sketch and no samples"
        );
        let small = sample(&values);
        assert!(
            small.bytes() < 1024,
            "ten samples are held exactly in {} bytes",
            small.bytes()
        );
    }

    #[test]
    fn crossing_the_exact_limit_promotes_the_held_samples() {
        let values: Vec<f64> = (0..1000).map(|index| (index % 101) as f64).collect();
        let mut accumulator = SampleAccumulator::new();
        for value in &values[..300] {
            accumulator.push(*value);
        }
        let promoted = accumulator.statistics().expect("values measure");
        assert!(
            promoted.median().is_some(),
            "a promoted accumulator still reports quartiles"
        );
        let expected = sample(&values[..300]).statistics().expect("values measure");
        assert_eq!(promoted.mean(), expected.mean());
        assert_eq!(promoted.median(), expected.median());
    }

    #[test]
    fn merging_exact_and_sketch_states_keeps_the_quartiles() {
        let left: Vec<f64> = (0..200).map(|index| (index % 37) as f64 * 0.5).collect();
        let right: Vec<f64> = (0..400).map(|index| (index % 53) as f64 * 0.25).collect();
        let mut exact_first = sample(&left);
        exact_first.merge(&sample(&right));
        let mut sketch_first = sample(&right);
        sketch_first.merge(&sample(&left));
        let mut joined = left.clone();
        joined.extend(right.iter().copied());
        let expected = sample(&joined).statistics().expect("values measure");
        for merged in [&exact_first, &sketch_first] {
            let statistics = merged.statistics().expect("values measure");
            let median = statistics.median().expect("a median");
            let wanted = expected.median().expect("a median");
            assert!(
                (median - wanted).abs() <= 0.05 * (expected.maximum() - expected.minimum()),
                "merged median {median} against {wanted}"
            );
        }
    }

    #[test]
    fn a_small_accumulator_round_trips_through_its_parts() {
        let held = sample(&[4.0, 1.0, 9.0, 2.0]);
        let restored = SampleAccumulator::restore(held.parts()).expect("the parts restore");
        let statistics = restored.statistics().expect("values measure");
        assert_eq!(
            statistics.mean(),
            held.statistics().expect("values measure").mean()
        );
        assert_eq!(
            statistics.median(),
            Some(3.0),
            "a held sample restores its exact median"
        );
    }

    #[test]
    fn the_sketch_stays_bounded_as_samples_grow() {
        let mut accumulator = SampleAccumulator::new();
        for index in 0..100_000 {
            accumulator.push((index % 251) as f64 * 0.37);
        }
        let serialized = accumulator.parts().sketch.as_ref().map_or(0, Vec::len);
        assert!(
            serialized < 8 * 1024,
            "a hundred thousand samples sketch to {serialized} bytes"
        );
        assert!(
            accumulator.bytes() < 16 * 1024,
            "a hundred thousand samples are held in {} bytes",
            accumulator.bytes()
        );
    }
}
