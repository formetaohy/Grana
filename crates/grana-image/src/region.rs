use std::ops::Range;

use grana_volume::{NoData, VoxelData};

pub(crate) fn allocate(
    no_data: NoData,
    ranges: &[Range<u32>; 3],
) -> Result<VoxelData, crate::Error> {
    let dimensions =
        std::array::from_fn(|axis| ranges[axis].end.saturating_sub(ranges[axis].start));
    let count =
        grana_volume::voxel_count(dimensions, no_data.format().bytes()).ok_or_else(|| {
            crate::Error::Resolved {
                detail: "the requested region exceeds the voxel budget".to_string(),
            }
        })?;
    Ok(VoxelData::filled(no_data, count))
}

pub(crate) fn copy_plane(
    out: &mut VoxelData,
    out_ranges: &[Range<u32>; 3],
    source: &VoxelData,
    source_dims: [u32; 2],
    columns: [Range<u32>; 2],
    z: u32,
) {
    assert_eq!(
        out.format(),
        source.format(),
        "a plane carries the format of the volume it serves"
    );
    assert_eq!(
        source.voxel_count() as u64,
        u64::from(source_dims[0]) * u64::from(source_dims[1]),
        "a plane holds one channel of a whole slice"
    );
    if z < out_ranges[2].start || z >= out_ranges[2].end {
        return;
    }
    let x = out_ranges[0].start.max(columns[0].start)..out_ranges[0].end.min(columns[0].end);
    let y = out_ranges[1].start.max(columns[1].start)..out_ranges[1].end.min(columns[1].end);
    if x.start >= x.end || y.start >= y.end {
        return;
    }
    let out_dims = dims(out_ranges);
    let out_origin = origin(out_ranges);
    macro_rules! copy_arms {
        ($($variant:ident),*) => {
            match (out, source) {
                $(
                    (VoxelData::$variant(out), VoxelData::$variant(source)) => plane_rows(
                        PlaneRows {
                            out,
                            out_dims,
                            out_origin,
                            source,
                            source_dims,
                            x: &x,
                            y: &y,
                            z,
                        },
                    ),
                )*
                _ => panic!("a plane carries the format of the volume it serves"),
            }
        };
    }
    copy_arms!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
}

pub(crate) fn copy_region(
    out: &mut VoxelData,
    out_ranges: &[Range<u32>; 3],
    source: &VoxelData,
    source_dims: [u32; 3],
    origin: [u32; 3],
) {
    assert_eq!(
        out.format(),
        source.format(),
        "a region carries the format of the volume it serves"
    );
    assert_eq!(
        source.voxel_count() as u64,
        u64::from(source_dims[0]) * u64::from(source_dims[1]) * u64::from(source_dims[2]),
        "a region holds the voxels its dimensions name"
    );
    let out_dims = dims(out_ranges);
    let out_origin = origin_of(out_ranges);
    let x = out_ranges[0].start.max(origin[0])..out_ranges[0].end.min(origin[0] + source_dims[0]);
    let y = out_ranges[1].start.max(origin[1])..out_ranges[1].end.min(origin[1] + source_dims[1]);
    let z = out_ranges[2].start.max(origin[2])..out_ranges[2].end.min(origin[2] + source_dims[2]);
    if x.start >= x.end || y.start >= y.end || z.start >= z.end {
        return;
    }
    macro_rules! copy_arms {
        ($($variant:ident),*) => {
            match (out, source) {
                $(
                    (VoxelData::$variant(out), VoxelData::$variant(source)) => {
                        for layer in z.clone() {
                            region_rows(RegionRows {
                                out: &mut *out,
                                out_dims,
                                out_origin,
                                source,
                                source_dims,
                                origin,
                                x: &x,
                                y: &y,
                                z: layer,
                            });
                        }
                    }
                )*
                _ => panic!("a region carries the format of the volume it serves"),
            }
        };
    }
    copy_arms!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64);
}

struct RegionRows<'a, T> {
    out: &'a mut [T],
    out_dims: [u32; 3],
    out_origin: [u32; 3],
    source: &'a [T],
    source_dims: [u32; 3],
    origin: [u32; 3],
    x: &'a Range<u32>,
    y: &'a Range<u32>,
    z: u32,
}

fn region_rows<T: Copy>(rows: RegionRows<'_, T>) {
    let RegionRows {
        out,
        out_dims,
        out_origin,
        source,
        source_dims,
        origin,
        x,
        y,
        z,
    } = rows;
    let width = (x.end - x.start) as usize;
    for line in y.clone() {
        let source_at = (x.start - origin[0]) as usize
            + source_dims[0] as usize
                * ((line - origin[1]) as usize
                    + source_dims[1] as usize * (z - origin[2]) as usize);
        let out_at = (x.start - out_origin[0]) as usize
            + out_dims[0] as usize
                * ((line - out_origin[1]) as usize
                    + out_dims[1] as usize * (z - out_origin[2]) as usize);
        out[out_at..out_at + width].copy_from_slice(&source[source_at..source_at + width]);
    }
}

fn origin_of(ranges: &[Range<u32>; 3]) -> [u32; 3] {
    [ranges[0].start, ranges[1].start, ranges[2].start]
}

pub(crate) struct PlaneRows<'a, T> {
    pub out: &'a mut [T],
    pub out_dims: [u32; 3],
    pub out_origin: [u32; 3],
    pub source: &'a [T],
    pub source_dims: [u32; 2],
    pub x: &'a Range<u32>,
    pub y: &'a Range<u32>,
    pub z: u32,
}

pub(crate) fn plane_rows<T: Copy>(rows: PlaneRows<'_, T>) {
    let PlaneRows {
        out,
        out_dims,
        out_origin,
        source,
        source_dims,
        x,
        y,
        z,
    } = rows;
    let width = (x.end - x.start) as usize;
    for line in y.clone() {
        let source_at = x.start as usize + source_dims[0] as usize * line as usize;
        let out_at = (x.start - out_origin[0]) as usize
            + out_dims[0] as usize
                * ((line - out_origin[1]) as usize
                    + out_dims[1] as usize * (z - out_origin[2]) as usize);
        out[out_at..out_at + width].copy_from_slice(&source[source_at..source_at + width]);
    }
}

fn origin(ranges: &[Range<u32>; 3]) -> [u32; 3] {
    [ranges[0].start, ranges[1].start, ranges[2].start]
}

fn dims(ranges: &[Range<u32>; 3]) -> [u32; 3] {
    [
        ranges[0].end - ranges[0].start,
        ranges[1].end - ranges[1].start,
        ranges[2].end - ranges[2].start,
    ]
}
