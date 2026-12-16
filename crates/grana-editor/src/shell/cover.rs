use std::f32::consts::TAU;

use glam::Vec2;
use grana_ui::{
    Align, BuildContext, Color, Corners, Element, Length, Level, Painter, Rect, TextStyle,
    TypeStyle,
};

use crate::Message;

pub(super) fn view<'a>(ctx: &mut BuildContext<'_, Message>, area: Rect) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let title = grana_i18n::shell::microscopy(ctx.language());
    let drop = grana_i18n::shell::drop_file(ctx.language());
    grana_ui::canvas(Length::Fill, area.height())
        .view((title, drop), move |_, painter, info| {
            let rect = info.rect;
            let corners = Corners::new(44.0, 44.0, 108.0, 44.0);
            let palette = theme.palette;
            painter.gradient(
                rect,
                corners,
                Color::bytes(30, 47, 77),
                Color::bytes(12, 34, 49),
            );
            let previous = painter.clip();
            painter.push_clip(rect, corners);
            let unit = rect.width().min(rect.height() * 0.78);
            let origin = rect.center() + Vec2::new(0.02, 0.09) * unit;
            section(painter, origin, unit);
            let at = rect.min + Vec2::new(34.0, 32.0);
            grana_brand::paint(painter, Rect::from_min_size(at, Vec2::splat(52.0)));
            painter.text_at(
                at + Vec2::new(66.0, -5.0),
                "Grana",
                TextStyle::new(TypeStyle::new(46.0, 660.0, 56.0), Color::WHITE),
            );
            painter.text_at(
                at + Vec2::new(2.0, 64.0),
                title,
                TextStyle::new(theme.font(Level::Headline), palette.primary()),
            );
            let bottom = Rect::from_min_size(
                Vec2::new(at.x + 2.0, rect.max.y - 64.0),
                Vec2::new(rect.width() - 80.0, 40.0),
            );
            painter.text_in(
                bottom,
                drop,
                TextStyle::new(theme.font(Level::Body), palette.on_surface_variant()),
                Align::Center,
            );
            painter.pop_clip(previous);
        })
        .at(area)
        .named("home.cover")
}

fn section(painter: &mut Painter<'_>, origin: Vec2, unit: f32) {
    let blue = Color::bytes(90, 127, 255);
    let mint = Color::bytes(108, 250, 214);
    for layer in 0usize..32 {
        let z = layer as f32 / 31.0;
        let tint = blue.lerp(mint, z);
        let axis = origin + Vec2::new(0.18, -0.34) * unit * (z - 0.5);
        let scale = unit * (0.37 - 0.51 * (z - 0.5).powi(2));
        let edge = |angle: f32| {
            let r = scale
                * (1.0
                    + 0.115 * (angle * 3.0 + 3.2 * z).sin()
                    + 0.06 * (5.0 * angle - z * 4.0).cos());
            let (sin, cos) = angle.sin_cos();
            axis + Vec2::new(cos + 0.26 * sin, 0.48 * sin - 0.16 * cos) * r
        };
        let mut previous = edge(0.0);
        for n in 1..=100 {
            let angle = TAU * n as f32 / 100.0;
            let next = edge(angle);
            let front = (angle.sin() + 1.0) * 0.5;
            let opacity = if layer.is_multiple_of(8) || layer == 31 {
                0.88
            } else {
                0.15 + 0.46 * front
            };
            painter.segment(previous, next, 1.25, tint.with_alpha(opacity));
            if (n * 7 + layer * 13) % 61 == 0 {
                painter.rect(
                    Rect::from_center_size(next, Vec2::splat(4.0)),
                    Corners::capsule(),
                    tint,
                );
            }
            previous = next;
        }
    }
}
