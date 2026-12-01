use std::collections::HashMap as StdHashMap;
use std::ops::Range;

use foldhash::fast::RandomState;

type FastMap<K, V> = StdHashMap<K, V, RandomState>;

use glam::Vec3;
use grana_geometry::marching::{CORNER, EDGE_CORNER};
use grana_geometry::mc33;
use grana_geometry::{Mesh, MeshVertex};
use grana_volume::{Level, VoxelValue};
use rayon::prelude::*;

use crate::cube::{CUBE, CubeSet, Cubes, offset};

const WORD: usize = 64;
const BACKGROUND: u32 = 0;
const BACKGROUND_TOLERANCE: f32 = 0.5;
const PIECE_PLANES: u32 = 8;
const BAND_RADIUS: f32 = 4.0;
const SMOOTH_SIGMA: f32 = 0.8;
const KERNEL_WIDTH: f32 = 3.0;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct EdgeKey {
    label: u32,
    x: u32,
    y: u32,
    z: u32,
    axis: u8,
}

pub trait TraceVoxel: VoxelValue + PartialEq + Send + Sync {
    fn label(self) -> u32;

    fn background(value: f32) -> Self {
        <Self as VoxelValue>::from_f32((value + BACKGROUND_TOLERANCE).floor().max(f32::MIN))
    }
}

macro_rules! narrow_voxel {
    ($($format:ty),*) => {
        $(
            impl TraceVoxel for $format {
                fn label(self) -> u32 {
                    u32::from(self)
                }
            }
        )*
    };
}

macro_rules! signed_voxel {
    ($($format:ty),*) => {
        $(
            impl TraceVoxel for $format {
                fn label(self) -> u32 {
                    match self <= 0 {
                        true => BACKGROUND,
                        false => u32::try_from(self)
                            .expect("a traced label fits the u32 object range"),
                    }
                }
            }
        )*
    };
}

impl TraceVoxel for u32 {
    fn label(self) -> u32 {
        self
    }
}

impl TraceVoxel for u64 {
    fn label(self) -> u32 {
        u32::try_from(self).expect("a traced label fits the u32 object range")
    }
}

impl TraceVoxel for i8 {
    fn label(self) -> u32 {
        match self <= 0 {
            true => BACKGROUND,
            false => u32::try_from(self).expect("a positive i8 fits the u32 object range"),
        }
    }
}

impl TraceVoxel for i16 {
    fn label(self) -> u32 {
        match self <= 0 {
            true => BACKGROUND,
            false => u32::try_from(self).expect("a positive i16 fits the u32 object range"),
        }
    }
}

narrow_voxel!(u8, u16);
signed_voxel!(i32, i64);

impl TraceVoxel for f32 {
    fn label(self) -> u32 {
        self.round().max(0.0) as u32
    }

    fn background(value: f32) -> Self {
        value
    }
}

impl TraceVoxel for f64 {
    fn label(self) -> u32 {
        self.round().max(0.0) as u32
    }

    fn background(value: f32) -> Self {
        f64::from(value)
    }
}

pub struct TraceBand<'a> {
    level: Level,
    origin: [u32; 3],
    extent: [u32; 3],
    cells: [Range<u32>; 3],
    cubes: &'a Cubes,
}

impl<'a> TraceBand<'a> {
    pub fn new(level: Level, origin: [u32; 3], cells: [Range<u32>; 3], cubes: &'a Cubes) -> Self {
        let extent = cubes.extent();
        for axis in 0..3 {
            assert!(
                cells[axis].start < cells[axis].end && cells[axis].end <= extent[axis],
                "a label band emits cells inside its extent"
            );
        }
        Self {
            level,
            origin,
            extent,
            cells,
            cubes,
        }
    }
}

struct Metric {
    tensor: [f32; 9],
    band: f32,
    search_reach: [i32; 3],
    kernel: Vec<([i32; 3], f32)>,
    kernel_reach: [i32; 3],
}

impl Metric {
    fn of(level: Level) -> Self {
        Self::with(level, BAND_RADIUS, SMOOTH_SIGMA)
    }

    fn with(level: Level, radius: f32, width: f32) -> Self {
        let matrix = level.basis().matrix();
        let tensor = matrix.transpose() * matrix;
        let scale = matrix.determinant().abs().cbrt().max(1.0e-6);
        let band = radius * scale;
        let sigma = width * scale;
        let inverse = tensor.inverse();
        let reach = |radius: f32| {
            [0, 1, 2].map(|axis| {
                let variance = inverse.col(axis)[axis].max(0.0);
                (radius * variance.sqrt()).ceil() as i32 + 1
            })
        };
        let search_reach = reach(band);
        let kernel_reach = reach(KERNEL_WIDTH * sigma);
        let mut kernel = Vec::new();
        let mut weight_sum = 0.0f64;
        let cutoff = KERNEL_WIDTH * sigma;
        for z in -kernel_reach[2]..=kernel_reach[2] {
            for y in -kernel_reach[1]..=kernel_reach[1] {
                for x in -kernel_reach[0]..=kernel_reach[0] {
                    let delta = Vec3::new(x as f32, y as f32, z as f32);
                    let squared = delta.dot(tensor * delta);
                    if squared > cutoff * cutoff {
                        continue;
                    }
                    let weight = f64::from((-squared / (2.0 * sigma * sigma)).exp());
                    weight_sum += weight;
                    kernel.push(([x, y, z], weight));
                }
            }
        }
        assert!(weight_sum > 0.0, "a smoothing kernel carries weight");
        let kernel = kernel
            .into_iter()
            .map(|(delta, weight)| (delta, (weight / weight_sum) as f32))
            .collect();
        Self {
            tensor: tensor.to_cols_array(),
            band,
            search_reach,
            kernel,
            kernel_reach,
        }
    }

    fn dilation(&self) -> u32 {
        self.kernel_reach.iter().copied().max().unwrap_or(0) as u32 + 1
    }

    fn halo(&self) -> u32 {
        (self.search_reach[2] + self.kernel_reach[2] + 2) as u32 + crate::close::HALO
    }
}

pub fn trace_halo(level: Level) -> u32 {
    Metric::of(level).halo()
}

struct Field<'a, L: TraceVoxel> {
    level: Level,
    origin: [u32; 3],
    extent: [u32; 3],
    cells: [Range<u32>; 3],
    cubes: &'a CubeSet<L>,
    background: L,
}

impl<'a, L: TraceVoxel> Field<'a, L> {
    fn of(
        level: Level,
        origin: [u32; 3],
        extent: [u32; 3],
        cells: [Range<u32>; 3],
        cubes: &'a CubeSet<L>,
    ) -> Self {
        Self {
            level,
            origin,
            extent,
            cells,
            cubes,
            background: cubes.background(),
        }
    }

    fn at(&self, voxel: [i32; 3]) -> L {
        if (0..3).any(|axis| voxel[axis] < 0 || voxel[axis] as u32 >= self.extent[axis]) {
            return self.background;
        }
        let voxel = voxel.map(|value| value as u32);
        let cube = voxel.map(|value| value / CUBE);
        let Some(values) = self.cubes.core(cube) else {
            return self.background;
        };
        values[offset(voxel.map(|value| value % CUBE))]
    }

    fn label(&self, voxel: [i32; 3]) -> u32 {
        self.at(voxel).label()
    }
}

fn voxel_key(voxel: [i32; 3]) -> u64 {
    const BIAS: u64 = 1 << 20;
    let mut key = 0u64;
    for (axis, component) in voxel.iter().enumerate() {
        let value = *component as i64 + BIAS as i64;
        debug_assert!((0..(1 << 21)).contains(&value), "a voxel key fits its bits");
        key |= (value as u64) << (21 * axis);
    }
    key
}

struct Faces {
    bins: FastMap<u64, Vec<usize>>,
    centers: Vec<[f32; 3]>,
    normals: Vec<usize>,
    tensor: [f32; 9],
    bin_scale: f32,
}

impl Faces {
    fn of<L: TraceVoxel>(field: &Field<'_, L>, metric: &Metric, cells: &Range<u32>) -> Self {
        let reach = metric.search_reach;
        let kernel = metric.kernel_reach;
        let scope = [
            (field.cells[0].start as i32 - kernel[0] - reach[0])
                ..(field.cells[0].end as i32 + kernel[0] + reach[0] + 1),
            (field.cells[1].start as i32 - kernel[1] - reach[1])
                ..(field.cells[1].end as i32 + kernel[1] + reach[1] + 1),
            (cells.start as i32 - kernel[2] - reach[2])
                ..(cells.end as i32 + kernel[2] + reach[2] + 1),
        ];
        let mut centers = Vec::new();
        let mut normals = Vec::new();
        for z in scope[2].clone() {
            for y in scope[1].clone() {
                for x in scope[0].clone() {
                    if field.at([x, y, z]) == field.background {
                        continue;
                    }
                    let label = field.at([x, y, z]).label();
                    for axis in 0..3 {
                        for direction in [-1i32, 1] {
                            let mut neighbour = [x, y, z];
                            neighbour[axis] += direction;
                            if field.at(neighbour).label() == label {
                                continue;
                            }
                            let mut centre = [x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5];
                            centre[axis] += direction as f32 * 0.5;
                            centers.push(centre);
                            normals.push(axis);
                        }
                    }
                }
            }
        }
        let mut faces = Self {
            bins: FastMap::default(),
            centers,
            normals,
            tensor: metric.tensor,
            bin_scale: metric.band * 0.75,
        };
        for index in 0..faces.centers.len() {
            let key = faces.bin_key(faces.centers[index]);
            faces.bins.entry(key).or_default().push(index);
        }
        faces
    }

    fn bin_key(&self, point: [f32; 3]) -> u64 {
        const BIAS: i64 = 1 << 20;
        let mut key = 0u64;
        for (axis, component) in point.iter().enumerate() {
            let index = (*component / self.bin_scale).floor() as i64 + BIAS;
            debug_assert!((0..(1 << 21)).contains(&index), "a face bin fits its bits");
            key |= (index as u64) << (21 * axis);
        }
        key
    }

    fn query(&self, centre: [f32; 3], metric: &Metric) -> f32 {
        let mut best = metric.band * metric.band;
        let base = [0, 1, 2].map(|axis| (centre[axis] / self.bin_scale).floor() as i64);
        for bz in -1..=1i64 {
            for by in -1..=1i64 {
                for bx in -1..=1i64 {
                    const BIAS: i64 = 1 << 20;
                    let bin = [base[0] + bx, base[1] + by, base[2] + bz];
                    let mut key = 0u64;
                    for (axis, component) in bin.iter().enumerate() {
                        key |= ((*component + BIAS) as u64) << (21 * axis);
                    }
                    let Some(faces) = self.bins.get(&key) else {
                        continue;
                    };
                    for index in faces {
                        let squared = self.squared_point_face(
                            centre,
                            self.centers[*index],
                            self.normals[*index],
                        );
                        best = best.min(squared);
                    }
                }
            }
        }
        best.sqrt().min(metric.band)
    }

    fn squared_point_face(&self, point: [f32; 3], centre: [f32; 3], normal: usize) -> f32 {
        let mut excess = [0.0f32; 3];
        for axis in 0..3 {
            let delta = (point[axis] - centre[axis]).abs();
            excess[axis] = if axis == normal {
                delta
            } else {
                (delta - 0.5).max(0.0)
            };
        }
        let mut squared = 0.0f32;
        for row in 0..3 {
            for column in 0..3 {
                squared += excess[row] * self.tensor[row * 3 + column] * excess[column];
            }
        }
        squared
    }
}

struct Smooth<'a, 'b, L: TraceVoxel> {
    field: &'a Field<'b, L>,
    metric: &'a Metric,
    faces: &'a Faces,
    distances: FastMap<u64, f32>,
    values: FastMap<(u32, u64), f32>,
}

impl<'a, 'b, L: TraceVoxel> Smooth<'a, 'b, L> {
    fn of(field: &'a Field<'b, L>, metric: &'a Metric, faces: &'a Faces) -> Self {
        Self {
            field,
            metric,
            faces,
            distances: FastMap::default(),
            values: FastMap::default(),
        }
    }

    fn distance(&mut self, voxel: [i32; 3]) -> f32 {
        let key = voxel_key(voxel);
        if let Some(distance) = self.distances.get(&key) {
            return *distance;
        }
        let centre = [
            voxel[0] as f32 + 0.5,
            voxel[1] as f32 + 0.5,
            voxel[2] as f32 + 0.5,
        ];
        let distance = self.faces.query(centre, self.metric);
        self.distances.insert(key, distance);
        distance
    }

    fn value(&mut self, label: u32, voxel: [i32; 3]) -> f32 {
        let key = (label, voxel_key(voxel));
        if let Some(value) = self.values.get(&key) {
            return *value;
        }
        let exact = self.distance(voxel);
        let sign = if self.field.label(voxel) == label {
            -1.0
        } else {
            1.0
        };
        let mut sum = 0.0f32;
        for index in 0..self.metric.kernel.len() {
            let (delta, weight) = self.metric.kernel[index];
            let support = [0, 1, 2].map(|axis| voxel[axis] + delta[axis]);
            let distance = self.distance(support);
            let support_sign = if self.field.label(support) == label {
                -1.0
            } else {
                1.0
            };
            sum += weight * support_sign * distance;
        }
        let value = if sum == 0.0 || sum.signum() == sign {
            sum
        } else {
            sign * exact
        };
        self.values.insert(key, value);
        value
    }

    fn gradient(&mut self, label: u32, voxel: [i32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|axis| {
            let mut forward = voxel;
            let mut backward = voxel;
            forward[axis] += 1;
            backward[axis] -= 1;
            (self.value(label, forward) - self.value(label, backward)) * 0.5
        })
    }
}

struct Active {
    low: [u32; 3],
    span: [usize; 3],
    words: usize,
    bits: Vec<u64>,
}

impl Active {
    fn of<L: TraceVoxel>(field: &Field<'_, L>, cells: &Range<u32>, dilation: u32) -> Self {
        let low = [field.cells[0].start, field.cells[1].start, cells.start];
        let span = [
            (field.cells[0].end - low[0]) as usize,
            (field.cells[1].end - low[1]) as usize,
            (cells.end - cells.start) as usize,
        ];
        let words = span[0].div_ceil(WORD);
        let mut active = Self {
            low,
            span,
            words,
            bits: vec![0u64; words * span[1] * span[2]],
        };
        let high = [
            low[0] + span[0] as u32 - 1,
            low[1] + span[1] as u32 - 1,
            low[2] + span[2] as u32 - 1,
        ];
        let voxels = [0, 1, 2].map(|axis| {
            low[axis].saturating_sub(1)..high[axis].saturating_add(2).min(field.extent[axis])
        });
        let layers = voxels[2].start / CUBE..voxels[2].end.div_ceil(CUBE);
        for (cube, values) in field.cubes.occupied(layers) {
            let first = cube.map(|value| value * CUBE);
            let last =
                [0, 1, 2].map(|axis| first[axis].saturating_add(CUBE).min(field.extent[axis]));
            let range = [0, 1, 2]
                .map(|axis| voxels[axis].start.max(first[axis])..voxels[axis].end.min(last[axis]));
            for z in range[2].clone() {
                for y in range[1].clone() {
                    let row = offset([0, y - first[1], z - first[2]]);
                    for x in range[0].clone() {
                        let value = values[row + (x - first[0]) as usize];
                        if value != field.background {
                            active.mark(low, high, [x, y, z], dilation);
                        }
                    }
                }
            }
        }
        active
    }

    fn mark(&mut self, low: [u32; 3], high: [u32; 3], voxel: [u32; 3], dilation: u32) {
        let range = [0, 1, 2].map(|axis| {
            voxel[axis].saturating_sub(dilation).max(low[axis])
                ..=voxel[axis].saturating_add(dilation).min(high[axis])
        });
        for z in range[2].clone() {
            for y in range[1].clone() {
                let line = (z - low[2]) as usize * self.span[1] + (y - low[1]) as usize;
                for x in range[0].clone() {
                    let column = (x - low[0]) as usize;
                    self.bits[line * self.words + column / WORD] |= 1u64 << (column % WORD);
                }
            }
        }
    }
}

#[derive(Default)]
struct Piece {
    labels: Vec<u32>,
    slots: FastMap<u32, usize>,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    objects: Vec<u32>,
    edge_keys: Vec<EdgeKey>,
    keys: FastMap<EdgeKey, u32>,
    indices: Vec<u32>,
    triangle_normals: Vec<[f32; 3]>,
    triangle_volumes: Vec<f32>,
    base: u32,
    frontier: u32,
    shell_low: [u32; 3],
    shell_high: [u32; 3],
}

impl Piece {
    fn trace<L: TraceVoxel>(field: &Field<'_, L>, metric: &Metric, cells: Range<u32>) -> Self {
        let mut piece = Self {
            base: field.origin[2] + cells.start,
            frontier: field.origin[2] + cells.end,
            shell_low: [0, 1, 2].map(|axis| field.origin[axis] + field.cells[axis].start),
            shell_high: [0, 1, 2].map(|axis| field.origin[axis] + field.cells[axis].end),
            ..Self::default()
        };
        let active = Active::of(field, &cells, metric.dilation());
        let faces = Faces::of(field, metric, &cells);
        let mut smooth = Smooth::of(field, metric, &faces);
        for z in cells {
            for y in field.cells[1].clone() {
                let row =
                    (z - active.low[2]) as usize * active.span[1] + (y - active.low[1]) as usize;
                for word in 0..active.words {
                    let mut bits = active.bits[row * active.words + word];
                    while bits != 0 {
                        let column = word * WORD + bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        let cell = [active.low[0] + column as u32, y, z];
                        piece.cell(&mut smooth, cell);
                    }
                }
            }
        }
        piece.measure();
        piece
    }

    fn measure(&mut self) {
        let triangles = self.indices.len() / 3;
        self.triangle_normals.reserve(triangles);
        self.triangle_volumes.reserve(triangles);
        for triangle in self.indices.as_chunks::<3>().0 {
            let points = triangle.map(|vertex| self.positions[vertex as usize]);
            let cross = (Vec3::from(points[1]) - Vec3::from(points[0]))
                .cross(Vec3::from(points[2]) - Vec3::from(points[0]));
            self.triangle_normals.push(cross.to_array());
            self.triangle_volumes.push(
                Vec3::from(points[0]).dot(Vec3::from(points[1]).cross(Vec3::from(points[2]))),
            );
        }
    }

    fn cell<L: TraceVoxel>(&mut self, smooth: &mut Smooth<'_, '_, L>, cell: [u32; 3]) {
        let base_cell = cell.map(|value| value as i32);
        let mut corner_labels = [BACKGROUND; 8];
        let mut distinct = [BACKGROUND; 8];
        let mut count = 0usize;
        for corner in 0..8 {
            let point = CORNER[corner];
            let voxel = [
                base_cell[0] + point[0] as i32,
                base_cell[1] + point[1] as i32,
                base_cell[2] + point[2] as i32,
            ];
            let label = smooth.field.label(voxel);
            corner_labels[corner] = label;
            if label != BACKGROUND && !distinct[..count].contains(&label) {
                distinct[count] = label;
                count += 1;
            }
        }
        for label in distinct[..count].iter().copied() {
            let mut values = [0.0f32; 8];
            let mut bits = 0usize;
            for corner in 0..8 {
                let point = CORNER[corner];
                let voxel = [
                    base_cell[0] + point[0] as i32,
                    base_cell[1] + point[1] as i32,
                    base_cell[2] + point[2] as i32,
                ];
                let value = smooth.value(label, voxel);
                values[corner] = value;
                if value < 0.0 {
                    bits |= 1 << corner;
                }
            }
            if bits == 0 || bits == 0xFF {
                continue;
            }
            let slot = self.slot(label);
            let facet = mc33::triangles(&values);
            let mut centre = None;
            for triple in &facet.triples[..facet.count] {
                let mut vertices = [0u32; 3];
                for (offset, vertex) in vertices.iter_mut().enumerate() {
                    *vertex = if triple[offset] == mc33::CENTER {
                        centre.unwrap_or_else(|| {
                            let vertex = self.centre(smooth, label, slot, cell, &values);
                            centre = Some(vertex);
                            vertex
                        })
                    } else {
                        self.edge(smooth, label, slot, cell, triple[offset] as usize, &values)
                    };
                }
                if vertices[0] == vertices[1]
                    || vertices[1] == vertices[2]
                    || vertices[2] == vertices[0]
                {
                    continue;
                }
                self.indices.extend_from_slice(&vertices);
            }
        }
    }

    fn centre<L: TraceVoxel>(
        &mut self,
        smooth: &mut Smooth<'_, '_, L>,
        label: u32,
        slot: usize,
        cell: [u32; 3],
        values: &[f32; 8],
    ) -> u32 {
        let mean = Vec3::new(
            cell[0] as f32 + 0.5,
            cell[1] as f32 + 0.5,
            cell[2] as f32 + 0.5,
        );
        let mut gradient = Vec3::ZERO;
        let mut count = 0.0f32;
        let base_cell = cell.map(|value| value as i32);
        for edge in EDGE_CORNER {
            let [first, second] = edge;
            if values[first] * values[second] >= 0.0 {
                continue;
            }
            let start = values[first];
            let end = values[second];
            let denominator = start - end;
            let t = if denominator == 0.0 {
                0.5
            } else {
                (start / denominator).clamp(0.0, 1.0)
            };
            let mut axis = 0usize;
            for component in 0..3 {
                if CORNER[first][component] != CORNER[second][component] {
                    axis = component;
                }
            }
            let near_voxel = [
                base_cell[0] + CORNER[first][0].min(CORNER[second][0]) as i32,
                base_cell[1] + CORNER[first][1].min(CORNER[second][1]) as i32,
                base_cell[2] + CORNER[first][2].min(CORNER[second][2]) as i32,
            ];
            let mut far_voxel = near_voxel;
            far_voxel[axis] += 1;
            let gradient_near = smooth.gradient(label, near_voxel);
            let gradient_far = smooth.gradient(label, far_voxel);
            gradient += Vec3::new(
                gradient_near[0] * (1.0 - t) + gradient_far[0] * t,
                gradient_near[1] * (1.0 - t) + gradient_far[1] * t,
                gradient_near[2] * (1.0 - t) + gradient_far[2] * t,
            );
            count += 1.0;
        }
        let gradient = gradient / count.max(1.0);
        let normal = smooth.field.level.basis().gradient(gradient.to_array());
        let normal = Vec3::from(normal).normalize_or(Vec3::Z);
        let vertex = self.positions.len() as u32;
        let absolute = [0, 1, 2].map(|axis| smooth.field.origin[axis] as f32 + mean[axis]);
        self.positions
            .push(smooth.field.level.voxel_center(absolute));
        self.normals.push(normal.to_array());
        self.objects.push(slot as u32);
        self.edge_keys.push(EdgeKey {
            label,
            x: 0,
            y: 0,
            z: 0,
            axis: u8::MAX,
        });
        vertex
    }

    fn slot(&mut self, label: u32) -> usize {
        if let Some(slot) = self.slots.get(&label) {
            return *slot;
        }
        let slot = self.labels.len();
        self.slots.insert(label, slot);
        self.labels.push(label);
        slot
    }

    fn edge<L: TraceVoxel>(
        &mut self,
        smooth: &mut Smooth<'_, '_, L>,
        label: u32,
        slot: usize,
        cell: [u32; 3],
        edge: usize,
        values: &[f32; 8],
    ) -> u32 {
        let [first, second] = EDGE_CORNER[edge];
        let corner = [CORNER[first], CORNER[second]];
        let mut low = [0u32; 3];
        let mut axis = 0usize;
        for component in 0..3 {
            low[component] =
                cell[component] + corner[0][component].min(corner[1][component]) as u32;
            if corner[0][component] != corner[1][component] {
                axis = component;
            }
        }
        let absolute = [0, 1, 2].map(|component| smooth.field.origin[component] + low[component]);
        let key = EdgeKey {
            label,
            x: absolute[0],
            y: absolute[1],
            z: absolute[2],
            axis: axis as u8,
        };
        if let Some(vertex) = self.keys.get(&key) {
            return *vertex;
        }
        let (near, far) = if corner[0][axis] < corner[1][axis] {
            (first, second)
        } else {
            (second, first)
        };
        let start = values[near];
        let end = values[far];
        let denominator = start - end;
        let t = if denominator == 0.0 {
            0.5
        } else {
            (start / denominator).clamp(0.0, 1.0)
        };
        let point = [0, 1, 2].map(|component| {
            let along = if component == axis { t } else { 0.0 };
            absolute[component] as f32 + along
        });
        let near_voxel = [low[0] as i32, low[1] as i32, low[2] as i32];
        let mut far_voxel = near_voxel;
        far_voxel[axis] += 1;
        let gradient_near = smooth.gradient(label, near_voxel);
        let gradient_far = smooth.gradient(label, far_voxel);
        let index_gradient = [0, 1, 2]
            .map(|component| gradient_near[component] * (1.0 - t) + gradient_far[component] * t);
        let normal = smooth.field.level.basis().gradient(index_gradient);
        let normal = Vec3::from(normal).normalize_or(Vec3::Z);
        let vertex = self.positions.len() as u32;
        self.positions.push(smooth.field.level.voxel_center(point));
        self.normals.push(normal.to_array());
        self.objects.push(slot as u32);
        self.edge_keys.push(key);
        self.keys.insert(key, vertex);
        vertex
    }
}

pub struct Traced {
    pub mesh: Mesh,
    pub labels: Vec<u32>,
    pub volumes: Vec<f64>,
    pub areas: Vec<f64>,
}

#[derive(Default)]
pub struct Tracer {
    labels: Vec<u32>,
    slots: FastMap<u32, usize>,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    objects: Vec<u32>,
    keys: FastMap<EdgeKey, u32>,
    piece_keys: FastMap<EdgeKey, u32>,
    indices: Vec<u32>,
    volume: Vec<f64>,
    area: Vec<f64>,
}

impl Tracer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    pub fn push(&mut self, band: TraceBand<'_>) {
        let TraceBand {
            level,
            origin,
            extent,
            cells,
            cubes,
        } = band;
        macro_rules! field {
            ($set:expr) => {
                Field::of(level, origin, extent, cells, $set)
            };
        }
        match cubes {
            Cubes::U8(set) => self.band(field!(set)),
            Cubes::U16(set) => self.band(field!(set)),
            Cubes::U32(set) => self.band(field!(set)),
            Cubes::U64(set) => self.band(field!(set)),
            Cubes::I8(set) => self.band(field!(set)),
            Cubes::I16(set) => self.band(field!(set)),
            Cubes::I32(set) => self.band(field!(set)),
            Cubes::I64(set) => self.band(field!(set)),
            Cubes::F32(set) => self.band(field!(set)),
            Cubes::F64(set) => self.band(field!(set)),
        }
    }

    fn band<L: TraceVoxel>(&mut self, field: Field<'_, L>) {
        let metric = Metric::of(field.level);
        let cells = field.cells[2].clone();
        let planes = cells.end - cells.start;
        let threads = rayon::current_num_threads().max(1) as u32;
        let pieces = planes.div_ceil(PIECE_PLANES).clamp(1, threads);
        let step = planes.div_ceil(pieces);
        let ranges = (0..pieces)
            .map(|index| {
                let start = cells.start + index * step;
                start..start.saturating_add(step).min(cells.end)
            })
            .filter(|range| !range.is_empty())
            .collect::<Vec<_>>();
        let traced = ranges
            .into_par_iter()
            .map(|range| Piece::trace(&field, &metric, range))
            .collect::<Vec<_>>();
        for piece in traced {
            let frontier = piece.frontier;
            self.absorb(piece);
            self.piece_keys.retain(|key, _| key.z >= frontier);
        }
        self.piece_keys.clear();
    }

    fn push_vertex(&mut self, position: [f32; 3], normal: [f32; 3], object: u32) -> u32 {
        let vertex = self.positions.len() as u32;
        self.positions.push(position);
        self.normals.push(normal);
        self.objects.push(object);
        vertex
    }

    fn absorb(&mut self, piece: Piece) {
        let Piece {
            labels,
            positions,
            normals,
            objects,
            edge_keys,
            indices,
            triangle_normals,
            triangle_volumes,
            base,
            frontier,
            shell_low,
            shell_high,
            ..
        } = piece;
        let mut mapped = Vec::with_capacity(labels.len());
        for label in labels {
            mapped.push(self.slot(label));
        }
        let vertex_count = positions.len();
        self.positions.reserve(vertex_count);
        self.normals.reserve(vertex_count);
        self.objects.reserve(vertex_count);
        let mut remap = Vec::with_capacity(vertex_count);
        for (local, (position, normal)) in positions.into_iter().zip(normals).enumerate() {
            let key = edge_keys[local];
            let object = mapped[objects[local] as usize] as u32;
            if key.axis == u8::MAX {
                let global = self.push_vertex(position, normal, object);
                remap.push(global);
                continue;
            }
            assert!(
                key.x >= shell_low[0]
                    && key.x <= shell_high[0]
                    && key.y >= shell_low[1]
                    && key.y <= shell_high[1]
                    && key.z >= shell_low[2]
                    && key.z <= shell_high[2],
                "a traced edge lies inside its slab"
            );
            assert!(
                key.z >= base && key.z <= frontier,
                "a traced edge lies inside its piece"
            );
            let shell = key.x == shell_low[0]
                || key.x == shell_high[0]
                || key.y == shell_low[1]
                || key.y == shell_high[1]
                || key.z == shell_low[2]
                || key.z == shell_high[2];
            let cached = if shell {
                self.keys.get(&key).copied()
            } else {
                None
            }
            .or_else(|| {
                if key.z == base {
                    self.piece_keys.get(&key).copied()
                } else {
                    None
                }
            });
            let global = match cached {
                Some(global) => global,
                None => {
                    let global = self.push_vertex(position, normal, object);
                    if shell {
                        self.keys.insert(key, global);
                    } else if key.z == frontier {
                        self.piece_keys.insert(key, global);
                    }
                    global
                }
            };
            remap.push(global);
        }
        assert_eq!(
            indices.len() / 3,
            triangle_normals.len(),
            "every traced triangle carries a face normal"
        );
        assert_eq!(
            indices.len() / 3,
            triangle_volumes.len(),
            "every traced triangle carries a volume"
        );
        self.indices.reserve(indices.len());
        for (triangle, (triangle_normal, triangle_volume)) in indices
            .as_chunks::<3>()
            .0
            .iter()
            .zip(triangle_normals.iter().zip(&triangle_volumes))
        {
            let vertices = triangle.map(|local| remap[local as usize]);
            let cross = Vec3::from(*triangle_normal);
            let slot = self.objects[vertices[0] as usize] as usize;
            self.volume[slot] += f64::from(*triangle_volume) / 6.0;
            self.area[slot] += f64::from(cross.length()) * 0.5;
            self.indices.extend_from_slice(&vertices);
        }
    }

    fn slot(&mut self, label: u32) -> usize {
        if let Some(slot) = self.slots.get(&label) {
            return *slot;
        }
        let slot = self.labels.len();
        self.slots.insert(label, slot);
        self.labels.push(label);
        self.volume.push(0.0);
        self.area.push(0.0);
        slot
    }

    pub fn finish(mut self) -> Option<Traced> {
        if self.indices.is_empty() {
            return None;
        }
        let mut order = (0..self.labels.len()).collect::<Vec<_>>();
        order.sort_by_key(|slot| self.labels[*slot]);
        let mut remap = vec![0usize; order.len()];
        for (slot, previous) in order.iter().copied().enumerate() {
            remap[previous] = slot;
        }
        self.labels = order.iter().map(|slot| self.labels[*slot]).collect();
        self.volume = order.iter().map(|slot| self.volume[*slot]).collect();
        self.area = order.iter().map(|slot| self.area[*slot]).collect();
        for object in &mut self.objects {
            *object = remap[*object as usize] as u32;
        }
        let flip = self
            .volume
            .iter()
            .map(|volume| *volume < 0.0)
            .collect::<Vec<_>>();
        for triangle in self.indices.as_chunks_mut::<3>().0 {
            if flip[self.objects[triangle[0] as usize] as usize] {
                triangle.swap(1, 2);
            }
        }
        let vertices = self
            .positions
            .iter()
            .zip(&self.normals)
            .zip(&self.objects)
            .map(|((position, normal), object)| MeshVertex::new(*position, *normal, *object))
            .collect();
        Some(Traced {
            mesh: Mesh::new(vertices, self.indices),
            labels: self.labels,
            volumes: self.volume.iter().map(|volume| volume.abs()).collect(),
            areas: self.area,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_volume::{Extent, Spacing, VoxelData};

    const SIDE: u32 = 16;

    fn level() -> Level {
        Level::new(Extent::new(SIDE, SIDE, SIDE), Spacing::new(1.0, 1.0, 1.0))
    }

    fn sheet(z: u32, depth: u32) -> Vec<u32> {
        let mut labels = vec![0u32; (SIDE * SIDE * SIDE) as usize];
        for layer in z..z + depth {
            for y in 4..12u32 {
                for x in 4..12u32 {
                    labels[(x + SIDE * (y + SIDE * layer)) as usize] = 1;
                }
            }
        }
        labels
    }

    fn plane_at(z: u32) -> Vec<u32> {
        sheet(z, 2)
    }

    fn cube() -> Vec<u32> {
        let mut labels = vec![0u32; (SIDE * SIDE * SIDE) as usize];
        for z in 4..12u32 {
            for y in 4..12u32 {
                for x in 4..12u32 {
                    labels[(x + SIDE * (y + SIDE * z)) as usize] = 1;
                }
            }
        }
        labels
    }

    fn sliced(labels: &[u32], low: u32, high: u32) -> VoxelData {
        let mut data = Vec::with_capacity(((high - low) * SIDE * SIDE) as usize);
        for z in low..high {
            for y in 0..SIDE {
                let row = (z * SIDE + y) * SIDE;
                data.extend_from_slice(&labels[row as usize..(row + SIDE) as usize]);
            }
        }
        VoxelData::U32(data)
    }

    fn band(labels: &[u32], low: u32, high: u32) -> Cubes {
        Cubes::of([SIDE, SIDE, high - low], 0.0, &sliced(labels, low, high))
    }

    fn traced_in_bands(labels: &[u32], span: u32) -> Traced {
        let mut tracer = Tracer::new();
        let halo = trace_halo(level());
        let mut z = 0u32;
        while z < SIDE {
            let top = (z + span).min(SIDE);
            let low = z.saturating_sub(halo);
            let high = (top + halo).min(SIDE);
            let cubes = band(labels, low, high);
            let first = z - low;
            let last = (top - low).min(high - low - 1);
            tracer.push(TraceBand::new(
                level(),
                [0, 0, low],
                [0..SIDE - 1, 0..SIDE - 1, first..last],
                &cubes,
            ));
            z = top;
        }
        tracer.finish().expect("the labels trace a surface")
    }

    fn x_slab(labels: &[u32], low: u32, high: u32) -> VoxelData {
        let mut data = Vec::with_capacity(((high - low) * SIDE * SIDE) as usize);
        for z in 0..SIDE {
            for y in 0..SIDE {
                for x in low..high {
                    data.push(labels[(x + SIDE * (y + SIDE * z)) as usize]);
                }
            }
        }
        VoxelData::U32(data)
    }

    fn traced_in_x_slabs(labels: &[u32], slab: u32) -> Traced {
        let mut tracer = Tracer::new();
        let halo = trace_halo(level());
        let mut x = 0u32;
        while x < SIDE {
            let top = (x + slab).min(SIDE);
            let low = x.saturating_sub(halo);
            let high = (top + halo).min(SIDE);
            let cubes = Cubes::of([high - low, SIDE, SIDE], 0.0, &x_slab(labels, low, high));
            let core = (x - low)..(top - low).min(high - low - 1);
            tracer.push(TraceBand::new(
                level(),
                [low, 0, 0],
                [core, 0..SIDE - 1, 0..SIDE - 1],
                &cubes,
            ));
            x = top;
        }
        tracer.finish().expect("the labels trace a surface")
    }

    fn bounds(traced: &Traced) -> ([f32; 3], [f32; 3]) {
        let mut low = [f32::INFINITY; 3];
        let mut high = [f32::NEG_INFINITY; 3];
        for vertex in traced.mesh.vertices() {
            for (axis, value) in vertex.position().into_iter().enumerate() {
                low[axis] = low[axis].min(value);
                high[axis] = high[axis].max(value);
            }
        }
        (low, high)
    }

    fn diagonal_sheet(thickness: u32) -> Vec<u32> {
        let mut labels = vec![0u32; (SIDE * SIDE * SIDE) as usize];
        for z in 2..SIDE - 2 {
            for y in 4..SIDE - 4 {
                for x in 2..SIDE - 2 {
                    let depth = x as i32 - z as i32;
                    if depth >= 0 && depth < thickness as i32 {
                        labels[(x + SIDE * (y + SIDE * z)) as usize] = 1;
                    }
                }
            }
        }
        labels
    }

    fn components(traced: &Traced) -> (usize, usize) {
        let vertices = traced.mesh.vertex_count();
        let mut adjacency = vec![Vec::<u32>::new(); vertices];
        let mut edges = FastMap::<(u32, u32), usize>::default();
        for triangle in traced.mesh.indices().as_chunks::<3>().0 {
            for pair in [(0, 1), (1, 2), (2, 0)] {
                let (a, b) = (triangle[pair.0], triangle[pair.1]);
                if !adjacency[a as usize].contains(&b) {
                    adjacency[a as usize].push(b);
                }
                if !adjacency[b as usize].contains(&a) {
                    adjacency[b as usize].push(a);
                }
                let key = (a.min(b), a.max(b));
                *edges.entry(key).or_default() += 1;
            }
        }
        let mut seen = vec![false; vertices];
        let mut count = 0usize;
        let mut queue = std::collections::VecDeque::new();
        for seed in 0..vertices {
            if seen[seed] {
                continue;
            }
            count += 1;
            seen[seed] = true;
            queue.push_back(seed as u32);
            while let Some(vertex) = queue.pop_front() {
                for next in &adjacency[vertex as usize] {
                    if !seen[*next as usize] {
                        seen[*next as usize] = true;
                        queue.push_back(*next);
                    }
                }
            }
        }
        let boundary = edges.values().filter(|uses| **uses == 1).count();
        (count, boundary)
    }

    fn random_field(seed: u64) -> Vec<u32> {
        let mut labels = vec![0u32; (SIDE * SIDE * SIDE) as usize];
        let mut state = seed;
        for z in 2..SIDE - 2 {
            for y in 2..SIDE - 2 {
                for x in 2..SIDE - 2 {
                    state = state
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    if ((state >> 33) as usize).is_multiple_of(4) {
                        labels[(x + SIDE * (y + SIDE * z)) as usize] = 1;
                    }
                }
            }
        }
        labels
    }

    fn winding_error(traced: &Traced) -> f64 {
        let mut centre = [0.0f64; 3];
        let vertices = traced.mesh.vertices();
        for vertex in vertices {
            for (axis, value) in vertex.position().into_iter().enumerate() {
                centre[axis] += f64::from(value);
            }
        }
        for axis in centre.iter_mut() {
            *axis /= vertices.len() as f64;
        }
        let mut wrong = 0.0f64;
        let mut total = 0.0f64;
        for triangle in traced.mesh.indices().as_chunks::<3>().0 {
            let points = triangle.map(|index| vertices[index as usize].position());
            let cross = (Vec3::from(points[1]) - Vec3::from(points[0]))
                .cross(Vec3::from(points[2]) - Vec3::from(points[0]));
            let middle = [0, 1, 2].map(|axis| {
                f64::from(points[0][axis] + points[1][axis] + points[2][axis]) / 3.0 - centre[axis]
            });
            let alignment = cross.x as f64 * middle[0]
                + cross.y as f64 * middle[1]
                + cross.z as f64 * middle[2];
            total += 1.0;
            if alignment < 0.0 {
                wrong += 1.0;
            }
        }
        wrong / total
    }

    #[test]
    fn noisy_fields_trace_watertight_shells_without_boundary_edges() {
        for seed in [7u64, 19, 101] {
            let labels = random_field(seed);
            let Some(traced) = ({
                let mut tracer = Tracer::new();
                let low = 0u32;
                let high = SIDE;
                let cubes = band(&labels, low, high);
                tracer.push(TraceBand::new(
                    level(),
                    [0, 0, low],
                    [0..SIDE - 1, 0..SIDE - 1, 0..(high - low).min(SIDE - 1)],
                    &cubes,
                ));
                tracer.finish()
            }) else {
                continue;
            };
            let (_, boundary) = components(&traced);
            assert_eq!(
                boundary, 0,
                "a noisy field closes every surface edge, seed {seed} left {boundary} open"
            );
        }
    }

    #[test]
    fn a_solid_blob_orients_every_triangle_outward() {
        let traced = traced_in_bands(&cube(), SIDE);
        let error = winding_error(&traced);
        assert_eq!(
            error, 0.0,
            "every cube triangle faces outward, {error} of them do not"
        );
    }

    #[test]
    fn a_diagonal_thin_membrane_traces_one_watertight_shell() {
        for thickness in [1u32, 2] {
            let labels = diagonal_sheet(thickness);
            let traced = traced_in_bands(&labels, SIDE);
            let (count, boundary) = components(&traced);
            println!(
                "diagonal t{thickness}: triangles {} vertices {} components {count} boundary {boundary}",
                traced.mesh.triangle_count(),
                traced.mesh.vertex_count()
            );
        }
        let labels = diagonal_sheet(1);
        let traced = traced_in_bands(&labels, SIDE);
        assert!(
            traced.mesh.triangle_count() > 0,
            "a one voxel membrane keeps its surface"
        );
        let (count, boundary) = components(&traced);
        assert_eq!(
            count, 1,
            "a one voxel diagonal membrane stays one connected surface, not {count} fragments"
        );
        assert_eq!(
            boundary, 0,
            "the membrane shell closes without {boundary} boundary edges"
        );
    }

    #[test]
    fn an_axis_thin_membrane_traces_one_watertight_shell() {
        let labels = sheet(8, 1);
        let traced = traced_in_bands(&labels, SIDE);
        assert!(
            traced.mesh.triangle_count() > 0,
            "a one voxel membrane keeps its surface"
        );
        let (count, boundary) = components(&traced);
        assert_eq!(
            count, 1,
            "a one voxel axis membrane stays one connected surface, not {count} fragments"
        );
        assert_eq!(
            boundary, 0,
            "the membrane shell closes without {boundary} boundary edges"
        );
    }

    #[test]
    fn keeps_a_thin_sheet_as_its_own_surface() {
        let inside = traced_in_bands(&plane_at(4), SIDE);
        let traced = traced_in_bands(&plane_at(8), SIDE);
        assert_eq!(traced.labels, vec![1], "one label carries one surface");
        let (low, high) = bounds(&traced);
        assert!(
            high[0] - low[0] >= 5.0 && high[1] - low[1] >= 5.0,
            "the sheet spans most of the voxels it holds beyond smoothing erosion: {low:?}..{high:?}"
        );
        assert!(
            high[2] - low[2] <= 2.5,
            "a thin sheet traces into a thin surface, not a block: {low:?}..{high:?}"
        );
        assert!(
            traced.mesh.triangle_count() > 0,
            "the sheet carries triangles"
        );
        assert!(
            traced.volumes[0] > 0.0 && traced.areas[0] > 0.0,
            "the sheet carries positive volume {} and area {}",
            traced.volumes[0],
            traced.areas[0]
        );
        assert_eq!(
            traced.mesh.triangle_count(),
            inside.mesh.triangle_count(),
            "a sheet that ends on a cube boundary closes every face of one inside a cube"
        );
    }

    #[test]
    fn labels_beyond_the_f32_mantissa_stay_distinct_and_measure_exactly() {
        const LOW: u32 = (1 << 24) + 3;
        const HIGH: u32 = LOW + 1;
        assert_eq!(
            LOW as f32, HIGH as f32,
            "the pair collapses to one f32 label"
        );
        let mut labels = vec![0u32; (SIDE * SIDE * SIDE) as usize];
        let mut intensities = vec![0.0f32; (SIDE * SIDE * SIDE) as usize];
        for z in 4..8u32 {
            for y in 4..8u32 {
                for x in 4..8u32 {
                    let slot = (x + SIDE * (y + SIDE * z)) as usize;
                    let (label, intensity) = match x < 6 {
                        true => (LOW, 64.0),
                        false => (HIGH, 128.0),
                    };
                    labels[slot] = label;
                    intensities[slot] = intensity;
                }
            }
        }
        let mut builder = crate::label::LabelBuilder::new(0, level(), &[None]);
        builder.push(crate::label::LabelSlab {
            origin: [0, 0, 0],
            shift: [0, 0, 0],
            core: [SIDE, SIDE, SIDE],
            extent: [SIDE, SIDE, SIDE],
            labels: &labels,
            channels: &[VoxelData::F32(intensities)],
            truncated: &[],
        });
        let set = builder.finish().expect("the labels trace surfaces");
        assert_eq!(
            set.object_count(),
            2,
            "adjacent labels share no object past the f32 mantissa"
        );
        let first = set
            .intensities()
            .object(0, 0)
            .expect("the low object carries intensity statistics");
        let second = set
            .intensities()
            .object(1, 0)
            .expect("the high object carries intensity statistics");
        assert_eq!(first.mean(), 64.0, "the low object keeps its exact mean");
        assert_eq!(second.mean(), 128.0, "the high object keeps its exact mean");
        assert_eq!(first.sum(), 64.0 * 32.0, "the low object sums every voxel");
        assert_eq!(
            second.sum(),
            128.0 * 32.0,
            "the high object sums every voxel"
        );
    }

    #[test]
    fn separates_neighbouring_labels_and_orients_their_normals_outward() {
        let mut labels = plane_at(8);
        for z in 8..10u32 {
            for y in 4..12u32 {
                for x in 12..16u32 {
                    labels[(x + SIDE * (y + SIDE * z)) as usize] = 2;
                }
            }
        }
        let traced = traced_in_bands(&labels, SIDE);
        assert_eq!(traced.labels, vec![1, 2], "each label names its own object");
        let mut outward = [0.0f64; 2];
        let mut count = [0usize; 2];
        let mut centre = [[0.0f64; 3]; 2];
        for vertex in traced.mesh.vertices() {
            let object = vertex.object() as usize;
            for (axis, value) in vertex.position().into_iter().enumerate() {
                centre[object][axis] += f64::from(value);
            }
            count[object] += 1;
        }
        for (centre, count) in centre.iter_mut().zip(&count) {
            for axis in centre.iter_mut() {
                *axis /= *count as f64;
            }
        }
        for vertex in traced.mesh.vertices() {
            let object = vertex.object() as usize;
            for (axis, value) in vertex.position().into_iter().enumerate() {
                outward[object] +=
                    f64::from(vertex.normal()[axis]) * (f64::from(value) - centre[object][axis]);
            }
        }
        for (object, outward) in outward.iter().enumerate() {
            assert!(
                *outward > 0.0,
                "the normals of object {object} point away from its surface"
            );
        }
    }

    fn positions(traced: &Traced) -> Vec<([u32; 3], u32)> {
        let mut rows = traced
            .mesh
            .vertices()
            .iter()
            .map(|vertex| (vertex.position().map(f32::to_bits), vertex.object()))
            .collect::<Vec<_>>();
        rows.sort_unstable();
        rows
    }

    fn surface(traced: &Traced) -> Vec<([u32; 3], [u32; 3], u32)> {
        let mut rows = traced
            .mesh
            .vertices()
            .iter()
            .map(|vertex| {
                (
                    vertex.position().map(f32::to_bits),
                    vertex.normal().map(f32::to_bits),
                    vertex.object(),
                )
            })
            .collect::<Vec<_>>();
        rows.sort_unstable();
        rows
    }

    #[test]
    fn tilted_plane_vertices_track_the_true_plane() {
        let slope = 0.3f64;
        let lift = 6.0f64;
        let mut labels = vec![0u32; (SIDE * SIDE * SIDE) as usize];
        for z in 0..SIDE {
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let centre_z = z as f64 + 0.5;
                    let centre_x = x as f64 + 0.5;
                    if centre_z < slope * centre_x + lift {
                        labels[(x + SIDE * (y + SIDE * z)) as usize] = 1;
                    }
                }
            }
        }
        let traced = traced_in_bands(&labels, SIDE);
        let level = level();
        let mut worst = 0.0f64;
        let mut total = 0.0f64;
        let mut count = 0usize;
        for vertex in traced.mesh.vertices() {
            let corner = level.voxel_of(vertex.position());
            if corner[0] < 4.0 || corner[0] > 12.0 || corner[1] < 3.0 || corner[1] > 13.0 {
                continue;
            }
            if corner[2] < 3.0 || corner[2] > 12.0 {
                continue;
            }
            let plane = slope * f64::from(corner[0]) + lift;
            let error = (f64::from(corner[2]) - plane).abs();
            worst = worst.max(error);
            total += error;
            count += 1;
        }
        assert!(count > 100, "the tilted face carries vertices: {count}");
        let mean = total / count as f64;
        assert!(
            mean <= 0.1,
            "tilted face vertices average within 0.1 voxel of the true plane, mean {mean}"
        );
        assert!(
            worst <= 0.25,
            "tilted face vertices stay within 0.25 voxel of the true plane, worst {worst}"
        );
    }

    #[test]
    fn closing_seals_membrane_cracks_without_bridging_real_gaps() {
        let extent = [SIDE, SIDE, SIDE];
        let intact = sheet(8, 2);
        let mut cracked = intact.clone();
        for layer in 8..10u32 {
            for y in 8..10u32 {
                for x in 8..10u32 {
                    cracked[(x + SIDE * (y + SIDE * layer)) as usize] = 0;
                }
            }
        }
        assert_ne!(cracked, intact, "the crack removes voxels from the sheet");
        let mut sealed = cracked.clone();
        crate::close::slab(&mut sealed, extent, level());
        assert_eq!(
            sealed, intact,
            "closing restores a cracked membrane to its intact labels"
        );
        let mut streamed = vec![0u32; (SIDE * SIDE * SIDE) as usize];
        let plane = (SIDE * SIDE) as usize;
        let mut stream = crate::close::Stream::new(SIDE, SIDE, level());
        for z in 0..SIDE {
            stream.push(z, &cracked[z as usize * plane..(z as usize + 1) * plane]);
            while let Some((zc, closed)) = stream.pop() {
                streamed[zc as usize * plane..(zc as usize + 1) * plane].copy_from_slice(&closed);
            }
        }
        for (zc, closed) in stream.finish() {
            streamed[zc as usize * plane..(zc as usize + 1) * plane].copy_from_slice(&closed);
        }
        assert_eq!(
            streamed, intact,
            "the streaming closure matches the dense slab closure"
        );
        let whole = traced_in_bands(&sealed, SIDE);
        let reference = traced_in_bands(&intact, SIDE);
        assert_eq!(
            surface(&whole),
            surface(&reference),
            "a sealed membrane traces the intact surface"
        );
        let banded = traced_in_bands(&sealed, 4);
        assert_eq!(
            surface(&banded),
            surface(&reference),
            "a sealed membrane stays bit identical across band boundaries"
        );
        let mut paired = sheet(5, 2);
        for layer in 10..12u32 {
            for y in 4..12u32 {
                for x in 4..12u32 {
                    paired[(x + SIDE * (y + SIDE * layer)) as usize] = 1;
                }
            }
        }
        let mut held = paired.clone();
        crate::close::slab(&mut held, extent, level());
        for layer in 7..10u32 {
            let plane = &held[(layer * SIDE * SIDE) as usize..((layer + 1) * SIDE * SIDE) as usize];
            assert!(
                plane.iter().all(|label| *label == 0),
                "a three voxel gap survives closing"
            );
        }
    }

    #[test]
    fn a_split_band_traces_the_same_surface_as_one_band() {
        let labels = cube();
        let whole = traced_in_bands(&labels, SIDE);
        let split = traced_in_bands(&labels, 8);
        assert_eq!(
            whole.mesh.triangle_count(),
            split.mesh.triangle_count(),
            "a band boundary does not emit a cell twice"
        );
        assert_eq!(
            whole.volumes, split.volumes,
            "a band boundary preserves every object volume"
        );
        assert_eq!(
            whole.areas, split.areas,
            "a band boundary preserves every object area"
        );
        let across = traced_in_x_slabs(&labels, 8);
        assert_eq!(
            whole.mesh.triangle_count(),
            across.mesh.triangle_count(),
            "an x slab boundary does not emit a cell twice"
        );
        assert_eq!(
            positions(&whole),
            positions(&across),
            "an x slab boundary shares every vertex it names"
        );
        let whole = surface(&whole);
        let split = surface(&split);
        assert_eq!(
            whole.len(),
            split.len(),
            "a band boundary shares every vertex it names"
        );
        if let Some(at) = whole
            .iter()
            .zip(&split)
            .position(|(left, right)| left != right)
        {
            panic!(
                "the band rim at vertex {at} differs: {:?} against {:?}",
                whole[at], split[at]
            );
        }
    }
}
