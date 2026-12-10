use glam::Vec3;
use grana_volume::{LEVEL_MARGIN, Pyramid, Region, level_at, level_union};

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

pub(crate) fn measure_at(pyramid: &Pyramid, direction: Vec3, width: f32) -> f32 {
    level_at(pyramid, direction, width)
}

pub(crate) fn measure_range(
    pyramid: &Pyramid,
    camera: &Camera,
    height: f32,
    direction: Vec3,
    near: f32,
    far: f32,
) -> (f32, f32) {
    if camera.projection() == CameraProjection::Orthographic {
        let measure = measure_at(pyramid, direction, width_at(camera, height, 1.0));
        return (measure, measure);
    }
    let near_measure = measure_at(pyramid, direction, width_at(camera, height, near));
    let far_measure = measure_at(pyramid, direction, width_at(camera, height, far));
    (near_measure.min(far_measure), near_measure.max(far_measure))
}

pub(crate) fn brick_distances(eye: Vec3, low: Vec3, high: Vec3) -> (f32, f32) {
    let clamped = eye.clamp(low, high);
    let near = (clamped - eye).length();
    let extent = 0.5 * (high - low);
    let middle = 0.5 * (low + high);
    let far = (middle - eye).length() + extent.length();
    (near, far)
}

pub(crate) fn brick_needed(
    pyramid: &Pyramid,
    camera: &Camera,
    height: f32,
    window: (usize, usize),
    level: usize,
    low: Vec3,
    high: Vec3,
) -> bool {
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
    let (measure_min, measure_max) = measure_range(pyramid, camera, height, direction, near, far);
    let (low_union, _) = level_union(measure_min);
    let (_, high_union) = level_union(measure_max);
    let low = (low_union - LEVEL_MARGIN).clamp(window.0 as f32, window.1 as f32);
    let high = (high_union + LEVEL_MARGIN).clamp(window.0 as f32, window.1 as f32);
    let level = level as f32;
    level >= low && level <= high
}

pub(crate) fn span(
    pyramid: &Pyramid,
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
    let (measure_min, measure_max) = measure_range(pyramid, camera, height, direction, near, far);
    let target =
        ((measure_min.floor().max(0.0).min((count - 1) as f32)) as usize).max(first.min(count - 1));
    let last = (measure_max.ceil().max(0.0).min((count - 1) as f32) as usize)
        .max(target)
        .min(count - 1);
    (target, last)
}
