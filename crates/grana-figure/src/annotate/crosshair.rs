use glam::{Mat4, Vec2, Vec3};
use grana_canvas::Rect;

const W_NEAR: f32 = 1.0e-4;

pub(crate) fn project(view_projection: Mat4, point: Vec3, rect: Rect) -> Option<Vec2> {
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
