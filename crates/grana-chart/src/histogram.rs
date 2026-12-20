use glam::Vec2;
use grana_canvas::{Corners, Painter, Rect};
use grana_measure::Histogram;

use crate::axis::Axis;
use crate::decor::Decor;
use crate::distribution::empty_style;
use crate::grid;
use crate::style::Style;

pub fn paint(
    painter: &mut Painter,
    rect: Rect,
    histogram: &Histogram,
    style: &Style,
    decor: &Decor,
    empty: Option<&str>,
) {
    let metrics = style.metrics;
    let palette = style.palette;
    let accent = palette.primary();
    let frame = metrics.frame(rect);
    let x = Axis::new(histogram.low(), histogram.high(), 5);
    let y = Axis::new(0.0, histogram.peak().max(1) as f32, 4);
    grid::grid(painter, rect, style, x, y);
    let bins = histogram.bins();
    let width = frame.width() / bins.max(1) as f32;
    let gap = if width > 4.0 { 1.0 } else { 0.0 };
    for bin in 0..bins {
        let total = histogram.total(bin);
        if total == 0 {
            continue;
        }
        let left = frame.min.x + width * bin as f32;
        let bar = (width - gap).max(0.5);
        let height = total as f32 / y.high() * frame.height();
        painter.rect(
            Rect::from_min_max(
                Vec2::new(left, frame.max.y - height),
                Vec2::new(left + bar, frame.max.y),
            ),
            Corners::top(1.5),
            palette.on_surface().with_alpha(0.14),
        );
        let gated = histogram.gated(bin);
        if gated > 0 {
            let height = gated as f32 / y.high() * frame.height();
            painter.rect(
                Rect::from_min_max(
                    Vec2::new(left, frame.max.y - height),
                    Vec2::new(left + bar, frame.max.y),
                ),
                Corners::top(1.5),
                accent.with_alpha(0.85),
            );
        }
    }
    if let Some((low, high)) = decor.gates.x {
        let one = x.x(frame, low);
        let two = x.x(frame, high);
        painter.rect(
            Rect::from_min_max(
                Vec2::new(one.min(two), frame.min.y),
                Vec2::new(one.max(two), frame.max.y),
            ),
            Corners::ZERO,
            accent.with_alpha(0.07),
        );
        for pixel in [one, two] {
            painter.segment(
                Vec2::new(pixel, frame.min.y),
                Vec2::new(pixel, frame.max.y),
                0.8,
                accent.with_alpha(0.35),
            );
        }
    }
    if histogram.peak() == 0
        && let Some(empty) = empty
    {
        painter.text_in(
            frame,
            empty,
            empty_style(style),
            grana_canvas::Align::Center,
        );
    }
}
