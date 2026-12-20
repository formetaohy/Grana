use glam::Vec2;
use grana_canvas::{Align, Border, Corners, Fill, Painter, Rect};
use grana_measure::Scatter;

use crate::axis::Axis;
use crate::decor::Decor;
use crate::distribution::empty_style;
use crate::grid;
use crate::layout::{cell_centre, cell_size};
use crate::style::Style;

pub fn paint(
    painter: &mut Painter,
    rect: Rect,
    scatter: &Scatter,
    style: &Style,
    decor: &Decor,
    empty: Option<&str>,
) {
    let palette = style.palette;
    let accent = palette.primary();
    let frame = style.metrics.frame(rect);
    let x = Axis::new(scatter.x_low(), scatter.x_high(), 5);
    let y = Axis::new(scatter.y_low(), scatter.y_high(), 4);
    match (scatter.x_categories(), scatter.y_categories()) {
        (None, None) => grid::grid(painter, rect, style, x, y),
        (Some(categories), None) => {
            grid::category_labels(painter, rect, style, categories.labels());
            grid::category_separators_x(painter, frame, style, categories.len());
            grid::axis(painter, rect, style, y);
        }
        (None, Some(categories)) => {
            grid::vertical(painter, rect, style, x);
            grid::category_labels_y(painter, rect, style, categories.labels());
            grid::category_separators_y(painter, frame, style, categories.len());
        }
        (Some(x_categories), Some(y_categories)) => {
            grid::category_labels(painter, rect, style, x_categories.labels());
            grid::category_labels_y(painter, rect, style, y_categories.labels());
            grid::category_separators_x(painter, frame, style, x_categories.len());
            grid::category_separators_y(painter, frame, style, y_categories.len());
        }
    }
    if let Some(flags) = &decor.gates.x_categories {
        let count = flags.len().max(1);
        let width = frame.width() / count as f32;
        for (index, selected) in flags.iter().enumerate() {
            if *selected {
                painter.rect(
                    Rect::from_min_max(
                        Vec2::new(frame.min.x + width * index as f32, frame.min.y),
                        Vec2::new(frame.min.x + width * (index + 1) as f32, frame.max.y),
                    ),
                    Corners::ZERO,
                    accent.with_alpha(0.05),
                );
            }
        }
    }
    if let Some(flags) = &decor.gates.y_categories {
        let count = flags.len().max(1);
        let height = frame.height() / count as f32;
        for (index, selected) in flags.iter().enumerate() {
            if *selected {
                painter.rect(
                    Rect::from_min_max(
                        Vec2::new(frame.min.x, frame.max.y - height * (index + 1) as f32),
                        Vec2::new(frame.max.x, frame.max.y - height * index as f32),
                    ),
                    Corners::ZERO,
                    accent.with_alpha(0.05),
                );
            }
        }
    }
    match (decor.gates.x, decor.gates.y) {
        (Some(first), Some(second)) => {
            let bounds = Rect::from_min_max(
                Vec2::new(x.x(frame, first.0), y.y(frame, second.1)),
                Vec2::new(x.x(frame, first.1), y.y(frame, second.0)),
            );
            painter.outlined(
                bounds,
                Corners::ZERO,
                Fill::Solid(accent.with_alpha(0.05)),
                Border {
                    width: 0.75,
                    color: accent.with_alpha(0.32),
                },
            );
        }
        (Some(gate), None) => {
            let low = x.x(frame, gate.0);
            let high = x.x(frame, gate.1);
            painter.rect(
                Rect::from_min_max(Vec2::new(low, frame.min.y), Vec2::new(high, frame.max.y)),
                Corners::ZERO,
                accent.with_alpha(0.05),
            );
        }
        (None, Some(gate)) => {
            let low = y.y(frame, gate.1);
            let high = y.y(frame, gate.0);
            painter.rect(
                Rect::from_min_max(Vec2::new(frame.min.x, low), Vec2::new(frame.max.x, high)),
                Corners::ZERO,
                accent.with_alpha(0.05),
            );
        }
        (None, None) => {}
    }
    let scale = (1.0 + scatter.peak().max(1) as f32).ln();
    let x_bins = scatter.x_bins();
    let y_bins = scatter.y_bins();
    let cell = cell_size(frame, x_bins, y_bins);
    let ink = |alpha: f32| palette.on_surface().with_alpha(alpha);
    for row in 0..y_bins {
        for column in 0..x_bins {
            let total = scatter.total_at(column, row);
            if total == 0 {
                continue;
            }
            let centre = cell_centre(frame, column, row, x_bins, y_bins);
            let weight = ((1.0 + total as f32).ln() / scale).clamp(0.0, 1.0);
            painter.rect(
                Rect::from_center_size(centre, Vec2::new(cell.x + 0.5, cell.y + 0.5)),
                Corners::ZERO,
                ink(0.04 + 0.34 * weight),
            );
            let gated = scatter.gated_at(column, row);
            if gated > 0 {
                let weight = ((1.0 + gated as f32).ln() / scale).clamp(0.0, 1.0);
                painter.rect(
                    Rect::from_center_size(centre, Vec2::new(cell.x * 0.7, cell.y * 0.7)),
                    Corners::ZERO,
                    accent.with_alpha(0.22 + 0.68 * weight),
                );
            }
        }
    }
    if scatter.peak() == 0
        && let Some(empty) = empty
    {
        painter.text_in(frame, empty, empty_style(style), Align::Center);
    }
}
