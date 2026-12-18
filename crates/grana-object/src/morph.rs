use std::collections::HashMap;

use glam::{Vec2, Vec3};
use grana_geometry::PackedMesh;

use crate::Spot;

const STATIONS: usize = 33;
const ELLIPSE_POINTS: usize = 64;
const CONTOUR_LIMIT: usize = 160;
const EPSILON: f32 = 1.0e-6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MorphAxis {
    Principal,
    X,
    Y,
    Z,
    Custom([f32; 3]),
}

impl MorphAxis {
    pub const ALL: [Self; 4] = [Self::Principal, Self::X, Self::Y, Self::Z];

    pub fn custom(direction: [f32; 3]) -> Self {
        assert!(
            direction.iter().all(|value| value.is_finite()),
            "a custom profile direction must be finite"
        );
        let vector = Vec3::from(direction);
        assert!(
            vector.length_squared() > 1.0e-12,
            "a custom profile direction must not vanish"
        );
        Self::Custom(vector.normalize().to_array())
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Principal => "principal",
            Self::X => "x",
            Self::Y => "y",
            Self::Z => "z",
            Self::Custom(_) => "custom",
        }
    }

    pub fn index(self) -> u8 {
        match self {
            Self::Principal => 0,
            Self::X => 1,
            Self::Y => 2,
            Self::Z => 3,
            Self::Custom(_) => 4,
        }
    }

    pub fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::Principal),
            1 => Some(Self::X),
            2 => Some(Self::Y),
            3 => Some(Self::Z),
            _ => None,
        }
    }

    pub fn unit(self) -> Option<Vec3> {
        match self {
            Self::X => Some(Vec3::X),
            Self::Y => Some(Vec3::Y),
            Self::Z => Some(Vec3::Z),
            Self::Custom(direction) => {
                let vector = Vec3::from(direction);
                (vector.length_squared() > 1.0e-12).then(|| vector.normalize())
            }
            Self::Principal => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MorphSample {
    offset: f32,
    width: f32,
    area: f32,
    perimeter: f32,
}

impl MorphSample {
    pub fn new(offset: f32, width: f32, area: f32, perimeter: f32) -> Self {
        assert!(
            offset.is_finite() && offset >= 0.0,
            "a profile sample stands at a non negative offset"
        );
        for value in [width, area, perimeter] {
            assert!(
                value.is_finite() && value >= 0.0,
                "a profile sample records finite non negative measures"
            );
        }
        Self {
            offset,
            width,
            area,
            perimeter,
        }
    }

    pub fn offset(self) -> f32 {
        self.offset
    }

    pub fn width(self) -> f32 {
        self.width
    }

    pub fn area(self) -> f32 {
        self.area
    }

    pub fn perimeter(self) -> f32 {
        self.perimeter
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MorphProfile {
    axis: MorphAxis,
    direction: [f32; 3],
    start: [f32; 3],
    length: f32,
    samples: Vec<MorphSample>,
    station: usize,
    contours: Vec<Vec<[f32; 2]>>,
}

impl MorphProfile {
    pub fn new(
        axis: MorphAxis,
        direction: [f32; 3],
        start: [f32; 3],
        length: f32,
        samples: Vec<MorphSample>,
        station: usize,
        contours: Vec<Vec<[f32; 2]>>,
    ) -> Self {
        let direction_vector = Vec3::from(direction);
        assert!(
            direction.iter().all(|value| value.is_finite())
                && (direction_vector.length_squared() - 1.0).abs() <= 1.0e-4,
            "a profile direction is a finite unit vector"
        );
        assert!(
            start.iter().all(|value| value.is_finite()),
            "a profile starts at a finite point"
        );
        assert!(
            length.is_finite() && length > 0.0,
            "a profile spans a positive length"
        );
        assert!(!samples.is_empty(), "a profile carries at least one sample");
        assert!(
            samples
                .iter()
                .all(|sample| sample.offset <= length + 1.0e-4 * length.max(1.0)),
            "profile samples stay inside the profile span"
        );
        assert!(
            samples
                .windows(2)
                .all(|pair| pair[0].offset <= pair[1].offset),
            "profile samples stand in order along the axis"
        );
        assert!(
            station < samples.len(),
            "a profile selects one of its samples"
        );
        assert!(
            contours
                .iter()
                .flatten()
                .all(|point| { point[0].is_finite() && point[1].is_finite() }),
            "profile contours hold finite plane points"
        );
        Self {
            axis,
            direction,
            start,
            length,
            samples,
            station,
            contours,
        }
    }

    pub fn axis(&self) -> MorphAxis {
        self.axis
    }

    pub fn direction(&self) -> [f32; 3] {
        self.direction
    }

    pub fn start(&self) -> [f32; 3] {
        self.start
    }

    pub fn length(&self) -> f32 {
        self.length
    }

    pub fn samples(&self) -> &[MorphSample] {
        &self.samples
    }

    pub fn station(&self) -> usize {
        self.station
    }

    pub fn contours(&self) -> &[Vec<[f32; 2]>] {
        &self.contours
    }

    pub fn offset(&self) -> f32 {
        self.samples[self.station].offset
    }

    pub fn width(&self) -> f32 {
        self.samples[self.station].width
    }

    pub fn area(&self) -> f32 {
        self.samples[self.station].area
    }

    pub fn perimeter(&self) -> f32 {
        self.samples[self.station].perimeter
    }

    pub fn section_point(&self) -> [f32; 3] {
        let origin = Vec3::from(self.start);
        let direction = Vec3::from(self.direction);
        (origin + direction * self.offset()).to_array()
    }

    pub fn peak(&self) -> (f32, f32) {
        let peak = self.samples.iter().fold(self.samples[0], |held, sample| {
            if sample.width > held.width {
                *sample
            } else {
                held
            }
        });
        (peak.offset, peak.width)
    }

    pub fn with_section(&self, station: usize, contours: Vec<Vec<[f32; 2]>>) -> Self {
        assert!(
            station < self.samples.len(),
            "a profile selects one of its samples"
        );
        Self::new(
            self.axis,
            self.direction,
            self.start,
            self.length,
            self.samples.clone(),
            station,
            contours,
        )
    }
}

pub fn spot_profile(spot: &Spot, axis: MorphAxis, station: Option<usize>) -> MorphProfile {
    let center = spot.center();
    let radii = spot.radii();
    let direction = match axis {
        MorphAxis::Principal => {
            let mut chosen = 0usize;
            for index in 1..3 {
                if radii[index] > radii[chosen] {
                    chosen = index;
                }
            }
            match chosen {
                0 => Vec3::X,
                1 => Vec3::Y,
                _ => Vec3::Z,
            }
        }
        other => other
            .unit()
            .expect("a specified ellipsoid profile direction is a unit vector"),
    };
    let half = (0..3)
        .map(|axis| f64::from(radii[axis]) * f64::from(direction[axis]))
        .map(|value| value * value)
        .sum::<f64>()
        .sqrt() as f32;
    let start = (Vec3::from(center) - direction * half).to_array();
    let length = 2.0 * half;
    let mut samples = Vec::with_capacity(STATIONS);
    let mut outlines = Vec::with_capacity(STATIONS);
    for index in 0..STATIONS {
        let offset = ((index as f32 + 0.5) / STATIONS as f32) * length;
        let point = (Vec3::from(start) + direction * offset).to_array();
        let section = ellipsoid_section(center, radii, direction.to_array(), point);
        samples.push(MorphSample::new(
            offset,
            section.width,
            section.area,
            section.perimeter,
        ));
        outlines.push(section.loops);
    }
    let station = station
        .filter(|index| *index < samples.len())
        .unwrap_or_else(|| widest(&samples));
    let contours = outlines
        .into_iter()
        .nth(station)
        .unwrap_or_default()
        .into_iter()
        .map(decimate)
        .collect();
    MorphProfile::new(
        axis,
        direction.to_array(),
        start,
        length,
        samples,
        station,
        contours,
    )
}

pub fn spot_section(
    spot: &Spot,
    direction: [f32; 3],
    start: [f32; 3],
    offset: f32,
) -> Vec<Vec<[f32; 2]>> {
    let direction = Vec3::from(direction);
    let point = (Vec3::from(start) + direction * offset).to_array();
    let section = ellipsoid_section(spot.center(), spot.radii(), direction.to_array(), point);
    section.loops.into_iter().map(decimate).collect::<Vec<_>>()
}

pub fn mesh_profile(
    mesh: &PackedMesh,
    object: usize,
    axis: MorphAxis,
    station: Option<usize>,
) -> Option<MorphProfile> {
    let group = mesh.groups().get(object)?;
    let vertices = group.vertex_count() as usize;
    let triangles = group.index_count() as usize / 3;
    if vertices == 0 || triangles == 0 {
        return None;
    }
    let mut mean = [0.0f64; 3];
    for vertex in 0..vertices {
        let point = mesh.position(object, vertex);
        for (slot, value) in mean.iter_mut().zip(point) {
            *slot += f64::from(value);
        }
    }
    for value in &mut mean {
        *value /= vertices as f64;
    }
    let direction = match axis {
        MorphAxis::Principal => {
            let mut covariance = [[0.0f64; 3]; 3];
            for vertex in 0..vertices {
                let point = mesh.position(object, vertex);
                let offset = [0, 1, 2].map(|axis| f64::from(point[axis]) - mean[axis]);
                for row in 0..3 {
                    for column in 0..3 {
                        covariance[row][column] += offset[row] * offset[column];
                    }
                }
            }
            let vector = principal_axis(covariance)?;
            Vec3::from(vector).normalize()
        }
        other => other
            .unit()
            .expect("a specified mesh profile direction is a unit vector"),
    };
    let mut minimum = f32::INFINITY;
    let mut maximum = f32::NEG_INFINITY;
    let mut reach = 0.0f32;
    let anchor = Vec3::new(mean[0] as f32, mean[1] as f32, mean[2] as f32);
    for vertex in 0..vertices {
        let offset = Vec3::from(mesh.position(object, vertex)) - anchor;
        let projection = offset.dot(direction);
        minimum = minimum.min(projection);
        maximum = maximum.max(projection);
        reach = reach.max(offset.length());
    }
    let length = maximum - minimum;
    if !(length.is_finite() && length > EPSILON) {
        return None;
    }
    let start = (anchor + direction * minimum).to_array();
    let shape = mesh_triangles(mesh, object, triangles);
    let mut samples = Vec::with_capacity(STATIONS);
    let mut outlines = Vec::with_capacity(STATIONS);
    let scale = (2.0 * reach).max(length).max(1.0e-3);
    for index in 0..STATIONS {
        let offset = ((index as f32 + 0.5) / STATIONS as f32) * length;
        let point = Vec3::from(start) + direction * offset;
        let section = triangle_section(&shape, direction, point, scale);
        samples.push(MorphSample::new(
            offset,
            section.width,
            section.area,
            section.perimeter,
        ));
        outlines.push(section.loops);
    }
    let station = station
        .filter(|index| *index < samples.len())
        .unwrap_or_else(|| widest(&samples));
    let contours = outlines
        .into_iter()
        .nth(station)
        .unwrap_or_default()
        .into_iter()
        .map(decimate)
        .collect();
    Some(MorphProfile::new(
        axis,
        direction.to_array(),
        start,
        length,
        samples,
        station,
        contours,
    ))
}

pub fn mesh_section(
    mesh: &PackedMesh,
    object: usize,
    direction: [f32; 3],
    start: [f32; 3],
    offset: f32,
) -> Option<Vec<Vec<[f32; 2]>>> {
    let group = mesh.groups().get(object)?;
    let triangles = group.index_count() as usize / 3;
    if triangles == 0 {
        return Some(Vec::new());
    }
    let direction = Vec3::from(direction).normalize_or_zero();
    if direction == Vec3::ZERO {
        return None;
    }
    let shape = mesh_triangles(mesh, object, triangles);
    let point = Vec3::from(start) + direction * offset;
    let anchor = shape[0][0];
    let extent = shape
        .iter()
        .flat_map(|triangle| triangle.iter())
        .map(|corner| corner.distance(anchor))
        .fold(0.0f32, f32::max)
        .max(1.0);
    let section = triangle_section(&shape, direction, point, extent);
    Some(section.loops.into_iter().map(decimate).collect())
}

fn widest(samples: &[MorphSample]) -> usize {
    let mut chosen = 0usize;
    for (index, sample) in samples.iter().enumerate() {
        if sample.width > samples[chosen].width {
            chosen = index;
        }
    }
    chosen
}

fn decimate(contour: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    if contour.len() <= CONTOUR_LIMIT {
        return contour;
    }
    let step = contour.len() as f32 / CONTOUR_LIMIT as f32;
    (0..CONTOUR_LIMIT)
        .map(|index| {
            let slot = ((index as f32) * step).floor() as usize;
            contour[slot.min(contour.len() - 1)]
        })
        .collect()
}

struct PlaneBasis {
    right: Vec3,
    up: Vec3,
}

fn plane_basis(direction: Vec3) -> PlaneBasis {
    let normal = direction.normalize();
    let guide = if normal.x.abs() < 0.9 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let right = normal.cross(guide).normalize();
    let up = normal.cross(right).normalize();
    PlaneBasis { right, up }
}

fn ellipse_perimeter(a: f32, b: f32) -> f32 {
    let h = ((a - b) / (a + b)).powi(2);
    std::f32::consts::PI * (a + b) * (1.0 + 3.0 * h / (10.0 + (4.0 - 3.0 * h).sqrt()))
}

struct Section {
    width: f32,
    area: f32,
    perimeter: f32,
    loops: Vec<Vec<[f32; 2]>>,
}

impl Section {
    fn empty() -> Self {
        Self {
            width: 0.0,
            area: 0.0,
            perimeter: 0.0,
            loops: Vec::new(),
        }
    }
}

fn ellipsoid_section(
    center: [f32; 3],
    radii: [f32; 3],
    direction: [f32; 3],
    point: [f32; 3],
) -> Section {
    let basis = plane_basis(Vec3::from(direction));
    let axis = |vector: Vec3| -> [f64; 3] {
        [
            f64::from(vector.x) / f64::from(radii[0]),
            f64::from(vector.y) / f64::from(radii[1]),
            f64::from(vector.z) / f64::from(radii[2]),
        ]
    };
    let dot = |left: [f64; 3], right: [f64; 3]| -> f64 {
        left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
    };
    let offset = Vec3::from(point) - Vec3::from(center);
    let origin = axis(offset);
    let first = axis(basis.right);
    let second = axis(basis.up);
    let a11 = dot(first, first);
    let a22 = dot(second, second);
    let a12 = dot(first, second);
    let b1 = dot(origin, first);
    let b2 = dot(origin, second);
    let determinant = a11 * a22 - a12 * a12;
    if determinant <= 1.0e-18 {
        return Section::empty();
    }
    let inverse_first = (a22 * b1 - a12 * b2) / determinant;
    let inverse_second = (-a12 * b1 + a11 * b2) / determinant;
    let radius_squared = 1.0 - dot(origin, origin) + b1 * inverse_first + b2 * inverse_second;
    if radius_squared <= 0.0 {
        return Section::empty();
    }
    let middle_u = -inverse_first;
    let middle_v = -inverse_second;
    let trace = a11 + a22;
    let root = (0.25 * (a11 - a22) * (a11 - a22) + a12 * a12).sqrt();
    let major_eigen = 0.5 * trace + root;
    let minor_eigen = 0.5 * trace - root;
    if major_eigen <= 0.0 || minor_eigen <= 0.0 {
        return Section::empty();
    }
    let angle = 0.5 * (2.0 * a12).atan2(a11 - a22);
    let (sine, cosine) = angle.sin_cos();
    let major = (radius_squared / major_eigen).sqrt();
    let minor = (radius_squared / minor_eigen).sqrt();
    let mut contour = Vec::with_capacity(ELLIPSE_POINTS);
    for index in 0..ELLIPSE_POINTS {
        let theta = std::f64::consts::TAU * index as f64 / ELLIPSE_POINTS as f64;
        let (s, c) = theta.sin_cos();
        let along = major * c;
        let across = minor * s;
        let u = middle_u + cosine * along - sine * across;
        let v = middle_v + sine * along + cosine * across;
        contour.push([u as f32, v as f32]);
    }
    Section {
        width: (2.0 * major) as f32,
        area: (std::f64::consts::PI * major * minor) as f32,
        perimeter: ellipse_perimeter(major as f32, minor as f32),
        loops: vec![contour],
    }
}

fn principal_axis(mut matrix: [[f64; 3]; 3]) -> Option<[f32; 3]> {
    let mut vectors = [[1.0f64, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..64 {
        let mut pair = (0usize, 1usize);
        let mut largest = 0.0f64;
        for (row, column) in [(0, 1), (0, 2), (1, 2)] {
            let value = matrix[row][column].abs();
            if value > largest {
                largest = value;
                pair = (row, column);
            }
        }
        if largest <= 1.0e-30 {
            break;
        }
        let (p, q) = pair;
        let angle = 0.5 * (2.0 * matrix[p][q]).atan2(matrix[q][q] - matrix[p][p]);
        let cosine = angle.cos();
        let sine = angle.sin();
        for row in &mut matrix {
            let held = row[p];
            row[p] = cosine * held - sine * row[q];
            row[q] = sine * held + cosine * row[q];
        }
        for column in 0..3 {
            let held = matrix[p][column];
            matrix[p][column] = cosine * held - sine * matrix[q][column];
            matrix[q][column] = sine * held + cosine * matrix[q][column];
        }
        for row in &mut vectors {
            let held = row[p];
            row[p] = cosine * held - sine * row[q];
            row[q] = sine * held + cosine * row[q];
        }
    }
    let mut chosen = 0usize;
    for index in 1..3 {
        if matrix[index][index] > matrix[chosen][chosen] {
            chosen = index;
        }
    }
    let vector = Vec3::new(
        vectors[0][chosen] as f32,
        vectors[1][chosen] as f32,
        vectors[2][chosen] as f32,
    );
    if !(vector.is_finite() && vector.length_squared() > 1.0e-12) {
        return None;
    }
    let vector = vector.normalize();
    let array = vector.to_array();
    let dominant = array
        .iter()
        .enumerate()
        .max_by(|left, right| left.1.abs().total_cmp(&right.1.abs()))
        .map(|(index, _)| index)
        .unwrap_or(0);
    if array[dominant] < 0.0 {
        Some([-array[0], -array[1], -array[2]])
    } else {
        Some(array)
    }
}

fn mesh_triangles(mesh: &PackedMesh, object: usize, count: usize) -> Vec<[Vec3; 3]> {
    let mut shapes = Vec::with_capacity(count);
    for triangle in 0..count {
        let corners = mesh.triangle(object, triangle);
        shapes.push(corners.map(Vec3::from));
    }
    shapes
}

fn triangle_section(triangles: &[[Vec3; 3]], direction: Vec3, point: Vec3, scale: f32) -> Section {
    let basis = plane_basis(direction);
    let tolerance = (scale * 1.0e-4).max(EPSILON);
    let mut raw_segments = Vec::new();
    for triangle in triangles {
        let distances = triangle.map(|corner| (corner - point).dot(direction));
        let mut crossings = [Vec2::ZERO; 3];
        let mut count = 0usize;
        for corner in 0..3 {
            let next = (corner + 1) % 3;
            let from = distances[corner];
            let to = distances[next];
            if (from < 0.0) == (to < 0.0) {
                continue;
            }
            let travel = from / (from - to);
            let crossing = triangle[corner] + (triangle[next] - triangle[corner]) * travel;
            let offset = crossing - point;
            crossings[count] = Vec2::new(offset.dot(basis.right), offset.dot(basis.up));
            count += 1;
        }
        if count != 2 {
            continue;
        }
        if crossings[0].distance(crossings[1]) > tolerance {
            raw_segments.push([crossings[0], crossings[1]]);
        }
    }
    if raw_segments.is_empty() {
        return Section::empty();
    }
    fn vertex(
        points: &mut Vec<Vec2>,
        cells: &mut HashMap<(i64, i64), Vec<usize>>,
        value: Vec2,
        tolerance: f32,
    ) -> usize {
        let cell = |coordinate: f32| (coordinate / tolerance).floor() as i64;
        let (x, y) = (cell(value.x), cell(value.y));
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(indices) = cells.get(&(x + dx, y + dy)) {
                    for index in indices {
                        if points[*index].distance(value) <= tolerance {
                            return *index;
                        }
                    }
                }
            }
        }
        let index = points.len();
        points.push(value);
        cells.entry((x, y)).or_default().push(index);
        index
    }
    let mut points = Vec::<Vec2>::new();
    let mut cells = HashMap::<(i64, i64), Vec<usize>>::new();
    let mut edges = Vec::with_capacity(raw_segments.len());
    let mut adjacency = Vec::<Vec<(usize, usize)>>::new();
    for segment in raw_segments {
        let first = vertex(&mut points, &mut cells, segment[0], tolerance);
        let second = vertex(&mut points, &mut cells, segment[1], tolerance);
        if first == second {
            continue;
        }
        while adjacency.len() < points.len() {
            adjacency.push(Vec::new());
        }
        let edge = edges.len();
        edges.push((first, second));
        adjacency[first].push((edge, second));
        adjacency[second].push((edge, first));
    }
    let mut used = vec![false; edges.len()];
    let mut loops = Vec::new();
    for start in 0..adjacency.len() {
        for &(first_edge, _) in &adjacency[start] {
            if used[first_edge] {
                continue;
            }
            let mut chain = vec![start];
            let mut current = start;
            let mut edge = first_edge;
            let mut closed = false;
            loop {
                used[edge] = true;
                let (left, right) = edges[edge];
                let next = if left == current { right } else { left };
                if next == start {
                    closed = true;
                    break;
                }
                chain.push(next);
                current = next;
                let Some(&(following, _)) = adjacency[current].iter().find(|(id, _)| !used[*id])
                else {
                    break;
                };
                edge = following;
            }
            if closed && chain.len() >= 3 {
                loops.push(
                    chain
                        .into_iter()
                        .map(|index| points[index].to_array())
                        .collect::<Vec<_>>(),
                );
            }
        }
    }
    let hull = convex_hull(&points);
    let width = hull_diameter(&hull);
    let mut area = 0.0f32;
    let mut perimeter = 0.0f32;
    for contour in &loops {
        let mut twice = 0.0f64;
        for index in 0..contour.len() {
            let from = contour[index];
            let to = contour[(index + 1) % contour.len()];
            twice += f64::from(from[0]) * f64::from(to[1]) - f64::from(to[0]) * f64::from(from[1]);
            perimeter += (Vec2::from(from).distance(Vec2::from(to))).max(0.0);
        }
        area += (0.5 * twice.abs()) as f32;
    }
    Section {
        width,
        area,
        perimeter,
        loops,
    }
}

fn convex_hull(points: &[Vec2]) -> Vec<Vec2> {
    let mut ordered = points.to_vec();
    ordered.sort_by(|left, right| {
        left.x
            .total_cmp(&right.x)
            .then_with(|| left.y.total_cmp(&right.y))
    });
    ordered.dedup_by(|left, right| *left == *right);
    if ordered.len() <= 1 {
        return ordered;
    }
    let cross = |origin: Vec2, first: Vec2, second: Vec2| -> f32 {
        (first.x - origin.x) * (second.y - origin.y) - (first.y - origin.y) * (second.x - origin.x)
    };
    let mut hull = Vec::with_capacity(ordered.len() * 2);
    for point in &ordered {
        while hull.len() >= 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], *point) <= 0.0 {
            hull.pop();
        }
        hull.push(*point);
    }
    let lower = hull.len() + 1;
    for point in ordered.iter().rev().skip(1) {
        while hull.len() >= lower
            && cross(hull[hull.len() - 2], hull[hull.len() - 1], *point) <= 0.0
        {
            hull.pop();
        }
        hull.push(*point);
    }
    hull.pop();
    hull
}

fn hull_diameter(hull: &[Vec2]) -> f32 {
    let count = hull.len();
    if count < 2 {
        return 0.0;
    }
    if count == 2 {
        return hull[0].distance(hull[1]);
    }
    let mut best = 0.0f32;
    let mut j = 1usize;
    for i in 0..count {
        let next = (i + 1) % count;
        let edge = hull[next] - hull[i];
        let area = |index: usize| -> f32 { (hull[index % count] - hull[i]).perp_dot(edge).abs() };
        loop {
            let current = area(j);
            let following = area(j + 1);
            if following > current + 1.0e-10 {
                j += 1;
            } else {
                break;
            }
        }
        let opposite = j % count;
        best = best.max(hull[i].distance(hull[opposite]));
        best = best.max(hull[next].distance(hull[opposite]));
        best = best.max(hull[i].distance(hull[(opposite + 1) % count]));
        best = best.max(hull[next].distance(hull[(opposite + 1) % count]));
    }
    best
}
