mod grid;
mod sampling;
mod scan;
mod test;

use std::ops::Range;

use grana_base::fault::Fault;
use grana_core::{Intensity, VoxelData};

pub use sampling::{ColocSampling, coloc_sampling};
pub use scan::{ColocScan, ColocScanConfig};

pub(crate) type ColocRead<'a> =
    dyn Fn(u32, usize, &[Range<u32>; 3]) -> Result<VoxelData, Fault> + Sync + 'a;

pub(crate) fn unit(scale: [f32; 2], value: f64) -> f32 {
    if value.is_finite() {
        (((value - f64::from(scale[0])) * f64::from(scale[1])).clamp(0.0, 1.0)) as f32
    } else {
        0.0
    }
}

pub(crate) fn scale(intensity: Intensity) -> [f32; 2] {
    let span = intensity.span();
    if span > 0.0 {
        [intensity.min(), 1.0 / span]
    } else {
        [intensity.min(), 0.0]
    }
}
