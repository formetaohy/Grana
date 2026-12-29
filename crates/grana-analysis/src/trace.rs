use std::collections::HashMap as StdHashMap;
use std::ops::Range;

use foldhash::fast::RandomState;

type FastMap<K, V> = StdHashMap<K, V, RandomState>;

use glam::{DVec3, Vec3};
use grana_core::{Level, VoxelValue};
use grana_geometry::mc33::{self, CORNER, EDGE_CORNER};
use grana_geometry::{Mesh, MeshVertex, SurfaceShape};
use rayon::prelude::*;

use crate::cube::{CUBE, CubeSet, offset};

const WORD: usize = 64;
const BACKGROUND: u32 = 0;
const BACKGROUND_TOLERANCE: f32 = 0.5;
const PIECE_PLANES: u32 = 8;
const BAND_RADIUS: f32 = 4.0;
const BIN_SCALE: f32 = BAND_RADIUS * 0.75;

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

pub struct TraceBand<'a, L: TraceVoxel> {
    level: Level,
    origin: [u32; 3],
    extent: [u32; 3],
    cells: [Range<u32>; 3],
    cubes: &'a CubeSet<L>,
}

impl<'a, L: TraceVoxel> TraceBand<'a, L> {
    pub fn new(
        level: Level,
        origin: [u32; 3],
        cells: [Range<u32>; 3],
        cubes: &'a CubeSet<L>,
    ) -> Self {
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

const SEARCH_REACH: i32 = BAND_RADIUS as i32 + 1;

pub fn trace_halo() -> u32 {
    (SEARCH_REACH as u32 + 2) + crate::close::HALO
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

enum Faces {
    Lattice {
        low: [i64; 3],
        dims: [usize; 3],
        bits: Vec<u8>,
    },
    Bins {
        bins: FastMap<[i64; 3], Vec<usize>>,
        centers: Vec<[f32; 3]>,
        normals: Vec<usize>,
    },
}

const LATTICE_LIMIT: usize = 32 << 20;
const BAND: i64 = BAND_RADIUS as i64;

impl Faces {
    fn of<L: TraceVoxel>(field: &Field<'_, L>, cells: &Range<u32>) -> Self {
        let reach = SEARCH_REACH;
        let scope = [
            (field.cells[0].start as i32 - reach)..(field.cells[0].end as i32 + reach + 1),
            (field.cells[1].start as i32 - reach)..(field.cells[1].end as i32 + reach + 1),
            (cells.start as i32 - reach)..(cells.end as i32 + reach + 1),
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
        let mut low = [i64::MAX; 3];
        let mut high = [i64::MIN; 3];
        for centre in &centers {
            for axis in 0..3 {
                let at = centre[axis].floor() as i64;
                low[axis] = low[axis].min(at);
                high[axis] = high[axis].max(at);
            }
        }
        if centers.is_empty() {
            return Self::Bins {
                bins: FastMap::default(),
                centers,
                normals,
            };
        }
        let dims = [0, 1, 2].map(|axis| (high[axis] - low[axis] + 1) as usize);
        let volume = dims[0]
            .checked_mul(dims[1])
            .and_then(|value| value.checked_mul(dims[2]));
        if let Some(volume) = volume.filter(|volume| *volume <= LATTICE_LIMIT) {
            let mut bits = vec![0u8; volume];
            for (centre, normal) in centers.iter().zip(&normals) {
                let at = [0, 1, 2].map(|axis| centre[axis].floor() as i64 - low[axis]);
                let index = (at[2] as usize * dims[1] + at[1] as usize) * dims[0] + at[0] as usize;
                bits[index] |= 1 << normal;
            }
            return Self::Lattice { low, dims, bits };
        }
        let mut bins = FastMap::<[i64; 3], Vec<usize>>::default();
        for (index, centre) in centers.iter().enumerate() {
            let key = centre.map(|component| (component / BIN_SCALE).floor() as i64);
            bins.entry(key).or_default().push(index);
        }
        Self::Bins {
            bins,
            centers,
            normals,
        }
    }

    fn query(&self, centre: [f32; 3]) -> f32 {
        match self {
            Self::Lattice { low, dims, bits } => {
                let base = centre.map(|component| component.floor() as i64);
                let mut best = BAND_RADIUS * BAND_RADIUS;
                let mut radius = 0i64;
                while radius <= BAND {
                    if radius > 0 {
                        let lower = radius as f32 - 0.5;
                        if lower * lower >= best {
                            break;
                        }
                    }
                    for dz in -radius..=radius {
                        for dy in -radius..=radius {
                            for dx in -radius..=radius {
                                if dx.abs().max(dy.abs()).max(dz.abs()) != radius {
                                    continue;
                                }
                                let at = [
                                    base[0] + dx - low[0],
                                    base[1] + dy - low[1],
                                    base[2] + dz - low[2],
                                ];
                                if at
                                    .iter()
                                    .enumerate()
                                    .any(|(axis, value)| *value < 0 || *value >= dims[axis] as i64)
                                {
                                    continue;
                                }
                                let mask = bits[(at[2] as usize * dims[1] + at[1] as usize)
                                    * dims[0]
                                    + at[0] as usize];
                                if mask == 0 {
                                    continue;
                                }
                                let offset = [dx as f32, dy as f32, dz as f32];
                                for axis in 0..3 {
                                    if mask & (1 << axis) == 0 {
                                        continue;
                                    }
                                    let normal = (offset[axis] - 0.5).abs();
                                    let mut squared = normal * normal;
                                    for (other, value) in offset.iter().enumerate() {
                                        if other == axis {
                                            continue;
                                        }
                                        let excess = (value.abs() - 0.5).max(0.0);
                                        squared += excess * excess;
                                    }
                                    best = best.min(squared);
                                }
                            }
                        }
                    }
                    radius += 1;
                }
                best.sqrt().min(BAND_RADIUS)
            }
            Self::Bins {
                bins,
                centers,
                normals,
            } => {
                let mut best = BAND_RADIUS * BAND_RADIUS;
                let base = centre.map(|component| (component / BIN_SCALE).floor() as i64);
                for bz in -1..=1i64 {
                    for by in -1..=1i64 {
                        for bx in -1..=1i64 {
                            let key = [base[0] + bx, base[1] + by, base[2] + bz];
                            let Some(faces) = bins.get(&key) else {
                                continue;
                            };
                            for index in faces {
                                let face = centers[*index];
                                let normal = normals[*index];
                                let mut squared = 0.0f32;
                                for axis in 0..3 {
                                    let delta = (centre[axis] - face[axis]).abs();
                                    let excess = if axis == normal {
                                        delta
                                    } else {
                                        (delta - 0.5).max(0.0)
                                    };
                                    squared += excess * excess;
                                }
                                best = best.min(squared);
                            }
                        }
                    }
                }
                best.sqrt().min(BAND_RADIUS)
            }
        }
    }
}

struct Signed<'a, 'b, L: TraceVoxel> {
    field: &'a Field<'b, L>,
    faces: &'a Faces,
    distances: FastMap<[i32; 3], f32>,
    exact: FastMap<(u32, [i32; 3]), f32>,
}

impl<'a, 'b, L: TraceVoxel> Signed<'a, 'b, L> {
    fn of(field: &'a Field<'b, L>, faces: &'a Faces) -> Self {
        Self {
            field,
            faces,
            distances: FastMap::default(),
            exact: FastMap::default(),
        }
    }

    fn distance(&mut self, voxel: [i32; 3]) -> f32 {
        let key = voxel;
        if let Some(distance) = self.distances.get(&key) {
            return *distance;
        }
        let centre = [
            voxel[0] as f32 + 0.5,
            voxel[1] as f32 + 0.5,
            voxel[2] as f32 + 0.5,
        ];
        let distance = self.faces.query(centre);
        self.distances.insert(key, distance);
        distance
    }

    fn exact(&mut self, label: u32, voxel: [i32; 3]) -> f32 {
        let key = (label, voxel);
        if let Some(value) = self.exact.get(&key) {
            return *value;
        }
        let sign = if self.field.label(voxel) == label {
            -1.0
        } else {
            1.0
        };
        let value = sign * self.distance(voxel);
        self.exact.insert(key, value);
        value
    }

    fn gradient(&mut self, label: u32, voxel: [i32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|axis| {
            let mut forward = voxel;
            let mut backward = voxel;
            forward[axis] += 1;
            backward[axis] -= 1;
            (self.exact(label, forward) - self.exact(label, backward)) * 0.5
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
    base: u32,
    frontier: u32,
    shell_low: [u32; 3],
    shell_high: [u32; 3],
}

impl Piece {
    fn trace<L: TraceVoxel>(field: &Field<'_, L>, cells: Range<u32>) -> Self {
        let mut piece = Self {
            base: field.origin[2] + cells.start,
            frontier: field.origin[2] + cells.end,
            shell_low: [0, 1, 2].map(|axis| field.origin[axis] + field.cells[axis].start),
            shell_high: [0, 1, 2].map(|axis| field.origin[axis] + field.cells[axis].end),
            ..Self::default()
        };
        let active = Active::of(field, &cells, 1);
        let faces = Faces::of(field, &cells);
        let mut signed = Signed::of(field, &faces);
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
                        piece.cell(&mut signed, cell);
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
        for triangle in self.indices.as_chunks::<3>().0 {
            let points = triangle.map(|vertex| self.positions[vertex as usize]);
            let cross = (Vec3::from(points[1]) - Vec3::from(points[0]))
                .cross(Vec3::from(points[2]) - Vec3::from(points[0]));
            self.triangle_normals.push(cross.to_array());
        }
    }

    fn cell<L: TraceVoxel>(&mut self, signed: &mut Signed<'_, '_, L>, cell: [u32; 3]) {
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
            let label = signed.field.label(voxel);
            corner_labels[corner] = label;
            if label != BACKGROUND && !distinct[..count].contains(&label) {
                distinct[count] = label;
                count += 1;
            }
        }
        let uniform = corner_labels.iter().all(|label| *label == corner_labels[0]);
        if count == 0 || (count == 1 && uniform) {
            return;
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
                let value = signed.exact(label, voxel);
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
                            let vertex = self.centre(signed, label, slot, cell, &values);
                            centre = Some(vertex);
                            vertex
                        })
                    } else {
                        self.edge(signed, label, slot, cell, triple[offset] as usize, &values)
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
        signed: &mut Signed<'_, '_, L>,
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
            let gradient_near = signed.gradient(label, near_voxel);
            let gradient_far = signed.gradient(label, far_voxel);
            gradient += Vec3::new(
                gradient_near[0] * (1.0 - t) + gradient_far[0] * t,
                gradient_near[1] * (1.0 - t) + gradient_far[1] * t,
                gradient_near[2] * (1.0 - t) + gradient_far[2] * t,
            );
            count += 1.0;
        }
        let gradient = gradient / count.max(1.0);
        let normal = signed.field.level.basis().gradient(gradient.to_array());
        let normal = Vec3::from(normal).normalize_or(Vec3::Z);
        let vertex = self.positions.len() as u32;
        let absolute = [0, 1, 2].map(|axis| signed.field.origin[axis] as f32 + mean[axis]);
        self.positions
            .push(signed.field.level.voxel_center(absolute));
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
        signed: &mut Signed<'_, '_, L>,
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
        let absolute = [0, 1, 2].map(|component| signed.field.origin[component] + low[component]);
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
        let gradient_near = signed.gradient(label, near_voxel);
        let gradient_far = signed.gradient(label, far_voxel);
        let index_gradient = [0, 1, 2]
            .map(|component| gradient_near[component] * (1.0 - t) + gradient_far[component] * t);
        let normal = signed.field.level.basis().gradient(index_gradient);
        let normal = Vec3::from(normal).normalize_or(Vec3::Z);
        let vertex = self.positions.len() as u32;
        self.positions.push(signed.field.level.voxel_center(point));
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

impl Traced {
    pub fn shapes(&self) -> Vec<Option<SurfaceShape>> {
        let objects = self.labels.len();
        let mut positions = vec![Vec::<[f32; 3]>::new(); objects];
        let mut triangles = vec![Vec::<[u32; 3]>::new(); objects];
        let mut remap = vec![u32::MAX; self.mesh.vertex_count()];
        for (index, vertex) in self.mesh.vertices().iter().enumerate() {
            let object = vertex.object() as usize;
            assert!(object < objects, "a mesh vertex names its object");
            remap[index] = positions[object].len() as u32;
            positions[object].push(vertex.position());
        }
        for triangle in self.mesh.indices().as_chunks::<3>().0 {
            let object = self.mesh.vertices()[triangle[0] as usize].object() as usize;
            assert!(
                triangle
                    .iter()
                    .all(|index| self.mesh.vertices()[*index as usize].object() as usize == object),
                "a label surface triangle belongs to one object"
            );
            triangles[object].push(triangle.map(|index| remap[index as usize]));
        }
        positions
            .iter()
            .zip(&triangles)
            .map(|(positions, triangles)| SurfaceShape::of(positions, triangles))
            .collect()
    }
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

    pub fn push<L: TraceVoxel>(&mut self, band: TraceBand<'_, L>) {
        let TraceBand {
            level,
            origin,
            extent,
            cells,
            cubes,
        } = band;
        self.band(Field::of(level, origin, extent, cells, cubes));
    }

    fn band<L: TraceVoxel>(&mut self, field: Field<'_, L>) {
        let cells = field.cells[2].clone();
        let planes = cells.end - cells.start;
        let pieces = planes.div_ceil(PIECE_PLANES).max(1);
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
            .map(|range| Piece::trace(&field, range))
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
        self.indices.reserve(indices.len());
        for (triangle, triangle_normal) in indices.as_chunks::<3>().0.iter().zip(&triangle_normals)
        {
            let vertices = triangle.map(|local| remap[local as usize]);
            let cross = Vec3::from(*triangle_normal);
            let slot = self.objects[vertices[0] as usize] as usize;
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
        self.area = order.iter().map(|slot| self.area[*slot]).collect();
        for object in &mut self.objects {
            *object = remap[*object as usize] as u32;
        }
        let volume = enclosed_volumes(
            &self.positions,
            &self.objects,
            &self.indices,
            self.labels.len(),
        );
        let flip = volume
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
            volumes: volume.into_iter().map(f64::abs).collect(),
            areas: self.area,
        })
    }
}

fn enclosed_volumes(
    positions: &[[f32; 3]],
    objects: &[u32],
    indices: &[u32],
    count: usize,
) -> Vec<f64> {
    let mut volumes = vec![0.0f64; count];
    let mut anchors = vec![None::<DVec3>; count];
    for triangle in indices.as_chunks::<3>().0 {
        let slot = objects[triangle[0] as usize] as usize;
        let anchor = *anchors[slot]
            .get_or_insert_with(|| DVec3::from(positions[triangle[0] as usize].map(f64::from)));
        let [first, second, third] =
            triangle.map(|index| DVec3::from(positions[index as usize].map(f64::from)) - anchor);
        volumes[slot] += first.dot(second.cross(third)) / 6.0;
    }
    volumes
}
