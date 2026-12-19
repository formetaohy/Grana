use glam::{Mat4, Vec2, Vec3};
use grana_canvas::{Border, Color, Corners, Fill, Painter, Rect, TextStyle, TypeStyle};
use grana_measure::Unit;
use grana_scene::{AnnotationId, AnnotationKind, AnnotationTag, Scene};
use grana_volume::Space;

const POINT_RADIUS: f32 = 3.2;
const VERTEX_RADIUS: f32 = 2.8;
const MIDPOINT_RADIUS: f32 = 4.6;
const PICK_RADIUS: f32 = 10.0;
const CHIP_GAP: f32 = 8.0;
const CHIP_RISE: f32 = 12.0;
const TEXT_POINTS: f32 = 10.5;
const MARGIN: f32 = 8.0;
const ACCENT: Color = Color::rgba(0.56, 0.86, 1.0, 0.96);
const SELECTED: Color = Color::rgba(1.0, 0.86, 0.45, 1.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Anchor,
    Middle,
    End,
    Body,
    Vertex(usize),
    Midpoint(usize),
    Segment(usize),
}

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

pub fn pick(placed: &[Placed], point: Vec2) -> Option<(AnnotationId, Part)> {
    let mut best: Option<(f32, AnnotationId, Part)> = None;
    let mut consider = |distance: f32, id: AnnotationId, part: Part| {
        if distance <= PICK_RADIUS && best.is_none_or(|(nearest, ..)| distance < nearest) {
            best = Some((distance, id, part));
        }
    };
    for item in placed {
        if !item.vertices.is_empty() {
            for (index, vertex) in item.vertices.iter().enumerate() {
                consider(point.distance(*vertex), item.id, Part::Vertex(index));
            }
            if item.selected {
                let count = item.vertices.len();
                let segments = if item.closed { count } else { count - 1 };
                for segment in 0..segments {
                    let from = item.vertices[segment];
                    let to = item.vertices[(segment + 1) % count];
                    consider(
                        point.distance(from.lerp(to, 0.5)),
                        item.id,
                        Part::Midpoint(segment),
                    );
                }
            }
            continue;
        }
        let handles = [
            Some((Part::Anchor, item.at)),
            item.first.map(|first| (Part::Middle, first)),
            item.to.map(|to| (Part::End, to)),
        ];
        for (part, at) in handles.into_iter().flatten() {
            consider(point.distance(at), item.id, part);
        }
    }
    if best.is_some() {
        return best.map(|(_, id, part)| (id, part));
    }
    let mut edges: Option<(f32, AnnotationId, Part)> = None;
    for item in placed {
        if !item.vertices.is_empty() {
            let count = item.vertices.len();
            let segments = if item.closed { count } else { count - 1 };
            for segment in 0..segments {
                let from = item.vertices[segment];
                let to = item.vertices[(segment + 1) % count];
                let (distance, _) = segment_distance(point, from, to);
                if distance > PICK_RADIUS || edges.is_some_and(|(nearest, ..)| nearest <= distance)
                {
                    continue;
                }
                edges = Some((distance, item.id, Part::Segment(segment)));
            }
            continue;
        }
        let segments = [item.to, item.first].into_iter().flatten();
        for end in segments {
            let (distance, along) = segment_distance(point, item.at, end);
            if distance > PICK_RADIUS
                || !(0.2..=0.8).contains(&along)
                || edges.is_some_and(|(nearest, ..)| nearest <= distance)
            {
                continue;
            }
            edges = Some((distance, item.id, Part::Body));
        }
    }
    edges.map(|(_, id, part)| (id, part))
}

fn segment_distance(point: Vec2, from: Vec2, to: Vec2) -> (f32, f32) {
    let axis = to - from;
    let length = axis.length_squared();
    if length <= 1.0e-9 {
        return ((point - from).length(), 0.0);
    }
    let along = ((point - from).dot(axis) / length).clamp(0.0, 1.0);
    ((point - (from + axis * along)).length(), along)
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

pub(crate) fn pending(
    painter: &mut Painter,
    pane: Rect,
    view_projection: Mat4,
    rect: Rect,
    at: [f32; 3],
    extra: Option<[f32; 3]>,
) {
    let previous = painter.clip();
    painter.push_clip(pane, Corners::ZERO);
    if let Some(center) = project(view_projection, Vec3::from(at), rect) {
        let end = extra.and_then(|extra| project(view_projection, Vec3::from(extra), rect));
        if let Some(end) = end {
            painter.segment(center, end, 1.5, SELECTED);
        }
        painter.ring(center, 7.0, 1.4, 0.0, std::f32::consts::TAU, SELECTED);
        dot(painter, center, SELECTED);
        if let Some(end) = end {
            painter.ring(end, 7.0, 1.4, 0.0, std::f32::consts::TAU, SELECTED);
            dot(painter, end, SELECTED);
        }
    } else if let Some(center) =
        extra.and_then(|extra| project(view_projection, Vec3::from(extra), rect))
    {
        painter.ring(center, 7.0, 1.4, 0.0, std::f32::consts::TAU, SELECTED);
        dot(painter, center, SELECTED);
    }
    painter.pop_clip(previous);
}

pub(crate) fn draft(
    painter: &mut Painter,
    pane: Rect,
    view_projection: Mat4,
    rect: Rect,
    points: &[[f32; 3]],
    closed: bool,
    space: Space,
) {
    if points.is_empty() {
        return;
    }
    let vertices = points
        .iter()
        .map(|point| crate::crosshair::project(view_projection, Vec3::from(*point), rect))
        .collect::<Option<Vec<_>>>();
    let Some(vertices) = vertices else {
        return;
    };
    let previous = painter.clip();
    painter.push_clip(pane, Corners::ZERO);
    let count = vertices.len();
    if closed && count >= 3 {
        let ring = vertices
            .iter()
            .map(|point| point.to_array())
            .collect::<Vec<_>>();
        for triangle in grana_geometry::triangulate(&[ring.as_slice()]) {
            let [a, b, c] = triangle.map(|index| vertices[index as usize]);
            painter.triangle(a, b, c, SELECTED.with_alpha(0.10));
        }
        painter.segment(
            vertices[count - 1],
            vertices[0],
            1.2,
            SELECTED.with_alpha(0.55),
        );
    }
    for index in 0..count.saturating_sub(1) {
        painter.segment(vertices[index], vertices[index + 1], 1.6, SELECTED);
    }
    for vertex in &vertices {
        painter.ring(*vertex, 5.0, 1.2, 0.0, std::f32::consts::TAU, SELECTED);
        painter.rect(
            Rect::from_center_size(*vertex, Vec2::splat(VERTEX_RADIUS)),
            Corners::capsule(),
            SELECTED,
        );
    }
    let kind = if closed {
        AnnotationKind::try_contour(points.to_vec())
    } else {
        AnnotationKind::try_polyline(points.to_vec())
    };
    if let Some(kind) = kind {
        let text = if let Some(area) = kind.area() {
            format!(
                "P {} · A {}",
                crate::value(kind.length().unwrap_or(0.0), Unit::length(space), 2),
                crate::value(area, Unit::area(space), 2)
            )
        } else {
            format!(
                "L {}",
                crate::value(kind.length().unwrap_or(0.0), Unit::length(space), 2)
            )
        };
        let mut occupied = Vec::new();
        chip(
            painter,
            *vertices
                .last()
                .expect("a draft path names at least one point"),
            &text,
            SELECTED,
            &mut occupied,
        );
    }
    painter.pop_clip(previous);
}

fn project(view_projection: Mat4, point: Vec3, rect: Rect) -> Option<Vec2> {
    let at = crate::crosshair::project(view_projection, point, rect)?;
    (at.x >= rect.min.x - MARGIN
        && at.x <= rect.max.x + MARGIN
        && at.y >= rect.min.y - MARGIN
        && at.y <= rect.max.y + MARGIN)
        .then_some(at)
}
