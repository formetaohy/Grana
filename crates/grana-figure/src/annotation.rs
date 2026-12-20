use glam::{Mat4, Vec2, Vec3};
use grana_canvas::{Border, Color, Corners, Fill, Painter, Rect, TextStyle, TypeStyle};
use grana_measure::Unit;
use grana_scene::{AnnotationId, AnnotationKind, AnnotationTag, Scene};
use grana_volume::Space;

const POINT_RADIUS: f32 = 3.2;
const VERTEX_RADIUS: f32 = 2.8;
const MIDPOINT_RADIUS: f32 = 4.6;
const CHIP_GAP: f32 = 8.0;
const CHIP_RISE: f32 = 12.0;
const TEXT_POINTS: f32 = 10.5;
const MARGIN: f32 = 8.0;
const ACCENT: Color = Color::rgba(0.56, 0.86, 1.0, 0.96);
const SELECTED: Color = Color::rgba(1.0, 0.86, 0.45, 1.0);

pub struct Item {
    pub id: AnnotationId,
    pub anchor: [f32; 3],
    pub first: Option<[f32; 3]>,
    pub end: Option<[f32; 3]>,
    pub vertices: Vec<[f32; 3]>,
    pub closed: bool,
    pub text: String,
    pub selected: bool,
    pub marker: bool,
}

pub struct Placed {
    pub id: AnnotationId,
    pub at: Vec2,
    pub first: Option<Vec2>,
    pub to: Option<Vec2>,
    pub vertices: Vec<Vec2>,
    pub closed: bool,
    pub text: String,
    pub selected: bool,
    pub marker: bool,
}

pub fn collect(scene: &Scene, time: u32) -> Vec<Item> {
    let selected = scene.annotations.selected();
    let space = scene.space();
    scene
        .annotations
        .entries()
        .filter(|(_, annotation)| annotation.shown_at(time))
        .map(|(id, annotation)| {
            let kind = annotation.kind();
            Item {
                id,
                anchor: kind.anchor(),
                first: kind.first(),
                end: kind.end(),
                vertices: kind
                    .vertices()
                    .map(|points| points.to_vec())
                    .unwrap_or_default(),
                closed: kind.closed(),
                text: label(annotation.name(), &kind, space),
                selected: selected == Some(id),
                marker: kind.tag() != AnnotationTag::Text,
            }
        })
        .collect()
}

fn label(name: &str, kind: &AnnotationKind, space: Space) -> String {
    if let Some(degrees) = kind.degrees() {
        return format!("{name} · {degrees:.1}°");
    }
    if let Some(area) = kind.area() {
        let perimeter = kind.length().unwrap_or(0.0);
        return format!(
            "{name} · {} · {}",
            crate::value(perimeter, Unit::length(space), 2),
            crate::value(area, Unit::area(space), 2)
        );
    }
    match kind.length() {
        Some(length) => format!("{name} · {}", crate::value(length, Unit::length(space), 2)),
        None => name.to_string(),
    }
}

pub fn volume(items: &[Item], view_projection: Mat4, rect: Rect) -> Vec<Placed> {
    items
        .iter()
        .filter_map(|item| {
            if !item.vertices.is_empty() {
                let vertices = item
                    .vertices
                    .iter()
                    .map(|vertex| {
                        crate::crosshair::project(view_projection, Vec3::from(*vertex), rect)
                    })
                    .collect::<Option<Vec<_>>>()?;
                let at =
                    project(view_projection, Vec3::from(item.anchor), rect).unwrap_or(vertices[0]);
                return Some(Placed {
                    id: item.id,
                    at,
                    first: None,
                    to: None,
                    vertices,
                    closed: item.closed,
                    text: item.text.clone(),
                    selected: item.selected,
                    marker: item.marker,
                });
            }
            let at = project(view_projection, Vec3::from(item.anchor), rect)?;
            let first = match item.first {
                Some(first) => Some(project(view_projection, Vec3::from(first), rect)?),
                None => None,
            };
            let to = match item.end {
                Some(end) => Some(project(view_projection, Vec3::from(end), rect)?),
                None => None,
            };
            Some(Placed {
                id: item.id,
                at,
                first,
                to,
                vertices: Vec::new(),
                closed: false,
                text: item.text.clone(),
                selected: item.selected,
                marker: item.marker,
            })
        })
        .collect()
}

pub(crate) fn paint(painter: &mut Painter, pane: Rect, placed: &[Placed]) {
    if placed.is_empty() {
        return;
    }
    let previous = painter.clip();
    painter.push_clip(pane, Corners::ZERO);
    let mut occupied: Vec<Rect> = Vec::new();
    for item in placed {
        let color = if item.selected { SELECTED } else { ACCENT };
        if !item.vertices.is_empty() {
            paint_path(painter, item, color, &mut occupied);
            continue;
        }
        if let (Some(first), Some(to)) = (item.first, item.to) {
            painter.segment(item.at, first, 1.5, color);
            painter.segment(item.at, to, 1.5, color);
            dot(painter, item.at, color);
            dot(painter, first, color);
            dot(painter, to, color);
            let left = (first - item.at).normalize_or_zero();
            let right = (to - item.at).normalize_or_zero();
            if left.length_squared() > 0.0 && right.length_squared() > 0.0 {
                let start = left.y.atan2(left.x);
                let mut sweep = right.y.atan2(right.x) - start;
                while sweep > std::f32::consts::PI {
                    sweep -= std::f32::consts::TAU;
                }
                while sweep < -std::f32::consts::PI {
                    sweep += std::f32::consts::TAU;
                }
                let radius =
                    (item.at.distance(first).min(item.at.distance(to)) * 0.35).clamp(10.0, 28.0);
                let from = start + sweep.min(0.0);
                painter.ring(item.at, radius, 1.2, from, sweep.abs(), color);
            }
            chip(
                painter,
                Vec2::new(item.at.x + CHIP_GAP, item.at.y + CHIP_RISE),
                &item.text,
                color,
                &mut occupied,
            );
            continue;
        }
        match item.to {
            Some(to) => {
                painter.segment(item.at, to, 1.5, color);
                dot(painter, item.at, color);
                dot(painter, to, color);
                chip(
                    painter,
                    item.at.lerp(to, 0.5),
                    &item.text,
                    color,
                    &mut occupied,
                );
            }
            None => {
                if item.marker {
                    painter.ring(
                        item.at,
                        POINT_RADIUS + 2.6,
                        1.1,
                        0.0,
                        std::f32::consts::TAU,
                        color,
                    );
                    dot(painter, item.at, color);
                }
                chip(painter, item.at, &item.text, color, &mut occupied);
            }
        }
    }
    painter.pop_clip(previous);
}

fn paint_path(painter: &mut Painter, item: &Placed, color: Color, occupied: &mut Vec<Rect>) {
    let count = item.vertices.len();
    let segments = if item.closed { count } else { count - 1 };
    if item.closed && count >= 3 {
        let ring = item
            .vertices
            .iter()
            .map(|point| point.to_array())
            .collect::<Vec<_>>();
        let triangles = grana_geometry::triangulate(&[ring.as_slice()]);
        let fill = color.with_alpha(if item.selected { 0.16 } else { 0.08 });
        for triangle in triangles {
            let [a, b, c] = triangle.map(|index| item.vertices[index as usize]);
            painter.triangle(a, b, c, fill);
        }
    }
    let width = if item.selected { 2.1 } else { 1.5 };
    for segment in 0..segments {
        let from = item.vertices[segment];
        let to = item.vertices[(segment + 1) % count];
        painter.segment(from, to, width, color);
    }
    if item.selected {
        let handle = color.with_alpha(0.82);
        for segment in 0..segments {
            let from = item.vertices[segment];
            let to = item.vertices[(segment + 1) % count];
            let at = from.lerp(to, 0.5);
            painter.ring(at, MIDPOINT_RADIUS, 1.2, 0.0, std::f32::consts::TAU, handle);
        }
    }
    let radius = if item.selected {
        VERTEX_RADIUS + 0.8
    } else {
        VERTEX_RADIUS
    };
    for vertex in &item.vertices {
        painter.rect(
            Rect::from_center_size(*vertex, Vec2::splat(radius)),
            Corners::capsule(),
            color,
        );
    }
    let centre = item
        .vertices
        .iter()
        .fold(Vec2::ZERO, |total, vertex| total + *vertex)
        / count as f32;
    chip(painter, centre, &item.text, color, occupied);
}

fn dot(painter: &mut Painter, at: Vec2, color: Color) {
    painter.rect(
        Rect::from_center_size(at, Vec2::splat(POINT_RADIUS)),
        Corners::capsule(),
        color,
    );
}

fn chip(painter: &mut Painter, at: Vec2, text: &str, accent: Color, occupied: &mut Vec<Rect>) {
    let style = TextStyle::new(
        TypeStyle::new(TEXT_POINTS, 600.0, 14.0),
        Color::rgba(1.0, 1.0, 1.0, 0.94),
    );
    let size = painter.measure(text, style);
    let mut rect = Rect::from_min_size(
        Vec2::new(at.x + CHIP_GAP, at.y - CHIP_RISE - size.y - 5.0),
        Vec2::new(size.x + 14.0, size.y + 5.0),
    );
    for _ in 0..6 {
        let Some(other) = occupied.iter().find(|other| other.intersects(rect)) else {
            break;
        };
        rect = Rect::from_min_size(Vec2::new(rect.min.x, other.max.y + 2.0), rect.size());
    }
    occupied.push(rect);
    painter.outlined(
        rect,
        Corners::all(3.5),
        Fill::Solid(Color::black_alpha(0.66)),
        Border {
            width: 0.75,
            color: Color::white_alpha(0.18),
        },
    );
    painter.rect(
        Rect::from_center_size(
            Vec2::new(rect.min.x + 5.0, rect.center().y),
            Vec2::splat(2.4),
        ),
        Corners::capsule(),
        accent,
    );
    painter.text_at(Vec2::new(rect.min.x + 10.0, rect.min.y + 2.0), text, style);
    painter.segment(
        at,
        Vec2::new(rect.min.x, rect.center().y),
        1.0,
        Color::white_alpha(0.30),
    );
}

fn project(view_projection: Mat4, point: Vec3, rect: Rect) -> Option<Vec2> {
    let at = crate::crosshair::project(view_projection, point, rect)?;
    (at.x >= rect.min.x - MARGIN
        && at.x <= rect.max.x + MARGIN
        && at.y >= rect.min.y - MARGIN
        && at.y <= rect.max.y + MARGIN)
        .then_some(at)
}
