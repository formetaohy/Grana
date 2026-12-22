use std::collections::BTreeMap;
use std::collections::HashSet;
use std::ops::Range;

use rayon::prelude::*;

use crate::statistics::Evidence;
use crate::{Extent, Histogram, Intensity, Measured, NoData, Statistics, VoxelData};

const VOXEL_BUDGET: u64 = 4 << 20;

const THIN_VOXEL_BUDGET: u64 = 64 << 20;

const BLOCK_SIDE: u32 = 32;

const FRAME_LIMIT: u32 = 4;

const DISTINCT_LIMIT: usize = 1024;

struct Band {
    blocks: Vec<[Range<u32>; 3]>,
}

struct Sampled {
    ranges: [Range<u32>; 3],
    data: VoxelData,
}

pub struct Census {
    frames: u32,
    samples: u32,
    bands: Vec<Band>,
}

impl Census {
    pub fn of(extent: Extent, frames: u32) -> Self {
        assert!(frames > 0, "a census samples a pyramid with frames");
        let samples = frames.clamp(1, FRAME_LIMIT);
        let thin = extent.z() == 1;
        let plane = u64::from(extent.x()) * u64::from(extent.y()) * u64::from(extent.z());
        let full = u64::from(extent.x().div_ceil(BLOCK_SIDE))
            * u64::from(extent.y().div_ceil(BLOCK_SIDE))
            * u64::from(extent.x().min(BLOCK_SIDE))
            * u64::from(extent.y().min(BLOCK_SIDE));
        let budget = match thin && full.saturating_mul(u64::from(samples)) <= THIN_VOXEL_BUDGET {
            true => full.max(plane),
            false => (VOXEL_BUDGET / u64::from(samples)).max(1),
        };
        Self {
            frames,
            samples,
            bands: spread(extent, budget),
        }
    }

    pub fn planes(&self) -> impl Iterator<Item = &[[Range<u32>; 3]]> {
        self.bands.iter().map(|band| band.blocks.as_slice())
    }

    pub fn measure<E: Send>(
        &mut self,
        no_data: Option<NoData>,
        read: impl Fn(u32, [Range<u32>; 3]) -> Result<VoxelData, E> + Sync,
    ) -> Result<Measured, E> {
        let mut totals = Totals::empty();
        let mut sampled: Vec<Vec<Sampled>> = Vec::with_capacity(self.samples as usize);
        for sample in 0..self.samples {
            let time = if self.samples == 1 || self.frames == 1 {
                0
            } else {
                (u64::from(sample) * u64::from(self.frames - 1) / u64::from(self.samples - 1))
                    as u32
            };
            let bands = self
                .bands
                .par_iter()
                .map(|band| {
                    let mut held = Totals::empty();
                    let mut blocks = Vec::with_capacity(band.blocks.len());
                    for block in &band.blocks {
                        let data = read(time, block.clone())?;
                        held.add(&data, no_data);
                        blocks.push(Sampled {
                            ranges: block.clone(),
                            data,
                        });
                    }
                    Ok((held, blocks))
                })
                .collect::<Result<Vec<(Totals, Vec<Sampled>)>, E>>()?;
            let mut retained = Vec::new();
            for (held, blocks) in bands {
                totals.merge(held);
                retained.extend(blocks);
            }
            sampled.push(retained);
        }
        let labels = totals.domain();
        let statistics = totals.statistics();
        let intensity = statistics.intensity();
        let histogram = sampled
            .par_iter()
            .fold(
                || Histogram::over(intensity),
                |mut held, blocks| {
                    for block in blocks {
                        block
                            .data
                            .for_each_present_wide(no_data, |value| held.add(value));
                    }
                    held
                },
            )
            .reduce(
                || Histogram::over(intensity),
                |mut left, right| {
                    left.merge(&right);
                    left
                },
            );
        let statistics = statistics.with_background(histogram.background());
        let noise = crate::noise::measure(
            &sampled
                .iter()
                .flatten()
                .map(|block| {
                    (
                        block.ranges[0].end - block.ranges[0].start,
                        block.ranges[1].end - block.ranges[1].start,
                        block.ranges[2].end - block.ranges[2].start,
                        &block.data,
                    )
                })
                .collect::<Vec<_>>(),
            statistics.intensity().span(),
        );
        let statistics = statistics.with_noise(noise);
        let measured = Measured::of(statistics, histogram);
        Ok(match labels {
            Some(labels) => measured.labelled(labels),
            None => measured,
        })
    }
}

struct Totals {
    minimum: f64,
    maximum: f64,
    distinct: HashSet<u64, foldhash::fast::RandomState>,
    evidence: Evidence,
}

impl Totals {
    fn empty() -> Self {
        Self {
            minimum: f64::INFINITY,
            maximum: f64::NEG_INFINITY,
            distinct: HashSet::default(),
            evidence: Evidence::empty(),
        }
    }

    fn add(&mut self, data: &VoxelData, no_data: Option<NoData>) {
        let evidence = &mut self.evidence;
        let mut previous = None;
        data.for_each_present_wide(no_data, |value| {
            if !value.is_finite() {
                return;
            }
            self.minimum = self.minimum.min(value);
            self.maximum = self.maximum.max(value);
            evidence.observe(value);
            evidence.neighbour(&mut previous, value);
            if self.distinct.len() <= DISTINCT_LIMIT {
                self.distinct.insert(value.to_bits());
            }
        });
    }

    fn merge(&mut self, other: Self) {
        self.minimum = self.minimum.min(other.minimum);
        self.maximum = self.maximum.max(other.maximum);
        self.evidence.merge(other.evidence);
        if self.distinct.len() <= DISTINCT_LIMIT {
            self.distinct.extend(other.distinct);
        }
    }

    fn domain(&self) -> Option<u32> {
        let distinct = u32::try_from(self.distinct.len()).unwrap_or(u32::MAX);
        self.evidence.domain(self.minimum, self.maximum, distinct)
    }

    fn statistics(self) -> Statistics {
        if self.distinct.is_empty() {
            return Statistics::empty();
        }
        let intensity = Intensity::new(
            self.minimum
                .clamp(-f64::from(f32::MAX), f64::from(f32::MAX)) as f32,
            self.maximum
                .clamp(-f64::from(f32::MAX), f64::from(f32::MAX)) as f32,
        );
        let counted = u32::try_from(self.distinct.len()).unwrap_or(u32::MAX);
        Statistics::of(intensity, counted)
    }
}

fn spread(extent: Extent, budget: u64) -> Vec<Band> {
    let limit = [extent.x(), extent.y(), extent.z()];
    let chunks = limit.map(|value| value.div_ceil(BLOCK_SIDE).max(1));
    let total = chunks
        .iter()
        .map(|value| u64::from(*value))
        .product::<u64>();
    let block = limit
        .iter()
        .map(|value| u64::from((*value).min(BLOCK_SIDE)))
        .product::<u64>()
        .max(1);
    let fitting = budget / block;
    let counts = if fitting >= total {
        chunks
    } else {
        let per_axis = (fitting.max(1) as f64).powf(1.0 / 3.0) as u32;
        [0, 1, 2].map(|axis| per_axis.max(1).min(chunks[axis]))
    };
    let windows = [0, 1, 2].map(|axis| sampled(chunks[axis], counts[axis]));
    let mut planes: BTreeMap<u32, Vec<[Range<u32>; 3]>> = BTreeMap::new();
    for chunk in &windows[2] {
        let z = extent_of(*chunk, chunks[2], limit[2]);
        for plane in z.clone() {
            let held = planes.entry(plane).or_default();
            for chunk in &windows[1] {
                let y = extent_of(*chunk, chunks[1], limit[1]);
                for chunk in &windows[0] {
                    let x = extent_of(*chunk, chunks[0], limit[0]);
                    held.push([x.clone(), y.clone(), plane..plane + 1]);
                }
            }
        }
    }
    planes.into_values().map(|blocks| Band { blocks }).collect()
}

fn sampled(chunks: u32, count: u32) -> Vec<u32> {
    assert!(
        count >= 1 && count <= chunks,
        "a sampled axis takes between one and all of its chunks"
    );
    if count == 1 {
        return vec![chunks / 2];
    }
    (0..count)
        .map(|index| (u64::from(index) * u64::from(chunks - 1) / u64::from(count - 1)) as u32)
        .collect()
}

fn extent_of(chunk: u32, chunks: u32, limit: u32) -> Range<u32> {
    let start = u64::from(chunk) * u64::from(limit) / u64::from(chunks);
    let end = (u64::from(chunk + 1) * u64::from(limit) / u64::from(chunks)).min(u64::from(limit));
    start as u32..end as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thin_plane_that_fits_the_budget_is_sampled_whole() {
        let extent = Extent::new(1100, 700, 1);
        let bands = spread(extent, VOXEL_BUDGET);
        let blocks: usize = bands.iter().map(|band| band.blocks.len()).sum();
        let expected =
            extent.x().div_ceil(BLOCK_SIDE) as usize * extent.y().div_ceil(BLOCK_SIDE) as usize;
        assert_eq!(blocks, expected);
    }

    #[test]
    fn a_large_thin_plane_is_sampled_whole_until_the_thin_budget() {
        let extent = Extent::new(4096, 4096, 1);
        let census = Census::of(extent, 4);
        let blocks: usize = census.bands.iter().map(|band| band.blocks.len()).sum();
        let expected =
            extent.x().div_ceil(BLOCK_SIDE) as usize * extent.y().div_ceil(BLOCK_SIDE) as usize;
        assert_eq!(blocks, expected);
    }
}
