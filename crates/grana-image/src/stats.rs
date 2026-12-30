use std::ops::Range;

use grana_core::{Distribution, DistributionSummary, Extent};
use grana_warp::Warp;

use crate::Error;
use crate::Image;

const TILE_VOXELS: u64 = 8_388_608;

#[derive(Clone, Copy, Debug)]
pub struct SliceStatistics {
    frame: u32,
    channel: usize,
    slice: u32,
    summary: DistributionSummary,
    zero: u64,
}

impl SliceStatistics {
    pub fn frame(self) -> u32 {
        self.frame
    }

    pub fn channel(self) -> usize {
        self.channel
    }

    pub fn slice(self) -> u32 {
        self.slice
    }

    pub fn summary(self) -> DistributionSummary {
        self.summary
    }

    pub fn zero(self) -> u64 {
        self.zero
    }
}

fn tiles(extent: Extent) -> Vec<[Range<u32>; 3]> {
    let mut width = extent.x();
    let mut height = extent.y();
    while u64::from(width) * u64::from(height) > TILE_VOXELS {
        if width >= height {
            width = width.div_ceil(2);
        } else {
            height = height.div_ceil(2);
        }
    }
    let plane = u64::from(width) * u64::from(height);
    let depth = (TILE_VOXELS / plane).clamp(1, u64::from(extent.z())) as u32;
    let mut regions = Vec::new();
    let mut z = 0;
    while z < extent.z() {
        let z_end = (z + depth).min(extent.z());
        let mut y = 0;
        while y < extent.y() {
            let y_end = (y + height).min(extent.y());
            let mut x = 0;
            while x < extent.x() {
                let x_end = (x + width).min(extent.x());
                regions.push([x..x_end, y..y_end, z..z_end]);
                x = x_end;
            }
            y = y_end;
        }
        z = z_end;
    }
    regions
}

impl Image {
    pub fn exact_statistics(&self) -> Result<Vec<DistributionSummary>, Error> {
        let pyramid = self.pyramid();
        let extent = pyramid.level(0).extent();
        let frames = pyramid.frame_count();
        let regions = tiles(extent);
        let channels = pyramid.channels();
        let mut distributions = channels
            .iter()
            .map(|info| Distribution::new(info.format()))
            .collect::<Vec<_>>();
        for time in 0..frames {
            for region in &regions {
                for (channel, distribution) in distributions.iter_mut().enumerate() {
                    let data = self.read_region(time, 0, channel, region, &Warp::IDENTITY)?;
                    distribution.add(&data, channels[channel].no_data());
                }
            }
        }
        let pending = distributions
            .iter_mut()
            .enumerate()
            .filter_map(|(channel, distribution)| {
                distribution.needs_histogram().then(|| {
                    distribution.prepare_histogram();
                    channel
                })
            })
            .collect::<Vec<_>>();
        if !pending.is_empty() {
            for time in 0..frames {
                for region in &regions {
                    for &channel in &pending {
                        let data = self.read_region(time, 0, channel, region, &Warp::IDENTITY)?;
                        distributions[channel].add(&data, channels[channel].no_data());
                    }
                }
            }
        }
        Ok(distributions
            .into_iter()
            .map(Distribution::summary)
            .collect())
    }

    pub fn slice_statistics(&self) -> Result<Vec<SliceStatistics>, Error> {
        let pyramid = self.pyramid();
        let extent = pyramid.level(0).extent();
        let frames = pyramid.frame_count();
        let channels = pyramid.channels();
        let mut per_channel = (0..channels.len())
            .map(|_| Vec::with_capacity(frames as usize * extent.z() as usize))
            .collect::<Vec<_>>();
        for time in 0..frames {
            for slice in 0..extent.z() {
                let ranges = [0..extent.x(), 0..extent.y(), slice..slice + 1];
                for (channel, rows) in per_channel.iter_mut().enumerate() {
                    let info = &channels[channel];
                    let no_data = info.no_data();
                    let data = self.read_region(time, 0, channel, &ranges, &Warp::IDENTITY)?;
                    let mut distribution = Distribution::new(info.format());
                    distribution.add(&data, no_data);
                    if distribution.needs_histogram() {
                        distribution.prepare_histogram();
                        distribution.add(&data, no_data);
                    }
                    let mut zero = 0u64;
                    data.for_each_present_wide(no_data, |value| {
                        if value == 0.0 {
                            zero += 1;
                        }
                    });
                    rows.push(SliceStatistics {
                        frame: time,
                        channel,
                        slice,
                        summary: distribution.summary(),
                        zero,
                    });
                }
            }
        }
        Ok(per_channel.into_iter().flatten().collect())
    }
}
