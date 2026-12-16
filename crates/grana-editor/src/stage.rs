use glam::Vec2;
use grana_display::{Camera, SurfaceSize};
use grana_ui::{Button, Input, Modifiers, Rect};

const CLICK_SLOP: f32 = 3.0;

#[derive(Clone, Copy, Debug)]
pub enum Intent {
    Orbit,
    Pan,
    Tool,
    Paint,
    Grab(grana_scene::AnnotationId, grana_figure::AnnotationPart),
    Cross(u8),
}

#[derive(Clone, Copy, Debug)]
pub enum Interaction {
    Idle,
    Camera,
    Slice(i32),
    Pick(Vec2, Modifiers),
    Tool(ToolDrag),
    Grab(GrabDrag),
    Paint(PaintDrag),
    Cross(CrossDrag),
}

#[derive(Clone, Copy, Debug)]
pub struct ToolDrag {
    pub start: Vec2,
    pub position: Vec2,
    pub finished: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct GrabDrag {
    pub id: grana_scene::AnnotationId,
    pub part: grana_figure::AnnotationPart,
    pub delta: Vec2,
    pub started: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct PaintDrag {
    pub position: Vec2,
    pub started: bool,
    pub finished: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct CrossDrag {
    pub position: Vec2,
    pub axes: u8,
}

struct Gesture {
    button: Button,
    intent: Intent,
    origin: Vec2,
    previous: Vec2,
    moved: bool,
}

pub struct Stage {
    gesture: Option<Gesture>,
    viewport: Rect,
    surface: Option<SurfaceSize>,
}

impl Default for Stage {
    fn default() -> Self {
        Self::new()
    }
}

impl Stage {
    pub fn new() -> Self {
        Self {
            gesture: None,
            viewport: Rect::ZERO,
            surface: None,
        }
    }

    pub(crate) fn cancel(&mut self) {
        self.gesture = None;
    }

    pub fn intent(&self) -> Option<Intent> {
        self.gesture.as_ref().map(|gesture| gesture.intent)
    }

    pub fn set_viewport(&mut self, viewport: Rect) {
        self.viewport = viewport;
    }

    pub fn viewport(&self) -> Rect {
        self.viewport
    }

    pub fn set_surface(&mut self, surface: SurfaceSize) {
        self.surface = Some(surface);
    }

    pub fn laid_out(&self) -> bool {
        self.surface.is_some() && self.viewport.width() > 0.0 && self.viewport.height() > 0.0
    }

    pub fn surface(&self) -> SurfaceSize {
        self.surface.expect("the stage is laid out on a surface")
    }

    pub fn region(&self) -> [u32; 4] {
        let surface = self.surface();
        let [width, height] = surface.physical();
        let low = surface.pixels(self.viewport.min).round();
        let high = surface.pixels(self.viewport.max).round();
        assert!(
            high.x > low.x && high.y > low.y,
            "a view covers at least one pixel"
        );
        assert!(
            low.x >= 0.0 && low.y >= 0.0 && high.x <= width as f32 && high.y <= height as f32,
            "the view lies on the surface"
        );
        [
            low.x as u32,
            low.y as u32,
            (high.x - low.x) as u32,
            (high.y - low.y) as u32,
        ]
    }

    pub fn quad(&self) -> Rect {
        let [x, y, width, height] = self.region();
        let scale = self.surface().scale();
        Rect::from_min_size(
            Vec2::new(x as f32, y as f32) / scale,
            Vec2::new(width as f32, height as f32) / scale,
        )
    }

    pub fn contains(&self, point: Vec2) -> bool {
        self.viewport.width() > 0.0 && self.viewport.contains(point)
    }

    pub fn aspect(&self) -> f32 {
        self.viewport.width().max(1.0) / self.viewport.height().max(1.0)
    }

    pub fn input(&mut self, input: &Input, camera: &mut Camera, intent: Intent) -> Interaction {
        let started = self.gesture.is_none();
        if started {
            let button = [Button::Primary, Button::Middle, Button::Secondary]
                .into_iter()
                .find(|button| input.button(*button).pressed);
            let Some(button) = button else {
                let wheel = input.wheel().y;
                if wheel == 0.0 {
                    return Interaction::Idle;
                }
                let modifiers = input.modifiers();
                if camera.slice().is_some() && (modifiers.control || modifiers.logo) {
                    return Interaction::Slice(wheel.signum() as i32);
                }
                camera.zoom(wheel);
                return Interaction::Camera;
            };
            let origin = input
                .press_position(button)
                .expect("a press has a position");
            self.gesture = Some(Gesture {
                button,
                intent: if button == Button::Primary {
                    intent
                } else {
                    Intent::Pan
                },
                origin,
                previous: origin,
                moved: false,
            });
        }
        let gesture = self
            .gesture
            .as_mut()
            .expect("a pressed pointer owns the gesture");
        let release = input.release_position(gesture.button);
        let finished = release.is_some();
        let position = release.unwrap_or_else(|| input.position());
        let delta = position - gesture.previous;
        gesture.previous = position;
        let result = match gesture.intent {
            Intent::Orbit | Intent::Pan => {
                let distance = position - gesture.origin;
                let moving = gesture.moved || distance.length_squared() > CLICK_SLOP * CLICK_SLOP;
                if moving && delta != Vec2::ZERO {
                    let delta = if gesture.moved { delta } else { distance };
                    gesture.moved = true;
                    match gesture.intent {
                        Intent::Orbit => camera.orbit(delta),
                        _ => camera.pan(delta, self.viewport.height()),
                    }
                    Interaction::Camera
                } else if finished && !moving && gesture.button == Button::Primary {
                    Interaction::Pick(gesture.origin, input.modifiers())
                } else {
                    Interaction::Idle
                }
            }
            Intent::Tool => Interaction::Tool(ToolDrag {
                start: gesture.origin,
                position,
                finished,
            }),
            Intent::Grab(id, part) => Interaction::Grab(GrabDrag {
                id,
                part,
                delta,
                started,
            }),
            Intent::Paint => Interaction::Paint(PaintDrag {
                position,
                started,
                finished,
            }),
            Intent::Cross(axes) if started || delta != Vec2::ZERO => {
                Interaction::Cross(CrossDrag { position, axes })
            }
            Intent::Cross(_) => Interaction::Idle,
        };
        if finished {
            self.cancel();
        }
        result
    }
}
