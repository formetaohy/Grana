use grana_display::Camera;
use grana_volume::{BRICK_SIDE, BrickGrid, Pyramid, Region};

use crate::planner::span;

const SPARE_SLOT: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Detail {
    pub level: usize,
    pub bricks: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Residency {
    pub detail: Detail,
    pub slots: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelDemand {
    pub level: usize,
    pub bricks: Vec<u32>,
}

fn needed(
    pyramid: &Pyramid,
    camera: &Camera,
    height: f32,
    window: (usize, usize),
    level: usize,
    index: usize,
) -> bool {
    let source = pyramid.level(level);
    let grid = BrickGrid::new(source.extent());
    let counts = grid.counts();
    let cell = grid.coord(index);
    let origin = [
        cell.x() * BRICK_SIDE,
        cell.y() * BRICK_SIDE,
        cell.z() * BRICK_SIDE,
    ];
    let far = [
        (origin[0] + BRICK_SIDE).min(counts[0] * BRICK_SIDE),
        (origin[1] + BRICK_SIDE).min(counts[1] * BRICK_SIDE),
        (origin[2] + BRICK_SIDE).min(counts[2] * BRICK_SIDE),
    ];
    let (low, high) = source.cell_bounds(origin, far);
    crate::planner::brick_needed(
        pyramid,
        camera,
        height,
        window,
        level,
        glam::Vec3::from(low),
        glam::Vec3::from(high),
    )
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
    let (target, last) = span(pyramid, camera, size[1] as f32, floor);
    (target..=last)
        .map(|level| LevelDemand {
            level,
            bricks: crate::planner::volume_bricks(pyramid, camera, region, aspect, level)
                .into_iter()
                .filter(|index| {
                    needed(
                        pyramid,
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
