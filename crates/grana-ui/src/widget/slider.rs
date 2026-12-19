use std::ops::RangeInclusive;

use glam::Vec2;

use crate::color::Color;
use crate::content::{
    Content, DragValueContent, GradientBarContent, HistogramProfile, ProgressContent,
    RangeSliderContent, SliderContent,
};
use crate::element::{Element, Layout, Length, Size};
use crate::geometry::{Corners, Rect};
use crate::motion::Motion;
use crate::node::{Node, Runtime};
use crate::paint::Painter;
use crate::text::{Align, TextStyle};
use crate::theme::{Level, Role, Theme};

use super::PaintInfo;

const ARROW_STEP: f32 = 0.01;
const PAGE_STEP: f32 = 0.1;
const RANGE_EDGE: f32 = 6.0;
const RANGE_BAR: f32 = 7.0;
const RANGE_HANDLE: f32 = 12.0;
const PROFILE_HEIGHT: f32 = 44.0;
const PROFILE_GAP: f32 = 4.0;

fn range_height(histogram: bool) -> f32 {
    let base = 2.0 * RANGE_HANDLE;
    if histogram {
        base + PROFILE_HEIGHT + PROFILE_GAP
    } else {
        base
    }
}

pub fn slider_sized<'a, A>(
    theme: &Theme,
    label: Option<&str>,
    value: f32,
    range: RangeInclusive<f32>,
    logarithmic: bool,
    width: Length,
) -> Element<'a, A> {
    Element::new(Layout {
        size: Size::new(width, Length::Fixed(theme.metrics.control_height)),
        ..Layout::row()
    })
    .with_content(Content::Slider(SliderContent {
        value,
        range,
        label: label.map(str::to_string),
        readout: None,
        logarithmic,
        width,
    }))
}

pub fn slider_readout<'a, A>(
    theme: &Theme,
    label: Option<&str>,
    value: f32,
    range: RangeInclusive<f32>,
    logarithmic: bool,
    readout: &str,
) -> Element<'a, A> {
    let mut element = slider_sized(theme, label, value, range, logarithmic, Length::Fill);
    if let Content::Slider(slider) = &mut element.content {
        slider.readout = Some(readout.to_string());
    }
    element
}

pub fn range_slider<'a, A>(
    start: f32,
    end: f32,
    range: RangeInclusive<f32>,
    gradient: &[Color],
    histogram: Option<HistogramProfile>,
) -> Element<'a, A> {
    let height = range_height(histogram.is_some());
    Element::new(Layout {
        size: Size::new(Length::Fill, Length::Fixed(height)),
        ..Layout::row()
    })
    .with_content(Content::RangeSlider(RangeSliderContent {
        start,
        end,
        range,
        gradient: gradient.to_vec(),
        width: Length::Fill,
        histogram,
    }))
}

pub fn drag_value<'a, A>(theme: &Theme, value: f32, decimals: usize) -> Element<'a, A> {
    Element::new(Layout {
        size: Size::new(
            Length::Fixed(68.0),
            Length::Fixed(theme.metrics.control_height),
        ),
        ..Layout::row()
    })
    .with_content(Content::DragValue(DragValueContent {
        value,
        decimals,
        font: theme.font(Level::Monospace),
        width: 68.0,
    }))
}

pub fn progress<'a, A>(fraction: f32, width: f32) -> Element<'a, A> {
    Element::new(Layout {
        size: Size::new(Length::Fixed(width), Length::Fixed(10.0)),
        ..Layout::row()
    })
    .with_content(Content::Progress(ProgressContent { fraction, width }))
}

pub fn gradient_bar<'a, A>(colors: &[Color], height: f32) -> Element<'a, A> {
    Element::new(Layout {
        size: Size::new(Length::Fill, Length::Fixed(height)),
        ..Layout::row()
    })
    .with_content(Content::GradientBar(GradientBarContent {
        colors: colors.to_vec(),
        height,
        radius: Corners::all(2.0),
    }))
}

pub(super) fn measure_slider(slider: &SliderContent, available: Vec2, theme: &Theme) -> Vec2 {
    let width = match slider.width {
        Length::Auto | Length::Fill => available.x,
        Length::Fixed(value) => value,
        Length::Minimum(minimum) => minimum.max(available.x),
        Length::Maximum(maximum) => maximum.min(available.x),
    };
    Vec2::new(width, theme.metrics.control_height)
}

pub(super) fn measure_range(range: &RangeSliderContent, available: Vec2) -> Vec2 {
    let width = match range.width {
        Length::Auto | Length::Fill => available.x,
        Length::Fixed(value) => value,
        Length::Minimum(minimum) => minimum.max(available.x),
        Length::Maximum(maximum) => maximum.min(available.x),
    };
    Vec2::new(width, range_height(range.histogram.is_some()))
}

pub(super) fn measure_drag(drag: &DragValueContent, theme: &Theme) -> Vec2 {
    Vec2::new(drag.width, theme.metrics.control_height)
}

pub(crate) fn track(
    slider: &SliderContent,
    rect: Rect,
    text: &mut crate::text::Text,
    theme: &Theme,
) -> Rect {
    let label_width = slider.label.as_ref().map_or(0.0, |label| {
        let style = TextStyle::new(theme.label_font(), theme.palette.on_surface_variant);
        text.layout(label, style.font, 0.0, false, false, Align::Start)
            .size
            .x
            .clamp(58.0, 92.0)
            + 8.0
    });
    let readout_width = slider.readout.as_ref().map_or(0.0, |readout| {
        let style = TextStyle::new(theme.font(Level::Monospace), theme.palette.on_surface)
            .aligned(Align::End);
        text.layout(readout, style.font, 0.0, false, false, Align::End)
            .size
            .x
            .max(38.0)
            + 8.0
    });
    Rect::from_min_max(
        Vec2::new(rect.min.x + label_width, rect.center().y - 12.0),
        Vec2::new(rect.max.x - readout_width, rect.center().y + 12.0),
    )
}

pub(crate) fn normalized_value(slider: &SliderContent, value: f32) -> f32 {
    let (minimum, maximum) = (*slider.range.start(), *slider.range.end());
    let value = value.clamp(minimum, maximum);
    if slider.logarithmic && minimum > 0.0 {
        ((value.max(minimum).ln() - minimum.ln()) / (maximum.ln() - minimum.ln())).clamp(0.0, 1.0)
    } else {
        ((value - minimum) / (maximum - minimum)).clamp(0.0, 1.0)
    }
}

pub(crate) fn normalized(slider: &SliderContent) -> f32 {
    normalized_value(slider, slider.value)
}

pub(crate) fn range_normalized(range: &RangeSliderContent) -> (f32, f32) {
    let (minimum, maximum) = (*range.range.start(), *range.range.end());
    let span = (maximum - minimum).max(1.0e-6);
    (
        ((range.start - minimum) / span).clamp(0.0, 1.0),
        ((range.end - minimum) / span).clamp(0.0, 1.0),
    )
}

fn absolute(t: f32, range: &RangeInclusive<f32>, logarithmic: bool) -> f32 {
    let (minimum, maximum) = (*range.start(), *range.end());
    let t = t.clamp(0.0, 1.0);
    if logarithmic && minimum > 0.0 {
        (minimum.ln() + t * (maximum.ln() - minimum.ln())).exp()
    } else {
        minimum + t * (maximum - minimum)
    }
}

pub(crate) fn value_at(
    slider: &SliderContent,
    rect: Rect,
    pointer: Vec2,
    text: &mut crate::text::Text,
    theme: &Theme,
) -> f32 {
    let track = track(slider, rect, text, theme);
    let t = (pointer.x - track.min.x) / track.width().max(1.0);
    absolute(t, &slider.range, slider.logarithmic)
}

pub(crate) fn range_at(range: &RangeSliderContent, rect: Rect, pointer: Vec2) -> (f32, f32) {
    let (minimum, maximum) = (*range.range.start(), *range.range.end());
    let span = (maximum - minimum).max(1.0e-6);
    let track = Rect::from_min_max(
        Vec2::new(rect.min.x + RANGE_EDGE, rect.min.y),
        Vec2::new(rect.max.x - RANGE_EDGE, rect.max.y),
    );
    let value =
        minimum + ((pointer.x - track.min.x) / track.width().max(1.0)).clamp(0.0, 1.0) * span;
    if (value - range.start).abs() <= (value - range.end).abs() {
        (value.min(range.end - 1.0e-4), range.end)
    } else {
        (range.start, value.max(range.start + 1.0e-4))
    }
}

pub(crate) fn step(slider: &SliderContent, direction: f32, page: bool) -> f32 {
    let step = if page { PAGE_STEP } else { ARROW_STEP };
    let t = (normalized(slider) + direction * step).clamp(0.0, 1.0);
    absolute(t, &slider.range, slider.logarithmic)
}

pub(crate) fn range_step(range: &RangeSliderContent, direction: f32, page: bool) -> (f32, f32) {
    let (minimum, maximum) = (*range.range.start(), *range.range.end());
    let span = (maximum - minimum).max(1.0e-6);
    let step = span * if page { PAGE_STEP } else { ARROW_STEP };
    let epsilon = 1.0e-4 * span.max(1.0);
    if direction < 0.0 {
        let start = (range.start - step).max(minimum);
        if start < range.start {
            (start, range.end)
        } else {
            (range.start, (range.end - step).max(range.start + epsilon))
        }
    } else {
        let end = (range.end + step).min(maximum);
        if end > range.end {
            (range.start, end)
        } else {
            ((range.start + step).min(range.end - epsilon), range.end)
        }
    }
}

pub(crate) fn drag_step(drag: &DragValueContent, direction: f32, page: bool) -> f32 {
    let scale = 10f32.powi(-(drag.decimals as i32));
    let multiplier = if page { 10.0 } else { 1.0 };
    drag.value + direction * scale * multiplier
}

pub(crate) fn value_slider<A>(node: &Node<A>, pressed: bool) -> Option<(Motion, (f32, f32))> {
    let Content::Slider(slider) = &node.content else {
        return None;
    };
    let target = if pressed {
        node.runtime.drag_value
    } else {
        normalized(slider)
    };
    Some((Motion::INSTANT, (target, 0.0)))
}

pub(crate) fn value_range<A>(node: &Node<A>, pressed: bool) -> Option<(Motion, (f32, f32))> {
    let Content::RangeSlider(range) = &node.content else {
        return None;
    };
    let target = if pressed {
        (node.runtime.drag_value, node.runtime.drag_extent)
    } else {
        range_normalized(range)
    };
    Some((Motion::INSTANT, target))
}

pub(super) fn paint_slider(
    slider: &SliderContent,
    runtime: &Runtime,
    painter: &mut Painter,
    info: &PaintInfo<'_>,
) {
    let theme = info.theme;
    let palette = theme.palette;
    let metrics = theme.metrics;
    let caption = TextStyle::new(theme.label_font(), palette.on_surface_variant);
    let label_width = slider.label.as_ref().map_or(0.0, |label| {
        painter.measure(label, caption).x.clamp(58.0, 92.0) + 8.0
    });
    let readout_width = slider.readout.as_ref().map_or(0.0, |readout| {
        let style =
            TextStyle::new(theme.font(Level::Monospace), palette.on_surface).aligned(Align::End);
        painter.measure(readout, style).x.max(38.0) + 8.0
    });
    let rect = info.rect;
    let hit = Rect::from_min_max(
        Vec2::new(rect.min.x + label_width, rect.center().y - 12.0),
        Vec2::new(rect.max.x - readout_width, rect.center().y + 12.0),
    );
    let track_h = metrics.slider_track;
    let bar = Rect::from_center_size(hit.center(), Vec2::new(hit.width(), track_h));
    let position = runtime.value.value.clamp(0.0, 1.0);
    let engaged = info.engaged;
    let center = Vec2::new(bar.min.x + bar.width() * position, bar.center().y);
    let handle_w = metrics.slider_handle_width + engaged * 1.2;
    let handle_h = metrics.slider_handle_height + engaged * 2.5;
    let handle_rect = Rect::from_center_size(center, Vec2::new(handle_w, handle_h));
    if let Some(label) = &slider.label {
        painter.text_in(
            Rect::from_min_max(
                Vec2::new(rect.min.x, rect.min.y),
                Vec2::new(rect.min.x + label_width - 6.0, rect.max.y),
            ),
            label,
            TextStyle::new(caption.font, caption.color).truncating(),
            Align::Center,
        );
    }
    painter.rect(bar, Corners::ZERO, palette.outline_variant);
    painter.rect(
        Rect::from_min_max(bar.min, Vec2::new(center.x, bar.max.y)),
        Corners::ZERO,
        palette.on_surface_variant,
    );
    if bar.width() >= 80.0 {
        for index in 0..=10 {
            let x = bar.min.x + bar.width() * index as f32 / 10.0;
            let height = if index % 5 == 0 { 4.0 } else { 2.0 };
            painter.rect(
                Rect::from_min_size(Vec2::new(x - 0.5, bar.max.y + 2.0), Vec2::new(1.0, height)),
                Corners::ZERO,
                palette.outline.with_alpha(0.65),
            );
        }
    }
    if let Some(readout) = &slider.readout {
        painter.text_in(
            Rect::from_min_max(
                Vec2::new(rect.max.x - readout_width + 4.0, rect.min.y),
                rect.max,
            ),
            readout,
            TextStyle::new(theme.font(Level::Monospace), palette.on_surface).aligned(Align::End),
            Align::Center,
        );
    }
    painter.rect(
        handle_rect,
        Corners::all(0.8),
        palette.on_surface.lerp(palette.primary, engaged),
    );
}

pub(super) fn paint_range(
    range: &RangeSliderContent,
    runtime: &Runtime,
    painter: &mut Painter,
    info: &PaintInfo<'_>,
) {
    let palette = info.theme.palette;
    let rect = info.rect;
    let bar = Rect::from_center_size(
        Vec2::new(rect.center().x, rect.max.y - RANGE_HANDLE),
        Vec2::new(rect.width() - 2.0 * RANGE_EDGE, RANGE_BAR),
    );
    let low_t = runtime.value.value.clamp(0.0, 1.0);
    let high_t = runtime.extent.value.clamp(0.0, 1.0);
    let low_x = bar.min.x + bar.width() * low_t;
    let high_x = bar.min.x + bar.width() * high_t;
    let signal = range.gradient.last().copied().unwrap_or(palette.on_surface);
    if let Some(profile) = &range.histogram {
        let floor = bar.min.y - PROFILE_GAP;
        let plot = Rect::from_min_max(
            Vec2::new(bar.min.x, floor - PROFILE_HEIGHT),
            Vec2::new(bar.max.x, floor),
        );
        painter.rect(plot, Corners::ZERO, palette.surface_container_lowest);
        for i in 1..4 {
            let x = plot.min.x + i as f32 * plot.width() * 0.25;
            painter.segment(
                Vec2::new(x, plot.min.y),
                Vec2::new(x, floor),
                1.0,
                palette.outline_variant.with_alpha(0.5),
            );
        }
        profile.paint(
            painter,
            plot,
            low_t..=high_t,
            signal.lerp(Color::WHITE, 0.16),
            palette.outline_variant,
        );
        for x in [low_x, high_x] {
            painter.segment(
                Vec2::new(x, plot.min.y),
                Vec2::new(x, bar.min.y),
                1.0,
                palette.on_surface.with_alpha(0.8),
            );
        }
    }
    let engaged = info.engaged;
    let gap = info.theme.metrics.slider_gap;
    let outer_r = 1.0;
    let inner_r = 0.0;
    let left_end = (low_x - gap).clamp(bar.min.x, bar.max.x);
    if left_end > bar.min.x + 1.0 {
        painter.rect(
            Rect::from_min_max(bar.min, Vec2::new(left_end, bar.max.y)),
            Corners::left(outer_r, inner_r),
            palette.surface_container_highest,
        );
    }
    let right_start = (high_x + gap).clamp(bar.min.x, bar.max.x);
    if bar.max.x > right_start + 1.0 {
        painter.rect(
            Rect::from_min_max(Vec2::new(right_start, bar.min.y), bar.max),
            Corners::right(outer_r, inner_r),
            palette.surface_container_highest,
        );
    }
    let active_min = (low_x + gap).clamp(bar.min.x, bar.max.x);
    let active_max = (high_x - gap).clamp(active_min, bar.max.x);
    if active_max > active_min + 1.0 {
        let active_bar = Rect::from_min_max(
            Vec2::new(active_min, bar.min.y),
            Vec2::new(active_max, bar.max.y),
        );
        if range.gradient.len() > 1 {
            let clip = painter.clip();
            painter.push_clip(active_bar, Corners::all(inner_r));
            let segments = range.gradient.len();
            for (index, color) in range.gradient.iter().enumerate() {
                let left = active_bar.min.x + active_bar.width() * index as f32 / segments as f32;
                let right =
                    active_bar.min.x + active_bar.width() * (index + 1) as f32 / segments as f32;
                painter.rect(
                    Rect::from_min_max(
                        Vec2::new(left, active_bar.min.y),
                        Vec2::new(right + 0.6, active_bar.max.y),
                    ),
                    Corners::ZERO,
                    *color,
                );
            }
            painter.pop_clip(clip);
        } else {
            painter.rect(active_bar, Corners::all(inner_r), palette.primary);
        }
    }
    let handle_color = palette.on_surface.lerp(signal, 0.6 * engaged);
    let handle_size = Vec2::new(3.0 + engaged, 15.0 + engaged * 2.0);
    for x in [low_x, high_x] {
        let handle = Rect::from_center_size(Vec2::new(x, bar.center().y), handle_size);
        painter.rect(handle, Corners::all(0.8), handle_color);
    }
}

impl HistogramProfile {
    pub fn paint(
        &self,
        painter: &mut Painter,
        bar: Rect,
        window: RangeInclusive<f32>,
        inside: Color,
        outside: Color,
    ) {
        let peak = self.peak();
        if peak == 0 {
            return;
        }
        let bins = self.bins();
        let floor = bar.max.y;
        let span = bar.height();
        let width = bar.width() / bins.len() as f32;
        for (index, count) in bins.iter().enumerate() {
            if *count == 0 {
                continue;
            }
            let height = span * (*count as f32 / peak as f32).sqrt();
            let left = bar.min.x + width * index as f32;
            let right = (left + width + 0.5).min(bar.max.x);
            if right <= left {
                continue;
            }
            let middle = (index as f32 + 0.5) / bins.len() as f32;
            let color = if window.contains(&middle) {
                inside
            } else {
                outside
            };
            painter.gradient(
                Rect::from_min_max(Vec2::new(left, floor - height), Vec2::new(right, floor)),
                Corners::ZERO,
                color,
                color.with_alpha(color.alpha * 0.39),
            );
        }
    }
}

pub(super) fn paint_drag(drag: &DragValueContent, painter: &mut Painter, info: &PaintInfo<'_>) {
    let state = if info.press > 0.5 {
        crate::style::State::Pressed
    } else if info.hover > 0.5 {
        crate::style::State::Hover
    } else {
        crate::style::State::Rest
    };
    let look = info.theme.surface(Role::Field, state);
    painter.surface(info.rect, look);
    let text = format!("{:.*}", drag.decimals, drag.value);
    painter.text_in(
        info.rect.shrink2(Vec2::new(8.0, 0.0)),
        &text,
        TextStyle::new(drag.font, look.text).aligned(Align::End),
        Align::Center,
    );
}

pub(super) fn paint_progress(
    progress: &ProgressContent,
    painter: &mut Painter,
    info: &PaintInfo<'_>,
) {
    let palette = info.theme.palette;
    let rect = info.rect;
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), 3.0));
    let width = track.width() * progress.fraction.clamp(0.0, 1.0);
    painter.rect(track, Corners::ZERO, palette.outline_variant);
    painter.rect(
        Rect::from_min_size(track.min, Vec2::new(width, track.height())),
        Corners::ZERO,
        palette.primary,
    );
}

pub(super) fn paint_gradient_bar(
    bar: &GradientBarContent,
    painter: &mut Painter,
    info: &PaintInfo<'_>,
) {
    if bar.colors.len() < 2 {
        return;
    }
    let rect = info.rect;
    let clip = painter.clip();
    painter.push_clip(rect, bar.radius);
    let segments = bar.colors.len();
    for (index, color) in bar.colors.iter().enumerate() {
        let left = rect.min.x + rect.width() * index as f32 / segments as f32;
        let right = rect.min.x + rect.width() * (index + 1) as f32 / segments as f32;
        painter.rect(
            Rect::from_min_max(
                Vec2::new(left, rect.min.y),
                Vec2::new(right + 0.6, rect.max.y),
            ),
            Corners::ZERO,
            *color,
        );
    }
    painter.pop_clip(clip);
}
