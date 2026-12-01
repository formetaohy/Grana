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
    let pixel_world = match camera.projection() {
        CameraProjection::Perspective => {
            2.0 * nearest_distance(pyramid.level(0), camera.eye()) * (camera.fov_y() * 0.5).tan()
                / height.max(1.0)
        }
        CameraProjection::Orthographic => 2.0 * camera.half_height() / height.max(1.0),
    };
    let footprint = pixel_world / crate::material::samples_per_voxel(pyramid);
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
    let spacing = pyramid.level(level).spacing();
    spacing.x().min(spacing.y()).min(spacing.z())
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_display::Camera;
    use grana_volume::{
        Calibration, ChannelInfo, Extent, Intensity, Level, Spacing, Statistics, VoxelFormat,
        VoxelSemantics,
    };

    fn pyramid() -> Pyramid {
        let fine = Level::new(Extent::new(1024, 1024, 1024), Spacing::new(1.0, 1.0, 1.0));
        let mut levels = vec![fine];
        for _ in 0..2 {
            let coarser = levels.last().expect("a level").coarser();
            levels.push(coarser);
        }
        let statistics = Statistics::declared(Intensity::new(0.0, 255.0), VoxelSemantics::Scalar);
        let channel = ChannelInfo::new("signal", [0.2, 0.6, 0.2], statistics, VoxelFormat::U8);
        Pyramid::new(levels, 3, vec![channel], 1, 1.0, Calibration::Recorded)
    }

    fn target(pyramid: &Pyramid, height: f32) -> usize {
        let mut camera = Camera::new(35.0);
        camera.fit(Vec3::from(pyramid.level(0).world_extent()), 1.0);
        volume_target(TargetView {
            pyramid,
            camera: &camera,
            height,
            first: 0,
            kept: None,
        })
    }

    fn target_kept(pyramid: &Pyramid, height: f32, kept: usize) -> usize {
        let mut camera = Camera::new(35.0);
        camera.fit(Vec3::from(pyramid.level(0).world_extent()), 1.0);
        volume_target(TargetView {
            pyramid,
            camera: &camera,
            height,
            first: 0,
            kept: Some(kept),
        })
    }

    #[test]
    fn a_level_holds_until_the_footprint_leaves_its_band() {
        let sampled = pyramid();
        let mut heights = Vec::new();
        let mut height = 40.0f32;
        while height < 4000.0 {
            heights.push((height, target(&sampled, height)));
            height *= 1.02;
        }
        let mut crossed = 0;
        for pair in heights.windows(2) {
            let [(_, settled), (next_height, wanted)] = pair else {
                continue;
            };
            if settled == wanted {
                continue;
            }
            assert_eq!(
                target_kept(&sampled, *next_height, *settled),
                *settled,
                "a two percent footprint step never flips the level it settled on"
            );
            crossed += 1;
        }
        assert!(
            crossed > 0,
            "the sweep crosses a level boundary the hysteresis has to hold"
        );
        let coarse = target(&sampled, 40.0);
        assert!(coarse > 0, "a small viewport picks a coarser level");
        assert_eq!(
            target_kept(&sampled, 40.0, 0),
            coarse,
            "a footprint far outside the finest band releases it"
        );
    }
}
