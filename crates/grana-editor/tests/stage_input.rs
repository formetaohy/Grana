use glam::{Vec2, Vec3};
use grana_display::{Camera, Slice, SurfaceSize};
use grana_editor::{Intent, Interaction, Panes, Stage};
use grana_ui::{Button, Event, Input, Rect};

fn stage() -> Stage {
    let mut stage = Stage::new();
    stage.set_viewport(Rect::from_min_size(Vec2::ZERO, Vec2::new(400.0, 300.0)));
    stage.set_surface(SurfaceSize::new([800, 600], 2.0).unwrap());
    stage
}

fn push(input: &mut Input, events: impl IntoIterator<Item = Event>) {
    for event in events {
        input.push(event);
    }
    input.begin(Vec2::new(400.0, 300.0), 1.0, 1.0);
}

#[test]
fn crosshair_drag_owns_the_pointer_until_release() {
    let mut input = Input::new();
    let mut stage = stage();
    let mut camera = Camera::new(35.0);
    push(
        &mut input,
        [
            Event::Moved(Vec2::splat(100.0)),
            Event::Down(Button::Primary),
        ],
    );
    assert!(matches!(
        stage.input(&input, &mut camera, Intent::Cross(3)),
        Interaction::Cross(_)
    ));
    let end = Vec2::new(430.0, 130.0);
    push(
        &mut input,
        [
            Event::Moved(end),
            Event::Up(Button::Primary),
            Event::Moved(Vec2::ZERO),
        ],
    );
    let Interaction::Cross(drag) = stage.input(&input, &mut camera, Intent::Pan) else {
        panic!("the crosshair lost capture")
    };
    assert_eq!((drag.position, drag.axes), (end, 3));
    assert!(stage.intent().is_none());
}

#[test]
fn a_slice_drag_within_one_frame_pans_instead_of_picking() {
    let mut input = Input::new();
    let mut stage = stage();
    let mut camera = Camera::new(35.0);
    camera.set_slice(Slice::new(2, [1.0, 0.0, 0.0], [0.0, -1.0, 0.0], 1.0));
    camera.fit_slice(Vec3::ZERO, 100.0, 80.0, 4.0 / 3.0);
    push(
        &mut input,
        [
            Event::Moved(Vec2::splat(100.0)),
            Event::Down(Button::Primary),
            Event::Moved(Vec2::new(130.0, 115.0)),
            Event::Up(Button::Primary),
        ],
    );
    assert!(matches!(
        stage.input(&input, &mut camera, Intent::Pan),
        Interaction::Camera
    ));
    assert_ne!(camera.pivot(), Vec3::ZERO);
    assert!(stage.intent().is_none());
}

#[test]
fn planar_data_removes_empty_sections_and_rehomes_focus() {
    let mut panes = Panes::default();
    let bounds = Rect::from_min_size(Vec2::new(430.0, 66.0), Vec2::new(520.0, 282.0));
    panes.set_gallery(true);
    panes.arrange(bounds, 19);
    panes.set_focus(3);
    panes.arrange(bounds, 1);
    assert_eq!((panes.active(), panes.focus()), (2, 0));
    assert_eq!(panes.pane(1).stage().viewport().height(), bounds.height());
    assert_eq!(panes.at(bounds.center()), None);
    assert_eq!(panes.at(bounds.max - Vec2::ONE), Some(1));
}
