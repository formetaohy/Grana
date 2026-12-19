use glam::{Vec2, Vec3};
use grana_canvas::{Color, Painter, Rect};
use grana_display::Camera;
use grana_object::{ObjectId, SkeletonBranch};
use grana_scene::{ObjectFrame, ObjectSetId, Scene};

const BASE: Color = Color::rgba(1.0, 1.0, 1.0, 0.34);
const SELECTED: Color = Color::rgba(1.0, 0.72, 0.24, 0.98);
const HOVER: Color = Color::rgba(0.48, 0.84, 1.0, 0.96);
const PREVIEW: Color = Color::rgba(0.52, 0.92, 0.62, 0.96);
const MARKER: Color = Color::rgba(1.0, 0.82, 0.38, 0.98);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilamentHit {
    object: usize,
    id: ObjectId,
    branch: usize,
    point: [f32; 3],
    radius: f32,
    distance: f32,
}

impl FilamentHit {
    pub fn object(self) -> usize {
        self.object
    }

    pub fn id(self) -> ObjectId {
        self.id
    }

    pub fn branch(self) -> usize {
        self.branch
    }

    pub fn point(self) -> [f32; 3] {
        self.point
    }

    pub fn radius(self) -> f32 {
        self.radius
    }

    pub fn distance(self) -> f32 {
        self.distance
    }
}

pub struct FilamentOverlay<'a> {
    pub branches: &'a [SkeletonBranch],
    pub selected: Option<usize>,
    pub hover: Option<usize>,
    pub marker: Option<[f32; 3]>,
    pub preview: Option<([f32; 3], [f32; 3])>,
    pub draft: &'a [[f32; 3]],
    pub anchor: Option<[f32; 3]>,
    pub target: Option<[f32; 3]>,
}

pub fn pick(
    scene: &Scene,
    set: ObjectSetId,
    camera: &Camera,
    rect: Rect,
    pointer: Vec2,
    tolerance: f32,
) -> Option<FilamentHit> {
    let object = scene.objects.get(set)?;
    let frame = object.frame_handle(scene.time())?;
    let ObjectFrame::Filaments(filaments) = frame.resident_frame()? else {
        return None;
    };
    let projection = camera.view_projection(
        rect.width() / rect.height().max(1.0),
        0.5 * scene.dataset.world_size().length(),
    );
    let mut best: Option<(f32, FilamentHit)> = None;
    for (index, skeleton) in filaments.skeletons().iter().enumerate() {
        if !object.visible_object(scene.time(), index).unwrap_or(true) {
            continue;
        }
        let Some(id) = filaments.id(index) else {
            continue;
        };
        let Some(branches) = skeleton.branches() else {
            continue;
        };
        for (branch_index, branch) in branches.branches().iter().enumerate() {
            let points = branch.points();
            for pair in points.windows(2) {
                let Some(from) = project(
                    projection,
                    Vec3::new(pair[0][0], pair[0][1], pair[0][2]),
                    rect,
                ) else {
                    continue;
                };
                let Some(to) = project(
                    projection,
                    Vec3::new(pair[1][0], pair[1][1], pair[1][2]),
                    rect,
                ) else {
                    continue;
                };
                let delta = to - from;
                let length_squared = delta.length_squared();
                let t = match length_squared > 0.0 {
                    true => ((pointer - from).dot(delta) / length_squared).clamp(0.0, 1.0),
                    false => 0.0,
                };
                let screen = from + delta * t;
                let distance = screen.distance(pointer);
                if distance > tolerance || best.is_some_and(|(held, _)| distance >= held) {
                    continue;
                }
                let point =
                    Vec3::from_slice(&pair[0][..3]).lerp(Vec3::from_slice(&pair[1][..3]), t);
                let radius = pair[0][3] + (pair[1][3] - pair[0][3]) * t;
                best = Some((
                    distance,
                    FilamentHit {
                        object: index,
                        id,
                        branch: branch_index,
                        point: point.to_array(),
                        radius,
                        distance,
                    },
                ));
            }
        }
    }
    best.map(|(_, hit)| hit)
}

pub fn plane_point(
    scene: &Scene,
    camera: &Camera,
    rect: Rect,
    pointer: Vec2,
    center: [f32; 3],
) -> Option<[f32; 3]> {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return None;
    }
    let local = pointer - rect.min;
    let ndc = Vec2::new(
        2.0 * local.x / rect.width() - 1.0,
        1.0 - 2.0 * local.y / rect.height(),
    );
    let ray = camera.ray(ndc, rect.width() / rect.height());
    let pivot = Vec3::from(center);
    let (normal, offset) = match camera.slice() {
        Some(slice) => {
            let plane = slice.plane(camera.pivot());
            (plane.normal(), plane.offset())
        }
        None => {
            let normal = camera.forward();
            (normal, normal.dot(pivot))
        }
    };
    let component = ray.direction.dot(normal);
    if component.abs() <= 1.0e-6 {
        return None;
    }
    let distance = (offset - normal.dot(ray.origin)) / component;
    if distance <= 0.0 {
        return None;
    }
    let half = 0.5 * scene.dataset.world_size();
    let position = (ray.origin + ray.direction * distance).clamp(-half, half);
    Some(position.to_array())
}

pub(crate) fn paint(
    painter: &mut Painter,
    overlay: &FilamentOverlay<'_>,
    projection: glam::Mat4,
    rect: Rect,
) {
    for (index, branch) in overlay.branches.iter().enumerate() {
        let color = if overlay.selected == Some(index) {
            SELECTED
        } else if overlay.hover == Some(index) {
            HOVER
        } else {
            BASE
        };
        let width = if overlay.selected == Some(index) {
            3.0
        } else if overlay.hover == Some(index) {
            2.4
        } else {
            1.2
        };
        let points = branch.points();
        for pair in points.windows(2) {
            let (Some(from), Some(to)) = (
                project(
                    projection,
                    Vec3::new(pair[0][0], pair[0][1], pair[0][2]),
                    rect,
                ),
                project(
                    projection,
                    Vec3::new(pair[1][0], pair[1][1], pair[1][2]),
                    rect,
                ),
            ) else {
                continue;
            };
            painter.segment(from, to, width, color);
        }
    }
    if let Some((from, to)) = overlay.preview
        && let (Some(from), Some(to)) = (
            project(projection, Vec3::from(from), rect),
            project(projection, Vec3::from(to), rect),
        )
    {
        dashed(painter, from, to, 2.0, PREVIEW);
        painter.rect(
            Rect::from_center_size(to, Vec2::splat(6.0)),
            grana_canvas::Corners::capsule(),
            PREVIEW,
        );
    }
    if let Some(marker) = overlay.marker
        && let Some(point) = project(projection, Vec3::from(marker), rect)
    {
        painter.ring(point, 7.0, 1.8, 0.0, std::f32::consts::TAU, MARKER);
    }
    paint_draft(
        painter,
        overlay.anchor,
        overlay.draft,
        overlay.target,
        projection,
        rect,
    );
}

fn paint_draft(
    painter: &mut Painter,
    anchor: Option<[f32; 3]>,
    draft: &[[f32; 3]],
    target: Option<[f32; 3]>,
    projection: glam::Mat4,
    rect: Rect,
) {
    let mut chain = Vec::with_capacity(draft.len() + 1);
    if let Some(anchor) = anchor
        && let Some(point) = project(projection, Vec3::from(anchor), rect)
    {
        painter.ring(point, 5.0, 1.6, 0.0, std::f32::consts::TAU, PREVIEW);
        chain.push(point);
    }
    for position in draft {
        if let Some(point) = project(projection, Vec3::from(*position), rect) {
            chain.push(point);
            painter.rect(
                Rect::from_center_size(point, Vec2::splat(4.4)),
                grana_canvas::Corners::capsule(),
                PREVIEW,
            );
        }
    }
    for pair in chain.windows(2) {
        painter.segment(pair[0], pair[1], 2.0, PREVIEW);
    }
    if let Some(target) = target
        && let Some(point) = project(projection, Vec3::from(target), rect)
    {
        if let Some(last) = chain.last().copied() {
            dashed(painter, last, point, 2.0, PREVIEW);
        }
        painter.rect(
            Rect::from_center_size(point, Vec2::splat(6.0)),
            grana_canvas::Corners::capsule(),
            PREVIEW,
        );
    }
}

fn dashed(painter: &mut Painter, from: Vec2, to: Vec2, width: f32, color: Color) {
    const DASH: f32 = 5.0;
    const GAP: f32 = 4.0;
    let length = (to - from).length();
    if length <= 0.0 {
        return;
    }
    let mut offset = 0.0;
    while offset < length {
        let end = (offset + DASH).min(length);
        painter.segment(
            from.lerp(to, offset / length),
            from.lerp(to, end / length),
            width,
            color,
        );
        offset += DASH + GAP;
    }
}

fn project(view_projection: glam::Mat4, point: Vec3, rect: Rect) -> Option<Vec2> {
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
