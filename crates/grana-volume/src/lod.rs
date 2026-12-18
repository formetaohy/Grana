use glam::Vec3;

use crate::{BRICK_SIDE, PADDED_SIDE, Pyramid};

pub(crate) const LEVEL_UNION_WIDTH: f32 = 1.0;

pub const LEVEL_MARGIN: f32 = 1.0;

pub struct LodMeter {
    columns: [Vec3; 3],
    extents: [f32; 3],
    spacings: Vec<[f32; 3]>,
}

impl LodMeter {
    pub fn new(pyramid: &Pyramid) -> Self {
        let basis = pyramid.level(0).basis();
        let finest = pyramid.level(0).extent();
        let finest = [finest.x(), finest.y(), finest.z()];
        let mut columns = [Vec3::ZERO; 3];
        let mut extents = [0.0f32; 3];
        for axis in 0..3 {
            columns[axis] = basis.matrix().col(axis);
            extents[axis] = columns[axis].length().max(1.0e-9);
        }
        let spacings = (0..pyramid.level_count())
            .map(|level| {
                let dims = pyramid.level(level).extent();
                let dims = [dims.x(), dims.y(), dims.z()];
                [0, 1, 2].map(|axis| {
                    if dims[axis] == 0 {
                        extents[axis]
                    } else {
                        extents[axis] * finest[axis] as f32 / dims[axis] as f32
                    }
                })
            })
            .collect();
        Self {
            columns,
            extents,
            spacings,
        }
    }

    pub fn at(&self, direction: Vec3, width: f32) -> f32 {
        self.measure(direction.normalize_or_zero(), width.max(1.0e-9))
    }

    fn footprint(&self, direction: Vec3, level: usize) -> f32 {
        let spacing = self.spacings[level];
        let mut footprint = 0.0f32;
        for axis in 0..3 {
            let cosine = direction.dot(self.columns[axis]) / self.extents[axis];
            let sine = (1.0 - cosine * cosine).max(0.0).sqrt();
            footprint = footprint.max(spacing[axis] * sine);
        }
        footprint.max(1.0e-9)
    }

    fn measure(&self, direction: Vec3, width: f32) -> f32 {
        let count = self.spacings.len();
        if count <= 1 {
            return 0.0;
        }
        if self.footprint(direction, 0) > width {
            return 0.0;
        }
        let mut measure = 0.0f32;
        for level in 0..count {
            let footprint = self.footprint(direction, level);
            if footprint <= width {
                measure = level as f32;
                continue;
            }
            let finer = self.footprint(direction, level - 1);
            let fraction = (finer / width).ln() / (finer / footprint).ln();
            return (level - 1) as f32 + fraction.clamp(0.0, 1.0);
        }
        measure
    }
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
