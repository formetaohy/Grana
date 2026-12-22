use std::ops::Range;
use std::sync::Arc;

use grana_analysis::distance_field;
use grana_base::fault::Fault;
use grana_base::sync::{Cancel, Mutex};
use grana_core::{ChannelInfo, VoxelData};
use grana_scene::{MaskChannel, distance_halo};

use super::{ChannelsError, Site, TILE};

const CACHE_LIMIT: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    time: u32,
    level: u32,
    warps: u64,
    deps: u64,
    stamp: u64,
    coord: [u32; 3],
}

struct Tile {
    key: Key,
    core: [Range<u32>; 3],
    values: Vec<f32>,
}

pub(super) struct DistanceChannel {
    name: String,
    source: usize,
    max_distance: f32,
    mask: Option<Arc<MaskChannel>>,
    tiles: Mutex<Vec<Arc<Tile>>>,
}

impl DistanceChannel {
    pub(super) fn new(
        name: String,
        source: usize,
        max_distance: f32,
        mask: Option<Arc<MaskChannel>>,
    ) -> Self {
        Self {
            name,
            source,
            max_distance,
            mask,
            tiles: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn source(&self) -> usize {
        self.source
    }

    pub(super) fn max_distance(&self) -> f32 {
        self.max_distance
    }

    pub(super) fn stamp(&self) -> u64 {
        self.mask.as_ref().map_or(0, |mask| mask.stamp())
    }

    pub(super) fn region(
        &self,
        site: &Site<'_>,
        source: &ChannelInfo,
        ranges: &[Range<u32>; 3],
        deps: u64,
        cancel: &Cancel,
    ) -> Result<VoxelData, ChannelsError> {
        let info = site.info;
        let extent = info.extent();
        let limits = [extent.x(), extent.y(), extent.z()];
        if (0..3)
            .any(|axis| ranges[axis].start >= ranges[axis].end || ranges[axis].end > limits[axis])
        {
            return Err(ChannelsError::derived(Fault::RegionOutside));
        }
        let Some(halo) = distance_halo(self.max_distance, info.spacing(), extent) else {
            return Err(ChannelsError::derived(Fault::OperatorHalo {
                name: self.name.clone(),
            }));
        };
        let dims = [
            (ranges[0].end - ranges[0].start) as usize,
            (ranges[1].end - ranges[1].start) as usize,
            (ranges[2].end - ranges[2].start) as usize,
        ];
        let mut output = vec![0.0f32; dims[0] * dims[1] * dims[2]];
        let first = [0, 1, 2].map(|axis| ranges[axis].start / TILE);
        let last = [0, 1, 2].map(|axis| (ranges[axis].end - 1) / TILE);
        let warps = site.warps.digest();
        let stamp = self.stamp();
        for z in first[2]..=last[2] {
            for y in first[1]..=last[1] {
                for x in first[0]..=last[0] {
                    let coord = [x, y, z];
                    let key = Key {
                        time: site.time,
                        level: site.level as u32,
                        warps,
                        deps,
                        stamp,
                        coord,
                    };
                    let tile = match self.held(key) {
                        Some(tile) => tile,
                        None => {
                            if cancel.cancelled() {
                                return Err(ChannelsError::derived(Fault::Cancelled));
                            }
                            let core = [0, 1, 2].map(|axis| {
                                let start = coord[axis] * TILE;
                                start..start.saturating_add(TILE).min(limits[axis])
                            });
                            let values = self.compute(site, source, &core, &halo, &limits)?;
                            let tile = Arc::new(Tile { key, core, values });
                            self.store(Arc::clone(&tile));
                            tile
                        }
                    };
                    copy_tile(&tile, ranges, &mut output, dims);
                }
            }
        }
        Ok(VoxelData::F32(output))
    }

    fn compute(
        &self,
        site: &Site<'_>,
        source: &ChannelInfo,
        core: &[Range<u32>; 3],
        halo: &[u32; 3],
        limits: &[u32; 3],
    ) -> Result<Vec<f32>, ChannelsError> {
        let expanded = expand(core, halo, limits);
        let dims = [
            (expanded[0].end - expanded[0].start) as usize,
            (expanded[1].end - expanded[1].start) as usize,
            (expanded[2].end - expanded[2].start) as usize,
        ];
        let origin = [expanded[0].start, expanded[1].start, expanded[2].start];
        let span = [dims[0] as u32, dims[1] as u32, dims[2] as u32];
        let present = match &self.mask {
            Some(mask) => {
                let mask = mask
                    .mask(site.time, site.info)
                    .map_err(ChannelsError::derived)?;
                mask.presence(origin, span)
            }
            None => {
                let data = site.source.read(self.source, &expanded)?;
                let mut values = vec![0.0f32; data.voxel_count()];
                data.write_values_absent_as_nan(source.no_data(), &mut values);
                let fill = source.fill().value() as f32;
                values
                    .into_iter()
                    .map(|value| value.is_finite() && value != fill)
                    .collect()
            }
        };
        let spacing = site.info.spacing();
        let field = distance_field(
            &present,
            dims,
            [spacing.x(), spacing.y(), spacing.z()],
            self.max_distance,
        );
        let width = dims[0];
        let height = dims[1];
        let core_dims = [
            (core[0].end - core[0].start) as usize,
            (core[1].end - core[1].start) as usize,
            (core[2].end - core[2].start) as usize,
        ];
        let mut values = Vec::with_capacity(core_dims[0] * core_dims[1] * core_dims[2]);
        for z in core[2].clone() {
            for y in core[1].clone() {
                let start = (z - expanded[2].start) as usize * width * height
                    + (y - expanded[1].start) as usize * width
                    + (core[0].start - expanded[0].start) as usize;
                values.extend_from_slice(&field[start..start + core_dims[0]]);
            }
        }
        Ok(values)
    }

    fn held(&self, key: Key) -> Option<Arc<Tile>> {
        let mut tiles = self.tiles.lock_or_reset(|tiles| tiles.clear());
        let index = tiles.iter().position(|tile| tile.key == key)?;
        let tile = Arc::clone(&tiles[index]);
        tiles.remove(index);
        tiles.push(Arc::clone(&tile));
        Some(tile)
    }

    fn store(&self, tile: Arc<Tile>) {
        let mut tiles = self.tiles.lock_or_reset(|tiles| tiles.clear());
        tiles.push(tile);
        if tiles.len() > CACHE_LIMIT {
            tiles.remove(0);
        }
    }
}

fn expand(ranges: &[Range<u32>; 3], by: &[u32; 3], limits: &[u32; 3]) -> [Range<u32>; 3] {
    [0, 1, 2].map(|axis| {
        ranges[axis].start.saturating_sub(by[axis])
            ..ranges[axis].end.saturating_add(by[axis]).min(limits[axis])
    })
}

fn copy_tile(tile: &Tile, ranges: &[Range<u32>; 3], output: &mut [f32], dims: [usize; 3]) {
    let overlap = [0, 1, 2].map(|axis| {
        ranges[axis].start.max(tile.core[axis].start)..ranges[axis].end.min(tile.core[axis].end)
    });
    if overlap.iter().any(|range| range.start >= range.end) {
        return;
    }
    let width = (overlap[0].end - overlap[0].start) as usize;
    let tile_width = (tile.core[0].end - tile.core[0].start) as usize;
    let tile_height = (tile.core[1].end - tile.core[1].start) as usize;
    for z in overlap[2].clone() {
        for y in overlap[1].clone() {
            let source = (y - tile.core[1].start) as usize * tile_width
                + (z - tile.core[2].start) as usize * tile_width * tile_height
                + (overlap[0].start - tile.core[0].start) as usize;
            let target = (y - ranges[1].start) as usize * dims[0]
                + (z - ranges[2].start) as usize * dims[0] * dims[1]
                + (overlap[0].start - ranges[0].start) as usize;
            output[target..target + width].copy_from_slice(&tile.values[source..source + width]);
        }
    }
}
