use glam::Vec3;
use grana_display::Camera;
use grana_volume::{BrickGrid, LodMeter, Pyramid, Region};

use crate::planner;
use crate::window::Window;

pub(crate) struct MeasuredBrick {
    pub(crate) index: u32,
    pub(crate) low: f32,
    pub(crate) high: f32,
    pub(crate) middle: Vec3,
}

pub(crate) struct ViewMeasure<'a> {
    pub(crate) pyramid: &'a Pyramid,
    pub(crate) camera: &'a Camera,
    pub(crate) region: Region,
    pub(crate) aspect: f32,
    pub(crate) height: f32,
    pub(crate) target: usize,
    pub(crate) last: usize,
    pub(crate) residency: Option<(&'a crate::book::Book, u32)>,
}

pub(crate) fn measure(view: &ViewMeasure<'_>) -> Vec<Vec<MeasuredBrick>> {
    let ViewMeasure {
        pyramid,
        camera,
        region,
        aspect,
        height,
        target,
        last,
        residency,
    } = *view;
    let meter = LodMeter::new(pyramid);
    let radius = 0.5 * Vec3::from(pyramid.level(0).world_extent()).length();
    let planes = crate::frame::planes(camera.view_projection(aspect, radius));
    let frustum = crate::culling::Frustum::new(planes, region);
    let mut levels = Vec::with_capacity(last + 1 - target);
    let mut indices = Vec::new();
    for level in target..=last {
        let source = pyramid.level(level);
        let grid = BrickGrid::new(source.extent());
        frustum.gather_into(source, &mut indices);
        if let Some((book, time)) = residency {
            let mask = book.hollow_mask(time, level);
            indices.retain(|&index| {
                mask.get(index as usize / 64)
                    .is_none_or(|word| word & (1 << (index % 64)) == 0)
            });
        }
        let mut bricks = Vec::with_capacity(indices.len());
        for &index in &indices {
            let (low, high) = planner::brick_bounds(&source, grid, index as usize);
            let (union_low, union_high, middle) =
                planner::brick_measure(&meter, camera, height, low, high);
            bricks.push(MeasuredBrick {
                index,
                low: union_low,
                high: union_high,
                middle,
            });
        }
        levels.push(bricks);
    }
    levels
}

pub(crate) fn admitted(
    brick: &MeasuredBrick,
    level: usize,
    target: usize,
    last: usize,
    pin: usize,
) -> bool {
    level >= pin || planner::level_needed(brick.low, brick.high, (target, last), level)
}

fn indices(
    measured: &[Vec<MeasuredBrick>],
    target: usize,
    last: usize,
    pin: usize,
) -> Vec<Vec<u32>> {
    (target..=last)
        .map(|level| {
            measured[level - target]
                .iter()
                .filter(|brick| admitted(brick, level, target, last, pin))
                .map(|brick| brick.index)
                .collect()
        })
        .collect()
}

fn count(measured: &[Vec<MeasuredBrick>], target: usize, last: usize, pin: usize) -> usize {
    indices(measured, target, last, pin)
        .iter()
        .map(Vec::len)
        .sum()
}

pub(crate) struct Demand {
    pub(crate) capacity: usize,
    pub(crate) levels: Vec<(usize, Vec<u32>)>,
}

pub(crate) fn sized(
    pyramid: &Pyramid,
    camera: &Camera,
    size: [u32; 2],
    region: Region,
    floor: usize,
) -> Demand {
    assert!(
        size[0] > 0 && size[1] > 0,
        "an export covers a positive surface"
    );
    let meter = LodMeter::new(pyramid);
    let height = size[1] as f32;
    let target = planner::span(pyramid, &meter, camera, height, floor).0;
    let last = pyramid.level_count() - 1;
    let measured = measure(&ViewMeasure {
        pyramid,
        camera,
        region,
        aspect: size[0] as f32 / height.max(1.0),
        height,
        target,
        last,
        residency: None,
    });
    let mut capacity = 1usize;
    let mut pin = last;
    let mut demand = count(&measured, target, last, pin);
    loop {
        let window = Window::of(pyramid, target, capacity.max(demand + 1));
        pin = window.pin;
        demand = count(&measured, target, last, pin);
        if demand < capacity {
            break;
        }
        capacity = demand + 1;
    }
    Demand {
        capacity,
        levels: (target..=last)
            .zip(indices(&measured, target, last, pin))
            .filter(|(_, bricks)| !bricks.is_empty())
            .collect(),
    }
}
