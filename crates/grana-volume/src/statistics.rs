use std::collections::BTreeSet;

use crate::{Histogram, Intensity, NoData, Noise, VoxelData, VoxelSemantics};

const DISTINCT_LIMIT: usize = 65536;

const CONSTANCY: f64 = 0.7;

const SPARSITY: f64 = 0.25;

const ADJACENCY_FLOOR: u64 = 64;

const NAMED_EVERY: u32 = 2;

pub(crate) const LABEL_LIMIT: u32 = 65535;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Evidence {
    integral: bool,
    pairs: u64,
    held: u64,
    held_equal: u64,
    held_jumps: u64,
    held_spread: f64,
}

impl Evidence {
    pub(crate) fn empty() -> Self {
        Self {
            integral: true,
            pairs: 0,
            held: 0,
            held_equal: 0,
            held_jumps: 0,
            held_spread: 0.0,
        }
    }

    pub(crate) fn observe(&mut self, value: f64) {
        self.integral &= value.fract() == 0.0;
    }

    pub(crate) fn neighbour(&mut self, previous: &mut Option<f64>, value: f64) {
        if let Some(last) = *previous {
            self.pairs += 1;
            if last != 0.0 || value != 0.0 {
                self.held += 1;
                let same = last.to_bits() == value.to_bits();
                self.held_equal += u64::from(same);
                if !same {
                    self.held_jumps += 1;
                    self.held_spread += (value - last).abs();
                }
            }
        }
        *previous = Some(value);
    }

    pub(crate) fn merge(&mut self, other: Self) {
        self.integral &= other.integral;
        self.pairs += other.pairs;
        self.held += other.held;
        self.held_equal += other.held_equal;
        self.held_jumps += other.held_jumps;
        self.held_spread += other.held_spread;
    }

    pub(crate) fn domain(self, low: f64, high: f64, distinct: u32) -> Option<u32> {
        if !self.integral || low != 0.0 || self.pairs < ADJACENCY_FLOOR {
            return None;
        }
        if !(2.0..=f64::from(LABEL_LIMIT)).contains(&high) {
            return None;
        }
        let span = high as u32;
        if span > NAMED_EVERY * distinct || self.held < ADJACENCY_FLOOR {
            return None;
        }
        let constancy = self.held_equal as f64 >= CONSTANCY * self.held as f64;
        let sparsity = self.held_spread >= SPARSITY * self.held_jumps.max(1) as f64 * (high - low);
        (constancy || sparsity).then_some(span)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Measured {
    statistics: Statistics,
    histogram: Histogram,
    labels: Option<u32>,
}

impl Measured {
    pub(crate) fn of(statistics: Statistics, histogram: Histogram) -> Self {
        Self {
            statistics,
            histogram,
            labels: None,
        }
    }

    pub(crate) fn labelled(self, labels: u32) -> Self {
        Self {
            labels: Some(labels),
            ..self
        }
    }

    pub fn labels(&self) -> Option<u32> {
        self.labels
    }

    pub fn statistics(&self) -> Statistics {
        self.statistics
    }

    pub fn histogram(&self) -> &Histogram {
        &self.histogram
    }

    pub fn background(&self) -> f32 {
        self.statistics.background()
    }

    pub fn noise_at(&self, span: f32) -> Noise {
        let measured = self.statistics.intensity().span();
        if measured <= 0.0 || span <= 0.0 || !span.is_finite() {
            return self.statistics.noise();
        }
        let ratio = measured / span;
        self.statistics.noise().scaled(ratio * ratio)
    }

    pub fn into_parts(self) -> (Statistics, Histogram) {
        (self.statistics, self.histogram)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Statistics {
    intensity: Intensity,
    distinct: u32,
    semantics: VoxelSemantics,
    background: f32,
    noise: Noise,
    labels: Option<u32>,
}

impl Statistics {
    pub fn of(intensity: Intensity, distinct: u32) -> Self {
        assert!(distinct > 0, "a census counts at least one value");
        Self {
            intensity,
            distinct,
            semantics: infer(intensity, distinct),
            background: intensity.min(),
            noise: Noise::silence(),
            labels: None,
        }
    }

    pub fn empty() -> Self {
        Self {
            intensity: Intensity::new(0.0, 0.0),
            distinct: 0,
            semantics: VoxelSemantics::Empty,
            background: 0.0,
            noise: Noise::silence(),
            labels: None,
        }
    }

    pub fn declared(intensity: Intensity, semantics: VoxelSemantics) -> Self {
        assert!(
            semantics != VoxelSemantics::Empty,
            "an empty channel is constructed by Statistics::empty alone"
        );
        Self {
            intensity,
            distinct: 0,
            semantics: resolve(semantics, intensity),
            background: intensity.min(),
            noise: Noise::silence(),
            labels: None,
        }
    }

    pub fn labelled(labels: u32) -> Self {
        assert!(
            (1..=LABEL_LIMIT).contains(&labels),
            "a label domain names between one and {LABEL_LIMIT} labels"
        );
        Self {
            intensity: Intensity::new(-0.5, labels as f32 + 0.5),
            distinct: 0,
            semantics: if labels == 1 {
                VoxelSemantics::Presence
            } else {
                VoxelSemantics::Label
            },
            background: 0.0,
            noise: Noise::silence(),
            labels: Some(labels),
        }
    }

    pub fn noise(self) -> Noise {
        self.noise
    }

    pub fn with_noise(mut self, noise: Noise) -> Self {
        if self.semantics == VoxelSemantics::Scalar {
            self.noise = noise;
        }
        self
    }

    pub fn labels(self) -> Option<u32> {
        self.labels
    }

    pub fn digest(self) -> u64 {
        let mut value = 0x6a09_e667_f3bc_c909u64;
        let mut mix = |word: u64| {
            value = (value ^ word)
                .wrapping_mul(0x0000_0100_0000_01b3)
                .rotate_left(23);
        };
        mix(u64::from(self.intensity.min().to_bits()));
        mix(u64::from(self.intensity.max().to_bits()));
        mix(u64::from(self.distinct));
        mix(u64::from(self.semantics.code()));
        mix(u64::from(self.background.to_bits()));
        mix(u64::from(self.noise.value().to_bits()));
        mix(u64::from(self.noise.gradient().to_bits()));
        match self.labels {
            Some(labels) => {
                mix(1);
                mix(u64::from(labels));
            }
            None => mix(0),
        };
        value ^ (value >> 31)
    }

    pub fn census(data: &VoxelData, no_data: Option<NoData>) -> Measured {
        let mut values = BTreeSet::new();
        let mut evidence = Evidence::empty();
        let mut previous = None;
        let mut minimum = f64::INFINITY;
        let mut maximum = f64::NEG_INFINITY;
        data.for_each_present_wide(no_data, |value| {
            if !value.is_finite() {
                previous = None;
                return;
            }
            minimum = minimum.min(value);
            maximum = maximum.max(value);
            evidence.observe(value);
            evidence.neighbour(&mut previous, value);
            if values.len() <= DISTINCT_LIMIT {
                values.insert(value.to_bits());
            }
        });
        if minimum > maximum {
            let statistics = Self::empty();
            let histogram = Histogram::over(statistics.intensity());
            return Measured {
                statistics,
                histogram,
                labels: None,
            };
        }
        let distinct = u32::try_from(values.len()).unwrap_or(u32::MAX).max(1);
        let intensity = Intensity::new(
            minimum.clamp(-f64::from(f32::MAX), f64::from(f32::MAX)) as f32,
            maximum.clamp(-f64::from(f32::MAX), f64::from(f32::MAX)) as f32,
        );
        let mut histogram = Histogram::over(intensity);
        data.for_each_present_wide(no_data, |value| histogram.add(value));
        let statistics = Self::of(intensity, distinct).with_background(histogram.background());
        let measured = Measured {
            statistics,
            histogram,
            labels: None,
        };
        match evidence.domain(minimum, maximum, distinct) {
            Some(labels) => measured.labelled(labels),
            None => measured,
        }
    }

    pub fn intensity(self) -> Intensity {
        self.intensity
    }

    pub fn distinct(self) -> u32 {
        self.distinct
    }

    pub fn semantics(self) -> VoxelSemantics {
        self.semantics
    }

    pub fn background(self) -> f32 {
        self.background
    }

    pub fn with_background(mut self, background: f32) -> Self {
        assert!(
            background.is_finite(),
            "a channel background is a finite value"
        );
        self.background = background.clamp(self.intensity.min(), self.intensity.max());
        self
    }

    pub fn folded(self, other: Self) -> Self {
        let intensity = Intensity::new(
            self.intensity.min().min(other.intensity.min()),
            self.intensity.max().max(other.intensity.max()),
        );
        let semantics = match (self.semantics, other.semantics) {
            (VoxelSemantics::Empty, kept) | (kept, VoxelSemantics::Empty) => kept,
            (left, right) if left == right => left,
            _ => VoxelSemantics::Scalar,
        };
        let noise = match self.noise.loudness() >= other.noise.loudness() {
            true => self.noise,
            false => other.noise,
        };
        Self {
            intensity,
            distinct: self.distinct.max(other.distinct),
            semantics,
            background: self.background.min(other.background),
            noise,
            labels: self.labels.filter(|held| Some(*held) == other.labels),
        }
    }
}

fn resolve(semantics: VoxelSemantics, intensity: Intensity) -> VoxelSemantics {
    if semantics == VoxelSemantics::Label && intensity.min() >= -0.5 && intensity.max() <= 1.5 {
        VoxelSemantics::Presence
    } else {
        semantics
    }
}

fn infer(intensity: Intensity, distinct: u32) -> VoxelSemantics {
    let binary = distinct <= 2 && intensity.min() >= 0.0 && intensity.max() <= 1.0;
    if binary {
        VoxelSemantics::Presence
    } else {
        VoxelSemantics::Scalar
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plateaus(values: &[f64]) -> Evidence {
        let mut evidence = Evidence::empty();
        let mut previous = None;
        for value in values.iter().cycle().take(values.len() * 40) {
            evidence.observe(*value);
            evidence.neighbour(&mut previous, *value);
        }
        evidence
    }

    #[test]
    fn a_label_domain_holds_far_more_than_the_old_ceiling() {
        let mut values = Vec::new();
        for label in 0..=600u32 {
            for _ in 0..5 {
                values.push(f64::from(label));
            }
        }
        let held = plateaus(&values);
        assert_eq!(
            held.domain(0.0, 600.0, 601),
            Some(600),
            "ids past a byte stay a label domain"
        );
        assert_eq!(
            held.domain(0.0, 70_000.0, 70_001),
            None,
            "an id past the unit space holds no label table"
        );
        assert_eq!(
            plateaus(&[0.0, 0.0, 1.0, 1.0, 999.0, 999.0]).domain(0.0, 999.0, 3),
            None,
            "a span far wider than its ids stays scalar"
        );
        let mut holes = Vec::new();
        for label in [0.0f64, 2.0, 5.0, 8.0] {
            for _ in 0..5 {
                holes.push(label);
            }
        }
        assert_eq!(
            plateaus(&holes).domain(0.0, 8.0, 4),
            Some(8),
            "ids with small holes name the rows their span covers"
        );
    }

    #[test]
    fn a_binary_label_domain_reduces_by_presence_and_stays_indexed() {
        let binary = Statistics::labelled(1);
        assert_eq!(
            binary.semantics(),
            VoxelSemantics::Presence,
            "a single foreground label keeps its fine structure by presence"
        );
        assert_eq!(binary.labels(), Some(1), "the domain stays a label domain");
        assert_eq!(
            binary.semantics().reduction(),
            crate::Reduction::Presence,
            "one foreground voxel in eight survives the pyramid"
        );
        let multi = Statistics::labelled(2);
        assert_eq!(multi.semantics(), VoxelSemantics::Label);
        assert_eq!(
            multi.semantics().reduction(),
            crate::Reduction::Dominant,
            "two or more labels still vote"
        );
    }

    #[test]
    fn a_censused_binary_mask_is_presence_without_a_label_domain() {
        let mut mask = Vec::new();
        for _ in 0..200 {
            mask.extend_from_slice(&[0u8, 0, 1, 1]);
        }
        let measured = Statistics::census(&VoxelData::U8(mask), None);
        assert_eq!(
            measured.statistics().semantics(),
            VoxelSemantics::Presence,
            "a bare binary mask reduces by presence"
        );
        assert_eq!(
            measured.labels(),
            None,
            "census alone never promotes a mask to a label domain"
        );
        let mut labels = Vec::new();
        for _ in 0..200 {
            labels.extend_from_slice(&[0u8, 0, 1, 1, 2, 2]);
        }
        let measured = Statistics::census(&VoxelData::U8(labels), None);
        assert_eq!(measured.labels(), Some(2), "three ids form a label domain");
        assert_eq!(
            measured.statistics().semantics(),
            VoxelSemantics::Scalar,
            "census keeps scalar statistics; the label domain lands on the channel"
        );
    }

    #[test]
    fn a_declared_binary_label_domain_resolves_to_presence() {
        for intensity in [
            Intensity::new(-0.5, 1.5),
            Intensity::new(0.0, 1.0),
            Intensity::new(0.0, 0.0),
        ] {
            assert_eq!(
                Statistics::declared(intensity, VoxelSemantics::Label).semantics(),
                VoxelSemantics::Presence,
                "a declared domain over {intensity:?} names one foreground"
            );
        }
        assert_eq!(
            Statistics::declared(Intensity::new(0.0, 2.0), VoxelSemantics::Label).semantics(),
            VoxelSemantics::Label,
            "a domain reaching label two still votes"
        );
        assert_eq!(
            Statistics::declared(Intensity::new(0.0, 1.0), VoxelSemantics::Scalar).semantics(),
            VoxelSemantics::Scalar,
            "a scalar declaration keeps its meaning"
        );
    }
}
