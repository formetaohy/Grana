use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::ops::Range;

use rayon::prelude::*;

use crate::statistics::Evidence;
use crate::{Extent, Histogram, Intensity, Measured, NoData, Statistics, VoxelData};

const VOXEL_BUDGET: u64 = 4 << 20;

const BLOCK_SIDE: u32 = 32;

const FRAME_LIMIT: u32 = 4;

const DISTINCT_LIMIT: usize = 1024;

struct Band {
    blocks: Vec<[Range<u32>; 3]>,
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
        let budget = (VOXEL_BUDGET / u64::from(samples)).max(1);
        Self {
            frames,
            samples,
            bands: spread(extent, budget),
        }
    }

    pub fn windows(&self) -> &[[Range<u32>; 3]] {
        self.bands
            .first()
            .map_or(&[], |band| band.blocks.as_slice())
    }

    pub fn measure<E: Send>(
        &mut self,
        no_data: Option<NoData>,
        read: impl Fn(u32, [Range<u32>; 3]) -> Result<VoxelData, E> + Sync,
    ) -> Result<Measured, E> {
        let mut totals = Totals::empty();
        let mut sampled: Vec<Vec<VoxelData>> = Vec::with_capacity(self.samples as usize);
        for sample in 0..self.samples {
            let time = sample * self.frames / self.samples;
            let bands = self
                .bands
                .par_iter()
                .map(|band| {
                    let mut held = Totals::empty();
                    let mut blocks = Vec::with_capacity(band.blocks.len());
                    for block in &band.blocks {
                        let data = read(time, block.clone())?;
                        held.add(&data, no_data);
                        blocks.push(data);
                    }
                    Ok((held, blocks))
                })
                .collect::<Result<Vec<(Totals, Vec<VoxelData>)>, E>>()?;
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
                        block.for_each_present_wide(no_data, |value| held.add(value));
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
    distinct: BTreeSet<u64>,
    evidence: Evidence,
}

impl Totals {
    fn empty() -> Self {
        Self {
            minimum: f64::INFINITY,
            maximum: f64::NEG_INFINITY,
            distinct: BTreeSet::new(),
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
        let intensity = if self.minimum > self.maximum {
            Intensity::new(0.0, 0.0)
        } else {
            Intensity::new(self.minimum as f32, self.maximum as f32)
        };
        let counted = u32::try_from(self.distinct.len())
            .unwrap_or(u32::MAX)
            .max(1);
        Statistics::of(intensity, counted)
    }
}

fn spread(extent: Extent, budget: u64) -> Vec<Band> {
    let block = u64::from(BLOCK_SIDE).pow(3);
    let per_axis = (budget / block).max(1) as f64;
    let per_axis = per_axis.powf(1.0 / 3.0) as u32;
    let per_axis = per_axis.max(1);
    let limit = [extent.x(), extent.y(), extent.z()];
    let chunks = limit.map(|value| value.div_ceil(BLOCK_SIDE).max(1));
    let counts = [0, 1, 2].map(|axis| per_axis.min(chunks[axis]));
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
    (0..count).map(|index| index * chunks / count).collect()
}

fn extent_of(chunk: u32, chunks: u32, limit: u32) -> Range<u32> {
    let start = u64::from(chunk) * u64::from(limit) / u64::from(chunks);
    let end = (u64::from(chunk + 1) * u64::from(limit) / u64::from(chunks)).min(u64::from(limit));
    start as u32..end as u32
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn a_census_reads_every_window_once() {
        for extent in [
            Extent::new(1, 1, 4097),
            Extent::new(3, 5, 19),
            Extent::new(252, 252, 19),
            Extent::new(97, 33, 129),
        ] {
            let mut census = Census::of(extent, 1);
            let windows = std::sync::Mutex::new(Vec::new());
            let measured = census
                .measure(None, |_, ranges| {
                    let voxels = ranges
                        .iter()
                        .map(|range| (range.end - range.start) as usize)
                        .product::<usize>();
                    let value = {
                        let mut held = windows
                            .lock()
                            .expect("a counted census records its windows");
                        held.push(ranges.each_ref().map(|range| (range.start, range.end)));
                        1 + (held.len() % 2) as u8
                    };
                    Ok::<VoxelData, ()>(VoxelData::U8(vec![value; voxels]))
                })
                .expect("a counted census reads its windows");
            let windows = windows
                .into_inner()
                .expect("a counted census records its windows");
            let distinct = windows
                .iter()
                .copied()
                .collect::<BTreeSet<[(u32, u32); 3]>>();
            assert_eq!(
                distinct.len(),
                windows.len(),
                "{extent:?}: a census samples a set of windows, not {} reads of {}",
                windows.len(),
                distinct.len()
            );
            let voxels = windows
                .iter()
                .map(|ranges| {
                    ranges
                        .iter()
                        .map(|(start, end)| u64::from(end - start))
                        .product::<u64>()
                })
                .sum::<u64>();
            assert!(
                voxels <= VOXEL_BUDGET,
                "{extent:?}: a census reads {voxels} voxels, past its {VOXEL_BUDGET} voxel budget"
            );
            assert_eq!(
                measured.histogram().bins().iter().sum::<u32>(),
                voxels as u32,
                "{extent:?}: the profile weighs every voxel the census read"
            );
        }
    }
}
