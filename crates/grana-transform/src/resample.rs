use grana_core::{Extent, VoxelData, VoxelFormat};
use grana_format::archive::Block;
use grana_image::Image;
use grana_warp::Warp;

use crate::invert::Inversion;

pub fn scaled_extent(extent: Extent, scale: [f64; 3]) -> Extent {
    Extent::new(
        scaled_length(extent.x(), scale[0]),
        scaled_length(extent.y(), scale[1]),
        scaled_length(extent.z(), scale[2]),
    )
}

fn scaled_length(length: u32, scale: f64) -> u32 {
    (f64::from(length) * scale)
        .round()
        .clamp(1.0, f64::from(u32::MAX)) as u32
}

pub fn scaled_index(output: u32, scale: f64, limit: u32) -> u32 {
    let index = (f64::from(output) / scale).floor();
    index.clamp(0.0, f64::from(limit - 1)) as u32
}

pub(crate) fn block(
    image: &Image,
    scale: [f64; 3],
    inverted: Option<&Inversion>,
    block: Block,
) -> Result<VoxelData, String> {
    let extent = image.pyramid().level(0).extent();
    let limits = [extent.x(), extent.y(), extent.z()];
    let out = block.extent;
    let mut ranges = [0..0, 0..0, 0..0];
    let mut maps: [Vec<u32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for axis in 0..3 {
        let limit = limits[axis];
        let mut raw = Vec::with_capacity(out[axis] as usize);
        for local in 0..out[axis] {
            let at = block.origin[axis] + local;
            raw.push(scaled_index(at, scale[axis], limit));
        }
        let low = raw[0];
        let high = raw[raw.len() - 1] + 1;
        ranges[axis] = low..high;
        maps[axis] = raw.into_iter().map(|value| value - low).collect();
    }
    let source = image
        .read_region(block.frame, 0, block.channel, &ranges, &Warp::IDENTITY)
        .map_err(|error| error.to_string())?;
    let dims = [
        (ranges[0].end - ranges[0].start) as usize,
        (ranges[1].end - ranges[1].start) as usize,
        (ranges[2].end - ranges[2].start) as usize,
    ];
    assert_eq!(
        source.voxel_count(),
        dims[0] * dims[1] * dims[2],
        "a resampled block reads its whole source window"
    );
    let flip = match inverted {
        Some(held) => maps[2]
            .iter()
            .map(|slice| held.flips(block.frame, block.channel, ranges[2].start + *slice))
            .collect::<Vec<_>>(),
        None => Vec::new(),
    };
    let flipped = flip.iter().any(|value| *value);
    let identity_x = (0..out[0] as usize).all(|x| maps[0][x] as usize == x);
    let count = block.voxels();
    macro_rules! convert {
        ($variant:ident, $flip:expr) => {{
            let VoxelData::$variant(values) = &source else {
                unreachable!("a resampled block reads the format it reports")
            };
            let mut result = Vec::with_capacity(count);
            for z in 0..out[2] as usize {
                let plane = maps[2][z] as usize * dims[1];
                let invert = flipped && flip[z];
                for y in 0..out[1] as usize {
                    let row = (plane + maps[1][y] as usize) * dims[0];
                    if identity_x {
                        let run = &values[row..row + out[0] as usize];
                        if invert {
                            result.extend(run.iter().map(|value| ($flip)(*value)));
                        } else {
                            result.extend_from_slice(run);
                        }
                    } else if invert {
                        for x in 0..out[0] as usize {
                            result.push(($flip)(values[row + maps[0][x] as usize]));
                        }
                    } else {
                        for x in 0..out[0] as usize {
                            result.push(values[row + maps[0][x] as usize]);
                        }
                    }
                }
            }
            Ok(VoxelData::$variant(result))
        }};
    }
    match source.format() {
        VoxelFormat::U8 => convert!(U8, |value: u8| !value),
        VoxelFormat::U16 => convert!(U16, |value: u16| !value),
        VoxelFormat::U32 => convert!(U32, |value: u32| !value),
        VoxelFormat::U64 => convert!(U64, |value: u64| !value),
        VoxelFormat::I8 => convert!(I8, |value: i8| value.wrapping_neg()),
        VoxelFormat::I16 => convert!(I16, |value: i16| value.wrapping_neg()),
        VoxelFormat::I32 => convert!(I32, |value: i32| value.wrapping_neg()),
        VoxelFormat::I64 => convert!(I64, |value: i64| value.wrapping_neg()),
        VoxelFormat::F32 => convert!(F32, |value: f32| 1.0 - value),
        VoxelFormat::F64 => convert!(F64, |value: f64| 1.0 - value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_extent_and_index_repeat_source_voxels() {
        let scaled = scaled_extent(Extent::new(10, 7, 5), [1.0, 2.0, 3.75]);
        assert_eq!((scaled.x(), scaled.y(), scaled.z()), (10, 14, 19));
        assert_eq!(scaled_index(0, 3.75, 5), 0);
        assert_eq!(scaled_index(3, 3.75, 5), 0);
        assert_eq!(scaled_index(4, 3.75, 5), 1);
        assert_eq!(scaled_index(18, 3.75, 5), 4);
    }
}
