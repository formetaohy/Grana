use std::ops::Range;

use grana_volume::{VoxelData, VoxelFormat};

use crate::trace::TraceVoxel;

pub const CUBE: u32 = 8;
pub const PAD: u32 = CUBE + 1;
pub const PAD_VOXELS: usize = (PAD * PAD * PAD) as usize;

pub fn offset(local: [u32; 3]) -> usize {
    assert!(
        local.iter().all(|value| *value <= CUBE),
        "a padded offset lies inside one cube"
    );
    (local[2] as usize * PAD as usize + local[1] as usize) * PAD as usize + local[0] as usize
}

pub struct CubeSet<L> {
    extent: [u32; 3],
    grid: [u32; 3],
    slots: Vec<u32>,
    values: Vec<L>,
    background: L,
}

impl<L: TraceVoxel> CubeSet<L> {
    pub fn new(extent: [u32; 3], background: f32) -> Self {
        assert!(
            extent.iter().all(|value| *value > 0),
            "a cube set covers at least one voxel"
        );
        let grid = extent.map(|value| value.div_ceil(CUBE));
        let slots = grid.iter().map(|count| *count as usize).product();
        Self {
            extent,
            grid,
            slots: vec![0; slots],
            values: Vec::new(),
            background: L::background(background),
        }
    }

    pub fn of(extent: [u32; 3], background: f32, voxels: &[L]) -> Self {
        let mut set = Self::new(extent, background);
        set.fill(0, voxels);
        set
    }

    pub fn extent(&self) -> [u32; 3] {
        self.extent
    }

    pub fn background(&self) -> L {
        self.background
    }

    pub fn bytes(&self) -> u64 {
        (self.values.len() * size_of::<L>() + self.slots.len() * size_of::<u32>()) as u64
    }

    pub fn cubes(&self) -> usize {
        self.values.len() / PAD_VOXELS
    }

    pub fn fill(&mut self, first: u32, planes: &[L]) {
        let plane = self.extent[0] as usize * self.extent[1] as usize;
        assert!(
            plane > 0 && planes.len().is_multiple_of(plane),
            "stored planes hold every voxel of their row"
        );
        let depth = first + (planes.len() / plane) as u32;
        assert!(
            depth <= self.extent[2],
            "stored planes lie inside the extent they fill"
        );
        let background = self.background;
        let width = self.extent[0] as usize;
        for (inner, values) in planes.chunks_exact(plane).enumerate() {
            let z = first + inner as u32;
            for (row, values) in values.chunks_exact(width).enumerate() {
                let y = row as u32;
                for (x, value) in values.iter().enumerate() {
                    if *value != background {
                        self.scatter([x as u32, y, z], *value);
                    }
                }
            }
        }
    }

    pub fn core(&self, cube: [u32; 3]) -> Option<&[L]> {
        let slot = self.slot_of(cube)?;
        Some(&self.values[slot * PAD_VOXELS..(slot + 1) * PAD_VOXELS])
    }

    pub fn occupied(&self, layers: Range<u32>) -> impl Iterator<Item = ([u32; 3], &[L])> + '_ {
        let [columns, rows, _] = self.grid.map(|count| count as usize);
        let layers = layers.clone();
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| **slot != 0)
            .map(move |(index, slot)| {
                let slot = (*slot - 1) as usize;
                let coordinate = |value: usize| {
                    u32::try_from(value).expect("a cube coordinate fits the grid it lies in")
                };
                (
                    [
                        coordinate(index % columns),
                        coordinate((index / columns) % rows),
                        coordinate(index / (columns * rows)),
                    ],
                    &self.values[slot * PAD_VOXELS..(slot + 1) * PAD_VOXELS],
                )
            })
            .filter(move |(cube, _)| layers.contains(&cube[2]))
    }

    fn scatter(&mut self, voxel: [u32; 3], value: L) {
        let local = voxel.map(|value| value % CUBE);
        let owner = voxel.map(|value| value / CUBE);
        for cube_x in shares(local[0], owner[0]) {
            for cube_y in shares(local[1], owner[1]) {
                for cube_z in shares(local[2], owner[2]) {
                    let slot = self.slot([cube_x.0, cube_y.0, cube_z.0]);
                    let at = offset([cube_x.1, cube_y.1, cube_z.1]);
                    self.values[slot * PAD_VOXELS + at] = value;
                }
            }
        }
    }

    fn index_of(&self, cube: [u32; 3]) -> usize {
        assert!(
            (0..3).all(|axis| cube[axis] < self.grid[axis]),
            "a cube lies inside the grid it names"
        );
        (cube[2] as usize * self.grid[1] as usize + cube[1] as usize) * self.grid[0] as usize
            + cube[0] as usize
    }

    fn slot_of(&self, cube: [u32; 3]) -> Option<usize> {
        match self.slots[self.index_of(cube)] {
            0 => None,
            held => Some((held - 1) as usize),
        }
    }

    fn slot(&mut self, cube: [u32; 3]) -> usize {
        let index = self.index_of(cube);
        if self.slots[index] == 0 {
            let slot = self.values.len() / PAD_VOXELS;
            self.values
                .extend(std::iter::repeat_n(self.background, PAD_VOXELS));
            self.slots[index] =
                u32::try_from(slot + 1).expect("a region holds fewer than 4G cubes");
        }
        (self.slots[index] - 1) as usize
    }
}

fn shares(local: u32, owner: u32) -> impl Iterator<Item = (u32, u32)> {
    let previous = (local == 0 && owner > 0).then(|| (owner - 1, CUBE));
    std::iter::once((owner, local)).chain(previous)
}

pub enum Cubes {
    U8(CubeSet<u8>),
    U16(CubeSet<u16>),
    U32(CubeSet<u32>),
    U64(CubeSet<u64>),
    I8(CubeSet<i8>),
    I16(CubeSet<i16>),
    I32(CubeSet<i32>),
    I64(CubeSet<i64>),
    F32(CubeSet<f32>),
    F64(CubeSet<f64>),
}

impl Cubes {
    pub fn new(extent: [u32; 3], format: VoxelFormat, background: f32) -> Self {
        macro_rules! new {
            ($($variant:ident : $type:ty),*) => {
                match format {
                    $(VoxelFormat::$variant => Self::$variant(CubeSet::<$type>::new(extent, background)),)*
                }
            };
        }
        new!(U8: u8, U16: u16, U32: u32, U64: u64, I8: i8, I16: i16, I32: i32, I64: i64, F32: f32, F64: f64)
    }

    pub fn of(extent: [u32; 3], background: f32, data: &VoxelData) -> Self {
        macro_rules! of {
            ($($variant:ident),*) => {
                match data {
                    $(VoxelData::$variant(values) => Self::$variant(CubeSet::of(extent, background, values)),)*
                }
            };
        }
        of!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
    }

    pub fn fill(&mut self, first: u32, planes: &VoxelData) {
        macro_rules! fill {
            ($($variant:ident),*) => {
                match (self, planes) {
                    $((Self::$variant(set), VoxelData::$variant(values)) => set.fill(first, values),)*
                    _ => panic!("a cube set stores the format of the volume it holds"),
                }
            };
        }
        fill!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64);
    }

    pub fn bytes(&self) -> u64 {
        macro_rules! bytes {
            ($($variant:ident),*) => {
                match self {
                    $(Self::$variant(set) => set.bytes(),)*
                }
            };
        }
        bytes!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
    }

    pub fn extent(&self) -> [u32; 3] {
        macro_rules! extent {
            ($($variant:ident),*) => {
                match self {
                    $(Self::$variant(set) => set.extent(),)*
                }
            };
        }
        extent!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
    }
}
