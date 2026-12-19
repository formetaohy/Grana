use glam::{Mat4, Vec2, Vec3};
use grana_canvas::Rect;
use grana_volume::Level;

const HIT_RADIUS: f32 = 6.0;
const W_NEAR: f32 = 1.0e-4;

pub const AXIS_COLORS: [grana_canvas::Color; 3] = [
    grana_canvas::Color::rgba(0.94, 0.42, 0.42, 0.62),
    grana_canvas::Color::rgba(0.44, 0.82, 0.46, 0.62),
    grana_canvas::Color::rgba(0.44, 0.66, 0.98, 0.62),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrossLine {
    pub axis: usize,
    pub from: Vec2,
    pub to: Vec2,
}

pub fn project(view_projection: Mat4, point: Vec3, rect: Rect) -> Option<Vec2> {
    project_clip(view_projection * point.extend(1.0), rect)
}

fn project_clip(clip: glam::Vec4, rect: Rect) -> Option<Vec2> {
    if clip.w <= W_NEAR {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    Some(Vec2::new(
        rect.min.x + (ndc.x * 0.5 + 0.5) * rect.width(),
        rect.min.y + (0.5 - ndc.y * 0.5) * rect.height(),
    ))
}

fn project_segment(
    view_projection: Mat4,
    from: Vec3,
    to: Vec3,
    rect: Rect,
) -> Option<(Vec2, Vec2)> {
    let a = view_projection * from.extend(1.0);
    let b = view_projection * to.extend(1.0);
    let (a, b) = match (a.w > W_NEAR, b.w > W_NEAR) {
        (true, true) => (a, b),
        (false, false) => return None,
        (true, false) => {
            let at = (W_NEAR - a.w) / (b.w - a.w);
            (a, a + (b - a) * at)
        }
        (false, true) => {
            let at = (W_NEAR - b.w) / (a.w - b.w);
            (b + (a - b) * at, b)
        }
    };
    Some((project_clip(a, rect)?, project_clip(b, rect)?))
}

fn dims(level: Level) -> Vec3 {
    let extent = level.extent();
    Vec3::new(extent.x() as f32, extent.y() as f32, extent.z() as f32)
}

fn other_axes(axis: usize) -> [usize; 2] {
    match axis {
        0 => [1, 2],
        1 => [0, 2],
        _ => [0, 1],
    }
}

pub fn cross_lines(
    level: Level,
    viewing: (usize, u32),
    slices: &[(usize, u32)],
    view_projection: Mat4,
    rect: Rect,
) -> Vec<CrossLine> {
    let reach = dims(level);
    let mut lines = Vec::with_capacity(2);
    for &(axis, index) in slices {
        if axis == viewing.0 {
            continue;
        }
        let along = 3 - viewing.0 - axis;
        let mut fixed = [0.0f32; 3];
        fixed[axis] = index as f32 + 0.5;
        fixed[viewing.0] = viewing.1 as f32 + 0.5;
        let point = |at: f32| {
            let mut voxel = fixed;
            voxel[along] = at;
            Vec3::from(level.corner(voxel))
        };
        if let Some((from, to)) =
            project_segment(view_projection, point(0.0), point(reach[along]), rect)
        {
            lines.push(CrossLine { axis, from, to });
        }
    }
    lines
}

pub fn section_frame(
    level: Level,
    axis: usize,
    index: u32,
    view_projection: Mat4,
    rect: Rect,
) -> Vec<(Vec2, Vec2)> {
    let [b, c] = other_axes(axis);
    let reach = dims(level);
    let depth = index as f32 + 0.5;
    let corner = |bv: f32, cv: f32| {
        let mut voxel = [0.0f32; 3];
        voxel[axis] = depth;
        voxel[b] = bv;
        voxel[c] = cv;
        Vec3::from(level.corner(voxel))
    };
    let corners = [
        corner(0.0, 0.0),
        corner(reach[b], 0.0),
        corner(reach[b], reach[c]),
        corner(0.0, reach[c]),
    ];
    let mut segments = Vec::with_capacity(4);
    for edge in 0..4 {
        let from = corners[edge];
        let to = corners[(edge + 1) % 4];
        if let Some(segment) = project_segment(view_projection, from, to, rect) {
            segments.push(segment);
        }
    }
    segments
}

pub fn hit(lines: &[CrossLine], point: Vec2) -> u8 {
    if lines.is_empty() {
        return 0;
    }
    if let [first, second, ..] = lines
        && let Some(center) = segment_intersection(first.from, first.to, second.from, second.to)
        && (point - center).length() <= HIT_RADIUS
    {
        return lines.iter().fold(0u8, |mask, line| mask | (1 << line.axis));
    }
    let mut best: Option<(f32, usize)> = None;
    for line in lines {
        let (distance, _) = segment_distance(point, line.from, line.to);
        if distance <= HIT_RADIUS && best.is_none_or(|(nearest, _)| distance < nearest) {
            best = Some((distance, line.axis));
        }
    }
    best.map_or(0, |(_, axis)| 1 << axis)
}

fn segment_intersection(a_from: Vec2, a_to: Vec2, b_from: Vec2, b_to: Vec2) -> Option<Vec2> {
    let a_axis = a_to - a_from;
    let b_axis = b_to - b_from;
    let cross = a_axis.perp_dot(b_axis);
    if cross.abs() <= 1.0e-6 {
        return None;
    }
    let along_a = (b_from - a_from).perp_dot(b_axis) / cross;
    let along_b = (b_from - a_from).perp_dot(a_axis) / cross;
    if !(-0.1..=1.1).contains(&along_a) || !(-0.1..=1.1).contains(&along_b) {
        return None;
    }
    Some(a_from + a_axis * along_a)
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
