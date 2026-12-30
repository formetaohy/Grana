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
        let mut summaries = Vec::with_capacity(pyramid.channel_count());
        for channel in 0..pyramid.channel_count() {
            let info = &pyramid.channels()[channel];
            let no_data = info.no_data();
            let mut distribution = Distribution::new(info.format());
            for time in 0..frames {
                for region in &regions {
                    let data = self.read_region(time, 0, channel, region, &Warp::IDENTITY)?;
                    distribution.add(&data, no_data);
                }
            }
            if distribution.needs_histogram() {
                distribution.prepare_histogram();
                for time in 0..frames {
                    for region in &regions {
                        let data = self.read_region(time, 0, channel, region, &Warp::IDENTITY)?;
                        distribution.add(&data, no_data);
                    }
                }
            }
            summaries.push(distribution.summary());
        }
        Ok(summaries)
    }

    pub fn slice_statistics(&self) -> Result<Vec<SliceStatistics>, Error> {
        let pyramid = self.pyramid();
        let extent = pyramid.level(0).extent();
        let frames = pyramid.frame_count();
        let mut rows =
            Vec::with_capacity(pyramid.channel_count() * frames as usize * extent.z() as usize);
        for channel in 0..pyramid.channel_count() {
            let info = &pyramid.channels()[channel];
            let no_data = info.no_data();
            for time in 0..frames {
                for slice in 0..extent.z() {
                    let ranges = [0..extent.x(), 0..extent.y(), slice..slice + 1];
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
        Ok(rows)
    }
}
