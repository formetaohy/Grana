use grana_volume::{BrickGrid, Extent, VoxelData, pad_brick};

fn reference(values: &[u16], extent: Extent, origin: [u32; 3]) -> Vec<u16> {
    let limits = [extent.x(), extent.y(), extent.z()];
    let side = grana_volume::PADDED_SIDE as i64;
    let mut out = Vec::with_capacity((side * side * side) as usize);
    for z in 0..side {
        for y in 0..side {
            for x in 0..side {
                let cell = [0usize, 1, 2].map(|axis| {
                    let offset = [x, y, z][axis];
                    (origin[axis] as i64 + offset - 1).clamp(0, limits[axis] as i64 - 1) as u32
                });
                out.push(values[(cell[0] + limits[0] * (cell[1] + limits[1] * cell[2])) as usize]);
            }
        }
    }
    out
}

fn window(
    values: &[u16],
    extent: Extent,
    ranges: &[std::ops::Range<u32>; 3],
) -> (Vec<u16>, [u32; 3], Extent) {
    let limits = [extent.x(), extent.y(), extent.z()];
    let mut out = Vec::new();
    for z in ranges[2].clone() {
        for y in ranges[1].clone() {
            for x in ranges[0].clone() {
                out.push(values[(x + limits[0] * (y + limits[1] * z)) as usize]);
            }
        }
    }
    let source = [ranges[0].start, ranges[1].start, ranges[2].start];
    let size = Extent::new(
        ranges[0].end - ranges[0].start,
        ranges[1].end - ranges[1].start,
        ranges[2].end - ranges[2].start,
    );
    (out, source, size)
}

#[test]
fn pad_matches_its_reference() {
    let extent = Extent::new(70, 74, 66);
    let values = (0..extent.voxel_count())
        .map(|index| index.wrapping_mul(17) as u16)
        .collect::<Vec<u16>>();
    let grid = BrickGrid::new(extent);
    for index in 0..grid.count() {
        let coord = grid.coord(index);
        let origin = grid.origin(coord);
        let expected = reference(&values, extent, origin);
        let whole = pad_brick(
            &VoxelData::U16(values.clone()),
            [0, 0, 0],
            extent,
            origin,
            extent,
        );
        let VoxelData::U16(whole) = whole else {
            panic!("a padded brick keeps its format")
        };
        assert_eq!(whole, expected, "the whole volume pads brick {index}");
        let ranges = grid.padded_range(coord);
        let (source, source_origin, source_extent) = window(&values, extent, &ranges);
        let held = pad_brick(
            &VoxelData::U16(source),
            source_origin,
            source_extent,
            origin,
            extent,
        );
        let VoxelData::U16(held) = held else {
            panic!("a padded brick keeps its format")
        };
        assert_eq!(held, expected, "a window pads brick {index}");
    }
}
