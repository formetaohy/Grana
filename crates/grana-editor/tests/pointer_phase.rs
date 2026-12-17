use std::cell::RefCell;
use std::rc::Rc;

use glam::Vec2;
use grana_ui::{Button, Element, Event, Layout, Phase, Pointer, Rect, Ui};

fn arena() -> Option<Ui<()>> {
    let headless = grana_gpu::Headless::shared().ok()?;
    Some(Ui::new(
        &headless.device,
        &headless.queue,
        headless.format(),
        headless.pipelines(),
    ))
}

#[test]
fn hovering_never_emits_a_drag_move() {
    let Some(mut ui) = arena() else {
        return;
    };
    let seen = Rc::new(RefCell::new(Vec::new()));
    let full = Rect::from_min_size(Vec2::ZERO, Vec2::new(400.0, 300.0));
    let element = || {
        let seen = Rc::clone(&seen);
        Element::new(Layout::row())
            .named("track")
            .at(Rect::from_min_size(Vec2::ZERO, Vec2::new(200.0, 40.0)))
            .on_pointer(move |pointer: Pointer| {
                seen.borrow_mut().push(pointer.phase);
                None
            })
    };
    let _ = ui.update(Vec2::new(400.0, 300.0), 1.0, 0.0);
    ui.present(grana_ui::place(full, [element()]));
    let mut time = 0.0;
    let mut step = |events: &[Event]| {
        for event in events {
            ui.input_mut().push(event.clone());
        }
        time += 0.016;
        let _ = ui.update(Vec2::new(400.0, 300.0), 1.0, time);
        ui.present(grana_ui::place(full, [element()]));
    };
    step(&[Event::Moved(Vec2::new(50.0, 20.0))]);
    step(&[Event::Moved(Vec2::new(80.0, 20.0))]);
    step(&[Event::Down(Button::Primary)]);
    step(&[Event::Moved(Vec2::new(120.0, 20.0))]);
    step(&[Event::Up(Button::Primary)]);
    step(&[Event::Moved(Vec2::new(150.0, 20.0))]);
    assert_eq!(
        *seen.borrow(),
        [
            Phase::Hover,
            Phase::Hover,
            Phase::Down,
            Phase::Move,
            Phase::Up,
            Phase::Hover
        ],
        "a hovered pointer reports hover, and only a held button reports drag moves"
    );
}
