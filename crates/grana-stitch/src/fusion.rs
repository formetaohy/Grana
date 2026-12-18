use std::ops::Range;

use grana_volume::{Extent, Spacing};
use grana_warp::Warp;

use crate::Error;

const GATHER_MARGIN: f32 = 1.0;
const BORDER: f64 = 1.0e-3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Region {
    origin: [u32; 3],
    length: [u32; 3],
}

impl Region {
    pub(crate) fn new(origin: [u32; 3], length: [u32; 3]) -> Self {
        assert!(
            length.iter().all(|value| *value > 0),
            "a fused region spans at least one voxel on every axis"
        );
        Self { origin, length }
    }

    pub(crate) fn origin(self) -> [u32; 3] {
        self.origin
    }

    pub(crate) fn length(self) -> [u32; 3] {
        self.length
    }

    pub(crate) fn voxels(self) -> usize {
        self.length.iter().map(|value| *value as usize).product()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Grid {
    origin: [f32; 3],
    spacing: Spacing,
}

impl Grid {
    pub(crate) fn new(origin: [f32; 3], spacing: Spacing) -> Self {
        assert!(
            origin.iter().all(|value| value.is_finite()),
            "a fusion grid holds a finite origin"
        );
        Self { origin, spacing }
    }

    fn corner(self, index: [f32; 3]) -> [f32; 3] {
        let spacing = self.spacing.axes();
        [0, 1, 2].map(|axis| self.origin[axis] + index[axis] * spacing[axis])
    }
}

pub(crate) trait Sampler {
    fn extent(&self) -> Extent;
    fn spacing(&self) -> Spacing;
    fn read(&self, ranges: &[Range<u32>; 3]) -> Result<Vec<f32>, Error>;
}

pub(crate) struct View<'a> {
    sampler: &'a dyn Sampler,
    origin: [f32; 3],
    warp: Warp,
    feather: f32,
}

impl<'a> View<'a> {
    pub(crate) fn new(
        sampler: &'a dyn Sampler,
        origin: [f32; 3],
        warp: Warp,
        feather: f32,
    ) -> Self {
        assert!(
            origin.iter().all(|value| value.is_finite()),
            "a fused view holds a finite origin"
        );
        assert!(
            feather.is_finite() && feather >= 0.0,
            "a fused view feathers over a finite non-negative margin"
        );
        Self {
            sampler,
            origin,
            warp,
            feather,
        }
    }
}

pub(crate) fn blend(
    grid: &Grid,
    region: Region,
    views: &[View<'_>],
    out: &mut [f32],
) -> Result<(), Error> {
    assert_eq!(
        out.len(),
        region.voxels(),
        "a fused region fills every voxel it spans"
    );
    out.fill(0.0);
    let mut weights = vec![0.0f32; region.voxels()];
    for view in views {
        contribute(grid, region, view, out, &mut weights)?;
    }
    for (value, weight) in out.iter_mut().zip(&weights) {
        *value = if *weight > 0.0 { *value / *weight } else { 0.0 };
    }
    Ok(())
}

fn contribute(
    grid: &Grid,
    region: Region,
    view: &View<'_>,
    out: &mut [f32],
    weights: &mut [f32],
) -> Result<(), Error> {
    let Some(coverage) = cover(grid, region, view)? else {
        return Ok(());
    };
    let spacing = view.sampler.spacing().axes();
    let source = view.sampler.extent();
    let dims = [source.x(), source.y(), source.z()];
    let length = region.length();
    let origin = region.origin();
    let stride = [length[0] as usize, length[1] as usize];
    for z in 0..length[2] as usize {
        for y in 0..length[1] as usize {
            for x in 0..length[0] as usize {
                let center = [
                    (origin[0] as usize + x) as f32 + 0.5,
                    (origin[1] as usize + y) as f32 + 0.5,
                    (origin[2] as usize + z) as f32 + 0.5,
                ];
                let placed = view.warp.placed(grid.corner(center));
                let voxel = [0, 1, 2].map(|axis| {
                    (f64::from(placed[axis]) - f64::from(view.origin[axis]))
                        / f64::from(spacing[axis])
                });
                let point = voxel.map(|value| value - 0.5);
                let room = [0, 1, 2].map(|axis| f64::from(dims[axis]) - 1.0);
                let inside =
                    (0..3).all(|axis| point[axis] >= -BORDER && point[axis] <= room[axis] + BORDER);
                if !inside {
                    continue;
                }
                let clamped = [0, 1, 2].map(|axis| point[axis].clamp(0.0, room[axis]));
                let feather = feather(clamped.map(|value| value + 0.5), dims, view.feather);
                if feather <= 0.0 {
                    continue;
                }
                let local = [0, 1, 2].map(|axis| clamped[axis] as f32 - coverage.base[axis] as f32);
                let Some(value) = sample(&coverage.values, coverage.extent, local) else {
                    continue;
                };
                let slot = x + stride[0] * (y + stride[1] * z);
                out[slot] += value * feather;
                weights[slot] += feather;
            }
        }
    }
    Ok(())
}

struct Coverage {
    values: Vec<f32>,
    extent: Extent,
    base: [u32; 3],
}

fn cover(grid: &Grid, region: Region, view: &View<'_>) -> Result<Option<Coverage>, Error> {
    let source = view.sampler.extent();
    let dims = [source.x(), source.y(), source.z()];
    let Some(ranges) = gather(grid, region, view, dims) else {
        return Ok(None);
    };
    let extent = Extent::new(
        ranges[0].len() as u32,
        ranges[1].len() as u32,
        ranges[2].len() as u32,
    );
    let values = view.sampler.read(&ranges)?;
    if values.len() != extent.voxel_count() as usize {
        return Err(Error::new(format!(
            "a fused view yields {} voxels for {} requested",
            values.len(),
            extent.voxel_count()
        )));
    }
    Ok(Some(Coverage {
        values,
        extent,
        base: [ranges[0].start, ranges[1].start, ranges[2].start],
    }))
}

fn gather(grid: &Grid, region: Region, view: &View<'_>, dims: [u32; 3]) -> Option<[Range<u32>; 3]> {
    let length = region.length();
    let origin = region.origin();
    let spacing = view.sampler.spacing().axes();
    let mut low = [f32::INFINITY; 3];
    let mut high = [f32::NEG_INFINITY; 3];
    let mut low_world = [f32::INFINITY; 3];
    let mut high_world = [f32::NEG_INFINITY; 3];
    for corner in 0..8usize {
        let index = [0usize, 1, 2].map(|axis| {
            if (corner >> axis) & 1 == 1 {
                (origin[axis] + length[axis]) as f32
            } else {
                origin[axis] as f32
            }
        });
        let world = grid.corner(index);
        let placed = view.warp.placed(world);
        for axis in 0..3 {
            low[axis] = low[axis].min(placed[axis]);
            high[axis] = high[axis].max(placed[axis]);
            low_world[axis] = low_world[axis].min(world[axis]);
            high_world[axis] = high_world[axis].max(world[axis]);
        }
    }
    let reach = if view.warp.deformed() {
        view.warp.bound(low_world, high_world)
    } else {
        0.0
    };
    let mut ranges: [Range<u32>; 3] = std::array::from_fn(|_| 0..0);
    for axis in 0..3 {
        let room = dims[axis] as f32 - 1.0;
        let stride = spacing[axis];
        let held = [
            low[axis] - view.origin[axis],
            high[axis] - view.origin[axis],
        ];
        let first = ((held[0] - reach) / stride - 0.5 - GATHER_MARGIN).floor();
        let last = ((held[1] + reach) / stride - 0.5 + GATHER_MARGIN).ceil();
        if last < 0.0 || first > room {
            return None;
        }
        let first = first.clamp(0.0, room) as u32;
        let last = (last.clamp(0.0, room) as u32 + 1).min(dims[axis]);
        if last <= first {
            return None;
        }
        ranges[axis] = first..last;
    }
    Some(ranges)
}

fn feather(voxel: [f64; 3], dims: [u32; 3], margin: f32) -> f32 {
    if margin <= 0.0 {
        return 1.0;
    }
    let mut weight = 1.0f32;
    for axis in 0..3 {
        let room = f64::from(dims[axis]).max(1.0);
        let distance = voxel[axis].min(room - voxel[axis]).max(0.0);
        let ramp = (distance / f64::from(margin)).clamp(0.0, 1.0) as f32;
        weight *= ramp * ramp * (3.0 - 2.0 * ramp);
    }
    weight
}

fn sample(values: &[f32], extent: Extent, point: [f32; 3]) -> Option<f32> {
    let dims = [
        extent.x() as usize,
        extent.y() as usize,
        extent.z() as usize,
    ];
    let mut base = [0usize; 3];
    let mut fraction = [0.0f32; 3];
    for axis in 0..3 {
        let room = dims[axis].saturating_sub(2);
        let floor = point[axis].floor();
        let held = (floor as isize).clamp(0, room as isize) as usize;
        base[axis] = held;
        fraction[axis] = (point[axis] - held as f32).clamp(0.0, 1.0);
    }
    let mut total = 0.0f32;
    let mut kept = 0.0f32;
    for corner in 0..8usize {
        let mut weight = 1.0f32;
        let mut index = [0usize; 3];
        for axis in 0..3 {
            let high = (corner >> axis) & 1 == 1;
            let fraction = if high {
                fraction[axis]
            } else {
                1.0 - fraction[axis]
            };
            weight *= fraction;
            index[axis] = (base[axis] + usize::from(high)).min(dims[axis] - 1);
        }
        if weight <= 0.0 {
            continue;
        }
        let held = values[index[0] + dims[0] * (index[1] + dims[1] * index[2])];
        if !held.is_finite() {
            continue;
        }
        total += weight * held;
        kept += weight;
    }
    (kept > 0.0).then(|| total / kept)
}
