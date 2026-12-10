use glam::Vec3;

use crate::{BRICK_SIDE, PADDED_SIDE, Pyramid};

pub(crate) const LEVEL_UNION_WIDTH: f32 = 1.0;

pub const LEVEL_MARGIN: f32 = 1.0;

pub(crate) fn level_need(pyramid: &Pyramid, direction: Vec3, width: f32) -> Vec3 {
    let basis = pyramid.level(0).basis();
    let mut need = Vec3::ZERO;
    for axis in 0..3 {
        let column = basis.matrix().col(axis);
        let extent = column.length().max(1.0e-9);
        let cosine = direction.dot(column) / extent;
        let reach = width * (1.0 - cosine * cosine).max(0.0).sqrt();
        need[axis] = reach / extent;
    }
    need
}

pub(crate) fn level_violation(pyramid: &Pyramid, level: usize, need: Vec3) -> f32 {
    let finest = pyramid.level(0).voxel();
    let voxel = pyramid.level(level).voxel();
    let mut worst = 0.0f32;
    for axis in 0..3 {
        worst = worst.max(voxel[axis] / finest[axis].max(1.0e-9) / need[axis].max(1.0e-9));
    }
    worst.max(1.0e-9)
}

pub(crate) fn level_measure(pyramid: &Pyramid, need: Vec3) -> f32 {
    let count = pyramid.level_count();
    let mut measure = (count - 1) as f32;
    for level in 0..count - 1 {
        let fine = level_violation(pyramid, level, need);
        let coarse = level_violation(pyramid, level + 1, need);
        if coarse > 1.0 {
            measure = level as f32
                + if fine < 1.0 && coarse > fine {
                    (1.0 / fine).ln() / (coarse / fine).ln()
                } else {
                    0.0
                };
            break;
        }
        measure = (level + 1) as f32;
    }
    measure.max(0.0)
}

pub fn level_at(pyramid: &Pyramid, direction: Vec3, width: f32) -> f32 {
    level_measure(pyramid, level_need(pyramid, direction, width))
}

pub fn level_union(measure: f32) -> (f32, f32) {
    let low = measure.floor();
    (low, low + LEVEL_UNION_WIDTH)
}

pub fn lod_shader() -> String {
    format!(
        "const BRICK_SIDE: f32 = {};\nconst PADDED_TEXEL: u32 = {}u;\nconst LEVEL_UNION_WIDTH: f32 = {};\nconst LEVEL_MARGIN: f32 = {};",
        BRICK_SIDE as f32, PADDED_SIDE, LEVEL_UNION_WIDTH, LEVEL_MARGIN,
    )
}
