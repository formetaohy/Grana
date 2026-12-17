use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use grana_volume::{
    BRICK_SIDE, BrickCoord, BrickGrid, Extent, NoData, Pyramid, Reduction, VoxelData,
};
use rayon::prelude::*;

use super::vault::PLANE_CACHE;
use super::{Plane, mip};
use crate::Error;
use crate::read::Read;
use crate::reader::Reader;
use crate::region;

const MIN_COMPRESSION: u64 = 32;

const TILE_BUDGET: u64 = PLANE_CACHE / 2;

type Tiles = BTreeMap<[u32; 2], Plane>;

pub(super) struct Sparse {
    levels: Vec<Level>,
}

struct Level {
    grid: BrickGrid,
    channels: Vec<Vec<Tiles>>,
    hollow: Vec<u64>,
}

impl Sparse {
    pub(super) fn open(reader: &Reader, pyramid: &Pyramid) -> Result<Option<Self>, Error> {
        let Reader::Tiff(image) = reader else {
            return Ok(None);
        };
        let extent = pyramid.level(0).extent();
        if pyramid.stored() != 1
            || pyramid.frame_count() != 1
            || extent.z() == 1
            || pyramid
                .channels()
                .iter()
                .any(|channel| !matches!(channel.fill(), NoData::U8(0) | NoData::U16(0)))
        {
            return Ok(None);
        }
        let stride = pyramid
            .channels()
            .iter()
            .map(|channel| channel.format().bytes() as u64)
            .sum::<u64>();
        let dense = extent.voxel_count().saturating_mul(stride);
        if dense / MIN_COMPRESSION < image.stored_bytes() {
            return Ok(None);
        }
        let depth = extent.z() as usize;
        let count = pyramid.channel_count();
        let occupied = AtomicU64::new(0);
        let overflow = AtomicBool::new(false);
        let scanned = (0..count * depth)
            .into_par_iter()
            .map(|job| -> Result<Option<(usize, u32, Tiles)>, Error> {
                if overflow.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                let channel = job / depth;
                let z = (job % depth) as u32;
                let data = image.scan_plane(0, channel as u32, z)?;
                let tiles = split(extent, &data);
                let held = tiles.values().map(Plane::bytes).sum::<u64>();
                let total = occupied
                    .fetch_add(held, Ordering::Relaxed)
                    .saturating_add(held);
                if total > TILE_BUDGET {
                    overflow.store(true, Ordering::Relaxed);
                    return Ok(None);
                }
                Ok(Some((channel, z, tiles)))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        if overflow.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let mut channels: Vec<Vec<Tiles>> = (0..count)
            .map(|_| (0..depth).map(|_| Tiles::new()).collect())
            .collect();
        for (channel, z, tiles) in scanned.into_iter().flatten() {
            channels[channel][z as usize] = tiles;
        }
        let mut levels = vec![Level::new(extent, channels)];
        for level in &pyramid.levels()[1..] {
            let source = levels.last().unwrap();
            let target = level.extent();
            let channels = source
                .channels
                .iter()
                .zip(pyramid.channels())
                .map(|(planes, info)| {
                    coarsen(
                        planes,
                        source.grid.extent(),
                        target,
                        info.fill(),
                        info.semantics().reduction(),
                    )
                })
                .collect::<Vec<_>>();
            let held = channels
                .iter()
                .flat_map(|planes| planes.iter())
                .flat_map(|tiles| tiles.values())
                .map(Plane::bytes)
                .sum::<u64>();
            let total = occupied
                .fetch_add(held, Ordering::Relaxed)
                .saturating_add(held);
            if total > TILE_BUDGET {
                return Ok(None);
            }
            levels.push(Level::new(target, channels));
        }
        Ok(Some(Self { levels }))
    }

    pub(super) fn hollow(&self, level: usize) -> &[u64] {
        &self.levels[level].hollow
    }

    pub(super) fn read(
        &self,
        read: Read<'_>,
        clipped: &[Range<u32>; 3],
    ) -> Result<VoxelData, Error> {
        let planes = &self.levels[read.level].channels[read.channel];
        let mut out = region::allocate(read.fill, read.ranges)?;
        for z in clipped[2].clone() {
            scatter(&planes[z as usize], z, read.ranges, &mut out);
        }
        Ok(out)
    }
}

impl Level {
    fn new(extent: Extent, channels: Vec<Vec<Tiles>>) -> Self {
        let grid = BrickGrid::new(extent);
        let mut hollow = vec![u64::MAX; grid.count().div_ceil(64)];
        *hollow.last_mut().unwrap() >>= grid.count().next_multiple_of(64) - grid.count();
        for planes in &channels {
            for (z, tiles) in planes.iter().enumerate() {
                for (&[x, y], tile) in tiles {
                    mark(&mut hollow, grid, [x, y, z as u32], tile);
                }
            }
        }
        Self {
            grid,
            channels,
            hollow,
        }
    }
}

fn mark(hollow: &mut [u64], grid: BrickGrid, [x, y, z]: [u32; 3], tile: &Plane) {
    let origin = [x * BRICK_SIDE, y * BRICK_SIDE, z];
    let size = [tile.width(), tile.height(), 1];
    let extent = grid.extent();
    let limit = [extent.x(), extent.y(), extent.z()];
    let apron = (grana_volume::PADDED_SIDE - BRICK_SIDE) / 2;
    let padded = [0, 1, 2]
        .map(|i| origin[i].saturating_sub(apron)..(origin[i] + size[i] + apron).min(limit[i]));
    let (first, last) = grid.cover(&padded);
    for k in first[2]..=last[2] {
        for j in first[1]..=last[1] {
            for i in first[0]..=last[0] {
                let coord = BrickCoord::new(i, j, k);
                let index = grid.index(coord);
                let bit = 1 << (index % 64);
                let word = &mut hollow[index / 64];
                if *word & bit == 0 {
                    continue;
                }
                let ranges = grid.padded_range(coord);
                let [columns, rows] = [0, 1].map(|axis| {
                    ranges[axis].start.saturating_sub(origin[axis])
                        ..(ranges[axis].end - origin[axis]).min(size[axis])
                });
                if populated(tile.data(), tile.width(), columns, rows) {
                    *word &= !bit;
                }
            }
        }
    }
}

fn populated(data: &VoxelData, stride: u32, x: Range<u32>, y: Range<u32>) -> bool {
    fn scan<T: Copy + Default + PartialEq>(
        data: &[T],
        stride: u32,
        x: Range<u32>,
        mut y: Range<u32>,
    ) -> bool {
        let zero = [T::default(); BRICK_SIDE as usize];
        y.any(|row| {
            let start = row as usize * stride as usize + x.start as usize;
            data[start..start + x.len()] != zero[..x.len()]
        })
    }
    match data {
        VoxelData::U8(data) => scan(data, stride, x, y),
        VoxelData::U16(data) => scan(data, stride, x, y),
        _ => unreachable!("sparse tiles store unsigned byte or word samples"),
    }
}

fn split(extent: Extent, data: &VoxelData) -> Tiles {
    let mut tiles = Tiles::new();
    let plane = Extent::new(extent.x(), extent.y(), 1);
    let grid = BrickGrid::new(plane);
    for index in 0..grid.count() {
        let coord = grid.coord(index);
        let [x, y, z] = grid.range(coord);
        if populated(data, plane.x(), x.clone(), y.clone()) {
            let tile = Plane::new(x.len() as u32, y.len() as u32, data.region(plane, x, y, z));
            tiles.insert([coord.x(), coord.y()], tile);
        }
    }
    tiles
}

fn scatter(tiles: &Tiles, z: u32, ranges: &[Range<u32>; 3], out: &mut VoxelData) {
    let blocks =
        |axis: usize| ranges[axis].start / BRICK_SIDE..ranges[axis].end.div_ceil(BRICK_SIDE);
    for y in blocks(1) {
        for x in blocks(0) {
            if let Some(tile) = tiles.get(&[x, y]) {
                region::copy_region(
                    out,
                    ranges,
                    tile.data(),
                    [tile.width(), tile.height(), 1],
                    [x * BRICK_SIDE, y * BRICK_SIDE, z],
                );
            }
        }
    }
}

fn coarsen(
    planes: &[Tiles],
    source: Extent,
    target: Extent,
    fill: NoData,
    reduction: Reduction,
) -> Vec<Tiles> {
    let dims = [source.x(), source.y(), source.z()];
    let limits = [target.x(), target.y(), target.z()];
    let step = [0, 1, 2].map(|i| if limits[i] < dims[i] { 2 } else { 1 });
    (0..target.z())
        .into_par_iter()
        .map(|z| {
            let lower = &planes[(z * step[2]) as usize];
            let upper = (step[2] == 2).then(|| &planes[(2 * z + 1).min(source.z() - 1) as usize]);
            let keys = lower
                .keys()
                .chain(upper.into_iter().flat_map(Tiles::keys))
                .map(|[x, y]| [x / step[0], y / step[1]])
                .collect::<BTreeSet<_>>();
            let mut tiles = Tiles::new();
            for key in keys {
                let [x, y] =
                    [0, 1].map(|i| key[i] * BRICK_SIDE..((key[i] + 1) * BRICK_SIDE).min(limits[i]));
                let [columns, rows] = [0, 1].map(|i| {
                    let range = [&x, &y][i];
                    range.start * step[i]..(range.end * step[i]).min(dims[i])
                });
                let gather = |tiles: &Tiles| {
                    let mut data = VoxelData::filled(fill, columns.len() * rows.len());
                    scatter(tiles, 0, &[columns.clone(), rows.clone(), 0..1], &mut data);
                    Plane::new(columns.len() as u32, rows.len() as u32, data)
                };
                let reduced = mip::reduce(
                    &gather(lower),
                    upper.map(gather).as_ref(),
                    x.len() as u32,
                    y.len() as u32,
                    reduction,
                    fill,
                );
                if populated(
                    reduced.data(),
                    reduced.width(),
                    0..reduced.width(),
                    0..reduced.height(),
                ) {
                    tiles.insert(key, reduced);
                }
            }
            tiles
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_windows_and_aprons_match_dense_labels_at_odd_anisotropic_levels() {
        let extent = Extent::new(131, 67, 35);
        let fill = NoData::U16(0);
        let mut dense = VoxelData::filled(fill, extent.voxel_count() as usize);
        for (x, y, z, label) in [
            (31, 32, 31, 4),
            (32, 31, 32, 8),
            (65, 33, 33, 6),
            (64, 32, 33, 5),
            (130, 66, 34, 9),
        ] {
            dense.set_value(extent.index(x, y, z) as usize, label as f32);
        }
        let tiles = (0..extent.z())
            .map(|z| {
                split(
                    extent,
                    &dense.region(extent, 0..extent.x(), 0..extent.y(), z..z + 1),
                )
            })
            .collect();
        let mut sparse = Sparse {
            levels: vec![Level::new(extent, vec![tiles])],
        };
        for target in [extent, Extent::new(66, 34, 35), Extent::new(33, 17, 18)] {
            let previous = sparse.levels.last().unwrap();
            let source = previous.grid.extent();
            if target != source {
                let planes = coarsen(
                    &previous.channels[0],
                    source,
                    target,
                    fill,
                    Reduction::Dominant,
                );
                sparse.levels.push(Level::new(target, vec![planes]));
                let plane = |z| {
                    Plane::new(
                        source.x(),
                        source.y(),
                        dense.region(source, 0..source.x(), 0..source.y(), z..z + 1),
                    )
                };
                let mut reduced = VoxelData::filled(fill, target.voxel_count() as usize);
                for z in 0..target.z() {
                    let (lower, upper) = if target.z() == source.z() {
                        (plane(z), None)
                    } else {
                        (plane(z * 2), Some(plane((z * 2 + 1).min(source.z() - 1))))
                    };
                    let slice = mip::reduce(
                        &lower,
                        upper.as_ref(),
                        target.x(),
                        target.y(),
                        Reduction::Dominant,
                        fill,
                    );
                    region::copy_region(
                        &mut reduced,
                        &[0..target.x(), 0..target.y(), 0..target.z()],
                        slice.data(),
                        [target.x(), target.y(), 1],
                        [0, 0, z],
                    );
                }
                dense = reduced;
            }
            let grid = BrickGrid::new(target);
            let level = sparse.levels.len() - 1;
            for index in 0..grid.count() {
                let ranges = grid.padded_range(grid.coord(index));
                let [x, y, z] = ranges.clone();
                let reference = dense.region(target, x, y, z);
                let window = sparse
                    .read(Read::new(0, level, 0, &ranges, fill), &ranges)
                    .unwrap();
                assert_eq!(window, reference);
                let blank = sparse.hollow(level)[index / 64] & (1 << (index % 64)) != 0;
                assert_eq!(blank, reference.range().max() == 0.0);
            }
        }
    }
}
