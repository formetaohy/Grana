use glam::Vec2;
use grana_display::{Camera, SurfaceSize};
use grana_editor::{Intent, Stage};
use grana_ui::{Button, Event, Rect, Ui};

fn arena() -> Option<(grana_gpu::Headless, Ui<()>)> {
    let headless = grana_gpu::Headless::shared().ok()?;
    let ui = Ui::new(
        &headless.device,
        &headless.queue,
        headless.format(),
        headless.pipelines(),
    );
    Some((headless, ui))
}

fn stage() -> Stage {
    let mut stage = Stage::new();
    stage.set_viewport(Rect::from_min_size(Vec2::ZERO, Vec2::new(400.0, 300.0)));
    stage.set_surface(SurfaceSize::new([800, 600], 2.0).expect("a nonzero surface sizes"));
    stage
}

fn push(ui: &mut Ui<()>, events: &[Event]) {
    for event in events {
        ui.input_mut().push(event.clone());
    }
    ui.input_mut().begin(Vec2::new(400.0, 300.0), 1.0, 1.0);
}

fn input(
    stage: &mut Stage,
    ui: &mut Ui<()>,
    camera: &mut Camera,
    crosshair: bool,
) -> grana_editor::Interaction {
    stage.input(
        ui,
        camera,
        Intent {
            tool: None,
            paint: false,
            grabbed: false,
            crosshair,
        },
    )
}

#[test]
fn crosshair_press_starts_a_cross_drag_without_pick() {
    let Some((_headless, mut ui)) = arena() else {
        return;
    };
    let mut stage = stage();
    let mut camera = Camera::new(35.0);
    push(&mut ui, &[Event::Moved(Vec2::new(100.0, 100.0))]);
    input(&mut stage, &mut ui, &mut camera, true);
    push(&mut ui, &[Event::Down(Button::Primary)]);
    let interaction = input(&mut stage, &mut ui, &mut camera, true);
    assert!(
        interaction.cross.is_some(),
        "a press on the crosshair starts the cross drag"
    );
    push(
        &mut ui,
        &[
            Event::Moved(Vec2::new(140.0, 120.0)),
            Event::Moved(Vec2::new(141.0, 121.0)),
        ],
    );
    let dragging = input(&mut stage, &mut ui, &mut camera, true);
    let cross = dragging.cross.expect("the drag keeps reporting");
    assert_eq!(
        cross.position,
        Vec2::new(141.0, 121.0),
        "the drag tracks the pointer"
    );
    assert!(!cross.finished, "the drag continues");
    push(&mut ui, &[Event::Up(Button::Primary)]);
    let released = input(&mut stage, &mut ui, &mut camera, true);
    let finished = released.cross.expect("the release closes the drag");
    assert!(finished.finished, "the release finishes the drag");
    assert!(
        released.pick.is_none(),
        "a crosshair press never falls through to picking"
    );
}

#[test]
fn without_crosshair_a_slice_press_pans_instead() {
    let Some((_headless, mut ui)) = arena() else {
        return;
    };
    let mut stage = stage();
    let mut camera = Camera::new(35.0);
    camera.set_slice(grana_display::Slice::new(
        2,
        [1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0],
        1.0,
    ));
    camera.fit_slice(Vec3::ZERO, 100.0, 80.0, 4.0 / 3.0);
    push(&mut ui, &[Event::Moved(Vec2::new(100.0, 100.0))]);
    input(&mut stage, &mut ui, &mut camera, false);
    push(&mut ui, &[Event::Down(Button::Primary)]);
    input(&mut stage, &mut ui, &mut camera, false);
    push(&mut ui, &[Event::Moved(Vec2::new(130.0, 115.0))]);
    let dragging = input(&mut stage, &mut ui, &mut camera, false);
    assert!(
        dragging.cross.is_none(),
        "a pan press never reports the cross drag"
    );
    assert!(
        dragging.camera,
        "a press away from the crosshair pans the slice camera"
    );
    push(&mut ui, &[Event::Up(Button::Primary)]);
    input(&mut stage, &mut ui, &mut camera, false);
}

use glam::Vec3;
