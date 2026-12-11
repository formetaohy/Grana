use grana_volume::{Level, VoxelFormat};

use crate::zarr::shape;

const SHARD_OVERHEAD: u64 = 8 << 10;
const COMPRESSED_EXPANSION: u64 = 128;
const METADATA: u64 = 1 << 20;

pub fn image_space(levels: &[Level], frames: u32, channels: usize, sample: VoxelFormat) -> u64 {
    planned(
        levels,
        u64::from(frames),
        channels as u64,
        sample.bytes() as u64,
    )
}

pub fn label_space(levels: &[Level], frames: usize, labels: usize) -> u64 {
    planned(
        levels,
        frames as u64,
        1,
        crate::zarr::label::Dtype::of(labels).bytes(),
    )
}

fn planned(levels: &[Level], frames: u64, channels: u64, bytes_per_voxel: u64) -> u64 {
    let mut raw = 0u64;
    let mut shards = 0u64;
    for level in levels {
        let extent = shape::extent(*level);
        raw = raw.saturating_add(
            shape::voxels(extent)
                .saturating_mul(frames)
                .saturating_mul(channels)
                .saturating_mul(bytes_per_voxel),
        );
        shards = shards.saturating_add(
            shape::count(extent)
                .saturating_mul(frames)
                .saturating_mul(channels),
        );
    }
    raw.saturating_add(raw / COMPRESSED_EXPANSION)
        .saturating_add(shards.saturating_mul(SHARD_OVERHEAD))
        .saturating_add(METADATA)
}
