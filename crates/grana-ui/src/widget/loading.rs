use std::f32::consts::TAU;

use crate::content::{Content, LoadingContent};
use crate::element::{Element, Layout, Length, Size};
use crate::paint::Painter;
use crate::widget::PaintInfo;

pub fn loading<'a, A>(size: f32) -> Element<'a, A> {
    Element::new(Layout {
        size: Size::new(Length::Fixed(size), Length::Fixed(size)),
        ..Layout::row()
    })
    .with_content(Content::Loading(LoadingContent { size }))
}

pub(super) fn paint_loading(painter: &mut Painter, info: &PaintInfo<'_>) {
    let size = info.rect.width().min(info.rect.height());
    if size <= 0.0 {
        return;
    }
    let center = info.rect.center();
    let palette = info.theme.palette;
    let radius = size * 0.38;
    painter.ring(center, radius, 1.5, 0.0, TAU, palette.outline_variant);
    painter.ring(
        center,
        radius,
        2.0,
        (info.time.fract() - 0.5) * TAU,
        TAU * 0.27,
        palette.primary,
    );
}
