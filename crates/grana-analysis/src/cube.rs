use std::ops::Range;

use crate::trace::TraceVoxel;

pub const CUBE: u32 = 8;
pub const PAD: u32 = CUBE + 1;
pub(crate) const PAD_VOXELS: usize = (PAD * PAD * PAD) as usize;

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
    free: Vec<u32>,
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
            free: Vec::new(),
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

    pub fn release(&mut self, layers: Range<u32>) {
        let [columns, rows, depth] = self.grid.map(|count| count as usize);
        let start = (layers.start as usize).min(depth);
        let end = (layers.end as usize).min(depth);
        for index in start * columns * rows..end * columns * rows {
            let held = std::mem::take(&mut self.slots[index]);
            if held == 0 {
                continue;
            }
            let slot = held as usize - 1;
            self.values[slot * PAD_VOXELS..(slot + 1) * PAD_VOXELS].fill(self.background);
            self.free.push(held - 1);
        }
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
            let slot = match self.free.pop() {
                Some(slot) => slot,
                None => {
                    let slot = u32::try_from(self.values.len() / PAD_VOXELS)
                        .expect("a region holds fewer than 4G cubes");
                    self.values
                        .extend(std::iter::repeat_n(self.background, PAD_VOXELS));
                    slot
                }
            };
            self.slots[index] = slot + 1;
        }
        (self.slots[index] - 1) as usize
    }
}

fn shares(local: u32, owner: u32) -> impl Iterator<Item = (u32, u32)> {
    let previous = (local == 0 && owner > 0).then(|| (owner - 1, CUBE));
    std::iter::once((owner, local)).chain(previous)
}
