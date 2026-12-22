use std::sync::Arc;

use glam::{Vec2, Vec3};
use grana_canvas::{
    Align, Color, Corners, Fill, Painter, Rect, Text, TextLayout, TextStyle, TypeStyle,
};
use grana_core::{Anatomy, Directions, Space};
use grana_display::{CATEGORICAL, Camera, Palette};
use grana_measure::Unit;
use grana_scene::{ObjectKind, Scene};

use crate::annotate::value;

const BAR: Color = Color::rgba(1.0, 1.0, 1.0, 0.90);
const LABEL: Color = Color::rgba(1.0, 1.0, 1.0, 0.82);
const SCALE_TARGET: f32 = 104.0;
const LEGEND_WIDTH: f32 = 176.0;
const LEGEND_BAR_WIDTH: f32 = 7.0;
const LEGEND_BAR_HEIGHT: f32 = 72.0;
const LEGEND_MARGIN: f32 = 14.0;
const LEGEND_SAMPLES: usize = 48;
const LEGEND_SWATCH: f32 = 12.0;
const LEGEND_SWATCH_GAP: f32 = 4.0;
const CAPTION_WIDTH: f32 = 340.0;
const CAPTION_MARGIN: f32 = 16.0;
const CAPTION_TITLE: Color = Color::rgba(1.0, 1.0, 1.0, 0.95);
const CAPTION_DETAIL: Color = Color::rgba(1.0, 1.0, 1.0, 0.60);
const CAPTION_LINE: Color = Color::rgba(1.0, 1.0, 1.0, 0.82);
const AXIS: [Color; 3] = [
    Color::rgba(1.00, 0.42, 0.42, 0.95),
    Color::rgba(0.44, 0.90, 0.52, 0.95),
    Color::rgba(0.46, 0.62, 1.00, 0.95),
];
const AXIS_NAMES: [&str; 3] = ["X", "Y", "Z"];
const AXIS_RADIUS: f32 = 19.0;
const AXIS_MARGIN: f32 = 36.0;

pub struct Legend {
    pub title: String,
    pub domain: LegendDomain,
}

pub struct CategoryEntry {
    pub label: String,
    pub color: [f32; 3],
}

pub enum LegendDomain {
    Scale {
        palette: Palette,
        reversed: bool,
        extent: (f32, f32),
        unit: Unit,
        decimals: u8,
    },
    Categorical {
        colors: Vec<[f32; 3]>,
    },
    Categories {
        entries: Vec<CategoryEntry>,
    },
}

impl LegendDomain {
    fn height(&self) -> f32 {
        match self {
            Self::Scale { .. } => LEGEND_BAR_HEIGHT,
            Self::Categorical { .. } => LEGEND_SWATCH,
            Self::Categories { entries } => (entries.len().max(1) as f32) * (LEGEND_SWATCH + 4.0),
        }
    }
}

pub struct Caption {
    pub title: String,
    pub detail: String,
    pub lines: Vec<String>,
}

pub(crate) struct Placed {
    title: Arc<TextLayout>,
    detail: Arc<TextLayout>,
    lines: Vec<Arc<TextLayout>>,
    width: f32,
    height: f32,
}

impl Placed {
    pub(crate) fn new(text: &mut Text, caption: &Caption, rect: Rect) -> Self {
        let title = text.layout(
            &caption.title,
            title_style().font,
            CAPTION_WIDTH,
            true,
            false,
            Align::Start,
        );
        let detail = text.layout(
            &caption.detail,
            detail_style().font,
            CAPTION_WIDTH,
            true,
            false,
            Align::Start,
        );
        let mut lines = caption
            .lines
            .iter()
            .map(|line| {
                text.layout(
                    line,
                    line_style().font,
                    CAPTION_WIDTH,
                    true,
                    false,
                    Align::Start,
                )
            })
            .collect::<Vec<_>>();
        let room = (rect.height() - CAPTION_MARGIN - 34.0).max(0.0);
        let mut height = height_of(&title, &detail, &lines);
        while !lines.is_empty() && height > room {
            lines.pop();
            height = height_of(&title, &detail, &lines);
        }
        let width = lines
            .iter()
            .fold(title.size.x.max(detail.size.x), |width, line| {
                width.max(line.size.x)
            });
        Self {
            title,
            detail,
            lines,
            width,
            height,
        }
    }
}

fn height_of(title: &TextLayout, detail: &TextLayout, lines: &[Arc<TextLayout>]) -> f32 {
    title.size.y
        + detail.size.y
        + lines.iter().map(|line| line.size.y).sum::<f32>()
        + 4.0
        + 9.0
        + lines.len() as f32 * 3.0
}

#[derive(Clone, Copy)]
pub(crate) struct Frame<'a> {
    pub(crate) backdrop: bool,
    pub(crate) scale: bool,
    pub(crate) directions: Option<Directions>,
    pub(crate) anatomy: Anatomy,
    pub(crate) camera: Option<&'a Camera>,
}

pub(crate) fn figure(
    painter: &mut Painter,
    rect: Rect,
    world_per_point: f32,
    space: Space,
    legends: &[Legend],
    caption: Option<&Placed>,
    frame: Frame<'_>,
) {
    if frame.scale {
        scale_bar(painter, rect, world_per_point, space, frame.backdrop);
    }
    paint_caption(painter, rect, caption, frame.backdrop);
    paint_legends(painter, rect, legends, frame.backdrop);
    paint_directions(painter, rect, frame.directions, frame.backdrop);
    if let Some(camera) = frame.camera
        && camera.slice().is_none()
        && !frame.anatomy.is_empty()
    {
        orientation(painter, rect, camera, frame.anatomy);
    }
}

fn paint_directions(
    painter: &mut Painter,
    rect: Rect,
    directions: Option<Directions>,
    backdrop: bool,
) {
    let Some(directions) = directions else {
        return;
    };
    if directions.is_empty() || rect.width() < 180.0 || rect.height() < 140.0 {
        return;
    }
    let style = TextStyle::new(TypeStyle::new(10.5, 600.0, 14.0), BAR);
    let margin = 14.0;
    let center = rect.center();
    let mut labels = Vec::new();
    if let Some(label) = directions.left {
        labels.push((label, Vec2::new(rect.min.x + margin, center.y)));
    }
    if let Some(label) = directions.right {
        labels.push((label, Vec2::new(rect.max.x - margin, center.y)));
    }
    if let Some(label) = directions.up {
        labels.push((label, Vec2::new(center.x, rect.min.y + margin)));
    }
    if let Some(label) = directions.down {
        labels.push((label, Vec2::new(center.x, rect.max.y - margin)));
    }
    for (index, (text, anchor)) in labels.into_iter().enumerate() {
        let size = painter.measure(text, style);
        let origin = match index {
            0 => anchor,
            1 => anchor - Vec2::new(size.x, size.y * 0.5),
            2 => anchor - Vec2::new(size.x * 0.5, 0.0),
            _ => anchor - Vec2::new(size.x * 0.5, size.y),
        };
        if backdrop {
            painter.rect(
                Rect::from_min_size(
                    origin - Vec2::new(4.0, 2.0),
                    Vec2::new(size.x + 8.0, size.y + 4.0),
                ),
                Corners::all(3.0),
                Color::black_alpha(0.42),
            );
        }
        painter.text_at(origin, text, style);
    }
}

pub fn caption(scene: &Scene, time: u32) -> Caption {
    let frames = scene.frame_count();
    let detail = if frames > 1 {
        let seconds = time as f32 * scene.dataset.frame_interval();
        crate::annotate::copy::frame_of(time + 1, frames, seconds)
    } else {
        crate::annotate::copy::single_frame().to_string()
    };
    let lines = scene
        .objects
        .iter()
        .filter(|set| scene.shown(set) && set.detected() > 0)
        .map(|set| {
            let count = set.object_count(time);
            crate::annotate::copy::count(set.name(), count, noun(set.kind()))
        })
        .collect();
    Caption {
        title: scene.dataset.name().to_string(),
        detail,
        lines,
    }
}

fn paint_caption(painter: &mut Painter, rect: Rect, caption: Option<&Placed>, backdrop: bool) {
    let Some(placed) = caption else {
        return;
    };
    if rect.width() < 160.0 || rect.height() < 72.0 {
        return;
    }
    let origin = rect.min + Vec2::splat(CAPTION_MARGIN);
    if backdrop {
        let card = Rect::from_min_size(
            origin - Vec2::new(10.0, 8.0),
            Vec2::new(placed.width + 20.0, placed.height + 14.0),
        );
        painter.outlined(
            card,
            Corners::all(6.0),
            Fill::Solid(Color::black_alpha(0.45)),
            grana_canvas::Border {
                width: 0.5,
                color: Color::white_alpha(0.10),
            },
        );
    }
    let mut top = origin.y;
    painter.text(
        placed.title.as_ref(),
        Vec2::new(origin.x, top),
        CAPTION_TITLE,
    );
    top += placed.title.size.y + 2.0;
    painter.text(
        placed.detail.as_ref(),
        Vec2::new(origin.x, top),
        CAPTION_DETAIL,
    );
    top += placed.detail.size.y + 9.0;
    for line in &placed.lines {
        painter.text(line.as_ref(), Vec2::new(origin.x, top), CAPTION_LINE);
        top += line.size.y + 3.0;
    }
}

fn noun(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Spots => crate::annotate::copy::spots_noun(),
        ObjectKind::Surfaces => crate::annotate::copy::objects_noun(),
        ObjectKind::Filaments => crate::annotate::copy::filaments_noun(),
        ObjectKind::Cells => crate::annotate::copy::cells_noun(),
        ObjectKind::Spines => crate::annotate::copy::spines_noun(),
    }
}

pub fn legends(scene: &Scene) -> Result<Vec<Legend>, grana_base::fault::Fault> {
    let mut legends = Vec::new();
    for set in scene.objects.iter() {
        if !scene.shown(set) {
            continue;
        }
        if set.detected() > 0
            && let Some(key) = set.object_coloring().metric()
        {
            let Some(column) = scene
                .object_columns(set.id())?
                .into_iter()
                .find(|column| column.key() == key.key())
            else {
                continue;
            };
            let domain = if key.is_object() {
                let Some(colors) = scene.object_colors(set)? else {
                    continue;
                };
                LegendDomain::Categorical {
                    colors: colors.into_iter().take(CATEGORICAL.len()).collect(),
                }
            } else if let Some(categories) = column.categories() {
                LegendDomain::Categories {
                    entries: categories
                        .iter()
                        .enumerate()
                        .map(|(slot, label)| CategoryEntry {
                            label: label.clone(),
                            color: grana_display::categorical(slot),
                        })
                        .collect(),
                }
            } else {
                let Some(extent) = scene.object_extent(set)? else {
                    continue;
                };
                LegendDomain::Scale {
                    palette: set.object_coloring().palette(),
                    reversed: set.object_coloring().reversed(),
                    extent,
                    unit: column.unit(),
                    decimals: column.decimals(),
                }
            };
            legends.push(Legend {
                title: crate::annotate::copy::title(set.name(), &column_label(&column)),
                domain,
            });
        }
        if let Some(key) = set.track_coloring().metric()
            && set.track_visible()
            && let Some(column) = scene
                .track_columns(set.id())?
                .into_iter()
                .find(|column| column.key() == key.key())
        {
            let domain = if let Some(categories) = column.categories() {
                LegendDomain::Categories {
                    entries: categories
                        .iter()
                        .enumerate()
                        .map(|(slot, label)| CategoryEntry {
                            label: label.clone(),
                            color: grana_display::categorical(slot),
                        })
                        .collect(),
                }
            } else {
                let Some(extent) = scene.track_extent(set)? else {
                    continue;
                };
                LegendDomain::Scale {
                    palette: set.track_coloring().palette(),
                    reversed: set.track_coloring().reversed(),
                    extent,
                    unit: column.unit(),
                    decimals: column.decimals(),
                }
            };
            legends.push(Legend {
                title: crate::annotate::copy::track_title(set.name(), &column_label(&column)),
                domain,
            });
        }
    }
    Ok(legends)
}

fn column_label(column: &grana_measure::Column) -> String {
    grana_measure::copy::column(column.label())
}

fn caption_style() -> TextStyle {
    TextStyle::new(TypeStyle::new(11.0, 400.0, 14.0), LABEL)
}

fn title_style() -> TextStyle {
    TextStyle::new(TypeStyle::new(13.0, 600.0, 17.0), CAPTION_TITLE)
}

fn detail_style() -> TextStyle {
    TextStyle::new(TypeStyle::new(10.5, 400.0, 13.0), CAPTION_DETAIL)
}

fn line_style() -> TextStyle {
    TextStyle::new(TypeStyle::new(10.5, 400.0, 14.0), CAPTION_LINE)
}

fn scale_bar(
    painter: &mut Painter,
    rect: Rect,
    world_per_point: f32,
    space: Space,
    backdrop: bool,
) {
    let length = nice_length(SCALE_TARGET * world_per_point);
    let points = length / world_per_point;
    let left = rect.min.x + 14.0;
    let bottom = rect.max.y - 18.0;
    let color = BAR;
    let label = format_length(length, space);
    let style = caption_style();
    if backdrop {
        let width = painter.measure(&label, style).x;
        painter.rect(
            Rect::from_min_size(
                Vec2::new(left - 6.0, bottom - 10.0),
                Vec2::new(points + width + 19.0, 20.0),
            ),
            Corners::all(3.0),
            Color::black_alpha(0.56),
        );
    }
    painter.segment(
        Vec2::new(left, bottom),
        Vec2::new(left + points, bottom),
        1.5,
        color,
    );
    painter.segment(
        Vec2::new(left, bottom - 3.0),
        Vec2::new(left, bottom + 3.0),
        1.5,
        color,
    );
    painter.segment(
        Vec2::new(left + points, bottom - 3.0),
        Vec2::new(left + points, bottom + 3.0),
        1.5,
        color,
    );
    painter.text_at(Vec2::new(left + points + 7.0, bottom - 7.0), &label, style);
}

fn orientation(painter: &mut Painter, rect: Rect, camera: &Camera, anatomy: Anatomy) {
    if rect.width() < 240.0 || rect.height() < 200.0 {
        return;
    }
    let center = Vec2::new(rect.max.x - AXIS_MARGIN, rect.max.y - AXIS_MARGIN);
    let right = camera.right();
    let up = camera.up();
    let forward = camera.forward();
    let mut painted = 0usize;
    for (index, axis) in anatomy.axes().enumerate() {
        painted += 1;
        let direction = Vec2::new(axis.direction().dot(right), -axis.direction().dot(up));
        let behind = axis.direction().dot(forward) > 0.0;
        let tint = AXIS[index % AXIS.len()].with_alpha(if behind { 0.32 } else { 0.95 });
        for (label, sign, alpha) in [(axis.positive(), 1.0, 1.0), (axis.negative(), -1.0, 0.55)] {
            let color = tint.with_alpha(tint.alpha * alpha);
            let tip = center + direction * (sign * AXIS_RADIUS);
            painter.segment(center, tip, 1.6, color);
            painter.text_at(
                tip + direction * (sign * 5.0) - Vec2::new(3.0, 5.5),
                label,
                TextStyle::new(TypeStyle::new(10.5, 600.0, 13.0), color),
            );
        }
    }
    if painted > 0 {
        return;
    }
    for (index, axis) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().enumerate() {
        let direction = Vec2::new(axis.dot(right), -axis.dot(up));
        let behind = axis.dot(forward) > 0.0;
        let tint = AXIS[index].with_alpha(if behind { 0.32 } else { 0.95 });
        let tip = center + direction * AXIS_RADIUS;
        painter.segment(center, tip, 1.6, tint);
        let style = TextStyle::new(TypeStyle::new(10.5, 600.0, 13.0), tint);
        painter.text_at(
            tip + direction * 5.0 - Vec2::new(3.0, 5.5),
            AXIS_NAMES[index],
            style,
        );
    }
}

fn paint_legends(painter: &mut Painter, rect: Rect, legends: &[Legend], backdrop: bool) {
    if legends.is_empty() || rect.width() < 320.0 || rect.height() < 240.0 {
        return;
    }
    let left = rect.max.x - LEGEND_MARGIN - LEGEND_WIDTH;
    let mut title_top = rect.min.y + 48.0;
    for legend in legends {
        let body_top = title_top + 15.0;
        let body_bottom = body_top + legend.domain.height();
        if body_bottom + 10.0 > rect.max.y {
            break;
        }
        let card = Rect::from_min_max(
            Vec2::new(left - 10.0, title_top - 8.0),
            Vec2::new(left + LEGEND_WIDTH, body_bottom + 8.0),
        );
        if backdrop {
            painter.outlined(
                card,
                Corners::all(10.0),
                Fill::Solid(Color::black_alpha(0.42)),
                grana_canvas::Border {
                    width: 1.0,
                    color: Color::white_alpha(0.12),
                },
            );
        }
        painter.text_at(
            Vec2::new(left + 2.0, title_top),
            &truncated(&legend.title),
            caption_style(),
        );
        match &legend.domain {
            LegendDomain::Scale {
                palette,
                reversed,
                extent,
                unit,
                decimals,
            } => {
                paint_scale(painter, left, body_top, body_bottom, *palette, *reversed);
                paint_ticks(
                    painter,
                    left,
                    body_top,
                    body_bottom,
                    *extent,
                    *unit,
                    *decimals,
                );
            }
            LegendDomain::Categorical { colors } => {
                paint_swatches(painter, left, body_top, colors);
            }
            LegendDomain::Categories { entries } => {
                paint_categories(painter, left, body_top, entries);
            }
        }
        title_top = body_bottom + 30.0;
    }
}

fn paint_scale(
    painter: &mut Painter,
    left: f32,
    bar_top: f32,
    bar_bottom: f32,
    palette: Palette,
    reversed: bool,
) {
    let step = (bar_bottom - bar_top) / LEGEND_SAMPLES as f32;
    for index in 0..LEGEND_SAMPLES {
        let position = (index as f32 + 0.5) / LEGEND_SAMPLES as f32;
        let position = if reversed { 1.0 - position } else { position };
        let [red, green, blue] = palette.sample(position);
        let bottom = bar_bottom - index as f32 * step;
        painter.rect(
            Rect::from_min_max(
                Vec2::new(left + 2.0, bottom - step),
                Vec2::new(left + 2.0 + LEGEND_BAR_WIDTH, bottom + 0.5),
            ),
            Corners::ZERO,
            Color::rgb(red, green, blue),
        );
    }
}

fn paint_ticks(
    painter: &mut Painter,
    left: f32,
    bar_top: f32,
    bar_bottom: f32,
    extent: (f32, f32),
    unit: Unit,
    decimals: u8,
) {
    let (minimum, maximum) = extent;
    let text_left = left + LEGEND_BAR_WIDTH + 10.0;
    for (align, offset, amount) in [
        (Align::Start, 0.0, maximum),
        (Align::Center, 0.5, 0.5 * (minimum + maximum)),
        (Align::End, 1.0, minimum),
    ] {
        let height = 14.0;
        let top = bar_top + (bar_bottom - bar_top - height) * offset;
        painter.text_at(
            Vec2::new(text_left, top + 1.0),
            &value(amount, unit, decimals),
            TextStyle::new(TypeStyle::new(10.5, 400.0, 14.0), LABEL).aligned(align),
        );
    }
}

fn paint_categories(painter: &mut Painter, left: f32, top: f32, entries: &[CategoryEntry]) {
    for (index, entry) in entries.iter().enumerate() {
        let y = top + index as f32 * (LEGEND_SWATCH + 4.0);
        let [red, green, blue] = entry.color;
        painter.rect(
            Rect::from_min_max(
                Vec2::new(left + 2.0, y),
                Vec2::new(left + 2.0 + LEGEND_SWATCH, y + LEGEND_SWATCH),
            ),
            Corners::all(3.0),
            Color::rgb(red, green, blue),
        );
        painter.text_at(
            Vec2::new(left + 2.0 + LEGEND_SWATCH + 6.0, y),
            &truncated(&entry.label),
            TextStyle::new(TypeStyle::new(10.5, 400.0, 14.0), LABEL),
        );
    }
}

fn paint_swatches(painter: &mut Painter, left: f32, top: f32, colors: &[[f32; 3]]) {
    for (index, [red, green, blue]) in colors.iter().copied().enumerate() {
        let x = left + 2.0 + index as f32 * (LEGEND_SWATCH + LEGEND_SWATCH_GAP);
        painter.rect(
            Rect::from_min_max(
                Vec2::new(x, top),
                Vec2::new(x + LEGEND_SWATCH, top + LEGEND_SWATCH),
            ),
            Corners::all(3.0),
            Color::rgb(red, green, blue),
        );
    }
}

fn truncated(title: &str) -> String {
    let mut characters = title.chars();
    let prefix = characters.by_ref().take(26).collect::<String>();
    if characters.next().is_some() {
        format!("{prefix}\u{2026}")
    } else {
        prefix
    }
}

fn nice_length(target: f32) -> f32 {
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

fn format_length(length: f32, space: Space) -> String {
    let unit = grana_measure::Unit::length(space).suffix();
    if length >= 10.0 {
        format!("{length:.0} {unit}")
    } else if length >= 1.0 {
        format!("{length:.1} {unit}")
    } else {
        format!("{length:.3} {unit}")
    }
}
