use std::ops::Range;

use grana_core::{Distribution, DistributionSummary, Extent};
use grana_warp::Warp;

use crate::Error;
use crate::Image;

const TILE_VOXELS: u64 = 8_388_608;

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
}
