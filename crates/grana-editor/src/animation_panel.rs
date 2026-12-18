use glam::Vec2;
use grana_session::Command;
use grana_ui::{
    Align, BuildContext, Color, Corners, Cursor, Element, Icon, Key, Length, Level, Rect, Role,
    TextStyle,
};

use crate::message::Message;
use crate::state::View;
use crate::view;

const TRACK_HEIGHT: f32 = 58.0;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let timeline_card = grana_ui::column()
        .width(Length::Fill)
        .gap(8.0)
        .children([timeline(ctx, state)]);
    grana_ui::row()
        .gap(12.0)
        .align(Align::Start)
        .children([timeline_card])
}

fn timeline<'a>(ctx: &mut BuildContext<'_, Message>, state: &'a View<'a>) -> Element<'a, Message> {
    let language = ctx.language();
    let duration = state.timeline.duration();
    let position = state.workspace.playback.position.clamp(0.0, duration);
    let previewing = state.workspace.playback.previewing;
    let empty = state.timeline.is_empty();
    let keys = state.timeline.keys().to_vec();
    let selected = state.workspace.playback.selected;
    let current_frame = state
        .timeline
        .sample(position)
        .map_or(1, |sample| sample.time + 1);
    let key_subtitle = grana_i18n::animation::keyframe_count(language, keys.len());
    let theme = *ctx.theme();
    let (symbol, label) = if previewing {
        (Icon::Pause, grana_i18n::animation::pause(language))
    } else {
        (Icon::Play, grana_i18n::animation::preview(language))
    };
    let mut controls = vec![
        grana_ui::widget::action_button(&theme, symbol, label, Role::Filled)
            .named("animation.preview")
            .press(Message::SetPreviewing(!previewing)),
    ];
    if state.access.author() {
        controls.push(
            grana_ui::widget::action_button(
                &theme,
                Icon::Plus,
                grana_i18n::animation::keyframe(language),
                Role::SurfaceHigh,
            )
            .named("animation.keyframe")
            .press(Message::Command(Command::SetKeyframe)),
        );
        if !empty {
            controls.push(
                view::button(ctx, grana_i18n::common::clear(language), Role::Standard)
                    .press(Message::Command(Command::ClearKeyframes)),
            );
        }
    }
    let controls = grana_ui::row().gap(6.0).align(Align::Center).children([
        ctx.button_group(controls),
        grana_ui::text(
            format!("{position:.2} / {duration:.2} s · F{current_frame}"),
            TextStyle::new(
                theme.font(Level::Monospace),
                theme.palette.on_surface_variant(),
            ),
        ),
    ]);
    let fps_value = state.timeline.fps();
    let frames = state.timeline.frames();
    let fps = if state.access.author() {
        let slider = grana_ui::widget::drag_value(&theme, fps_value as f32, 0)
            .named("animation.fps")
            .on_drag_value(0.5, |value| {
                Message::Command(Command::SetTimelineFps(
                    (value.round() as u32).clamp(1, grana_animation::Timeline::MAX_FPS),
                ))
            });
        form(
            ctx,
            slider,
            &grana_i18n::animation::fps_frames(language, frames),
        )
    } else {
        form(
            ctx,
            ctx.caption(&format!("{fps_value} fps")),
            &grana_i18n::animation::fps_frames(language, frames),
        )
    };
    let interval = state.io.frame_interval;
    let span = if state.access.author() {
        let slider = grana_ui::widget::drag_value(&theme, duration, 2)
            .named("animation.duration")
            .on_drag_value(0.1, |value| {
                Message::Command(Command::SetTimelineDuration(value.clamp(0.5, 600.0)))
            });
        form(
            ctx,
            slider,
            &grana_i18n::animation::duration_data(language, frames as f32 * interval),
        )
    } else {
        form(
            ctx,
            ctx.caption(&format!("{duration:.2} s")),
            &grana_i18n::animation::duration_data(language, frames as f32 * interval),
        )
    };
    let mut children = vec![
        view::card_title(
            ctx,
            Icon::Film,
            grana_i18n::animation::timeline(language),
            Some(&key_subtitle),
        ),
        animations(ctx, state, language),
        controls,
        view::form_row(ctx, grana_i18n::animation::frame_rate(language), fps),
        view::form_row(ctx, grana_i18n::animation::duration(language), span),
        keyframe_track(ctx, duration, position, &keys, selected),
    ];
    if !keys.is_empty() {
        children.push(keyframe_list(ctx, &keys, selected, state.access.author()));
    }
    view::card(ctx, 8.0, children)
}

fn animations<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    language: grana_i18n::Language,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let library = state.animations;
    let current = library.current_index();
    let authoring = state.access.author();
    let mut rows = Vec::new();
    for (index, entry) in library.entries().iter().enumerate() {
        let active = index == current;
        let role = if active { Role::Tonal } else { Role::Standard };
        let mut row = vec![
            view::button(ctx, entry.name(), role)
                .press(Message::Command(Command::SelectAnimation(index))),
        ];
        if authoring && library.len() > 1 {
            row.push(view::icon_button(
                ctx,
                &format!("animation.delete.{index}"),
                Icon::Trash,
                24.0,
                Role::Standard,
                grana_i18n::animation::delete_animation(language),
                Message::Command(Command::RemoveAnimation(index)),
            ));
        }
        rows.push(grana_ui::row().gap(4.0).align(Align::Center).children(row));
    }
    if authoring {
        let mut ordinal = library.len() + 1;
        let suggested = loop {
            let candidate = format!("Animation {ordinal}");
            if library.index_of(&candidate).is_none() {
                break candidate;
            }
            ordinal += 1;
        };
        let style = TextStyle::new(theme.font(Level::Body), palette.on_surface());
        let field = grana_ui::widget::text_field(&suggested, style, 190.0, false)
            .key(
                Key::new("animation.save.name")
                    .with(current as u64)
                    .with(library.len() as u64),
            )
            .on_submit(|text: &str| {
                Message::Command(Command::SaveAnimation {
                    name: text.to_string(),
                })
            });
        rows.push(
            grana_ui::row().gap(6.0).align(Align::Center).children([
                field,
                view::button(
                    ctx,
                    grana_i18n::animation::save_animation(language),
                    Role::Filled,
                )
                .press(Message::Command(Command::SaveAnimation { name: suggested })),
            ]),
        );
    }
    grana_ui::column()
        .width(Length::Fill)
        .gap(4.0)
        .children(rows)
}

fn form<'a>(
    ctx: &mut BuildContext<'_, Message>,
    control: Element<'a, Message>,
    detail: &str,
) -> Element<'a, Message> {
    let caption = ctx.caption(detail);
    grana_ui::row()
        .width(Length::Fill)
        .gap(6.0)
        .align(Align::Center)
        .children([control, caption])
}

fn keyframe_track<'a>(
    ctx: &mut BuildContext<'_, Message>,
    duration: f32,
    position: f32,
    keys: &[grana_animation::Keyframe],
    selected: Option<usize>,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let accent = palette.primary();
    let label_style = TextStyle::new(theme.font(Level::Caption), palette.outline());
    let empty = TextStyle::new(theme.font(Level::Caption), palette.on_surface_variant())
        .aligned(Align::Center);
    let hint = grana_i18n::animation::add_keyframe(ctx.language());
    let keys = keys.to_vec();
    let markers = keys
        .iter()
        .enumerate()
        .map(|(index, key)| (index, key.at / duration.max(1.0e-6)))
        .collect::<Vec<_>>();
    let markers_paint = markers.clone();
    let digest = markers.iter().fold(0u64, |hash, (index, fraction)| {
        hash.rotate_left(7) ^ ((*index as u64) << 32) ^ u64::from(fraction.to_bits())
    });
    let key_selected = selected;
    grana_ui::canvas(Length::Fill, TRACK_HEIGHT)
        .view(
            (
                position.to_bits(),
                duration.to_bits(),
                key_selected,
                keys.len(),
                digest,
            ),
            move |_, painter, info| {
                let rect = info.rect;
                let bar = Rect::from_min_max(
                    Vec2::new(rect.min.x + 8.0, rect.center().y - 6.0),
                    Vec2::new(rect.max.x - 8.0, rect.center().y + 6.0),
                );
                let playhead_x = bar.min.x + bar.width() * (position / duration.max(1.0e-6));
                let gap = 5.0;
                let active_end = (playhead_x - gap).clamp(bar.min.x, bar.max.x);
                if active_end > bar.min.x + 1.0 {
                    painter.rect(
                        Rect::from_min_max(bar.min, Vec2::new(active_end, bar.max.y)),
                        Corners::left(6.0, 2.0),
                        accent.with_alpha(0.75),
                    );
                }
                let inactive_start = (playhead_x + gap).clamp(bar.min.x, bar.max.x);
                if bar.max.x > inactive_start + 1.0 {
                    painter.rect(
                        Rect::from_min_max(Vec2::new(inactive_start, bar.min.y), bar.max),
                        Corners::right(6.0, 2.0),
                        palette.surface_container_highest(),
                    );
                }
                let ticks = 6;
                for index in 0..=ticks {
                    let x = bar.min.x + bar.width() * index as f32 / ticks as f32;
                    let label = format!("{:.1}s", duration * index as f32 / ticks as f32);
                    let tick_rect = if index == 0 {
                        Rect::from_min_size(Vec2::new(x, bar.max.y + 4.0), Vec2::new(40.0, 14.0))
                    } else if index == ticks {
                        Rect::from_min_size(
                            Vec2::new(x - 40.0, bar.max.y + 4.0),
                            Vec2::new(40.0, 14.0),
                        )
                    } else {
                        Rect::from_center_size(
                            Vec2::new(x, bar.max.y + 11.0),
                            Vec2::new(40.0, 14.0),
                        )
                    };
                    let align = if index == 0 {
                        Align::Start
                    } else if index == ticks {
                        Align::End
                    } else {
                        Align::Center
                    };
                    painter.text_in(tick_rect, &label, label_style.aligned(align), Align::Center);
                }
                painter.rect(
                    Rect::from_center_size(
                        Vec2::new(playhead_x, bar.center().y),
                        Vec2::new(4.0, 22.0),
                    ),
                    Corners::capsule(),
                    accent,
                );
                for (index, fraction) in &markers_paint {
                    let x = bar.min.x + bar.width() * fraction;
                    let center = Vec2::new(x, bar.center().y);
                    let active = key_selected == Some(*index)
                        || (info.pointer.x - x).abs() <= 10.0 && bar.contains(info.pointer);
                    let size = if active { 6.5 } else { 5.2 };
                    let color = if key_selected == Some(*index) {
                        palette.tertiary()
                    } else {
                        Color::WHITE
                    };
                    painter.triangle(
                        center + Vec2::new(0.0, -size),
                        center + Vec2::new(size, 0.0),
                        center + Vec2::new(0.0, size),
                        color,
                    );
                    painter.triangle(
                        center + Vec2::new(0.0, -size),
                        center + Vec2::new(-size, 0.0),
                        center + Vec2::new(0.0, size),
                        color,
                    );
                }
                if keys.is_empty() {
                    painter.text_in(
                        Rect::from_min_max(
                            Vec2::new(rect.min.x, rect.min.y),
                            Vec2::new(rect.max.x, rect.max.y - 14.0),
                        ),
                        hint,
                        empty,
                        Align::Center,
                    );
                }
            },
        )
        .named("animation.track")
        .cursor(Cursor::Crosshair)
        .on_pointer(move |pointer| {
            let bar = Rect::from_min_max(
                Vec2::new(pointer.rect.min.x + 8.0, pointer.rect.center().y - 6.0),
                Vec2::new(pointer.rect.max.x - 8.0, pointer.rect.center().y + 6.0),
            );
            let centre = |fraction: f32| bar.min.x + bar.width() * fraction;
            let t = ((pointer.position.x - bar.min.x) / bar.width().max(1.0)).clamp(0.0, 1.0);
            let time = t * duration;
            match pointer.phase {
                grana_ui::Phase::Up => {
                    if let Some((index, _)) = markers.iter().find(|(_, fraction)| {
                        (pointer.position.x - centre(*fraction)).abs() <= 10.0
                    }) {
                        return Some(Message::SetPlaybackSelected(Some(*index)));
                    }
                    Some(Message::SetPlaybackPosition(time))
                }
                grana_ui::Phase::Down | grana_ui::Phase::Move => {
                    Some(Message::SetPlaybackPosition(time))
                }
                grana_ui::Phase::Hover | grana_ui::Phase::Leave | grana_ui::Phase::Cancel => None,
            }
        })
}

fn keyframe_list<'a>(
    ctx: &mut BuildContext<'_, Message>,
    keys: &[grana_animation::Keyframe],
    selected: Option<usize>,
    authoring: bool,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let font = theme.font(Level::Monospace);
    let mut rows = Vec::new();
    for (index, key) in keys.iter().enumerate() {
        let active = selected == Some(index);
        let text = format!("{:>6.2}s · F{:>2}", key.at, key.time + 1);
        let body = grana_ui::canvas(Length::Fixed(420.0), 26.0)
            .view(
                (active, text),
                move |props: &(bool, String), painter, info| {
                    let (active, text) = props;
                    if *active {
                        painter.rect(info.rect, Corners::capsule(), palette.secondary_container());
                    } else if info.hover > 0.01 {
                        painter.rect(
                            info.rect,
                            Corners::all(theme.metrics.corner_sm()),
                            palette.on_surface().with_alpha(0.06 * info.hover),
                        );
                    }
                    painter.text_in(
                        info.rect.shrink2(Vec2::new(10.0, 0.0)),
                        text,
                        TextStyle::new(
                            font,
                            if *active {
                                palette.on_secondary_container()
                            } else {
                                palette.on_surface_variant()
                            },
                        ),
                        Align::Center,
                    );
                },
            )
            .named(&format!("animation.key.{index}"))
            .on_pointer(move |pointer| {
                (pointer.phase == grana_ui::Phase::Up)
                    .then_some(Message::SetPlaybackSelected(Some(index)))
            });
        let mut row = vec![body];
        if authoring {
            let delete = view::icon_button(
                ctx,
                &format!("animation.key.delete.{index}"),
                Icon::Trash,
                22.0,
                Role::Standard,
                grana_i18n::animation::delete_keyframe(ctx.language()),
                Message::Command(Command::DeleteKeyframe(index)),
            );
            row.push(delete);
        }
        rows.push(grana_ui::row().gap(4.0).align(Align::Center).children(row));
    }
    grana_ui::widget::scroll_list(
        Key::new("animation.keys"),
        Length::Fixed(88.0),
        None,
        0.0,
        rows,
    )
}
