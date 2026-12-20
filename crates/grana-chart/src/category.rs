use glam::Vec2;
use grana_canvas::{Align, Corners, Painter, Rect, TextStyle};
use grana_measure::CategoryPlot;

use crate::axis::Axis;
use crate::decor::Decor;
use crate::distribution::empty_style;
use crate::grid;
use crate::layout::{group_centre, slot as slot_width};
use crate::style::Style;

pub(crate) fn paint(
    painter: &mut Painter,
    rect: Rect,
    plot: &CategoryPlot,
    style: &Style,
    decor: &Decor,
    empty: Option<&str>,
) {
    let metrics = style.metrics;
    let palette = style.palette;
    let accent = palette.primary();
    let frame = metrics.frame(rect);
    let count = plot.categories().len();
    let y = Axis::new(0.0, plot.peak().max(1) as f32, 4);
    grid::axis(painter, rect, style, y);
    grid::category_separators_x(painter, frame, style, count);
    grid::category_labels(painter, rect, style, plot.categories().labels());
    if let Some(flags) = &decor.gates.x_categories {
        let width = slot_width(frame, count);
        for (index, selected) in flags.iter().enumerate().take(count) {
            if *selected {
                painter.rect(
                    Rect::from_min_max(
                        Vec2::new(frame.min.x + width * index as f32, frame.min.y),
                        Vec2::new(frame.min.x + width * (index + 1) as f32, frame.max.y),
                    ),
                    Corners::ZERO,
                    accent.with_alpha(0.07),
                );
            }
        }
    }
    let width = slot_width(frame, count);
    let bar = (0.62 * width).clamp(2.0, 34.0);
    let cold = TextStyle::new(metrics.caption, palette.outline())
        .aligned(Align::Center)
        .truncating();
    for (index, label) in plot.categories().labels().iter().enumerate() {
        let centre = group_centre(frame, index, count);
        let total = plot.count(index);
        if total > 0 {
            let height = total as f32 / y.high() * frame.height();
            painter.rect(
                Rect::from_min_max(
                    Vec2::new(centre - 0.5 * bar, frame.max.y - height),
                    Vec2::new(centre + 0.5 * bar, frame.max.y),
                ),
                Corners::top(1.5),
                palette.on_surface().with_alpha(0.14),
            );
            let gated = plot.gated(index);
            if gated > 0 {
                let height = gated as f32 / y.high() * frame.height();
                painter.rect(
                    Rect::from_min_max(
                        Vec2::new(centre - 0.5 * bar, frame.max.y - height),
                        Vec2::new(centre + 0.5 * bar, frame.max.y),
                    ),
                    Corners::top(1.5),
                    accent.with_alpha(0.85),
                );
            }
        }
        let tick = metrics.tick_band(rect);
        let step = ((count as f32 * 74.0 / frame.width().max(1.0)).ceil() as usize).max(1);
        if index % step == 0 {
            let reach = (slot_width(frame, count) * step as f32).max(28.0);
            painter.text_in(
                Rect::from_center_size(
                    Vec2::new(centre, tick.center().y),
                    Vec2::new(reach, metrics.tick_height),
                ),
                label,
                cold,
                Align::Center,
            );
        }
    }
    if plot.peak() == 0
        && let Some(empty) = empty
    {
        painter.text_in(frame, empty, empty_style(style), Align::Center);
    }
}
