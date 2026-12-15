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

#[cfg(test)]
mod tests {
    use super::*;

    const SIDE: usize = 32;

    struct Volume {
        extent: Extent,
        spacing: Spacing,
        values: Vec<f32>,
    }

    impl Volume {
        fn new(extent: Extent, values: Vec<f32>) -> Self {
            Self {
                extent,
                spacing: Spacing::new(1.0, 1.0, 1.0),
                values,
            }
        }

        fn constant(extent: Extent, value: f32) -> Self {
            Self::new(extent, vec![value; extent.voxel_count() as usize])
        }

        fn dims(&self) -> [usize; 3] {
            [
                self.extent.x() as usize,
                self.extent.y() as usize,
                self.extent.z() as usize,
            ]
        }

        fn at(&self, index: [usize; 3]) -> f32 {
            let dims = self.dims();
            self.values[index[0] + dims[0] * (index[1] + dims[1] * index[2])]
        }

        fn turned(&self) -> Self {
            let dims = self.dims();
            let mut values = vec![0.0f32; self.values.len()];
            for z in 0..dims[2] {
                for y in 0..dims[1] {
                    for x in 0..dims[0] {
                        values[x + dims[0] * (y + dims[1] * z)] = self.at([y, dims[0] - 1 - x, z]);
                    }
                }
            }
            Self::new(self.extent, values)
        }

        fn blobs(extent: Extent) -> Self {
            let dims = [extent.x() as f32, extent.y() as f32, extent.z() as f32];
            let mut state = 0x2545_f491_4f6c_dd1du64;
            let mut random = || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 11) as f32 / (1u64 << 53) as f32
            };
            let mut blobs = Vec::new();
            for _ in 0..14 {
                let center = [0, 1, 2].map(|axis| random() * dims[axis]);
                let sigma = 1.2 + 2.4 * random();
                let amplitude = if random() < 0.5 { -1.0f32 } else { 1.0 };
                blobs.push((center, sigma, amplitude));
            }
            let mut values = vec![0.0f32; extent.voxel_count() as usize];
            for z in 0..extent.z() as usize {
                for y in 0..extent.y() as usize {
                    for x in 0..extent.x() as usize {
                        let point = [x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5];
                        let mut total = 0.0f32;
                        for (center, sigma, amplitude) in &blobs {
                            let distance = [0, 1, 2]
                                .map(|axis| point[axis] - center[axis])
                                .iter()
                                .map(|value| value * value)
                                .sum::<f32>();
                            total += amplitude * (-distance / (2.0 * sigma * sigma)).exp();
                        }
                        values[x + extent.x() as usize * (y + extent.y() as usize * z)] =
                            0.5 + 0.5 * (0.6 * total).tanh();
                    }
                }
            }
            Self::new(extent, values)
        }

        fn error(&self, other: &Self) -> f64 {
            let dims = self.dims();
            let mut total = 0.0f64;
            let mut count = 0.0f64;
            for z in 2..dims[2] - 2 {
                for y in 2..dims[1] - 2 {
                    for x in 2..dims[0] - 2 {
                        let delta = f64::from(self.at([x, y, z]) - other.at([x, y, z]));
                        total += delta * delta;
                        count += 1.0;
                    }
                }
            }
            (total / count).sqrt()
        }
    }

    impl Sampler for Volume {
        fn extent(&self) -> Extent {
            self.extent
        }

        fn spacing(&self) -> Spacing {
            self.spacing
        }

        fn read(&self, ranges: &[Range<u32>; 3]) -> Result<Vec<f32>, Error> {
            let mut values = Vec::new();
            for z in ranges[2].clone() {
                for y in ranges[1].clone() {
                    for x in ranges[0].clone() {
                        values.push(self.at([x as usize, y as usize, z as usize]));
                    }
                }
            }
            Ok(values)
        }
    }

    fn extent() -> Extent {
        Extent::new(SIDE as u32, SIDE as u32, SIDE as u32)
    }

    fn whole() -> Region {
        Region::new([0; 3], [SIDE as u32; 3])
    }

    fn grid() -> Grid {
        Grid::new([0.0; 3], Spacing::new(1.0, 1.0, 1.0))
    }

    fn fuse(views: &[View<'_>]) -> Vec<f32> {
        let mut out = vec![0.0f32; whole().voxels()];
        blend(&grid(), whole(), views, &mut out).expect("the synthetic views fuse");
        out
    }

    fn turned_view(volume: &Volume) -> View<'_> {
        View::new(
            volume,
            [0.0; 3],
            Warp::affine(
                [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
                [SIDE as f32, 0.0, 0.0],
            ),
            0.0,
        )
    }

    #[test]
    fn a_single_view_feeds_back_its_own_voxels() {
        let volume = Volume::blobs(extent());
        let out = fuse(&[View::new(&volume, [0.0; 3], Warp::IDENTITY, 0.0)]);
        for z in 0..SIDE {
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let index = x + SIDE * (y + SIDE * z);
                    assert_eq!(
                        out[index], volume.values[index],
                        "the fused voxel at {x},{y},{z} equals its only source"
                    );
                }
            }
        }
    }

    #[test]
    fn a_turned_view_resamples_onto_the_shared_grid() {
        let truth = Volume::blobs(extent());
        let turned = truth.turned();
        let fused = Volume::new(extent(), fuse(&[turned_view(&turned)]));
        assert!(
            fused.error(&truth) < 1.0e-6,
            "a rigidly turned view lands back on the truth: {}",
            fused.error(&truth)
        );
    }

    #[test]
    fn a_translated_view_lands_on_its_own_offset() {
        let volume = Volume::blobs(extent());
        let views = [View::new(&volume, [3.0, 0.0, 0.0], Warp::IDENTITY, 0.0)];
        let out = fuse(&views);
        for z in 0..SIDE {
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let held = out[x + SIDE * (y + SIDE * z)];
                    if x < 3 {
                        assert_eq!(held, 0.0, "the shift leaves the first columns empty");
                    } else {
                        assert_eq!(
                            held,
                            volume.at([x - 3, y, z]),
                            "the fused voxel follows the view offset at {x},{y},{z}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_region_apart_from_the_origin_reads_its_own_voxels() {
        let volume = Volume::blobs(extent());
        let views = [View::new(&volume, [5.0, 0.0, 0.0], Warp::IDENTITY, 0.0)];
        let region = Region::new(
            [4, 2, 1],
            [SIDE as u32 - 4, SIDE as u32 - 2, SIDE as u32 - 2],
        );
        let mut out = vec![0.0f32; region.voxels()];
        blend(&grid(), region, &views, &mut out).expect("the view fuses");
        let length = region.length();
        let dims = [length[0] as usize, length[1] as usize];
        for z in 0..length[2] {
            for y in 0..length[1] {
                for x in 0..length[0] {
                    let canvas = [x + region.origin()[0], y + region.origin()[1], z + 1];
                    let held = out[x as usize + dims[0] * (y as usize + dims[1] * z as usize)];
                    if canvas[0] < 5 {
                        assert_eq!(held, 0.0, "no view covers {canvas:?}");
                        continue;
                    }
                    assert_eq!(
                        held,
                        volume.at([
                            (canvas[0] - 5) as usize,
                            canvas[1] as usize,
                            canvas[2] as usize
                        ]),
                        "the fused voxel at {canvas:?} follows the view offset"
                    );
                }
            }
        }
    }

    #[test]
    fn a_non_finite_voxel_leaves_its_neighbours_intact() {
        let mut volume = Volume::blobs(extent());
        let broken = 16 + SIDE * (16 + SIDE * 16);
        volume.values[broken] = f32::NAN;
        let neighbour = 17 + SIDE * (16 + SIDE * 16);
        let expected = volume.values[neighbour];
        let out = fuse(&[View::new(&volume, [0.0; 3], Warp::IDENTITY, 0.0)]);
        assert!(
            out[broken].is_finite(),
            "a non-finite source never reaches the fused voxels"
        );
        assert_eq!(
            out[neighbour], expected,
            "and its neighbours keep their own value"
        );
        assert!(
            out.iter().all(|value| value.is_finite()),
            "no fused voxel turns non-finite"
        );
    }

    #[test]
    fn two_views_of_one_region_keep_their_weighted_mean() {
        let dark = Volume::constant(extent(), 0.8);
        let bright = Volume::constant(extent(), 1.2);
        let views = [
            View::new(&dark, [0.0; 3], Warp::IDENTITY, 0.0),
            View::new(&bright, [0.0; 3], Warp::IDENTITY, 0.0),
        ];
        let out = fuse(&views);
        assert!(
            out.iter().all(|value| (value - 1.0).abs() < 1.0e-6),
            "equal weights average the two views"
        );
    }

    #[test]
    fn a_region_no_view_covers_stays_empty() {
        let volume = Volume::constant(extent(), 1.0);
        let views = [View::new(
            &volume,
            [4.0 * SIDE as f32; 3],
            Warp::IDENTITY,
            0.0,
        )];
        let out = fuse(&views);
        assert!(out.iter().all(|value| *value == 0.0));
    }

    #[test]
    fn feathering_hands_the_overlap_to_the_interior_view() {
        let dark = Volume::constant(extent(), 0.0);
        let bright = Volume::constant(extent(), 1.0);
        let views = [
            View::new(&dark, [0.0; 3], Warp::IDENTITY, 8.0),
            View::new(&bright, [16.0, 0.0, 0.0], Warp::IDENTITY, 8.0),
        ];
        let out = fuse(&views);
        let row = SIDE / 2 + SIDE * (SIDE / 2);
        let at = |x: usize| out[x + SIDE * row];
        assert!(
            at(1) < 0.01,
            "the lone dark view keeps its own border: {}",
            at(1)
        );
        assert!(
            at(SIDE - 2) > 0.85,
            "the bright view dominates the far end of the overlap: {}",
            at(SIDE - 2)
        );
        let handover = (16..SIDE).map(at).collect::<Vec<_>>();
        assert!(
            handover.windows(2).all(|pair| pair[1] >= pair[0]),
            "the overlap hands over monotonically: {handover:?}"
        );
        assert!(
            handover.windows(2).all(|pair| pair[1] - pair[0] < 0.15),
            "and never steps across a seam: {handover:?}"
        );
        assert!(
            handover[0] < 0.05 && handover[SIDE - 17] > 0.85,
            "and spans the whole overlap: {handover:?}"
        );
    }

    #[test]
    fn feathering_keeps_a_shared_value_untouched() {
        let first = Volume::constant(extent(), 0.4);
        let second = Volume::constant(extent(), 0.4);
        let views = [
            View::new(&first, [0.0; 3], Warp::IDENTITY, 8.0),
            View::new(&second, [16.0, 0.0, 0.0], Warp::IDENTITY, 8.0),
        ];
        let out = fuse(&views);
        for z in 0..SIDE {
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let held = out[x + SIDE * (y + SIDE * z)];
                    if held != 0.0 {
                        assert!(
                            (held - 0.4).abs() < 1.0e-6,
                            "the weighted mean keeps a shared value at {x},{y},{z}: {held}"
                        );
                    }
                }
            }
        }
    }
}
