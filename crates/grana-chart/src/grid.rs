use glam::Vec2;
use grana_canvas::{Align, Painter, Rect, TextStyle};

use crate::axis::Axis;
use crate::layout::slot;
use crate::style::{Metrics, Style};

pub(crate) fn grid(painter: &mut Painter, rect: Rect, style: &Style, x: Axis, y: Axis) {
    let metrics = style.metrics;
    let frame = metrics.frame(rect);
    let tick = metrics.tick_band(rect);
    let line = style.palette.outline_variant().with_alpha(0.35);
    let text = TextStyle::new(metrics.tick, style.palette.outline());
    for value in x.ticks() {
        let pixel = x.x(frame, value);
        painter.segment(
            Vec2::new(pixel, frame.min.y),
            Vec2::new(pixel, frame.max.y),
            0.5,
            line,
        );
        painter.text_in(
            tick_box(metrics, tick, pixel),
            &x.label(value),
            text.aligned(Align::Center),
            Align::Center,
        );
    }
    axis(painter, rect, style, y);
}

pub(crate) fn axis(painter: &mut Painter, rect: Rect, style: &Style, y: Axis) {
    axis_in(painter, rect, style.metrics.frame(rect), style, y);
}

pub(crate) fn axis_in(painter: &mut Painter, rect: Rect, frame: Rect, style: &Style, y: Axis) {
    let metrics = style.metrics;
    let text = TextStyle::new(metrics.tick, style.palette.outline());
    let line = style.palette.outline_variant().with_alpha(0.35);
    for value in y.ticks() {
        let pixel = y.y(frame, value);
        painter.segment(
            Vec2::new(frame.min.x, pixel),
            Vec2::new(frame.max.x, pixel),
            0.5,
            line,
        );
        painter.text_in(
            Rect::from_min_max(
                Vec2::new(rect.min.x + 4.0, pixel - 0.5 * metrics.tick_height),
                Vec2::new(frame.min.x - 6.0, pixel + 0.5 * metrics.tick_height),
            ),
            &y.label(value),
            text.aligned(Align::End),
            Align::Center,
        );
    }
}

pub(crate) fn tick_box(metrics: Metrics, band: Rect, pixel: f32) -> Rect {
    let half = 0.5 * metrics.tick_width;
    let low = band.min.x + half;
    let high = (band.max.x - half).max(low);
    Rect::from_center_size(
        Vec2::new(pixel.clamp(low, high), band.center().y),
        Vec2::new(metrics.tick_width, metrics.tick_height),
    )
}

pub(crate) fn vertical(painter: &mut Painter, rect: Rect, style: &Style, x: Axis) {
    let metrics = style.metrics;
    let frame = metrics.frame(rect);
    let tick = metrics.tick_band(rect);
    let line = style.palette.outline_variant().with_alpha(0.35);
    let text = TextStyle::new(metrics.tick, style.palette.outline());
    for value in x.ticks() {
        let pixel = x.x(frame, value);
        painter.segment(
            Vec2::new(pixel, frame.min.y),
            Vec2::new(pixel, frame.max.y),
            0.5,
            line,
        );
        painter.text_in(
            tick_box(metrics, tick, pixel),
            &x.label(value),
            text.aligned(Align::Center),
            Align::Center,
        );
    }
}

pub(crate) fn category_labels(painter: &mut Painter, rect: Rect, style: &Style, labels: &[String]) {
    let metrics = style.metrics;
    let frame = metrics.frame(rect);
    let tick = metrics.tick_band(rect);
    let count = labels.len();
    if count == 0 {
        return;
    }
    let width = slot(frame, count);
    let step = ((count as f32 * 74.0 / frame.width().max(1.0)).ceil() as usize).max(1);
    let text = TextStyle::new(metrics.tick, style.palette.outline())
        .aligned(Align::Center)
        .truncating();
    for (index, label) in labels.iter().enumerate() {
        if index % step != 0 {
            continue;
        }
        let centre = frame.min.x + width * (index as f32 + 0.5);
        painter.text_in(
            Rect::from_center_size(
                Vec2::new(centre, tick.center().y),
                Vec2::new(width * step as f32, metrics.tick_height),
            ),
            label,
            text,
            Align::Center,
        );
    }
}

pub(crate) fn category_labels_y(
    painter: &mut Painter,
    rect: Rect,
    style: &Style,
    labels: &[String],
) {
    let metrics = style.metrics;
    let frame = metrics.frame(rect);
    let count = labels.len();
    if count == 0 {
        return;
    }
    let height = frame.height() / count as f32;
    let step = ((count as f32 * (metrics.tick_height + 2.0) / frame.height().max(1.0)).ceil()
        as usize)
        .max(1);
    let text = TextStyle::new(metrics.tick, style.palette.outline())
        .aligned(Align::End)
        .truncating();
    for (index, label) in labels.iter().enumerate() {
        if index % step != 0 {
            continue;
        }
        let pixel = frame.max.y - height * (index as f32 + 0.5);
        painter.text_in(
            Rect::from_min_max(
                Vec2::new(rect.min.x + 4.0, pixel - 0.5 * metrics.tick_height),
                Vec2::new(frame.min.x - 6.0, pixel + 0.5 * metrics.tick_height),
            ),
            label,
            text,
            Align::Center,
        );
    }
}

pub(crate) fn category_separators_x(
    painter: &mut Painter,
    frame: Rect,
    style: &Style,
    count: usize,
) {
    let line = style.palette.outline_variant().with_alpha(0.22);
    for index in 1..count {
        let x = frame.min.x + slot(frame, count) * index as f32;
        painter.segment(
            Vec2::new(x, frame.min.y),
            Vec2::new(x, frame.max.y),
            0.5,
            line,
        );
    }
}

pub(crate) fn category_separators_y(
    painter: &mut Painter,
    frame: Rect,
    style: &Style,
    count: usize,
) {
    let line = style.palette.outline_variant().with_alpha(0.22);
    let height = frame.height() / count.max(1) as f32;
    for index in 1..count {
        let y = frame.max.y - height * index as f32;
        painter.segment(
            Vec2::new(frame.min.x, y),
            Vec2::new(frame.max.x, y),
            0.5,
            line,
        );
    }
}

pub(crate) fn slot_separators(painter: &mut Painter, frame: Rect, style: &Style, count: usize) {
    let line = style.palette.outline_variant().with_alpha(0.28);
    for index in 1..count {
        let x = frame.min.x + slot(frame, count) * index as f32;
        painter.segment(
            Vec2::new(x, frame.min.y),
            Vec2::new(x, frame.max.y),
            0.5,
            line,
        );
    }
}
