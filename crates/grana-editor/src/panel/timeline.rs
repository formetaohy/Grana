use crate::message::Message;
use crate::state::View;
use glam::Vec2;
use grana_session::Command;
use grana_ui::{
    Align, BuildContext, Corners, Element, Icon, Length, Level, Phase, Pointer, Rect, Role, State,
    TextStyle,
};

pub(super) fn depth<'a>(
    ctx: &mut BuildContext<'_, Message>,
    scene: Rect,
    axis: usize,
    index: u32,
    total: u32,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let p = theme.palette;
    let label = format!("{}  {} / {}", ["X", "Y", "Z"][axis], index + 1, total);
    let style = TextStyle::new(theme.font(Level::Monospace), p.on_surface());
    let readout = ctx
        .measure(&format!("Z  {total} / {total}"), style)
        .x
        .max(100.0);
    let rect = Rect::from_center_size(
        Vec2::new(scene.center().x, scene.min.y + 26.0),
        Vec2::new(192.0 + readout, 34.0),
    );
    let track = Rect::from_min_max(
        rect.min + Vec2::new(12.0, 0.0),
        rect.max - Vec2::new(readout + 12.0, 0.0),
    );
    let scale = Ruler {
        track,
        last: total - 1,
    };
    let ticks = grana_ui::canvas(Length::Fill, rect.height())
        .view((axis, index, total), move |_, painter, info| {
            let mid = track.center().y;
            let interval = scale.step(5.0);
            for i in (0..total).step_by(interval as usize) {
                let height = if (i / interval).is_multiple_of(5) {
                    13.0
                } else {
                    6.0
                };
                painter.rect(
                    Rect::from_center_size(Vec2::new(scale.x(i), mid), Vec2::new(1.0, height)),
                    Corners::ZERO,
                    p.outline(),
                );
            }
            painter.rect(
                Rect::from_center_size(
                    Vec2::new(scale.x(index), mid),
                    Vec2::new(2.0 + info.hover, 20.0),
                ),
                Corners::ZERO,
                p.primary(),
            );
        })
        .named("stage.depth")
        .at(track)
        .on_pointer(move |event| {
            let chosen = scale.frame(event.position.x);
            (matches!(event.phase, Phase::Down | Phase::Move | Phase::Up) && chosen != index)
                .then_some(Message::SetSliceDepth(chosen as f32 / scale.last as f32))
        });
    let value = grana_ui::canvas(Length::Fill, rect.height())
        .view(label, move |label, painter, info| {
            painter.text_in(info.rect, label, style.aligned(Align::End), Align::Center);
        })
        .at(Rect::from_min_max(
            Vec2::new(track.max.x + 8.0, rect.min.y),
            rect.max - Vec2::new(12.0, 0.0),
        ));
    Element::column()
        .at(rect)
        .background(theme.surface(Role::FloatingToolbar, State::Rest))
        .children([ticks, value])
}

#[derive(Clone, Copy)]
struct Ruler {
    track: Rect,
    last: u32,
}

impl Ruler {
    fn x(self, frame: u32) -> f32 {
        self.track.min.x + self.track.width() * (frame as f32 / self.last as f32)
    }

    fn frame(self, x: f32) -> u32 {
        let t = ((x - self.track.min.x) / self.track.width()).clamp(0.0, 1.0);
        (f64::from(t) * f64::from(self.last)).round() as u32
    }

    fn step(self, spacing: f32) -> u32 {
        let minimum = (self.last as f32 * spacing / self.track.width()).max(1.0);
        let decade = 10.0f32.powf(minimum.log10().floor());
        let factor = if minimum <= decade {
            1.0
        } else if minimum <= 2.0 * decade {
            2.0
        } else if minimum <= 5.0 * decade {
            5.0
        } else {
            10.0
        };
        (factor * decade) as u32
    }
}

pub(super) fn transport<'a>(
    ctx: &mut BuildContext<'_, Message>,
    rect: Rect,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let frame = state.scene.time();
    let count = state.scene.frame_count();
    let last = count - 1;
    let playing = state.workspace.playback.playing;
    let mut control = |key, icon, role, tip, action| {
        crate::view::icon_button(ctx, key, icon, 30.0, role, tip, action)
    };
    let back = control(
        "timeline.back",
        Icon::StepBack,
        Role::Standard,
        grana_i18n::timeline::previous_frame(language),
        Message::Command(Command::SetTime(frame.checked_sub(1).unwrap_or(last))),
    );
    let play = control(
        "timeline.play",
        if playing { Icon::Pause } else { Icon::Play },
        Role::Tonal,
        if playing {
            grana_i18n::timeline::pause(language)
        } else {
            grana_i18n::timeline::play(language)
        },
        Message::SetPlaying(!playing),
    )
    .width(Length::Fixed(38.0));
    let forward = control(
        "timeline.forward",
        Icon::StepForward,
        Role::Standard,
        grana_i18n::timeline::next_frame(language),
        Message::Command(Command::SetTime((frame + 1) % count)),
    );
    let mid = rect.center().y;
    let keys = Rect::from_min_size(
        Vec2::new(rect.min.x + 8.0, mid - 15.0),
        Vec2::new(102.0, 30.0),
    );
    let controls = grana_ui::row()
        .gap(2.0)
        .children([back, play, forward])
        .at(keys);
    let seconds = frame as f64 * f64::from(state.scene.dataset.frame_interval());
    let readout = format!("{:02} / {count:02}    {seconds:.2} s", frame + 1);
    let mono = theme.font(Level::Monospace);
    let style = TextStyle::new(mono, palette.on_surface()).aligned(Align::End);
    let width = ctx
        .measure(
            &format!(
                "{count:02} / {count:02}    {:.2} s",
                last as f64 * f64::from(state.scene.dataset.frame_interval())
            ),
            style,
        )
        .x
        .max(126.0);
    let display = Rect::from_min_size(
        Vec2::new(rect.max.x - width - 16.0, mid - 12.0),
        Vec2::new(width, 24.0),
    );
    let time = grana_ui::canvas(Length::Fill, 24.0)
        .view(readout, move |value, painter, info| {
            painter.text_in(info.rect, value, style, Align::Center);
        })
        .at(display);
    let track = Rect::from_min_max(
        Vec2::new(keys.max.x + 18.0, mid - 17.0),
        Vec2::new(display.min.x - 24.0, mid + 17.0),
    );
    let ruler = Ruler { track, last };
    let scrub = grana_ui::canvas(Length::Fill, track.height())
        .view((count, frame), move |_, painter, info| {
            let major = ruler.step(60.0);
            let minor = ruler.step(6.0);
            let y = track.max.y - 3.0;
            let cursor = ruler.x(frame);
            painter.segment(
                Vec2::new(track.min.x, y),
                Vec2::new(track.max.x, y),
                1.0,
                palette.outline_variant(),
            );
            let tick = |x: f32, height: f32| {
                Rect::from_min_size(Vec2::new(x - 0.5, y - height), Vec2::new(1.0, height))
            };
            for index in (0..=last).step_by(minor as usize) {
                let x = ruler.x(index);
                painter.rect(
                    tick(x, 5.0),
                    Corners::ZERO,
                    if index < frame {
                        palette.on_surface_variant()
                    } else {
                        palette.outline()
                    },
                );
            }
            let label = TextStyle::new(mono, palette.outline());
            for index in (0..=last).step_by(major as usize) {
                let x = ruler.x(index);
                painter.rect(tick(x, 12.0), Corners::ZERO, palette.on_surface_variant());
                let value = format!("{:02}", index + 1);
                let end = x + 5.0 + painter.measure(&value, label).x;
                if end <= track.max.x && !(x + 2.0..=end + 2.0).contains(&cursor) {
                    painter.text_at(Vec2::new(x + 5.0, track.min.y), &value, label);
                }
            }
            if info.inside {
                let target = ruler.frame(info.pointer.x);
                let x = ruler.x(target);
                if target != frame && (x - cursor).abs() > 16.0 {
                    painter.rect(tick(x, 17.0), Corners::ZERO, palette.on_surface());
                    let value = format!("{:02}", target + 1);
                    let width = painter.measure(&value, label).x + 8.0;
                    let x = (x - width * 0.5).clamp(track.min.x, track.max.x - width);
                    let badge = Rect::from_min_size(
                        Vec2::new(x, track.min.y - 2.0),
                        Vec2::new(width, 16.0),
                    );
                    painter.rect(badge, Corners::all(2.0), palette.on_surface());
                    painter.text_in(
                        badge,
                        &value,
                        TextStyle::new(mono, palette.surface()).aligned(Align::Center),
                        Align::Center,
                    );
                }
            }
            let signal = palette.primary();
            painter.rect(
                Rect::from_center_size(Vec2::new(cursor, mid), Vec2::new(2.0 + info.press, 32.0)),
                Corners::ZERO,
                signal,
            );
            painter.rect(
                Rect::from_center_size(
                    Vec2::new(cursor, track.min.y + 2.0),
                    Vec2::new(7.0 + info.hover * 2.0, 4.0),
                ),
                Corners::all(1.0),
                signal,
            );
        })
        .at(track)
        .named("timeline.scrub")
        .on_pointer(move |pointer: Pointer| {
            let chosen = ruler.frame(pointer.position.x);
            (matches!(pointer.phase, Phase::Down | Phase::Move | Phase::Up) && chosen != frame)
                .then_some(Message::Command(Command::SetTime(chosen)))
        });
    Element::column()
        .named("transport")
        .at(rect)
        .background(theme.surface(Role::FloatingToolbar, State::Rest))
        .children([controls, scrub, time])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ruler_maps_ticks_back_to_frames() {
        for last in [1, 18, 35, 1000, 1_000_000] {
            let ruler = Ruler {
                track: Rect::from_min_size(Vec2::new(484.0, 0.0), Vec2::new(402.0, 34.0)),
                last,
            };
            assert_eq!(ruler.frame(0.0), 0);
            assert_eq!(ruler.frame(1000.0), last);
            let step = ruler.step(6.0);
            assert!(ruler.x(step) - ruler.x(0) >= 6.0);
            for i in (0..=last).step_by(step as usize) {
                assert_eq!(ruler.frame(ruler.x(i)), i);
            }
        }
    }
}
