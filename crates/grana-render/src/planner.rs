use glam::Vec3;
use grana_volume::{Pyramid, Region};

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

pub(crate) fn spacing(level: grana_volume::Level) -> f32 {
    let voxel = level.voxel();
    (voxel[0] * voxel[1] * voxel[2]).cbrt()
}

pub(crate) fn width_at(camera: &Camera, height: f32, distance: f32) -> f32 {
    match camera.projection() {
        CameraProjection::Perspective => {
            distance.abs().max(1.0e-6) * 2.0 * (camera.fov_y() * 0.5).tan() / height.max(1.0)
        }
        CameraProjection::Orthographic => 2.0 * camera.half_height() / height.max(1.0),
    }
}

pub(crate) fn measure_at(pyramid: &Pyramid, width: f32) -> f32 {
    let count = pyramid.level_count();
    let finest = spacing(pyramid.level(0)).max(1.0e-9);
    if width <= finest {
        return 0.0;
    }
    let mut measure = (count - 1) as f32;
    for level in 0..count - 1 {
        let fine = spacing(pyramid.level(level)).max(1.0e-9);
        let coarse = spacing(pyramid.level(level + 1)).max(fine * 1.0001);
        if width <= coarse {
            measure =
                level as f32 + (width / fine).max(1.0).log2().max(0.0) / (coarse / fine).log2();
            break;
        }
    }
    measure
}

pub(crate) fn measure_range(
    pyramid: &Pyramid,
    camera: &Camera,
    height: f32,
    near: f32,
    far: f32,
) -> (f32, f32) {
    if camera.projection() == CameraProjection::Orthographic {
        let measure = measure_at(pyramid, width_at(camera, height, 1.0));
        return (measure, measure);
    }
    let near_measure = measure_at(pyramid, width_at(camera, height, near));
    let far_measure = measure_at(pyramid, width_at(camera, height, far));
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
    level: usize,
    low: Vec3,
    high: Vec3,
) -> bool {
    let (near, far) = brick_distances(camera.eye(), low, high);
    let (measure_min, measure_max) = measure_range(pyramid, camera, height, near, far);
    let level = level as f32;
    measure_min < level + 1.0 && measure_max + 1.0 > level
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
    let (measure_min, measure_max) = measure_range(pyramid, camera, height, near, far);
    let target =
        ((measure_min.floor().max(0.0).min((count - 1) as f32)) as usize).max(first.min(count - 1));
    let last = (measure_max.ceil().max(0.0).min((count - 1) as f32) as usize)
        .max(target)
        .min(count - 1);
    (target, last)
}
