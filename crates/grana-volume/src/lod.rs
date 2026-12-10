use glam::Vec3;

use crate::{BRICK_SIDE, PADDED_SIDE, Pyramid};

pub(crate) const LEVEL_UNION_WIDTH: f32 = 1.0;

pub const LEVEL_MARGIN: f32 = 1.0;

pub struct LodMeter {
    columns: [Vec3; 3],
    extents: [f32; 3],
    ratios: Vec<[f32; 3]>,
}

impl LodMeter {
    pub fn new(pyramid: &Pyramid) -> Self {
        let basis = pyramid.level(0).basis();
        let finest = pyramid.level(0).voxel();
        let mut columns = [Vec3::ZERO; 3];
        let mut extents = [0.0f32; 3];
        for axis in 0..3 {
            columns[axis] = basis.matrix().col(axis);
            extents[axis] = columns[axis].length().max(1.0e-9);
        }
        let ratios = (0..pyramid.level_count())
            .map(|level| {
                let voxel = pyramid.level(level).voxel();
                [
                    voxel[0] / finest[0].max(1.0e-9),
                    voxel[1] / finest[1].max(1.0e-9),
                    voxel[2] / finest[2].max(1.0e-9),
                ]
            })
            .collect();
        Self {
            columns,
            extents,
            ratios,
        }
    }

    pub fn at(&self, direction: Vec3, width: f32) -> f32 {
        self.measure(self.need(direction, width))
    }

    fn need(&self, direction: Vec3, width: f32) -> Vec3 {
        let mut need = Vec3::ZERO;
        for axis in 0..3 {
            let extent = self.extents[axis];
            let cosine = direction.dot(self.columns[axis]) / extent;
            let reach = width * (1.0 - cosine * cosine).max(0.0).sqrt();
            need[axis] = reach / extent;
        }
        need
    }

    fn violation(&self, level: usize, need: Vec3) -> f32 {
        let ratio = self.ratios[level];
        let mut worst = 0.0f32;
        for axis in 0..3 {
            worst = worst.max(ratio[axis] / need[axis].max(1.0e-9));
        }
        worst.max(1.0e-9)
    }

    fn measure(&self, need: Vec3) -> f32 {
        let count = self.ratios.len();
        let mut measure = (count - 1) as f32;
        for level in 0..count - 1 {
            let fine = self.violation(level, need);
            let coarse = self.violation(level + 1, need);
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
