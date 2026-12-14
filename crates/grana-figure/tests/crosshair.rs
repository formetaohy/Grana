use glam::{Mat4, Vec2, Vec3};
use grana_figure::{cross_lines, hit, project, section_frame};
use grana_ui::Rect;
use grana_volume::{Extent, Level, Spacing};

fn level() -> Level {
    Level::new(Extent::new(100, 80, 60), Spacing::new(1.0, 1.0, 1.0))
}

fn rect() -> Rect {
    Rect::from_min_size(Vec2::ZERO, Vec2::new(500.0, 400.0))
}

fn ortho() -> Mat4 {
    Mat4::orthographic_rh(-50.0, 50.0, -40.0, 40.0, -100.0, 100.0)
}

fn near(a: Vec2, b: Vec2) -> bool {
    (a - b).length() < 0.5
}

#[test]
fn project_maps_center_and_corners() {
    let at = project(ortho(), Vec3::ZERO, rect()).expect("the center projects");
    assert!(near(at, Vec2::new(250.0, 200.0)), "center -> {at:?}");
    let corner = project(ortho(), Vec3::new(50.0, 40.0, 0.0), rect()).expect("the corner projects");
    assert!(near(corner, Vec2::new(500.0, 0.0)), "corner -> {corner:?}");
}

#[test]
fn cross_lines_span_the_viewing_plane() {
    let level = level();
    let slices = [(0usize, 50u32), (1, 40), (2, 30)];
    let lines = cross_lines(level, (2, 30), &slices, ortho(), rect());
    assert_eq!(lines.len(), 2, "two sibling slices draw two lines");
    let vertical = lines
        .iter()
        .find(|line| line.axis == 0)
        .expect("the x slice draws a line");
    let horizontal = lines
        .iter()
        .find(|line| line.axis == 1)
        .expect("the y slice draws a line");
    assert!(
        !near(vertical.from, vertical.to) && (vertical.from.x - vertical.to.x).abs() < 0.5,
        "the x slice line runs vertical: {vertical:?}"
    );
    assert!(
        (horizontal.from.y - horizontal.to.y).abs() < 0.5,
        "the y slice line runs horizontal: {horizontal:?}"
    );
    assert!(
        vertical.from.x > 240.0 && vertical.from.x < 265.0,
        "the x slice line centers near the middle: {vertical:?}"
    );
    assert!(
        horizontal.from.y > 190.0 && horizontal.from.y < 210.0,
        "the y slice line centers near the middle: {horizontal:?}"
    );
    assert!(
        (vertical.from.y - vertical.to.y).abs() > 390.0,
        "the x slice line spans the volume height: {vertical:?}"
    );
}

#[test]
fn cross_lines_track_the_slice_indices() {
    let level = level();
    let first = cross_lines(
        level,
        (2, 30),
        &[(0usize, 20u32), (1, 40), (2, 30)],
        ortho(),
        rect(),
    );
    let second = cross_lines(
        level,
        (2, 30),
        &[(0usize, 70u32), (1, 40), (2, 30)],
        ortho(),
        rect(),
    );
    let before = first
        .iter()
        .find(|line| line.axis == 0)
        .expect("the first frame holds the x slice line");
    let after = second
        .iter()
        .find(|line| line.axis == 0)
        .expect("the second frame holds the x slice line");
    assert!(
        (after.from.x - before.from.x - 250.0).abs() < 1.0,
        "fifty voxels of slice travel cover half the width: {} -> {}",
        before.from.x,
        after.from.x
    );
}

#[test]
fn hit_selects_center_lines_or_nothing() {
    let level = level();
    let lines = cross_lines(
        level,
        (2, 30),
        &[(0usize, 50u32), (1, 40), (2, 30)],
        ortho(),
        rect(),
    );
    let vertical = lines
        .iter()
        .find(|line| line.axis == 0)
        .expect("the x slice line");
    let horizontal = lines
        .iter()
        .find(|line| line.axis == 1)
        .expect("the y slice line");
    let center = vertical.from.lerp(horizontal.from, 0.0);
    let crossing = Vec2::new(vertical.from.x, horizontal.from.y);
    let _ = center;
    assert_eq!(
        hit(&lines, crossing),
        0b011,
        "the crossing grabs both axes: {crossing:?}"
    );
    let on_vertical = Vec2::new(vertical.from.x - 2.0, horizontal.from.y + 120.0);
    assert_eq!(
        hit(&lines, on_vertical),
        0b001,
        "near the vertical line grabs only the x axis: {on_vertical:?}"
    );
    let on_horizontal = Vec2::new(vertical.from.x + 120.0, horizontal.from.y + 2.0);
    assert_eq!(
        hit(&lines, on_horizontal),
        0b010,
        "near the horizontal line grabs only the y axis: {on_horizontal:?}"
    );
    assert_eq!(
        hit(&lines, Vec2::new(20.0, 20.0)),
        0,
        "a distant point grabs nothing"
    );
}

#[test]
fn section_frame_outlines_the_slice_plane() {
    let level = level();
    let segments = section_frame(level, 2, 30, ortho(), rect());
    assert_eq!(segments.len(), 4, "the slice plane frame draws four edges");
    let mut endpoints = Vec::new();
    for (from, to) in &segments {
        endpoints.push(*from);
        endpoints.push(*to);
    }
    let expected = [
        Vec2::new(0.0, 400.0),
        Vec2::new(500.0, 400.0),
        Vec2::new(500.0, 0.0),
        Vec2::new(0.0, 0.0),
    ];
    for corner in expected {
        assert!(
            endpoints.iter().any(|at| near(*at, corner)),
            "the frame corner {corner:?} appears in {endpoints:?}"
        );
    }
}

#[test]
fn section_frame_culls_behind_the_eye() {
    let level = level();
    let front = Mat4::perspective_rh(0.7, 1.25, 1.0, 1000.0)
        * Mat4::look_at_rh(Vec3::new(0.0, 0.0, 200.0), Vec3::ZERO, Vec3::Y);
    let segments = section_frame(level, 2, 30, front, rect());
    assert_eq!(
        segments.len(),
        4,
        "the slice frame in front of the eye draws all four edges"
    );
    let behind = Mat4::perspective_rh(0.7, 1.25, 1.0, 1000.0)
        * Mat4::look_at_rh(
            Vec3::new(0.0, 0.0, -200.0),
            Vec3::new(0.0, 0.0, -400.0),
            Vec3::Y,
        );
    let culled = section_frame(level, 2, 30, behind, rect());
    assert!(
        culled.is_empty(),
        "the slice frame fully behind the eye vanishes: {}",
        culled.len()
    );
    let straddling = Mat4::perspective_rh(0.7, 1.25, 1.0, 1000.0)
        * Mat4::look_at_rh(Vec3::ZERO, Vec3::new(0.0, 0.0, -100.0), Vec3::Y);
    let clipped = section_frame(level, 2, 30, straddling, rect());
    assert!(
        clipped.len() <= 4,
        "a frame straddling the eye plane clips instead of exploding"
    );
}
