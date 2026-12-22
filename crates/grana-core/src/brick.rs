use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::{ChannelSet, Extent, VoxelData};

pub const CHANNEL_LIMIT: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BrickRequest {
    pub time: u32,
    pub level: usize,
    pub coord: BrickCoord,
    pub channels: ChannelSet,
}

pub fn read_order(requests: &[BrickRequest]) -> Vec<BrickRequest> {
    if requests.len() < 2 {
        return requests.to_vec();
    }
    let mut bands = HashMap::with_capacity(requests.len());
    for (rank, request) in requests.iter().enumerate() {
        bands
            .entry((request.level, request.coord.z()))
            .and_modify(|held: &mut usize| *held = (*held).min(rank))
            .or_insert(rank);
    }
    let mut keyed = requests
        .iter()
        .enumerate()
        .map(|(rank, request)| {
            (
                bands[&(request.level, request.coord.z())],
                request.coord.y(),
                request.coord.x(),
                rank,
            )
        })
        .collect::<Vec<_>>();
    keyed.sort_unstable();
    keyed
        .into_iter()
        .map(|(_, _, _, rank)| requests[rank])
        .collect()
}

impl BrickRequest {
    pub fn new(time: u32, level: usize, coord: BrickCoord) -> Self {
        Self::of(time, level, coord, ChannelSet::ALL)
    }

    pub fn of(time: u32, level: usize, coord: BrickCoord, channels: ChannelSet) -> Self {
        Self {
            time,
            level,
            coord,
            channels,
        }
    }
}

#[derive(Clone, Default)]
pub struct RequestSet {
    set: HashSet<BrickRequest>,
    xor: u64,
    sum: u64,
}

impl RequestSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, request: BrickRequest) -> bool {
        if !self.set.insert(request) {
            return false;
        }
        let held = request_hash(&request);
        self.xor ^= held;
        self.sum = self.sum.wrapping_add(held);
        true
    }

    pub fn remove(&mut self, request: &BrickRequest) -> bool {
        if !self.set.remove(request) {
            return false;
        }
        let held = request_hash(request);
        self.xor ^= held;
        self.sum = self.sum.wrapping_sub(held);
        true
    }

    pub fn contains(&self, request: &BrickRequest) -> bool {
        self.set.contains(request)
    }

    pub fn clear(&mut self) {
        self.set.clear();
        self.xor = 0;
        self.sum = 0;
    }

    pub fn retain(&mut self, keep: impl FnMut(&BrickRequest) -> bool) {
        self.set.retain(keep);
        self.rebuild();
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &BrickRequest> {
        self.set.iter()
    }

    pub fn digest(&self) -> u64 {
        let mut value = 0x6a09_e667_f3bc_c909u64;
        let mut mix = |word: u64| {
            value = (value ^ word)
                .wrapping_mul(0x0000_0100_0000_01b3)
                .rotate_left(23);
        };
        mix(self.xor);
        mix(self.sum);
        mix(self.set.len() as u64);
        value ^ (value >> 31)
    }

    fn rebuild(&mut self) {
        self.xor = 0;
        self.sum = 0;
        for request in &self.set {
            let held = request_hash(request);
            self.xor ^= held;
            self.sum = self.sum.wrapping_add(held);
        }
    }
}

fn request_hash(request: &BrickRequest) -> u64 {
    let mut value = 0x6a09_e667_f3bc_c909u64;
    let mut mix = |word: u64| {
        value = (value ^ word)
            .wrapping_mul(0x0000_0100_0000_01b3)
            .rotate_left(23);
    };
    mix(u64::from(request.time) | (request.level as u64) << 32);
    mix(u64::from(request.coord.x()) | u64::from(request.coord.y()) << 32);
    mix(u64::from(request.coord.z()));
    for channel in request.channels.iter() {
        mix(channel as u64 + 1);
    }
    value ^ (value >> 31)
}

pub const BRICK_SIDE: u32 = 32;
pub(crate) const BRICK_APRON: u32 = 1;
pub const PADDED_SIDE: u32 = BRICK_SIDE + 2 * BRICK_APRON;
pub(crate) const CELL_SIDE: u32 = 8;
pub(crate) const CELL_COUNT: usize = (BRICK_SIDE / CELL_SIDE).pow(3) as usize;
pub(crate) const CELL_AXIS: usize = BRICK_SIDE as usize / CELL_SIDE as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BrickCoord {
    x: u32,
    y: u32,
    z: u32,
}

impl BrickCoord {
    pub fn new(x: u32, y: u32, z: u32) -> Self {
        Self { x, y, z }
    }

    pub fn x(self) -> u32 {
        self.x
    }

    pub fn y(self) -> u32 {
        self.y
    }

    pub fn z(self) -> u32 {
        self.z
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrickGrid {
    extent: Extent,
    counts: [u32; 3],
}

impl BrickGrid {
    pub fn new(extent: Extent) -> Self {
        let counts =
            [extent.x(), extent.y(), extent.z()].map(|dimension| dimension.div_ceil(BRICK_SIDE));
        Self { extent, counts }
    }

    pub fn extent(self) -> Extent {
        self.extent
    }

    pub fn counts(self) -> [u32; 3] {
        self.counts
    }

    pub fn count(self) -> usize {
        self.counts.iter().map(|count| *count as usize).product()
    }

    pub fn index(self, coord: BrickCoord) -> usize {
        assert!(
            coord.x < self.counts[0] && coord.y < self.counts[1] && coord.z < self.counts[2],
            "brick coordinate out of bounds"
        );
        coord.x as usize
            + self.counts[0] as usize
                * (coord.y as usize + self.counts[1] as usize * coord.z as usize)
    }

    pub fn coord(self, index: usize) -> BrickCoord {
        assert!(index < self.count(), "brick index out of bounds");
        let columns = self.counts[0] as usize;
        let rows = self.counts[1] as usize;
        let coordinate = |value: usize| {
            u32::try_from(value).expect("a brick coordinate fits the grid it lies in")
        };
        BrickCoord {
            x: coordinate(index % columns),
            y: coordinate((index / columns) % rows),
            z: coordinate(index / (columns * rows)),
        }
    }

    pub fn origin(self, coord: BrickCoord) -> [u32; 3] {
        [
            u32::try_from(u64::from(coord.x) * u64::from(BRICK_SIDE))
                .expect("a brick origin lies inside the extent"),
            u32::try_from(u64::from(coord.y) * u64::from(BRICK_SIDE))
                .expect("a brick origin lies inside the extent"),
            u32::try_from(u64::from(coord.z) * u64::from(BRICK_SIDE))
                .expect("a brick origin lies inside the extent"),
        ]
    }

    pub fn extent_of(self, coord: BrickCoord) -> Extent {
        let origin = self.origin(coord);
        Extent::new(
            (self.extent.x() - origin[0]).min(BRICK_SIDE),
            (self.extent.y() - origin[1]).min(BRICK_SIDE),
            (self.extent.z() - origin[2]).min(BRICK_SIDE),
        )
    }

    pub fn range(self, coord: BrickCoord) -> [Range<u32>; 3] {
        let origin = self.origin(coord);
        let extent = self.extent_of(coord);
        [
            origin[0]..origin[0] + extent.x(),
            origin[1]..origin[1] + extent.y(),
            origin[2]..origin[2] + extent.z(),
        ]
    }

    pub fn padded_range(self, coord: BrickCoord) -> [Range<u32>; 3] {
        let mut range = self.range(coord);
        for (axis, limit) in [self.extent.x(), self.extent.y(), self.extent.z()]
            .into_iter()
            .enumerate()
        {
            range[axis].start = range[axis].start.saturating_sub(BRICK_APRON);
            range[axis].end = (range[axis].end + BRICK_APRON).min(limit);
        }
        range
    }

    pub fn cover(self, ranges: &[Range<u32>; 3]) -> ([u32; 3], [u32; 3]) {
        let limits = [self.extent.x(), self.extent.y(), self.extent.z()];
        assert!(
            (0..3).all(|axis| {
                ranges[axis].start < ranges[axis].end && ranges[axis].end <= limits[axis]
            }),
            "a covered range holds voxels inside the brick grid"
        );
        let first = [0, 1, 2].map(|axis| ranges[axis].start / BRICK_SIDE);
        let last = [0, 1, 2].map(|axis| (ranges[axis].end - 1) / BRICK_SIDE);
        (first, last)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BrickData {
    channels: Vec<VoxelData>,
}

impl BrickData {
    pub fn new(channels: Vec<VoxelData>) -> Self {
        assert!(!channels.is_empty(), "a brick holds at least one channel");
        let side = PADDED_SIDE as u64;
        assert!(
            channels
                .iter()
                .all(|channel| channel.voxel_count() as u64 == side * side * side),
            "every brick channel holds a padded cube"
        );
        Self { channels }
    }

    pub fn channels(&self) -> &[VoxelData] {
        &self.channels
    }

    pub fn into_channels(self) -> Vec<VoxelData> {
        self.channels
    }

    pub fn bytes(&self) -> u64 {
        self.channels.iter().map(VoxelData::bytes).sum()
    }
}

pub fn blank_brick(no_data: crate::NoData) -> VoxelData {
    VoxelData::filled(no_data, (PADDED_SIDE as usize).pow(3))
}

pub fn pad_brick(
    source: &VoxelData,
    source_origin: [u32; 3],
    source_extent: Extent,
    brick_origin: [u32; 3],
    volume_extent: Extent,
) -> VoxelData {
    macro_rules! lifted {
        ($variant:ident, $data:expr) => {
            VoxelData::$variant(pad(
                $data,
                source_origin,
                source_extent,
                brick_origin,
                volume_extent,
            ))
        };
    }
    match source {
        VoxelData::U8(data) => lifted!(U8, data),
        VoxelData::U16(data) => lifted!(U16, data),
        VoxelData::U32(data) => lifted!(U32, data),
        VoxelData::U64(data) => lifted!(U64, data),
        VoxelData::I8(data) => lifted!(I8, data),
        VoxelData::I16(data) => lifted!(I16, data),
        VoxelData::I32(data) => lifted!(I32, data),
        VoxelData::I64(data) => lifted!(I64, data),
        VoxelData::F32(data) => lifted!(F32, data),
        VoxelData::F64(data) => lifted!(F64, data),
    }
}

fn pad<T: Copy>(
    source: &[T],
    source_origin: [u32; 3],
    source_extent: Extent,
    brick_origin: [u32; 3],
    volume_extent: Extent,
) -> Vec<T> {
    assert_eq!(
        source.len() as u64,
        source_extent.voxel_count(),
        "the source voxels must match the source extent"
    );
    let side = PADDED_SIDE as usize;
    let row = side * side;
    let limits = [volume_extent.x(), volume_extent.y(), volume_extent.z()];
    let inside = [0, 1, 2].map(|axis| {
        brick_origin[axis] >= BRICK_APRON && brick_origin[axis] + BRICK_SIDE < limits[axis]
    });
    let stride_x = source_extent.x() as usize;
    let stride_y = stride_x * source_extent.y() as usize;
    if inside.iter().all(|axis| *axis)
        && stride_x == side
        && stride_y == row
        && source_origin
            == [
                brick_origin[0] - BRICK_APRON,
                brick_origin[1] - BRICK_APRON,
                brick_origin[2] - BRICK_APRON,
            ]
    {
        return source[..row * side].to_vec();
    }
    let line = Line::of(brick_origin[0], limits[0], source_origin[0], side);
    let mut padded = Vec::with_capacity(row * side);
    for z in 0..PADDED_SIDE {
        let vz = clamp(limits[2], brick_origin[2], z);
        let lz = (vz - source_origin[2]) as usize;
        assert!(
            lz < source_extent.z() as usize,
            "the source covers the brick"
        );
        for y in 0..PADDED_SIDE {
            let vy = clamp(limits[1], brick_origin[1], y);
            let ly = (vy - source_origin[1]) as usize;
            assert!(
                ly < source_extent.y() as usize,
                "the source covers the brick"
            );
            let start = ly * stride_x + lz * stride_y + line.start;
            if line.lead > 0 {
                padded.extend(std::iter::repeat_n(source[start], line.lead));
            }
            let body = source
                .get(start..start + line.width)
                .expect("the source covers the brick");
            padded.extend_from_slice(body);
            if line.tail > 0 {
                padded.extend(std::iter::repeat_n(
                    source[start + line.width - 1],
                    line.tail,
                ));
            }
        }
    }
    padded
}

struct Line {
    lead: usize,
    start: usize,
    width: usize,
    tail: usize,
}

impl Line {
    fn of(brick_origin: u32, limit: u32, source_origin: u32, side: usize) -> Self {
        let lead = usize::from(brick_origin < BRICK_APRON);
        let width = ((limit - brick_origin) as usize).min(side - 1) - lead + 1;
        let tail = side - lead - width;
        let start = usize::try_from(brick_origin as i64 + lead as i64 - 1 - source_origin as i64)
            .expect("the source covers the brick");
        Self {
            lead,
            start,
            width,
            tail,
        }
    }
}

fn clamp(limit: u32, origin: u32, offset: u32) -> u32 {
    let value = origin as i64 + offset as i64 - BRICK_APRON as i64;
    value.clamp(0, limit as i64 - 1) as u32
}
