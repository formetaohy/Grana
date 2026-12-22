use glam::Vec2;
use grana_canvas::{
    Align, Border, Color, Corners, Fill, Mark, Painter, Recorder, Rect, TextStyle, Theme, TypeStyle,
};
use grana_core::Space;

use crate::{Figure, LegendItem, LegendKind, PanelKind};

pub const WIDTH: u32 = 1600;

const MARGIN: f32 = 48.0;
const GAP: f32 = 24.0;
const ASPECT: f32 = 1.6;
const TITLE_HEIGHT: f32 = 52.0;
const CAPTION_HEIGHT: f32 = 42.0;
const CAPTION_GAP: f32 = 8.0;
const LEGEND_HEADER: f32 = 34.0;
const LEGEND_ROW: f32 = 38.0;
const SCALE_TARGET: f32 = 100.0;
const SCALE_MARGIN: f32 = 14.0;
const SCALE_HEIGHT: f32 = 24.0;

pub struct Slot {
    pub body: Rect,
    pub caption: Rect,
}

pub struct Layout {
    pub size: [u32; 2],
    pub title: Option<Rect>,
    pub panels: Vec<Slot>,
    pub legend: Option<Rect>,
}

pub enum Content<'a> {
    View {
        image: &'a grana_graphics::Raster,
        world_per_point: f32,
        space: Space,
    },
    Chart(&'a grana_chart::Page),
    Recorded(&'a grana_page::Recorded),
    Note,
    Unavailable(&'a str),
}

fn place_marks(
    page: &mut grana_graphics::vector::Page,
    slot: &Slot,
    marks: &[grana_canvas::Mark],
    [width, height]: [u32; 2],
) -> Result<(), grana_base::fault::Fault> {
    let scale = (slot.body.width() / width as f32).min(slot.body.height() / height as f32);
    let offset = [
        slot.body.min.x + (slot.body.width() - width as f32 * scale) * 0.5,
        slot.body.min.y + (slot.body.height() - height as f32 * scale) * 0.5,
    ];
    let placed = grana_page::placed(marks, offset, scale);
    grana_page::push(page, &placed)
}

pub fn panel_size(figure: &Figure) -> [u32; 2] {
    let columns = f32::from(figure.columns.clamp(1, crate::MAX_COLUMNS));
    let available = WIDTH as f32 - 2.0 * MARGIN - (columns - 1.0) * GAP;
    let width = (available / columns).floor().max(1.0) as u32;
    let height = ((width as f32 / ASPECT).round().max(1.0)) as u32;
    [width, height]
}

pub fn layout(figure: &Figure, legends: &[LegendItem]) -> Layout {
    let columns = usize::from(figure.columns.clamp(1, crate::MAX_COLUMNS));
    let body = panel_size(figure);
    let body_size = Vec2::new(body[0] as f32, body[1] as f32);
    let mut top = MARGIN;
    let title = (!figure.title.trim().is_empty()).then(|| {
        let rect = Rect::from_min_size(
            Vec2::new(MARGIN, top),
            Vec2::new(WIDTH as f32 - 2.0 * MARGIN, TITLE_HEIGHT),
        );
        top += TITLE_HEIGHT + GAP;
        rect
    });
    let mut panels = Vec::with_capacity(figure.panels.len());
    let rows = figure.panels.len().div_ceil(columns);
    for row in 0..rows {
        let start = row * columns;
        let end = (start + columns).min(figure.panels.len());
        for index in start..end {
            let column = index - start;
            let origin = Vec2::new(MARGIN + column as f32 * (body_size.x + GAP), top);
            let body = Rect::from_min_size(origin, body_size);
            let caption = Rect::from_min_size(
                Vec2::new(body.min.x, body.max.y + CAPTION_GAP),
                Vec2::new(body_size.x, CAPTION_HEIGHT - CAPTION_GAP),
            );
            panels.push(Slot { body, caption });
        }
        top += body_size.y + CAPTION_HEIGHT + GAP;
    }
    let legend = (figure.legend.enabled && !legends.is_empty()).then(|| {
        let height = LEGEND_HEADER + legends.len() as f32 * LEGEND_ROW;
        let rect = Rect::from_min_size(
            Vec2::new(MARGIN, top),
            Vec2::new(WIDTH as f32 - 2.0 * MARGIN, height),
        );
        top += height + GAP;
        rect
    });
    let height = (top - GAP + MARGIN).round().max(MARGIN * 2.0) as u32;
    Layout {
        size: [WIDTH, height],
        title,
        panels,
        legend,
    }
}

pub fn page(
    figure: &Figure,
    contents: &[Content<'_>],
    legends: &[LegendItem],
) -> Result<grana_graphics::vector::Page, grana_base::fault::Fault> {
    assert_eq!(
        contents.len(),
        figure.panels.len(),
        "a figure draws one content for its every panel"
    );
    let layout = layout(figure, legends);
    let theme = Theme::dark();
    let palette = theme.palette;
    let full = Rect::from_min_size(
        Vec2::ZERO,
        Vec2::new(layout.size[0] as f32, layout.size[1] as f32),
    );
    let background = [Mark::Rect {
        rect: full,
        corners: Corners::ZERO,
        color: palette.surface_dim(),
        clip: Rect::ZERO,
    }];
    let mut page = grana_page::canvas(layout.size, &background)?;
    for (slot, content) in layout.panels.iter().zip(contents) {
        match content {
            Content::View { image, .. } => {
                let rect = grana_graphics::vector::Rect::new(
                    slot.body.min.to_array(),
                    slot.body.max.to_array(),
                );
                page.push_picture(grana_graphics::vector::Picture::new(
                    grana_graphics::vector::Image::new(image.size(), image.pixels().to_vec()),
                    rect,
                ));
            }
            Content::Chart(chart) => {
                let marks = chart.marks();
                let [width, height] = chart.size();
                place_marks(&mut page, slot, &marks, [width, height])?;
            }
            Content::Recorded(recorded) => {
                let marks = recorded.marks();
                let [width, height] = recorded.size();
                place_marks(&mut page, slot, marks, [width, height])?;
            }
            Content::Note | Content::Unavailable(_) => {}
        }
    }
    let scale = shared_scale(figure, contents);
    let mut recorder = Recorder::new(theme);
    let marks = recorder.marks(full.size(), |painter: &mut Painter| {
        if let Some(rect) = layout.title {
            painter.text_in(
                rect,
                figure.title.trim(),
                TextStyle::new(TypeStyle::new(26.0, 600.0, 34.0), palette.on_surface())
                    .truncating(),
                Align::Center,
            );
        }
        for (index, (slot, content)) in layout.panels.iter().zip(contents).enumerate() {
            draw_panel(painter, &theme, figure, index, slot, content, scale);
        }
        if let Some(rect) = layout.legend {
            draw_legend(painter, &theme, rect, legends);
        }
    });
    grana_page::push(&mut page, &marks)?;
    Ok(page)
}

fn draw_panel(
    painter: &mut Painter,
    theme: &Theme,
    figure: &Figure,
    index: usize,
    slot: &Slot,
    content: &Content<'_>,
    scale: Option<f32>,
) {
    let palette = theme.palette;
    let outline = palette.outline_variant().with_alpha(0.45);
    let body = slot.body;
    match content {
        Content::View {
            world_per_point,
            space,
            ..
        } => {
            painter.outlined(
                body,
                Corners::all(8.0),
                Fill::None,
                Border {
                    width: 1.0,
                    color: outline,
                },
            );
            if figure.scale.enabled
                && let Some(length) = scale
            {
                draw_scale_bar(painter, body, *world_per_point, length, *space);
            }
        }
        Content::Chart(_) | Content::Recorded(_) => {
            painter.outlined(
                body,
                Corners::all(8.0),
                Fill::None,
                Border {
                    width: 1.0,
                    color: outline,
                },
            );
        }
        Content::Note => {
            painter.outlined(
                body,
                Corners::all(8.0),
                Fill::Solid(palette.surface_container_low()),
                Border {
                    width: 1.0,
                    color: outline,
                },
            );
            if let PanelKind::Note { text } = &figure.panels[index].kind {
                painter.text_in(
                    body.shrink(18.0),
                    text.trim(),
                    TextStyle::new(TypeStyle::new(13.5, 400.0, 19.5), palette.on_surface())
                        .wrapping(),
                    Align::Start,
                );
            }
        }
        Content::Unavailable(message) => {
            painter.outlined(
                body,
                Corners::all(8.0),
                Fill::Solid(palette.surface_container_low()),
                Border {
                    width: 1.0,
                    color: outline,
                },
            );
            painter.text_in(
                body.shrink(16.0),
                message,
                TextStyle::new(
                    TypeStyle::new(12.5, 500.0, 18.0),
                    palette.on_surface_variant(),
                )
                .aligned(Align::Center)
                .wrapping(),
                Align::Center,
            );
        }
    }
    let caption = slot.caption;
    let letter = panel_letter(index);
    let letter_style = TextStyle::new(TypeStyle::new(13.0, 700.0, 18.0), palette.primary());
    let letter_rect = Rect::from_min_size(caption.min, Vec2::new(24.0, caption.height()));
    painter.text_in(letter_rect, &letter, letter_style, Align::Center);
    let title = figure.panels[index].title.trim();
    if !title.is_empty() {
        let title_rect =
            Rect::from_min_max(Vec2::new(caption.min.x + 24.0, caption.min.y), caption.max);
        painter.text_in(
            title_rect,
            title,
            TextStyle::new(TypeStyle::new(12.5, 500.0, 18.0), palette.on_surface()).truncating(),
            Align::Center,
        );
    }
}

pub fn panel_letter(index: usize) -> String {
    let mut value = index;
    let mut letters = Vec::new();
    loop {
        letters.push(b'A' + (value % 26) as u8);
        if value < 26 {
            break;
        }
        value = value / 26 - 1;
    }
    letters.reverse();
    String::from_utf8(letters).expect("panel letters are ascii")
}

fn shared_scale(figure: &Figure, contents: &[Content<'_>]) -> Option<f32> {
    if !figure.scale.enabled {
        return None;
    }
    if let Some(length) = figure.scale.length {
        return Some(length);
    }
    let mut smallest = f32::INFINITY;
    for content in contents {
        if let Content::View {
            world_per_point, ..
        } = content
            && world_per_point.is_finite()
            && *world_per_point > 0.0
        {
            smallest = smallest.min(*world_per_point);
        }
    }
    smallest
        .is_finite()
        .then(|| nice_length(SCALE_TARGET * smallest))
}

pub(crate) fn draw_scale_bar(
    painter: &mut Painter,
    body: Rect,
    world_per_point: f32,
    length: f32,
    space: Space,
) {
    if !(world_per_point.is_finite() && world_per_point > 0.0 && length.is_finite() && length > 0.0)
    {
        return;
    }
    let points = length / world_per_point;
    if !(points.is_finite() && points >= 8.0) {
        return;
    }
    let label = format_length(length, space);
    let style = TextStyle::new(
        TypeStyle::new(12.0, 500.0, 16.0),
        Color::rgba(1.0, 1.0, 1.0, 0.92),
    );
    let label_width = painter.measure(&label, style).x;
    let width = points + label_width + 34.0;
    if width > body.width() - 2.0 * SCALE_MARGIN {
        return;
    }
    let left = body.min.x + SCALE_MARGIN;
    let bottom = body.max.y - SCALE_MARGIN;
    let pill = Rect::from_min_size(
        Vec2::new(left, bottom - SCALE_HEIGHT),
        Vec2::new(width, SCALE_HEIGHT),
    );
    painter.outlined(
        pill,
        Corners::capsule(),
        Fill::Solid(Color::black_alpha(0.55)),
        Border {
            width: 1.0,
            color: Color::white_alpha(0.14),
        },
    );
    let line_y = bottom - 8.0;
    let bar_left = left + 12.0;
    let bar_right = bar_left + points;
    let color = Color::rgba(1.0, 1.0, 1.0, 0.94);
    painter.segment(
        Vec2::new(bar_left, line_y),
        Vec2::new(bar_right, line_y),
        1.8,
        color,
    );
    painter.segment(
        Vec2::new(bar_left, line_y - 4.0),
        Vec2::new(bar_left, line_y + 4.0),
        1.8,
        color,
    );
    painter.segment(
        Vec2::new(bar_right, line_y - 4.0),
        Vec2::new(bar_right, line_y + 4.0),
        1.8,
        color,
    );
    let label_rect = Rect::from_min_size(
        Vec2::new(bar_right + 8.0, bottom - SCALE_HEIGHT),
        Vec2::new(label_width + 4.0, SCALE_HEIGHT),
    );
    painter.text_in(label_rect, &label, style, Align::Center);
}

pub(crate) fn nice_length(target: f32) -> f32 {
    let exponent = target.max(1.0e-9).log10().floor();
    let scale = 10.0f32.powf(exponent);
    let fraction = target / scale;
    let factor = if fraction >= 5.0 {
        5.0
    } else if fraction >= 2.0 {
        2.0
    } else {
        1.0
    };
    factor * scale
}

pub(crate) fn format_length(length: f32, space: Space) -> String {
    let unit = grana_measure::Unit::length(space).suffix();
    if length >= 10.0 {
        format!("{length:.0} {unit}")
    } else if length >= 1.0 {
        format!("{length:.1} {unit}")
    } else {
        format!("{length:.3} {unit}")
    }
}

pub(crate) fn draw_legend(
    painter: &mut Painter,
    theme: &Theme,
    rect: Rect,
    legends: &[LegendItem],
) {
    let palette = theme.palette;
    painter.text_in(
        Rect::from_min_size(rect.min, Vec2::new(rect.width(), LEGEND_HEADER - 6.0)),
        "Legend",
        TextStyle::new(
            TypeStyle::new(14.0, 600.0, 20.0),
            palette.on_surface_variant(),
        ),
        Align::Center,
    );
    let title_width = 320.0_f32.min(rect.width() * 0.32);
    for (index, item) in legends.iter().enumerate() {
        let top = rect.min.y + LEGEND_HEADER + index as f32 * LEGEND_ROW;
        let row = Rect::from_min_size(
            Vec2::new(rect.min.x, top),
            Vec2::new(rect.width(), LEGEND_ROW),
        );
        painter.text_in(
            Rect::from_min_size(row.min, Vec2::new(title_width, 22.0)),
            &item.title,
            TextStyle::new(TypeStyle::new(12.5, 500.0, 18.0), palette.on_surface()).truncating(),
            Align::Center,
        );
        let start = row.min.x + title_width;
        let right = row.max.x;
        match &item.kind {
            LegendKind::Swatches { colors } => {
                let mut x = start;
                for color in colors {
                    if x + 12.0 > right {
                        break;
                    }
                    painter.rect(
                        Rect::from_min_size(Vec2::new(x, top + 5.0), Vec2::splat(12.0)),
                        Corners::all(3.0),
                        Color::rgb(color[0], color[1], color[2]),
                    );
                    x += 18.0;
                }
            }
            LegendKind::Categories { entries } => {
                let style = TextStyle::new(
                    TypeStyle::new(12.0, 400.0, 16.0),
                    palette.on_surface_variant(),
                );
                let mut x = start;
                for (label, color) in entries {
                    if x + 16.0 > right {
                        break;
                    }
                    painter.rect(
                        Rect::from_min_size(Vec2::new(x, top + 5.0), Vec2::splat(11.0)),
                        Corners::all(3.0),
                        Color::rgb(color[0], color[1], color[2]),
                    );
                    let room = right - x - 18.0;
                    if room <= 12.0 {
                        break;
                    }
                    let truncated = truncate(label, 14);
                    painter.text_in(
                        Rect::from_min_size(
                            Vec2::new(x + 16.0, top),
                            Vec2::new(room.min(160.0), 22.0),
                        ),
                        &truncated,
                        style,
                        Align::Center,
                    );
                    let width = painter.measure(&truncated, style).x;
                    x += 16.0 + width + 14.0;
                }
            }
            LegendKind::Ramp { colors, low, high } => {
                let bar_width = 180.0_f32.min((right - start - 8.0).max(40.0));
                if !colors.is_empty() && start + bar_width <= right {
                    let step = bar_width / colors.len() as f32;
                    for (slot, color) in colors.iter().enumerate() {
                        painter.rect(
                            Rect::from_min_size(
                                Vec2::new(start + slot as f32 * step, top + 2.0),
                                Vec2::new(step + 0.5, 9.0),
                            ),
                            Corners::ZERO,
                            Color::rgb(color[0], color[1], color[2]),
                        );
                    }
                    let style = TextStyle::new(
                        TypeStyle::new(11.0, 400.0, 14.0),
                        palette.on_surface_variant(),
                    );
                    painter.text_in(
                        Rect::from_min_size(
                            Vec2::new(start, top + 13.0),
                            Vec2::new(bar_width, 16.0),
                        ),
                        low,
                        style,
                        Align::Center,
                    );
                    painter.text_in(
                        Rect::from_min_size(
                            Vec2::new(start, top + 13.0),
                            Vec2::new(bar_width, 16.0),
                        ),
                        high,
                        style.aligned(Align::End),
                        Align::Center,
                    );
                }
            }
        }
    }
}

fn truncate(text: &str, limit: usize) -> String {
    let mut characters = text.chars();
    let prefix = characters.by_ref().take(limit).collect::<String>();
    if characters.next().is_some() {
        format!("{prefix}\u{2026}")
    } else {
        prefix
    }
}
