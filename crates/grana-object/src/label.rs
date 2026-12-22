use std::ops::Range;

use grana_core::Level;
use grana_geometry::{Ellipsoid, PackedMesh};

use crate::Shape;

const UNIT: f32 = 65535.0;

pub struct LabelRaster<'a> {
    shape: &'a Shape,
    level: Level,
    extent: [u32; 3],
    bounds: Vec<[Range<u32>; 3]>,
    planes: Vec<[usize; 3]>,
}

impl<'a> LabelRaster<'a> {
    pub fn new(shape: &'a Shape, level: Level) -> Self {
        let objects = shape.objects();
        assert!(
            u32::try_from(objects).is_ok(),
            "a label raster numbers at most {} objects",
            u32::MAX
        );
        let extent = level.extent();
        let extent = [extent.x(), extent.y(), extent.z()];
        let mut bounds = Vec::with_capacity(objects);
        let mut planes = Vec::with_capacity(objects);
        match shape {
            Shape::Spots(spots) => {
                for spot in spots.iter() {
                    let (low, high) = spot.ellipsoid().bounds();
                    bounds.push(cells(low, high, level, extent));
                    planes.push([0, 1, 2]);
                }
            }
            Shape::Mesh(mesh) => {
                for group in mesh.groups() {
                    let low = group.min();
                    let high = [0, 1, 2].map(|axis| low[axis] + UNIT * group.scale()[axis]);
                    let cells = cells(low, high, level, extent);
                    let spread = [0, 1, 2].map(|axis| cells[axis].end - cells[axis].start);
                    let plane = spread
                        .iter()
                        .enumerate()
                        .max_by_key(|(_, value)| **value)
                        .map_or(0, |(axis, _)| axis);
                    bounds.push(cells);
                    planes.push([plane, (plane + 1) % 3, (plane + 2) % 3]);
                }
            }
        }
        Self {
            shape,
            level,
            extent,
            bounds,
            planes,
        }
    }

    pub fn objects(&self) -> usize {
        self.bounds.len()
    }

    pub fn render(&self, x: Range<u32>, y: Range<u32>, z: Range<u32>) -> Vec<u32> {
        self.render_visible(None, x, y, z)
    }

    pub fn render_visible(
        &self,
        keep: Option<&[bool]>,
        x: Range<u32>,
        y: Range<u32>,
        z: Range<u32>,
    ) -> Vec<u32> {
        self.render_visible_with(
            keep,
            &|object| {
                u32::try_from(object + 1).expect("a label raster numbers its objects within a u32")
            },
            x,
            y,
            z,
        )
    }

    pub fn render_visible_with(
        &self,
        keep: Option<&[bool]>,
        assign: &dyn Fn(usize) -> u32,
        x: Range<u32>,
        y: Range<u32>,
        z: Range<u32>,
    ) -> Vec<u32> {
        let origin = [x.start, y.start, z.start];
        let ranges = [x, y, z];
        assert!(
            (0..3).all(|axis| {
                ranges[axis].start < ranges[axis].end && ranges[axis].end <= self.extent[axis]
            }),
            "a label chunk lies inside the level it rasterizes"
        );
        let extent = [0, 1, 2].map(|axis| ranges[axis].end - ranges[axis].start);
        let mut labels =
            vec![0u32; (extent[0] as usize) * (extent[1] as usize) * (extent[2] as usize)];
        let area = Area {
            origin,
            extent,
            level: self.level,
        };
        for (object, bounds) in self.bounds.iter().enumerate() {
            if keep.is_some_and(|keep| !keep.get(object).copied().unwrap_or(false)) {
                continue;
            }
            let overlap = [0, 1, 2].map(|axis| {
                bounds[axis].start.max(ranges[axis].start)..bounds[axis].end.min(ranges[axis].end)
            });
            if (0..3).any(|axis| overlap[axis].start >= overlap[axis].end) {
                continue;
            }
            let label = assign(object);
            if label == 0 {
                continue;
            }
            match self.shape {
                Shape::Spots(spots) => {
                    area.ellipsoid(spots[object].ellipsoid(), label, &mut labels)
                }
                Shape::Mesh(mesh) => self.mesh(mesh, object, overlap, &area, label, &mut labels),
            }
        }
        labels
    }

    fn mesh(
        &self,
        mesh: &PackedMesh,
        object: usize,
        overlap: [Range<u32>; 3],
        area: &Area,
        label: u32,
        labels: &mut [u32],
    ) {
        let group = mesh.groups()[object];
        let count = group.index_count() as usize / 3;
        if count == 0 {
            return;
        }
        let [plane, across, down] = self.planes[object];
        let mut triangles = Vec::with_capacity(count);
        let mut low = [i64::MAX; 2];
        let mut high = [i64::MIN; 2];
        for index in 0..count {
            let triangle = mesh
                .triangle(object, index)
                .map(|point| area.continuous(point));
            for (slot, axis) in [across, down].into_iter().enumerate() {
                for point in triangle {
                    let cell = point[axis].floor() as i64;
                    low[slot] = low[slot].min(cell);
                    high[slot] = high[slot].max(cell);
                }
            }
            triangles.push(triangle);
        }
        let mut origin = [0i64; 2];
        let mut limit = [0i64; 2];
        for (slot, axis) in [across, down].into_iter().enumerate() {
            origin[slot] = (low[slot]).max(i64::from(overlap[axis].start));
            limit[slot] = (high[slot] + 1).min(i64::from(overlap[axis].end));
        }
        crate::sweep::sweep(&triangles, plane, across, down, origin, limit, |cell| {
            area.set(cell, label, labels)
        });
    }
}

fn cells(low: [f32; 3], high: [f32; 3], level: Level, extent: [u32; 3]) -> [Range<u32>; 3] {
    let low = level.voxel_of(low);
    let high = level.voxel_of(high);
    [0, 1, 2].map(|axis| {
        let start = (low[axis].floor() as i64).clamp(0, i64::from(extent[axis])) as u32;
        let end = ((high[axis].ceil() as i64) + 1).clamp(0, i64::from(extent[axis])) as u32;
        start..end
    })
}

struct Area {
    origin: [u32; 3],
    extent: [u32; 3],
    level: Level,
}

impl Area {
    fn continuous(&self, point: [f32; 3]) -> [f32; 3] {
        self.level.voxel_of(point)
    }

    fn ellipsoid(&self, ellipsoid: Ellipsoid, label: u32, labels: &mut [u32]) {
        let center = ellipsoid.center();
        let radii = ellipsoid.radii();
        let continuous = self.continuous(center);
        let spacing = self.level.voxel();
        let mut low = [0u32; 3];
        let mut high = [0u32; 3];
        for axis in 0..3 {
            let reach = radii[axis] / spacing[axis];
            low[axis] = ((continuous[axis] - reach).floor() as i64)
                .max(i64::from(self.origin[axis])) as u32;
            high[axis] = (((continuous[axis] + reach).ceil() as i64) + 1)
                .min(i64::from(self.origin[axis] + self.extent[axis]))
                as u32;
            if high[axis] <= low[axis] {
                return;
            }
        }
        let mut cell = low;
        while cell[2] < high[2] {
            cell[1] = low[1];
            while cell[1] < high[1] {
                cell[0] = low[0];
                while cell[0] < high[0] {
                    let point = self.level.voxel_center(cell.map(|value| value as f32));
                    if ellipsoid.contains(point) {
                        self.set(cell.map(i64::from), label, labels);
                    }
                    cell[0] += 1;
                }
                cell[1] += 1;
            }
            cell[2] += 1;
        }
    }

    fn set(&self, cell: [i64; 3], label: u32, labels: &mut [u32]) {
        let mut local = [0usize; 3];
        for axis in 0..3 {
            let value = cell[axis] - i64::from(self.origin[axis]);
            if value < 0 || value >= i64::from(self.extent[axis]) {
                return;
            }
            local[axis] = value as usize;
        }
        let index =
            local[0] + self.extent[0] as usize * (local[1] + self.extent[1] as usize * local[2]);
        labels[index] = label;
    }
}
