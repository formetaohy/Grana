use glam::{Vec2, Vec3};
use grana_editor::{
    Panes, crosshair_lines, enter_slice, ortho_slices, place_slice_at, section_frames,
};
use grana_scene::{Dataset, Scene};
use grana_volume::{
    Calibration, ChannelInfo, Extent, Intensity, Level, Pyramid, Spacing, Statistics, VoxelFormat,
};

fn scene() -> Scene {
    let levels = vec![Level::new(
        Extent::new(64, 48, 16),
        Spacing::new(1.0, 1.0, 1.0),
    )];
    let channel = ChannelInfo::new(
        "signal",
        [0.25, 0.55, 1.0],
        Statistics::of(Intensity::new(0.0, 255.0), 256),
        VoxelFormat::U8,
    );
    let pyramid = Pyramid::new(levels, 1, vec![channel], 1, 1.0, Calibration::Recorded);
    Scene::new(Dataset::zarr("crosshair", pyramid))
}

fn panes() -> Panes {
    let mut panes = Panes::default();
    panes.set_gallery(true);
    panes.assign(grana_ui::Rect::from_min_size(
        Vec2::ZERO,
        Vec2::new(1000.0, 800.0),
    ));
    panes
}

fn enter(scene: &Scene, panes: &mut Panes) {
    for (_, pane) in panes.iter_active_mut() {
        if let Some(axis) = pane.ortho() {
            let aspect = pane.stage().aspect();
            enter_slice(scene, pane.camera_mut(), axis, aspect);
        }
    }
}

#[test]
fn ortho_slices_follow_canonical_panes() {
    let scene = scene();
    let mut panes = panes();
    enter(&scene, &mut panes);
    let slices = ortho_slices(&scene, &panes);
    assert_eq!(slices.len(), 3, "three ortho panes report their slices");
    let axes = slices.iter().map(|&(axis, _)| axis).collect::<Vec<_>>();
    for axis in 0..3 {
        assert!(axes.contains(&axis), "the axis {axis} slice is present");
    }
    let before = slices
        .iter()
        .find(|&&(axis, _)| axis == 0)
        .map(|&(_, index)| index);
    let level = scene.dataset.pyramid().level(0);
    let extent = level.extent();
    assert_eq!(
        before,
        Some(extent.x() / 2),
        "the x slice starts at the volume middle"
    );
    let target = Vec3::from(level.slice_center(0, (extent.x() / 4).max(1)));
    place_slice_at(&scene, panes.pane_mut(3).camera_mut(), target);
    let moved = ortho_slices(&scene, &panes)
        .into_iter()
        .find(|&(axis, _)| axis == 0)
        .map(|(_, index)| index);
    assert_eq!(
        moved,
        Some((extent.x() / 4).max(1)),
        "the slice lands on the voxel the dragged point names"
    );
}

#[test]
fn crosshair_lines_appear_in_every_ortho_pane() {
    let scene = scene();
    let mut panes = panes();
    enter(&scene, &mut panes);
    for pane in 1..=3 {
        let lines = crosshair_lines(&scene, &panes, pane);
        assert_eq!(
            lines.len(),
            2,
            "pane {pane} shows the two sibling slice lines: {}",
            lines.len()
        );
        let viewing = panes.pane(pane).ortho().expect("an ortho pane");
        assert!(
            lines.iter().all(|line| line.axis != viewing),
            "pane {pane} never crosses its own slice axis"
        );
    }
    let primary = crosshair_lines(&scene, &panes, 0);
    assert!(primary.is_empty(), "the free pane carries no crosshair");
}

#[test]
fn section_frames_appear_in_the_free_pane() {
    let scene = scene();
    let mut panes = panes();
    enter(&scene, &mut panes);
    let world = scene.dataset.world_size();
    let aspect = panes.pane(0).stage().aspect();
    panes.pane_mut(0).camera_mut().fit(world, aspect);
    let frames = section_frames(&scene, &panes, 0);
    assert_eq!(frames.len(), 3, "three slice planes frame the free pane");
    for (axis, segments) in &frames {
        assert!(
            !segments.is_empty(),
            "the axis {axis} frame outlines the plane in the fitted view"
        );
    }
    for pane in 1..=3 {
        assert!(
            section_frames(&scene, &panes, pane).is_empty(),
            "the ortho pane {pane} carries no section frames"
        );
    }
}

#[test]
fn crosshair_drag_moves_the_target_slice() {
    let scene = scene();
    let mut panes = panes();
    enter(&scene, &mut panes);
    let level = scene.dataset.pyramid().level(0);
    let extent = level.extent();
    let start = ortho_slices(&scene, &panes)
        .into_iter()
        .find(|&(axis, _)| axis == 0)
        .map(|(_, index)| index)
        .expect("the x slice starts fitted");
    let lines = crosshair_lines(&scene, &panes, 1);
    let vertical = lines
        .iter()
        .find(|line| line.axis == 0)
        .expect("the xy pane holds the x slice line");
    let point = Vec2::new(vertical.from.x + 40.0, vertical.from.y + 40.0);
    let Some([x, y, z]) = drag_point(&scene, &panes, 1, point) else {
        panic!("the dragged point lands on the slice plane");
    };
    let _ = (x, y);
    place_slice_at(&scene, panes.pane_mut(3).camera_mut(), Vec3::new(x, y, z));
    let after = ortho_slices(&scene, &panes)
        .into_iter()
        .find(|&(axis, _)| axis == 0)
        .map(|(_, index)| index)
        .expect("the x slice stays indexed");
    assert_ne!(
        after, start,
        "dragging the vertical line moves the x slice: {start} -> {after}"
    );
    assert!(
        after < extent.x(),
        "the dragged slice stays inside the volume"
    );
}

fn drag_point(scene: &Scene, panes: &Panes, pane: usize, point: Vec2) -> Option<[f32; 3]> {
    let target = panes.pane(pane);
    let rect = target.stage().viewport();
    let camera = target.camera();
    let slice = camera.slice()?;
    let plane = slice.plane(camera.pivot());
    let aspect = rect.width() / rect.height();
    let x = (point.x - rect.min.x) / rect.width() * 2.0 - 1.0;
    let y = 1.0 - (point.y - rect.min.y) / rect.height() * 2.0;
    let ray = camera.ray(Vec2::new(x, y), aspect);
    let normal = plane.normal();
    let offset = plane.offset();
    let component = ray.direction.dot(normal);
    if component.abs() <= 1.0e-6 {
        return None;
    }
    let distance = (offset - normal.dot(ray.origin)) / component;
    let scene_half = 0.5 * scene.dataset.world_size();
    Some(
        (ray.origin + ray.direction * distance)
            .clamp(-scene_half, scene_half)
            .to_array(),
    )
}
