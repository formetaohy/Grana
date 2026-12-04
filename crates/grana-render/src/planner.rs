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

pub(crate) fn volume_count(
    pyramid: &Pyramid,
    camera: &Camera,
    region: Region,
    aspect: f32,
    level: usize,
) -> usize {
    assert!(aspect > 0.0, "a view has a positive aspect");
    let radius = 0.5 * Vec3::from(pyramid.level(0).world_extent()).length();
    let planes = crate::frame::planes(camera.view_projection(aspect, radius));
    let frustum = crate::culling::Frustum::new(planes, region);
    frustum.count(pyramid.level(level))
}

#[derive(Clone, Copy)]
pub(crate) struct TargetView<'a> {
    pub(crate) pyramid: &'a Pyramid,
    pub(crate) camera: &'a Camera,
    pub(crate) height: f32,
    pub(crate) first: usize,
    pub(crate) kept: Option<usize>,
}

const LEVEL_HYSTERESIS: f32 = 1.5;

pub(crate) fn volume_target(view: TargetView<'_>) -> usize {
    let TargetView {
        pyramid,
        camera,
        height,
        first,
        kept,
    } = view;
    let levels = pyramid.level_count();
    let footprint = pixel_world(pyramid, camera, height);
    let wanted = finest_for(pyramid, first, footprint);
    match kept {
        Some(kept)
            if kept >= first
                && kept < levels
                && kept != wanted
                && holds(pyramid, kept, footprint) =>
        {
            kept
        }
        _ => wanted,
    }
}

fn pixel_world(pyramid: &Pyramid, camera: &Camera, height: f32) -> f32 {
    match camera.projection() {
        CameraProjection::Perspective => {
            2.0 * nearest_distance(pyramid.level(0), camera.eye()) * (camera.fov_y() * 0.5).tan()
                / height.max(1.0)
        }
        CameraProjection::Orthographic => 2.0 * camera.half_height() / height.max(1.0),
    }
}

fn finest_for(pyramid: &Pyramid, first: usize, footprint: f32) -> usize {
    let mut target = first;
    for index in first..pyramid.level_count() {
        if minimum_spacing(pyramid, index) <= footprint {
            target = index;
        } else {
            break;
        }
    }
    target
}

fn holds(pyramid: &Pyramid, level: usize, footprint: f32) -> bool {
    let spacing = minimum_spacing(pyramid, level);
    let finer = spacing / LEVEL_HYSTERESIS;
    let coarser = match level + 1 < pyramid.level_count() {
        true => minimum_spacing(pyramid, level + 1) * LEVEL_HYSTERESIS,
        false => f32::INFINITY,
    };
    footprint >= finer && footprint < coarser
}

fn nearest_distance(level: grana_volume::Level, eye: Vec3) -> f32 {
    let (low, high) = level.bounds();
    let low = Vec3::from(low);
    let high = Vec3::from(high);
    (eye.clamp(low, high) - eye).length()
}

fn minimum_spacing(pyramid: &Pyramid, level: usize) -> f32 {
    let held = pyramid.level(level);
    let extent = held.extent();
    let voxel = held.voxel();
    let mut spacing = f32::INFINITY;
    for (axis, count) in [extent.x(), extent.y(), extent.z()].into_iter().enumerate() {
        if count > 1 {
            spacing = spacing.min(voxel[axis]);
        }
    }
    match spacing.is_finite() {
        true => spacing,
        false => voxel.iter().copied().fold(f32::INFINITY, f32::min),
    }
}
