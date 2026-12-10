use glam::Vec3;
use grana_volume::{
    BRICK_SIDE, BrickGrid, LEVEL_MARGIN, Level, LodMeter, Pyramid, Region, level_union,
};

use grana_display::{Camera, CameraProjection};

pub(crate) fn volume_bricks(
    pyramid: &Pyramid,
    camera: &Camera,
    region: Region,
    aspect: f32,
    level: usize,
) -> Vec<u32> {
    assert!(aspect > 0.0, "a view has a positive aspect");
    let radius = 0.5 * Vec3::from(pyramid.level(0).world_extent()).length();
    let planes = crate::frame::planes(camera.view_projection(aspect, radius));
    let frustum = crate::culling::Frustum::new(planes, region);
    frustum.gather(pyramid.level(level))
}

pub(crate) fn width_at(camera: &Camera, height: f32, distance: f32) -> f32 {
    match camera.projection() {
        CameraProjection::Perspective => {
            distance.abs().max(1.0e-6) * 2.0 * (camera.fov_y() * 0.5).tan() / height.max(1.0)
        }
        CameraProjection::Orthographic => 2.0 * camera.half_height() / height.max(1.0),
    }
}

pub(crate) fn measure_range(
    meter: &LodMeter,
    camera: &Camera,
    height: f32,
    direction: Vec3,
    near: f32,
    far: f32,
) -> (f32, f32) {
    if camera.projection() == CameraProjection::Orthographic {
        let measure = meter.at(direction, width_at(camera, height, 1.0));
        return (measure, measure);
    }
    let near_measure = meter.at(direction, width_at(camera, height, near));
    let far_measure = meter.at(direction, width_at(camera, height, far));
    (near_measure.min(far_measure), near_measure.max(far_measure))
}

pub(crate) fn brick_bounds(source: &Level, grid: BrickGrid, index: usize) -> (Vec3, Vec3) {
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
    (Vec3::from(low), Vec3::from(high))
}

pub(crate) fn level_needed(
    union_low: f32,
    union_high: f32,
    window: (usize, usize),
    level: usize,
) -> bool {
    let level = level as f32;
    let low = (union_low - LEVEL_MARGIN).clamp(window.0 as f32, window.1 as f32);
    let high = (union_high + LEVEL_MARGIN).clamp(window.0 as f32, window.1 as f32);
    level >= low && level <= high
}

pub(crate) fn brick_distances(eye: Vec3, low: Vec3, high: Vec3) -> (f32, f32) {
    let clamped = eye.clamp(low, high);
    let near = (clamped - eye).length();
    let extent = 0.5 * (high - low);
    let middle = 0.5 * (low + high);
    let far = (middle - eye).length() + extent.length();
    (near, far)
}

pub(crate) fn brick_measure(
    meter: &LodMeter,
    camera: &Camera,
    height: f32,
    low: Vec3,
    high: Vec3,
) -> (f32, f32, Vec3) {
    let (near, far) = brick_distances(camera.eye(), low, high);
    let middle = 0.5 * (low + high);
    let direction = if camera.projection() == CameraProjection::Perspective {
        (middle - camera.eye()).normalize_or_zero()
    } else {
        camera.forward()
    };
    let direction = if direction.length_squared() > 0.0 {
        direction.normalize()
    } else {
        camera.forward()
    };
    let (measure_min, measure_max) = measure_range(meter, camera, height, direction, near, far);
    let (low_union, _) = level_union(measure_min);
    let (_, high_union) = level_union(measure_max);
    (low_union, high_union, middle)
}

pub(crate) fn span(
    pyramid: &Pyramid,
    meter: &LodMeter,
    camera: &Camera,
    height: f32,
    first: usize,
) -> (usize, usize) {
    let count = pyramid.level_count();
    let (low, high) = pyramid.level(0).bounds();
    let (near, far) = brick_distances(camera.eye(), Vec3::from(low), Vec3::from(high));
    let middle = 0.5 * (Vec3::from(low) + Vec3::from(high));
    let direction = if camera.projection() == CameraProjection::Perspective {
        (middle - camera.eye()).normalize_or(camera.forward())
    } else {
        camera.forward()
    };
    let (measure_min, measure_max) = measure_range(meter, camera, height, direction, near, far);
    let target =
        ((measure_min.floor().max(0.0).min((count - 1) as f32)) as usize).max(first.min(count - 1));
    let last = (measure_max.ceil().max(0.0).min((count - 1) as f32) as usize)
        .max(target)
        .min(count - 1);
    (target, last)
}
