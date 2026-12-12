use grana_display::Camera;
use grana_volume::{Pyramid, Region};

const SPARE_SLOT: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Detail {
    level: usize,
    bricks: usize,
}

impl Detail {
    pub fn new(level: usize, bricks: usize) -> Self {
        Self { level, bricks }
    }

    pub fn level(&self) -> usize {
        self.level
    }

    pub fn bricks(&self) -> usize {
        self.bricks
    }

    pub fn absorb(&mut self, other: Detail) {
        self.level = self.level.min(other.level);
        self.bricks = self.bricks.max(other.bricks);
    }

    pub fn with_bricks(self, bricks: usize) -> Self {
        Self { bricks, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Residency {
    detail: Detail,
    pub(crate) slots: usize,
}

impl Residency {
    pub fn detail(&self) -> Detail {
        self.detail
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelDemand {
    level: usize,
    bricks: Vec<u32>,
}

impl LevelDemand {
    pub fn level(&self) -> usize {
        self.level
    }

    pub fn bricks(&self) -> &[u32] {
        &self.bricks
    }

    pub fn bricks_mut(&mut self) -> &mut [u32] {
        &mut self.bricks
    }
}

pub fn demanded(
    pyramid: &Pyramid,
    camera: &Camera,
    size: [u32; 2],
    region: Region,
    floor: usize,
) -> Vec<LevelDemand> {
    crate::demand::sized(pyramid, camera, size, region, floor)
        .levels
        .into_iter()
        .map(|(level, bricks)| LevelDemand { level, bricks })
        .collect()
}

fn total(demands: &[LevelDemand]) -> usize {
    demands
        .iter()
        .map(|demand| demand.bricks.len())
        .sum::<usize>()
}

fn detail(demands: &[LevelDemand], floor: usize) -> Detail {
    Detail {
        level: demands.first().map_or(floor, |demand| demand.level),
        bricks: total(demands),
    }
}

pub fn residency(pyramid: &Pyramid, camera: &Camera, size: [u32; 2], region: Region) -> Residency {
    let demand = crate::demand::sized(pyramid, camera, size, region, 0);
    let levels = demand
        .levels
        .iter()
        .map(|(level, bricks)| LevelDemand {
            level: *level,
            bricks: bricks.clone(),
        })
        .collect::<Vec<_>>();
    let detail = detail(&levels, 0);
    Residency {
        detail,
        slots: demand.capacity.max(detail.bricks + SPARE_SLOT).max(1),
    }
}

pub fn fitted(
    pyramid: &Pyramid,
    camera: &Camera,
    size: [u32; 2],
    region: Region,
    capacity: usize,
) -> Option<Detail> {
    let count = pyramid.level_count();
    for floor in 0..count {
        let detail = detail(&demanded(pyramid, camera, size, region, floor), floor);
        if detail.bricks <= capacity {
            return Some(detail);
        }
    }
    None
}

pub fn count(
    pyramid: &Pyramid,
    camera: &Camera,
    size: [u32; 2],
    region: Region,
    floor: usize,
) -> usize {
    total(&demanded(pyramid, camera, size, region, floor))
}
