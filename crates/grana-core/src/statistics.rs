use std::collections::BTreeSet;

use crate::{Histogram, Intensity, NoData, Noise, VoxelData, VoxelSemantics};

const DISTINCT_LIMIT: usize = 65536;

const CONSTANCY: f64 = 0.85;

const ADJACENCY_FLOOR: u64 = 64;

const NAMED_EVERY: u32 = 2;

pub(crate) const LABEL_LIMIT: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Evidence {
    integral: bool,
    pairs: u64,
    held: u64,
    held_equal: u64,
}

impl Evidence {
    pub(crate) fn empty() -> Self {
        Self {
            integral: true,
            pairs: 0,
            held: 0,
            held_equal: 0,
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
                self.held_equal += u64::from(last.to_bits() == value.to_bits());
            }
        }
        *previous = Some(value);
    }

    pub(crate) fn merge(&mut self, other: Self) {
        self.integral &= other.integral;
        self.pairs += other.pairs;
        self.held += other.held;
        self.held_equal += other.held_equal;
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
        (self.held_equal as f64 >= CONSTANCY * self.held as f64).then_some(span)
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
        assert!(labels >= 1, "a label domain names at least one label");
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
    use crate::VoxelData;

    #[test]
    fn label_domain_requires_neighbour_constancy() {
        let noise: Vec<u16> = (0..64 * 64)
            .map(|i| {
                (i as u64)
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407)
            })
            .map(|v| ((v >> 40) as u16) % 41)
            .collect();
        let measured = Statistics::census(&VoxelData::U16(noise), None);
        assert_eq!(
            measured.labels(),
            None,
            "uniform integer noise is not a label image"
        );

        let mut labels = Vec::with_capacity(64 * 64);
        for y in 0..64 {
            for x in 0..64 {
                let value = (x / 32) + 2 * (y / 32);
                labels.push(value as u16);
            }
        }
        let measured = Statistics::census(&VoxelData::U16(labels), None);
        assert_eq!(measured.labels(), Some(3));
    }
}
