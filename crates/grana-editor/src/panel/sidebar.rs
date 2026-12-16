use glam::Vec2;
use grana_ui::{
    Align, Axis, BuildContext, Corners, Cursor, Edges, Element, Icon, IconStyle, Key, Length,
    Level, Rect, Role, State, TextStyle, icon,
};
use grana_volume::{Calibration, CalibrationOrigin};

use super::SIDEBAR_PAD;
use crate::{Inspector, Message, View, inspector};

pub(super) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    rect: Rect,
    inspector: Inspector,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let language = ctx.language();
    let heading = inspector.label(language);
    let count = match inspector {
        Inspector::Channels => {
            let channels = &state.scene.channels;
            let enabled = channels.iter().filter(|channel| channel.enabled).count();
            Some(format!("{enabled} / {}", channels.len()))
        }
        Inspector::Scene => None,
        Inspector::Objects => Some(state.scene.objects.len().to_string()),
    };
    let mut title = vec![
        grana_ui::text(
            heading,
            TextStyle::new(theme.font(Level::Headline), theme.palette.on_surface()),
        )
        .width(Length::Fill),
    ];
    if let Some(count) = count {
        title.push(grana_ui::text(
            count,
            TextStyle::new(theme.font(Level::Label), theme.palette.primary()),
        ));
    }
    title.push(crate::view::icon_button(
        ctx,
        "inspector.close",
        Icon::Close,
        32.0,
        Role::Standard,
        grana_i18n::header::hide_sidebar(language),
        Message::Inspect(inspector),
    ));
    let header = grana_ui::row()
        .align(Align::Center)
        .gap(10.0)
        .height(Length::Fixed(54.0))
        .padding(Edges {
            left: 20.0,
            right: 10.0,
            ..Edges::ZERO
        })
        .children(title);
    let mut content = vec![inspector::source(ctx, state)];
    content.extend(match inspector {
        Inspector::Channels => inspector::channels_body(ctx, state),
        Inspector::Scene => inspector::view_body(ctx, state),
        Inspector::Objects => inspector::objects_body(ctx, state),
    });
    let scroll = grana_ui::column()
        .key(Key::index("inspector.scroll", inspector as usize))
        .height(Length::Fill)
        .scroll(Axis::Column, Length::Fill, None)
        .clipped()
        .children([grana_ui::column()
            .gap(12.0)
            .padding(Edges {
                top: 0.0,
                ..Edges::all(SIDEBAR_PAD)
            })
            .children(content)]);
    let mut parts = vec![header, scroll];
    if rect.height() > 360.0 {
        parts.push(summary(ctx, state));
    }
    grana_ui::column()
        .named("inspector")
        .at(rect)
        .background(theme.surface(Role::Sheet, State::Rest))
        .blocks_pointer()
        .children(parts)
}

fn summary<'a>(ctx: &mut BuildContext<'_, Message>, state: &View<'_>) -> Element<'a, Message> {
    let dataset = &state.scene.dataset;
    let extent = dataset.extent();
    let dims = format!(
        "{} × {} × {}   ·   {}C   ·   {}T",
        extent.x(),
        extent.y(),
        extent.z(),
        dataset.channels().len(),
        dataset.frame_count()
    );
    let language = ctx.language();
    let voxel = dataset.voxel_size();
    let note = match (
        state.scene.calibration_origin(),
        dataset.pyramid().calibration(),
    ) {
        (CalibrationOrigin::Project, _) => Some(grana_i18n::panel::depth_project(language)),
        (_, Calibration::Recorded | Calibration::Uncalibrated) => None,
        (_, Calibration::Inferred) => Some(grana_i18n::panel::depth_inferred(language)),
        (_, Calibration::Assumed) => Some(grana_i18n::panel::depth_assumed(language)),
        (_, Calibration::Declared) => Some(grana_i18n::panel::depth_declared(language)),
    };
    let mut spacing = if dataset.pyramid().calibration() == Calibration::Uncalibrated {
        grana_i18n::panel::uncalibrated(language).to_string()
    } else {
        let [x, y, z] = voxel.to_array().map(crate::state::voxel_text);
        format!("{x} × {y} × {z} µm")
    };
    if let Some(note) = note {
        spacing.push_str(&format!("  ·  {note}"));
    }
    let theme = *ctx.theme();
    let palette = theme.palette;
    let author = state.access.author();
    let tooltip = format!("{}: {spacing}", grana_i18n::panel::calibration(language));
    let summary = grana_ui::canvas(Length::Fill, 68.0)
        .view(
            (dims.clone(), spacing.clone(), author),
            move |_, painter, info| {
                let rect = info.rect.shrink2(Vec2::new(8.0, 6.0));
                painter.rect(
                    rect,
                    Corners::all(16.0),
                    palette
                        .surface_container()
                        .lerp(palette.secondary_container(), info.hover),
                );
                let left = rect.min.x + 16.0;
                let right = rect.max.x - 40.0;
                let row = |offset| {
                    Rect::from_min_size(
                        Vec2::new(left, rect.min.y + offset),
                        Vec2::new(right - left, 20.0),
                    )
                };
                let mono = theme.font(Level::Monospace);
                painter.text_in(
                    row(8.0),
                    &dims,
                    TextStyle::new(mono, palette.on_surface()).truncating(),
                    Align::Center,
                );
                painter.text_in(
                    row(28.0),
                    &spacing,
                    TextStyle::new(mono, palette.primary()).truncating(),
                    Align::Center,
                );
                icon::paint(
                    if author { Icon::Pencil } else { Icon::Ruler },
                    painter,
                    Vec2::new(rect.max.x - 22.0, rect.center().y),
                    18.0,
                    palette.on_surface_variant(),
                    IconStyle::REGULAR,
                );
            },
        )
        .tooltip(&tooltip)
        .named("dataset.summary");
    if author {
        summary
            .press(Message::BeginCalibration)
            .cursor(Cursor::Pointing)
            .focus_ring(Corners::all(20.0))
    } else {
        summary
    }
}
