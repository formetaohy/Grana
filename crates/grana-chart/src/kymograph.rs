use glam::Vec2;
use grana_canvas::{Align, Color, Corners, Mark, Painter, Rect, Theme};
use grana_profile::Kymograph;

use crate::axis::Axis;
use crate::chart::{HEIGHT, Heading, WIDTH, heading};
use crate::decor::Decor;
use crate::distribution::empty_style;
use crate::grid;
use crate::style::{DistributionStyle, Style};

const COLUMNS: usize = 80;
const ROWS: usize = 48;

pub struct KymographChart {
    heading: Heading,
    columns: usize,
    rows: usize,
    values: Vec<f32>,
    length: f32,
    frames: usize,
    tint: [f32; 3],
    empty: bool,
}

impl KymographChart {
    pub fn new(heading: Heading, kymograph: &Kymograph, channel: usize, tint: [f32; 3]) -> Self {
        assert!(
            channel < kymograph.names().len(),
            "a kymograph chart selects one of its channels"
        );
        assert!(
            tint.iter().all(|value| (0.0..=1.0).contains(value)),
            "a kymograph tint lies in the unit cube"
        );
        let frames = kymograph.frame_count();
        let samples = kymograph.sample_count();
        let length = kymograph.length();
        let range = kymograph.range(channel);
        let mut chart = Self {
            heading,
            columns: 0,
            rows: 0,
            values: Vec::new(),
            length,
            frames,
            tint,
            empty: range.is_none(),
        };
        let Some((mut low, mut high)) = range else {
            return chart;
        };
        if high <= low {
            let padding = (0.5 * low.abs()).max(0.5);
            low -= padding;
            high += padding;
        }
        let columns = samples.clamp(1, COLUMNS);
        let rows = frames.clamp(1, ROWS);
        let mut values = Vec::with_capacity(columns * rows);
        for row in 0..rows {
            let first_time = row * frames / rows;
            let last_time = ((row + 1) * frames / rows).max(first_time + 1);
            for column in 0..columns {
                let first_sample = column * samples / columns;
                let last_sample = ((column + 1) * samples / columns).max(first_sample + 1);
                let mut total = 0.0f64;
                let mut count = 0usize;
                for time in first_time..last_time {
                    let Some(frame) = kymograph.samples(time) else {
                        continue;
                    };
                    for index in first_sample..last_sample {
                        let Some(sample) = frame.get(index) else {
                            continue;
                        };
                        let value = sample.values()[channel];
                        if value.is_finite() {
                            total += f64::from(value);
                            count += 1;
                        }
                    }
                }
                let weight = if count == 0 {
                    0.0
                } else {
                    ((total / count as f64) as f32 - low) / (high - low)
                };
                values.push(weight.clamp(0.0, 1.0));
            }
        }
        chart.columns = columns;
        chart.rows = rows;
        chart.values = values;
        chart
    }

    pub fn size(&self) -> [u32; 2] {
        [WIDTH, HEIGHT]
    }

    pub fn distribution(&self) -> DistributionStyle {
        DistributionStyle::Box
    }

    pub fn paint(&self, painter: &mut Painter, rect: Rect, style: &Style, decor: &Decor<'_>) {
        let style = Style {
            language: self.heading.language,
            ..*style
        };
        heading(painter, rect, &self.heading, &style);
        let metrics = style.metrics;
        let palette = style.palette;
        let frame = metrics.frame(rect);
        if self.empty {
            if let Some(empty) = self.heading.empty.as_deref() {
                painter.text_in(frame, empty, empty_style(&style), Align::Center);
            }
            return;
        }
        let base = palette.surface_container_low();
        let tint = Color::from_rgb_f32(self.tint);
        let width = frame.width() / self.columns as f32;
        let height = frame.height() / self.rows as f32;
        let clip = painter.clip();
        painter.push_clip(frame, Corners::ZERO);
        for row in 0..self.rows {
            let bottom = frame.max.y - row as f32 * height;
            let top = bottom - height;
            for column in 0..self.columns {
                let left = frame.min.x + column as f32 * width;
                let weight = self.values[row * self.columns + column];
                let color = base.lerp(tint, weight);
                painter.rect(
                    Rect::from_min_max(
                        Vec2::new(left, top),
                        Vec2::new(left + width + 0.5, bottom + 0.5),
                    ),
                    Corners::ZERO,
                    color,
                );
            }
        }
        painter.pop_clip(clip);
        let x = Axis::new(0.0, self.length.max(1.0e-6), 5);
        let y = Axis::frames(1.0, self.frames.max(1) as f32, 4);
        grid::grid(painter, rect, &style, x, y);
        if let Some(pointer) = decor.pointer
            && frame.contains(pointer)
        {
            painter.segment(
                Vec2::new(pointer.x, frame.min.y),
                Vec2::new(pointer.x, frame.max.y),
                0.6,
                palette.on_surface().with_alpha(0.16),
            );
            painter.segment(
                Vec2::new(frame.min.x, pointer.y),
                Vec2::new(frame.max.x, pointer.y),
                0.6,
                palette.on_surface().with_alpha(0.16),
            );
        }
    }

    pub(crate) fn marks(&self) -> Vec<Mark> {
        let mut recorder = grana_canvas::Recorder::new(Theme::dark());
        let theme = *recorder.theme();
        let size = self.size();
        let points = Vec2::new(size[0] as f32, size[1] as f32);
        let page = Rect::from_min_size(Vec2::ZERO, points);
        let style = Style::page(&theme, DistributionStyle::Box);
        recorder.marks(points, |painter| {
            painter.rect(page, Corners::ZERO, theme.palette.surface_dim());
            self.paint(painter, page, &style, &Decor::default());
        })
    }
}
