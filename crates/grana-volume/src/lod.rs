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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Calibration, ChannelInfo, Extent, Intensity, Level, Spacing, Statistics, VoxelFormat,
    };

    fn pyramid() -> Pyramid {
        let levels = [
            Extent::new(1944, 1624, 363),
            Extent::new(972, 812, 182),
            Extent::new(486, 406, 91),
            Extent::new(243, 203, 46),
            Extent::new(122, 102, 23),
            Extent::new(61, 51, 12),
        ];
        let levels = levels
            .iter()
            .enumerate()
            .map(|(level, extent)| {
                let scale = 1u32 << level;
                Level::new(
                    *extent,
                    Spacing::new(
                        0.01 * scale as f32,
                        0.01 * scale as f32,
                        0.02 * scale as f32,
                    ),
                )
            })
            .collect::<Vec<_>>();
        Pyramid::new(
            levels,
            6,
            vec![ChannelInfo::new(
                "labels",
                [0.2, 0.8, 0.2],
                Statistics::declared(Intensity::new(0.0, 1.0), crate::VoxelSemantics::Label),
                VoxelFormat::U8,
            )],
            1,
            1.0,
            Calibration::Recorded,
        )
    }

    #[test]
    fn anisotropic_axes_do_not_collapse_the_level() {
        let meter = LodMeter::new(&pyramid());
        for direction in [Vec3::Z, -Vec3::Z, Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y] {
            let measure = meter.at(direction, 0.1);
            assert!(
                measure > 1.0,
                "a 100 nm footprint on an anisotropic volume is coarser than level one, got {measure} for {direction}"
            );
        }
    }

    #[test]
    fn rotation_stays_continuous_across_axis_alignment() {
        let meter = LodMeter::new(&pyramid());
        let width = 0.018;
        let aligned = meter.at(Vec3::Z, width);
        for tilt in [0.001f32, 0.01, 0.1] {
            let direction = Vec3::new(tilt, 0.0, 1.0).normalize();
            let tilted = meter.at(direction, width);
            assert!(
                (tilted - aligned).abs() < 0.25,
                "a small tilt moved the level from {aligned} to {tilted}"
            );
        }
    }

    #[test]
    fn anisotropic_views_share_the_same_target_level() {
        let meter = LodMeter::new(&pyramid());
        let along_y = meter.at(Vec3::Y, 0.018);
        let along_x = meter.at(Vec3::X, 0.018);
        let across = meter.at(Vec3::Z, 0.018);
        assert_eq!(
            along_x.floor(),
            along_y.floor(),
            "the two in-plane axes target the same level: {along_x} and {along_y}"
        );
        assert_eq!(
            across.floor(),
            along_x.floor(),
            "the axial and lateral views target the same level: {across} and {along_x}"
        );
        assert!(
            (across - along_x).abs() < 1.0,
            "the axial spacing shifts the measure by less than one level: {across} and {along_x}"
        );
    }
}
