use grana_display::Camera;
use grana_volume::{BrickGrid, LodMeter, Pyramid, Region};

use crate::planner::span;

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

fn needed(
    pyramid: &Pyramid,
    meter: &LodMeter,
    camera: &Camera,
    height: f32,
    window: (usize, usize),
    level: usize,
    index: usize,
) -> bool {
    let source = pyramid.level(level);
    let grid = BrickGrid::new(source.extent());
    let (low, high) = crate::planner::brick_bounds(&source, grid, index);
    let (union_low, union_high, _) =
        crate::planner::brick_measure(meter, camera, height, low, high);
    crate::planner::level_needed(union_low, union_high, window, level)
}

pub fn demanded(
    pyramid: &Pyramid,
    camera: &Camera,
    size: [u32; 2],
    region: Region,
    floor: usize,
) -> Vec<LevelDemand> {
    assert!(
        size[0] > 0 && size[1] > 0,
        "an export covers a positive surface"
    );
    let aspect = size[0] as f32 / size[1] as f32;
    let meter = LodMeter::new(pyramid);
    let (target, last) = span(pyramid, &meter, camera, size[1] as f32, floor);
    (target..=last)
        .map(|level| LevelDemand {
            level,
            bricks: crate::planner::volume_bricks(pyramid, camera, region, aspect, level)
                .into_iter()
                .filter(|index| {
                    needed(
                        pyramid,
                        &meter,
                        camera,
                        size[1] as f32,
                        (target, last),
                        level,
                        *index as usize,
                    )
                })
                .collect(),
        })
        .filter(|demand| !demand.bricks.is_empty())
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
    let detail = detail(&demanded(pyramid, camera, size, region, 0), 0);
    Residency {
        detail,
        slots: (detail.bricks + SPARE_SLOT).max(1),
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
