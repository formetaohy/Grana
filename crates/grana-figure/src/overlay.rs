use std::sync::Arc;

use glam::{Mat4, Vec2, Vec3};
use grana_display::{CATEGORICAL, Camera, Palette};
use grana_i18n::Language;
use grana_measure::Unit;
use grana_scene::{ObjectColor, ObjectKind, Scene, TrackColor};
use grana_ui::{
    Align, Color, Corners, Fill, Painter, Rect, Text, TextLayout, TextStyle, TypeStyle,
};
use grana_volume::{Clip, Region, Space};

use crate::annotation::{self, Item as AnnotationItem};
use crate::labels::{self, Label, LabelScratch};
use crate::value;

const BAR: Color = Color::rgba(1.0, 1.0, 1.0, 0.90);
const LABEL: Color = Color::rgba(1.0, 1.0, 1.0, 0.82);
const REGION: Color = Color::rgba(0.98, 0.75, 0.29, 0.40);
const CUT: Color = Color::rgba(1.00, 0.48, 0.44, 0.60);
const HANDLE_SIDE: f32 = 9.0;
const HANDLE_MINIMUM: f32 = 1.0e-3;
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
const PREVIEW: Color = Color::rgba(1.0, 1.0, 1.0, 0.92);
const PREVIEW_FILL: Color = Color::rgba(1.0, 1.0, 1.0, 0.16);
const PREVIEW_RING: f32 = 1.6;

const REGION_EDGES: [(usize, usize); 12] = [
    (0, 1),
    (1, 3),
    (3, 2),
    (2, 0),
    (4, 5),
    (5, 7),
    (7, 6),
    (6, 4),
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7),
];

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

pub struct Viewport<'a> {
    pub camera: &'a Camera,
    pub world: Vec3,
    pub rect: Rect,
    pub safe: Rect,
    pub region: &'a Region,
    pub clip: Clip,
    pub legends: &'a [Legend],
    pub labels: &'a [Label],
    pub labels_scratch: &'a std::cell::RefCell<LabelScratch>,
    pub annotations: &'a [AnnotationItem],
    pub pending: Option<[f32; 3]>,
    pub pending_extra: Option<[f32; 3]>,
    pub draft: &'a [[f32; 3]],
    pub draft_closed: bool,
    pub preview: Option<([f32; 3], f32)>,
    pub filament: Option<&'a crate::filament::FilamentOverlay<'a>>,
    pub fault: Option<&'a str>,
    pub space: Space,
}

pub struct Handle {
    pub axis: usize,
    pub side: usize,
    pub rect: Rect,
    pub screen: Vec2,
    pub world_per_point: f32,
}

pub fn paint(painter: &mut Painter, overlay: &Viewport<'_>) {
    let rect = overlay.rect;
    let aspect = rect.width() / rect.height();
    let view_projection = overlay
        .camera
        .view_projection(aspect, 0.5 * overlay.world.length());
    let clip = painter.clip();
    painter.push_clip(painter.clip().rect.intersect(rect), Corners::ZERO);
    region_box(painter, view_projection, *overlay.region, rect);
    clip_plane(painter, view_projection, overlay.clip, overlay.world, rect);
    let world_per_point = overlay
        .camera
        .world_per_point(rect.height(), overlay.camera.distance());
    figure(
        painter,
        overlay.safe,
        world_per_point,
        overlay.space,
        overlay.legends,
        None,
        Frame {
            backdrop: true,
            scale: true,
        },
    );
    if let Some(fault) = overlay.fault {
        let text = truncated(fault);
        let style = caption_style();
        let size = painter.measure(&text, style);
        let origin = overlay.safe.min + Vec2::splat(CAPTION_MARGIN);
        let card = Rect::from_min_size(
            Vec2::new(origin.x - 8.0, origin.y - 6.0),
            Vec2::new(size.x + 16.0, size.y + 12.0),
        );
        painter.outlined(
            card,
            Corners::all(6.0),
            Fill::Solid(Color::black_alpha(0.55)),
            grana_ui::Border {
                width: 0.5,
                color: Color::white_alpha(0.15),
            },
        );
        painter.text_at(origin, &text, style);
    }
    orientation(painter, overlay.safe, overlay.camera);
    if !overlay.labels.is_empty() {
        let mut scratch = overlay.labels_scratch.borrow_mut();
        let placed = labels::volume_labels(
            overlay.labels,
            view_projection,
            labels::Depth::new(overlay.camera),
            rect,
            &mut scratch,
        );
        drop(scratch);
        labels::paint(painter, rect, &placed);
    }
    let placed = annotation::volume(overlay.annotations, view_projection, rect);
    annotation::paint(painter, rect, &placed);
    annotation::draft(
        painter,
        rect,
        view_projection,
        rect,
        overlay.draft,
        overlay.draft_closed,
        overlay.space,
    );
    if let Some(pending) = overlay.pending {
        annotation::pending(
            painter,
            rect,
            view_projection,
            rect,
            pending,
            overlay.pending_extra,
        );
    }
    if let Some((position, radius)) = overlay.preview {
        paint_preview(painter, view_projection, rect, position, radius);
    }
    if let Some(filament) = overlay.filament {
        crate::filament::paint(painter, filament, view_projection, rect);
    }
    painter.pop_clip(clip);
}

fn paint_preview(
    painter: &mut Painter,
    view_projection: Mat4,
    rect: Rect,
    position: [f32; 3],
    radius: f32,
) {
    let centre = Vec3::from(position);
    let Some(anchor) = project(view_projection, centre, rect) else {
        return;
    };
    let edge = project(view_projection, centre + Vec3::Y * radius.max(1.0e-6), rect);
    let screen = edge.map_or(10.0, |edge| {
        (edge - anchor)
            .length()
            .clamp(6.0, rect.width().min(rect.height()) * 0.5)
    });
    painter.ring(
        anchor,
        screen,
        PREVIEW_RING,
        0.0,
        std::f32::consts::TAU,
        PREVIEW,
    );
    painter.rect(
        Rect::from_center_size(anchor, Vec2::splat(3.4)),
        Corners::capsule(),
        PREVIEW_FILL,
    );
}

pub fn handles(overlay: &Viewport<'_>) -> Vec<Handle> {
    let mut handles = Vec::new();
    let rect = overlay.rect;
    let aspect = rect.width() / rect.height();
    let view_projection = overlay
        .camera
        .view_projection(aspect, 0.5 * overlay.world.length());
    let minimum = (HANDLE_MINIMUM * overlay.world.min_element()).max(1.0e-5);
    if !overlay.region.enabled() {
        return handles;
    }
    let half = overlay.region.half();
    for axis in 0..3 {
        let unit = overlay.region.axis(axis);
        let span = overlay.world.abs().dot(unit.abs());
        let step = (0.05 * span).max(minimum);
        for side in 0..2 {
            let sign = if side == 0 { -1.0 } else { 1.0 };
            let point = overlay.region.center() + unit * (sign * half[axis]);
            let Some(anchor) = project(view_projection, point, rect) else {
                continue;
            };
            let Some(ahead) = project(view_projection, point + unit * step, rect) else {
                continue;
            };
            let screen = ahead - anchor;
            let length = screen.length();
            if length < 1.0e-3 {
                continue;
            }
            handles.push(Handle {
                axis,
                side,
                rect: Rect::from_center_size(anchor, Vec2::splat(HANDLE_SIDE)),
                screen,
                world_per_point: step / length,
            });
        }
    }
    handles
}

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub(crate) backdrop: bool,
    pub(crate) scale: bool,
}

pub(crate) fn figure(
    painter: &mut Painter,
    rect: Rect,
    world_per_point: f32,
    space: Space,
    legends: &[Legend],
    caption: Option<&Placed>,
    frame: Frame,
) {
    if frame.scale {
        scale_bar(painter, rect, world_per_point, space, frame.backdrop);
    }
    paint_caption(painter, rect, caption, frame.backdrop);
    paint_legends(painter, rect, legends, frame.backdrop);
}

pub fn caption(scene: &Scene, time: u32, language: Language) -> Caption {
    let frames = scene.frame_count();
    let detail = if frames > 1 {
        let seconds = time as f32 * scene.dataset.frame_interval();
        grana_i18n::figure::frame_of(language, time + 1, frames, seconds)
    } else {
        grana_i18n::figure::single_frame(language).to_string()
    };
    let lines = scene
        .objects
        .iter()
        .filter(|set| scene.shown(set) && set.detected() > 0)
        .map(|set| {
            let count = set.object_count(time);
            grana_i18n::figure::count(language, set.name(), count, noun(language, set.kind()))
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
            grana_ui::Border {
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

fn noun(language: Language, kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Spots => grana_i18n::object::spots_noun(language),
        ObjectKind::Surfaces => grana_i18n::object::objects_noun(language),
        ObjectKind::Filaments => grana_i18n::object::filaments_noun(language),
        ObjectKind::Cells => grana_i18n::object::cells_noun(language),
        ObjectKind::Spines => grana_i18n::object::spines_noun(language),
    }
}

fn term(language: Language, english: &str) -> String {
    grana_i18n::measure::term(language, english).unwrap_or_else(|| english.to_string())
}

pub fn legends(scene: &Scene, language: Language) -> Result<Vec<Legend>, grana_i18n::Fault> {
    let names = scene
        .dataset
        .channels()
        .iter()
        .map(|channel| channel.name().to_string())
        .collect::<Vec<_>>();
    let mut legends = Vec::new();
    for set in scene.objects.iter() {
        if !scene.shown(set) {
            continue;
        }
        if set.detected() > 0
            && let Some(metric) = set.object_coloring().metric()
        {
            let domain = match metric {
                ObjectColor::Identity => {
                    if scene.object_extent(set)?.is_none() {
                        continue;
                    }
                    LegendDomain::Categorical {
                        colors: scene
                            .object_colors(set)?
                            .unwrap_or_default()
                            .into_iter()
                            .take(CATEGORICAL.len())
                            .collect(),
                    }
                }
                ObjectColor::External(index) => {
                    let Some(categories) = set
                        .external_columns()
                        .get(index as usize)
                        .and_then(|column| column.categories())
                    else {
                        continue;
                    };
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
                }
                ObjectColor::Measurement(grana_measure::Measurement::SpineType) => {
                    LegendDomain::Categories {
                        entries: grana_object::SpineKind::ALL
                            .into_iter()
                            .enumerate()
                            .map(|(slot, kind)| CategoryEntry {
                                label: kind.label().to_string(),
                                color: grana_display::categorical(slot),
                            })
                            .collect(),
                    }
                }
                _ => {
                    let Some(extent) = scene.object_extent(set)? else {
                        continue;
                    };
                    LegendDomain::Scale {
                        palette: set.object_coloring().palette(),
                        reversed: set.object_coloring().reversed(),
                        extent,
                        unit: metric.unit().in_space(scene.space()),
                        decimals: metric.decimals(),
                    }
                }
            };
            legends.push(Legend {
                title: grana_i18n::figure::title(
                    language,
                    set.name(),
                    &metric_label(scene, set, metric, &names, language),
                ),
                domain,
            });
        }
        if let Some(metric) = set.track_coloring().metric()
            && set.track_visible()
            && let Some(extent) = set.track_extent()
        {
            legends.push(Legend {
                title: grana_i18n::figure::track_title(
                    language,
                    set.name(),
                    &track_label(scene, metric, language),
                ),
                domain: LegendDomain::Scale {
                    palette: set.track_coloring().palette(),
                    reversed: set.track_coloring().reversed(),
                    extent,
                    unit: metric.unit().in_space(scene.space()),
                    decimals: metric.decimals(),
                },
            });
        }
    }
    Ok(legends)
}

fn metric_label(
    scene: &Scene,
    set: &grana_scene::ObjectSet,
    metric: ObjectColor,
    channels: &[String],
    language: Language,
) -> String {
    match metric {
        ObjectColor::Identity => grana_i18n::figure::object(language).to_string(),
        ObjectColor::Measurement(measurement) => term(language, &measurement.label(channels)),
        ObjectColor::External(index) => set.external_columns().get(index as usize).map_or_else(
            || grana_i18n::figure::object(language).to_string(),
            |column| column.label().to_string(),
        ),
        ObjectColor::Formula(index) => set.formula_columns().get(index as usize).map_or_else(
            || grana_i18n::figure::object(language).to_string(),
            |formula| formula.label().to_string(),
        ),
        ObjectColor::Relation {
            target,
            field,
            shift,
        } => {
            let target = scene.objects.get(target).map_or_else(
                || grana_i18n::figure::target(language).to_string(),
                |set| set.name().to_string(),
            );
            let offset = if shift == 0 {
                String::new()
            } else {
                format!(" · t{shift:+}")
            };
            format!("{target}{offset} · {}", term(language, field.label()))
        }
        ObjectColor::Child { target, field } => {
            let target = scene.objects.get(target).map_or_else(
                || grana_i18n::figure::children(language).to_string(),
                |set| set.name().to_string(),
            );
            format!("{target} · {}", term(language, &field.label(channels)))
        }
        ObjectColor::ClassifierClass => term(language, grana_measure::CLASS_LABEL),
        ObjectColor::ClassifierProbability => term(language, grana_measure::PROBABILITY_LABEL),
        ObjectColor::Coloc { pair, metric } => {
            let name = |channel: usize| {
                channels
                    .get(channel)
                    .map_or_else(|| channel.to_string(), Clone::clone)
            };
            format!(
                "{} {}/{}",
                term(language, metric.label()),
                name(pair.a()),
                name(pair.b())
            )
        }
    }
}

fn track_label(scene: &Scene, metric: TrackColor, language: Language) -> String {
    match metric {
        TrackColor::Measurement(measurement) => term(language, measurement.label()),
        TrackColor::Relation {
            target,
            field,
            aggregate,
            shift,
        } => {
            let target = scene.objects.get(target).map_or_else(
                || grana_i18n::figure::target(language).to_string(),
                |set| set.name().to_string(),
            );
            let offset = if shift == 0 {
                String::new()
            } else {
                format!(" · t{shift:+}")
            };
            format!(
                "{target}{offset} {} · {}",
                term(language, field.label()),
                term(language, aggregate.name())
            )
        }
    }
}

fn region_box(painter: &mut Painter, view_projection: Mat4, region: Region, rect: Rect) {
    if !region.enabled() {
        return;
    }
    let projected = (0..8).map(|index| project(view_projection, region.corner(index), rect));
    let projected = projected.collect::<Vec<_>>();
    for (from, to) in REGION_EDGES {
        if let (Some(from), Some(to)) = (projected[from], projected[to]) {
            painter.segment(from, to, 1.0, REGION);
        }
    }
}

fn clip_plane(painter: &mut Painter, view_projection: Mat4, clip: Clip, world: Vec3, rect: Rect) {
    if !clip.enabled() {
        return;
    }
    let normal = clip.normal();
    let guide = if normal.x.abs() < 0.9 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let across = normal.cross(guide).normalize();
    let down = normal.cross(across).normalize();
    let centre = normal * clip.offset();
    let reach = world.length();
    let corners = vec![
        centre - across * reach - down * reach,
        centre + across * reach - down * reach,
        centre + across * reach + down * reach,
        centre - across * reach + down * reach,
    ];
    let half = 0.5 * world;
    let mut polygon = corners;
    for axis in 0..3 {
        let mut direction = Vec3::ZERO;
        direction[axis] = 1.0;
        polygon = clipped(polygon, direction, half[axis]);
        polygon = clipped(polygon, -direction, half[axis]);
    }
    if polygon.len() < 3 {
        return;
    }
    let projected = polygon
        .iter()
        .map(|point| project(view_projection, *point, rect))
        .collect::<Vec<_>>();
    for (index, from) in projected.iter().enumerate() {
        let to = projected[(index + 1) % projected.len()];
        if let (Some(from), Some(to)) = (from, to) {
            painter.segment(*from, to, 1.0, CUT);
        }
    }
}

fn clipped(points: Vec<Vec3>, normal: Vec3, offset: f32) -> Vec<Vec3> {
    let mut kept = Vec::with_capacity(points.len() + 1);
    for (index, point) in points.iter().enumerate() {
        let next = points[(index + 1) % points.len()];
        let here = normal.dot(*point) - offset;
        let there = normal.dot(next) - offset;
        if here <= 0.0 {
            kept.push(*point);
        }
        if (here < 0.0) != (there < 0.0) {
            kept.push(*point + (next - *point) * (here / (here - there)));
        }
    }
    kept
}

fn project(view_projection: Mat4, point: Vec3, rect: Rect) -> Option<Vec2> {
    let clip = view_projection * point.extend(1.0);
    if clip.w <= 1.0e-6 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    Some(Vec2::new(
        rect.min.x + (ndc.x * 0.5 + 0.5) * rect.width(),
        rect.min.y + (0.5 - ndc.y * 0.5) * rect.height(),
    ))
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
    let pill = Rect::from_min_size(
        Vec2::new(left - 10.0, bottom - 11.0),
        Vec2::new(points + 60.0, 22.0),
    );
    if backdrop {
        painter.outlined(
            pill,
            Corners::capsule(),
            Fill::Solid(Color::black_alpha(0.42)),
            grana_ui::Border {
                width: 1.0,
                color: Color::white_alpha(0.12),
            },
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
    painter.text_at(
        Vec2::new(left + points + 7.0, bottom - 7.0),
        &format_length(length, space),
        caption_style(),
    );
}

fn orientation(painter: &mut Painter, rect: Rect, camera: &Camera) {
    if rect.width() < 240.0 || rect.height() < 200.0 {
        return;
    }
    let center = Vec2::new(rect.max.x - AXIS_MARGIN, rect.max.y - AXIS_MARGIN);
    let right = camera.right();
    let up = camera.up();
    let forward = camera.forward();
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
                grana_ui::Border {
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
