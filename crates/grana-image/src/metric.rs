use std::ops::Range;

use glam::Vec3;
use grana_volume::{Basis, Extent, Filter, Level, Pyramid, VoxelData};
use grana_warp::Warp;

use crate::Error;
use crate::align;
use crate::image::Image;

pub struct Metric {
    pyramid: Pyramid,
}

impl Metric {
    pub fn of(pyramid: &Pyramid) -> Option<Self> {
        if pyramid
            .levels()
            .iter()
            .all(|level| level.basis().orthogonal())
        {
            return None;
        }
        let fine = pyramid.level(0);
        let basis = orthogonal(fine.basis());
        let center = Vec3::from(fine.center());
        let (low, high) = fine.bounds();
        let world = Vec3::from(high) - Vec3::from(low);
        let extent = Extent::new(
            axis_extent(world, basis, 0),
            axis_extent(world, basis, 1),
            axis_extent(world, basis, 2),
        );
        let levels = (0..pyramid.level_count())
            .map(|index| {
                let step = (1u32 << index) as f32;
                let level_basis = Basis::new(std::array::from_fn(|axis| {
                    (Vec3::from(basis.column(axis)) * step).to_array()
                }));
                let reach = Vec3::new(
                    extent.x().div_ceil(1 << index).max(1) as f32,
                    extent.y().div_ceil(1 << index).max(1) as f32,
                    extent.z().div_ceil(1 << index).max(1) as f32,
                );
                let origin = center - level_basis.matrix() * (0.5 * reach);
                Level::placed(reach_extent(reach), level_basis, origin.to_array())
            })
            .collect::<Vec<_>>();
        Some(Self {
            pyramid: Pyramid::placed(
                levels,
                pyramid.stored(),
                pyramid.channels().to_vec(),
                pyramid.frame_count(),
                pyramid.frame_interval(),
                pyramid.placement(),
                pyramid.calibration(),
            ),
        })
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    pub fn read_region(
        &self,
        image: &Image,
        time: u32,
        level: usize,
        channel: usize,
        ranges: &[Range<u32>; 3],
        warp: &Warp,
    ) -> Result<VoxelData, Error> {
        let fill = image.fill(channel)?;
        let semantics = image.pyramid().channels()[channel].semantics();
        let no_data = image.pyramid().channels()[channel].no_data();
        let filter = if semantics.reduction().averages() {
            Filter::Linear
        } else {
            Filter::Nearest
        };
        let source = image.pyramid().level(level);
        let target = self.pyramid.level(level);
        let limits = [
            source.extent().x(),
            source.extent().y(),
            source.extent().z(),
        ];
        let Some(gather) = gather(source, target, ranges, warp, limits) else {
            return Ok(align::filled(fill, ranges));
        };
        let data = image.read_region(time, level, channel, &gather, &Warp::IDENTITY)?;
        let dims = [
            (gather[0].end - gather[0].start) as usize,
            (gather[1].end - gather[1].start) as usize,
            (gather[2].end - gather[2].start) as usize,
        ];
        assert_eq!(
            data.voxel_count(),
            dims[0] * dims[1] * dims[2],
            "the gathered region holds every source voxel"
        );
        let width = (ranges[0].end - ranges[0].start) as usize;
        let height = (ranges[1].end - ranges[1].start) as usize;
        let depth = (ranges[2].end - ranges[2].start) as usize;
        let matrix = target.basis().matrix();
        let inverse = source.basis().inverse();
        let origin = Vec3::from(target.origin()) - Vec3::from(source.origin());
        let start = Vec3::new(
            ranges[0].start as f32,
            ranges[1].start as f32,
            ranges[2].start as f32,
        );
        let first = Vec3::new(
            gather[0].start as f32,
            gather[1].start as f32,
            gather[2].start as f32,
        );
        let mut samples = Vec::with_capacity(width * height * depth);
        for z in 0..depth {
            for y in 0..height {
                for x in 0..width {
                    let at = start + Vec3::new(x as f32, y as f32, z as f32);
                    let world = target.corner((at + Vec3::splat(0.5)).to_array());
                    let delta = source.basis().untransform(warp.sample(world));
                    let point = inverse * (origin + matrix * at) + Vec3::from(delta);
                    let position = (point - first).to_array().map(f64::from);
                    samples.push(
                        data.sample(dims, position, filter, no_data)
                            .map_or(fill.sample(), |value| value as f32),
                    );
                }
            }
        }
        let mut iter = samples.into_iter();
        Ok(VoxelData::from_values(
            data.format(),
            width * height * depth,
            || f64::from(iter.next().expect("a resampled voxel names its sample")),
        ))
    }
}

fn gather(
    source: Level,
    target: Level,
    ranges: &[Range<u32>; 3],
    warp: &Warp,
    limits: [u32; 3],
) -> Option<[Range<u32>; 3]> {
    let matrix = target.basis().matrix();
    let inverse = source.basis().inverse();
    let origin = Vec3::from(target.origin()) - Vec3::from(source.origin());
    let world_origin = Vec3::from(target.origin());
    let mut world_low = Vec3::splat(f32::INFINITY);
    let mut world_high = Vec3::splat(f32::NEG_INFINITY);
    for corner in 0..8usize {
        let index = [0, 1, 2].map(|axis| {
            if (corner >> axis) & 1 == 1 {
                ranges[axis].end as f32 + 0.5
            } else {
                ranges[axis].start as f32 - 0.5
            }
        });
        let point = world_origin + matrix * Vec3::from(index);
        world_low = world_low.min(point);
        world_high = world_high.max(point);
    }
    let magnitude = warp.bound(world_low.to_array(), world_high.to_array());
    let pad = [0, 1, 2].map(|axis| {
        let row = inverse.row(axis);
        magnitude * (row.x.abs() + row.y.abs() + row.z.abs()) + 1.0
    });
    let mut low = Vec3::splat(f32::INFINITY);
    let mut high = Vec3::splat(f32::NEG_INFINITY);
    let mut corner_of = [[0u32; 3]; 8];
    for (corner, slot) in corner_of.iter_mut().enumerate() {
        for axis in 0..3 {
            let range = &ranges[axis];
            slot[axis] = if corner & (1 << axis) == 0 {
                range.start
            } else {
                range.end
            };
        }
    }
    for corner in corner_of {
        let index = Vec3::new(corner[0] as f32, corner[1] as f32, corner[2] as f32);
        let point = inverse * (origin + matrix * index);
        low = low.min(point);
        high = high.max(point);
    }
    let mut gathered = [0..0, 0..0, 0..0];
    for axis in 0..3 {
        let limit = i64::from(limits[axis]);
        let first_edge = low[axis] - pad[axis];
        let last_edge = high[axis] + pad[axis];
        if last_edge < 0.0 || first_edge > (limit - 1) as f32 {
            return None;
        }
        let first = (first_edge.floor() as i64).clamp(0, limit - 1);
        let last = ((last_edge.floor() as i64) + 2).clamp(first + 1, limit);
        gathered[axis] = first as u32..last as u32;
    }
    Some(gathered)
}

fn axis_extent(world: Vec3, basis: Basis, axis: usize) -> u32 {
    let column = Vec3::from(basis.column(axis));
    let reach = column.normalize().abs().dot(world) / column.length();
    reach.ceil().max(1.0) as u32
}

fn orthogonal(basis: Basis) -> Basis {
    let columns = [0, 1, 2].map(|axis| Vec3::from(basis.column(axis)));
    let lengths = columns.map(Vec3::length);
    let first = columns[0] / lengths[0];
    let second = (columns[1] - first * columns[1].dot(first)).normalize();
    let third = first.cross(second);
    let scale = (basis.determinant().abs() / (lengths[0] * lengths[1] * lengths[2])).cbrt();
    Basis::new([
        (first * (lengths[0] * scale)).to_array(),
        (second * (lengths[1] * scale)).to_array(),
        (third * (lengths[2] * scale)).to_array(),
    ])
}

fn reach_extent(reach: Vec3) -> Extent {
    Extent::new(
        reach.x.max(1.0) as u32,
        reach.y.max(1.0) as u32,
        reach.z.max(1.0) as u32,
    )
}
