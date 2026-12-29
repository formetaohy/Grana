use glam::Vec3;

use crate::Ellipsoid;

const LEAF: usize = 8;
const DEPTH: usize = 128;
const PARALLEL: f32 = 1.0e-12;
const REACH: f32 = 1.0e-6;
const PROBE: [f32; 3] = [0.7231, -0.4127, 0.5533];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Primitive {
    Triangle([Vec3; 3]),
    Ellipsoid(Ellipsoid),
}

impl Primitive {
    pub fn triangle(points: [Vec3; 3]) -> Self {
        assert!(
            points.iter().all(|point| point.is_finite()),
            "a primitive triangle is finite"
        );
        Self::Triangle(points)
    }

    pub fn ellipsoid(ellipsoid: Ellipsoid) -> Self {
        Self::Ellipsoid(ellipsoid)
    }

    pub fn distance(self, point: Vec3) -> f32 {
        match self {
            Self::Triangle(points) => point.distance(closest(points, point)),
            Self::Ellipsoid(ellipsoid) => ellipsoid.distance(point.to_array()),
        }
        .max(0.0)
    }

    pub fn nearest(self, point: Vec3) -> Vec3 {
        match self {
            Self::Triangle(points) => closest(points, point),
            Self::Ellipsoid(ellipsoid) => Vec3::from(ellipsoid.nearest(point.to_array())),
        }
    }

    fn extent(self) -> (Vec3, Vec3) {
        match self {
            Self::Triangle(points) => points.iter().copied().fold(
                (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
                |(low, high), point| (low.min(point), high.max(point)),
            ),
            Self::Ellipsoid(ellipsoid) => {
                let (low, high) = ellipsoid.bounds();
                (Vec3::from(low), Vec3::from(high))
            }
        }
    }

    fn centre(self) -> Vec3 {
        match self {
            Self::Triangle(points) => (points[0] + points[1] + points[2]) / 3.0,
            Self::Ellipsoid(ellipsoid) => Vec3::from(ellipsoid.center()),
        }
    }

    pub fn hit(self, origin: Vec3, direction: Vec3) -> Option<f32> {
        let (near, far) = self.span(origin, direction)?;
        (far >= 0.0).then(|| near.max(0.0))
    }

    fn span(self, origin: Vec3, direction: Vec3) -> Option<(f32, f32)> {
        match self {
            Self::Triangle(points) => {
                triangle_ray(points, origin, direction).map(|distance| (distance, distance))
            }
            Self::Ellipsoid(ellipsoid) => ellipsoid.span(origin, direction),
        }
    }

    fn crossings(self, origin: Vec3, direction: Vec3) -> u32 {
        match self {
            Self::Triangle(points) => u32::from(triangle_ray(points, origin, direction).is_some()),
            Self::Ellipsoid(_) => match self.span(origin, direction) {
                Some((near, far)) => u32::from(near > REACH) + u32::from(far > REACH),
                None => 0,
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Node {
    low: Vec3,
    high: Vec3,
    start: u32,
    count: u32,
    right: u32,
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    object: u32,
    primitive: Primitive,
}

pub struct Bvh {
    nodes: Vec<Node>,
    order: Vec<u32>,
    entries: Vec<Entry>,
}

impl Bvh {
    pub fn new(primitives: impl IntoIterator<Item = (u32, Primitive)>) -> Self {
        let entries = primitives
            .into_iter()
            .map(|(object, primitive)| Entry { object, primitive })
            .collect::<Vec<_>>();
        if entries.is_empty() {
            return Self {
                nodes: Vec::new(),
                order: Vec::new(),
                entries,
            };
        }
        let extents = entries
            .iter()
            .map(|entry| entry.primitive.extent())
            .collect::<Vec<_>>();
        let mut order = morton_order(&entries);
        let mut nodes = Vec::new();
        Self::build(&mut order, 0, &extents, &mut nodes);
        Self {
            nodes,
            order,
            entries,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn primitives(&self) -> usize {
        self.entries.len()
    }

    pub fn nearest(&self, point: Vec3) -> Option<(f32, u32)> {
        self.nearest_skipping(point, None)
            .map(|(distance, object, _)| (distance, object))
    }

    pub fn nearest_at(&self, point: Vec3) -> Option<(f32, u32, Vec3)> {
        self.nearest_skipping(point, None)
    }

    pub fn nearest_other_at(&self, point: Vec3, skipped: u32) -> Option<(f32, u32, Vec3)> {
        self.nearest_skipping(point, Some(skipped))
    }

    fn nearest_skipping(&self, point: Vec3, skipped: Option<u32>) -> Option<(f32, u32, Vec3)> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best = f32::INFINITY;
        let mut object = 0;
        let mut at = Vec3::ZERO;
        let mut stack = [0u32; DEPTH];
        let mut depth = 1usize;
        stack[0] = 0;
        while depth > 0 {
            depth -= 1;
            let index = stack[depth];
            let node = self.nodes[index as usize];
            if box_distance(node.low, node.high, point) >= best {
                continue;
            }
            if node.count > 0 {
                for slot in node.start..node.start + node.count {
                    let entry = self.entries[self.order[slot as usize] as usize];
                    if Some(entry.object) == skipped {
                        continue;
                    }
                    let distance = entry.primitive.distance(point);
                    if distance < best {
                        best = distance;
                        object = entry.object;
                        at = entry.primitive.nearest(point);
                    }
                }
                continue;
            }
            push(&mut stack, &mut depth, index + 1);
            push(&mut stack, &mut depth, node.right);
        }
        best.is_finite().then_some((best, object, at))
    }

    pub fn ray(&self, origin: Vec3, direction: Vec3, reach: f32) -> Option<(f32, u32)> {
        assert!(
            origin.is_finite() && direction.is_finite(),
            "a ray is finite"
        );
        assert!(
            direction.length_squared() > PARALLEL,
            "a ray follows a positive direction"
        );
        assert!(
            reach >= 0.0 && !reach.is_nan(),
            "a ray reaches a non negative distance"
        );
        if self.nodes.is_empty() {
            return None;
        }
        let mut best = reach;
        let mut object = 0;
        let mut found = false;
        let mut stack = [0u32; DEPTH];
        let mut depth = 1usize;
        stack[0] = 0;
        while depth > 0 {
            depth -= 1;
            let index = stack[depth];
            let node = self.nodes[index as usize];
            let Some((entry, exit)) = box_span(node.low, node.high, origin, direction) else {
                continue;
            };
            if exit < 0.0 || entry > best {
                continue;
            }
            if node.count > 0 {
                for slot in node.start..node.start + node.count {
                    let entry = self.entries[self.order[slot as usize] as usize];
                    let Some((near, far)) = entry.primitive.span(origin, direction) else {
                        continue;
                    };
                    if far < 0.0 || near > best {
                        continue;
                    }
                    let distance = near.max(0.0);
                    if !found || distance < best {
                        best = distance;
                        object = entry.object;
                        found = true;
                    }
                }
                continue;
            }
            push(&mut stack, &mut depth, index + 1);
            push(&mut stack, &mut depth, node.right);
        }
        found.then_some((best, object))
    }

    pub fn containing(&self, point: Vec3) -> Vec<u32> {
        assert!(point.is_finite(), "a containment probe is finite");
        let Some(root) = self.nodes.first() else {
            return Vec::new();
        };
        if (0..3).any(|axis| point[axis] < root.low[axis] || point[axis] > root.high[axis]) {
            return Vec::new();
        }
        let direction = Vec3::from(PROBE).normalize();
        let mut counts: Vec<(u32, u32)> = Vec::new();
        let mut stack = [0u32; DEPTH];
        let mut depth = 1usize;
        stack[0] = 0;
        while depth > 0 {
            depth -= 1;
            let index = stack[depth];
            let node = self.nodes[index as usize];
            if !box_crossed(node.low, node.high, point, direction) {
                continue;
            }
            if node.count > 0 {
                for slot in node.start..node.start + node.count {
                    let entry = self.entries[self.order[slot as usize] as usize];
                    let crossings = entry.primitive.crossings(point, direction);
                    if crossings == 0 {
                        continue;
                    }
                    match counts.iter_mut().find(|count| count.0 == entry.object) {
                        Some(count) => count.1 += crossings,
                        None => counts.push((entry.object, crossings)),
                    }
                }
                continue;
            }
            push(&mut stack, &mut depth, index + 1);
            push(&mut stack, &mut depth, node.right);
        }
        counts
            .into_iter()
            .filter(|count| count.1 % 2 == 1)
            .map(|count| count.0)
            .collect()
    }

    pub fn contains(&self, point: Vec3) -> Option<u32> {
        self.contains_skipping(point, None)
    }

    pub fn contains_other(&self, point: Vec3, skipped: u32) -> Option<u32> {
        self.contains_skipping(point, Some(skipped))
    }

    fn contains_skipping(&self, point: Vec3, skipped: Option<u32>) -> Option<u32> {
        let node = self.nodes.first()?;
        if (0..3).any(|axis| point[axis] < node.low[axis] || point[axis] > node.high[axis]) {
            return None;
        }
        let direction = Vec3::from(PROBE).normalize();
        let mut counts: Vec<(u32, u32)> = Vec::new();
        let mut stack = [0u32; DEPTH];
        let mut depth = 1usize;
        stack[0] = 0;
        while depth > 0 {
            depth -= 1;
            let index = stack[depth];
            let node = self.nodes[index as usize];
            if !box_crossed(node.low, node.high, point, direction) {
                continue;
            }
            if node.count > 0 {
                for slot in node.start..node.start + node.count {
                    let entry = self.entries[self.order[slot as usize] as usize];
                    if Some(entry.object) == skipped {
                        continue;
                    }
                    let crossings = entry.primitive.crossings(point, direction);
                    if crossings == 0 {
                        continue;
                    }
                    match counts.iter_mut().find(|count| count.0 == entry.object) {
                        Some(existing) => existing.1 += crossings,
                        None => counts.push((entry.object, crossings)),
                    }
                }
                continue;
            }
            push(&mut stack, &mut depth, index + 1);
            push(&mut stack, &mut depth, node.right);
        }
        counts
            .iter()
            .find(|count| count.1 % 2 == 1)
            .map(|count| count.0)
    }

    fn build(
        order: &mut [u32],
        base: usize,
        extents: &[(Vec3, Vec3)],
        nodes: &mut Vec<Node>,
    ) -> u32 {
        let index = nodes.len() as u32;
        if order.len() <= LEAF {
            let mut low = Vec3::splat(f32::INFINITY);
            let mut high = Vec3::splat(f32::NEG_INFINITY);
            for slot in order.iter() {
                let (entry_low, entry_high) = extents[*slot as usize];
                low = low.min(entry_low);
                high = high.max(entry_high);
            }
            nodes.push(Node {
                low,
                high,
                start: base as u32,
                count: order.len() as u32,
                right: 0,
            });
            return index;
        }
        nodes.push(Node {
            low: Vec3::ZERO,
            high: Vec3::ZERO,
            start: 0,
            count: 0,
            right: 0,
        });
        let middle = order.len() / 2;
        let (left, right) = order.split_at_mut(middle);
        Self::build(left, base, extents, nodes);
        let right_index = Self::build(right, base + middle, extents, nodes);
        let left_node = nodes[index as usize + 1];
        let right_node = nodes[right_index as usize];
        nodes[index as usize].low = left_node.low.min(right_node.low);
        nodes[index as usize].high = left_node.high.max(right_node.high);
        nodes[index as usize].right = right_index;
        index
    }
}

fn morton_order(entries: &[Entry]) -> Vec<u32> {
    let centres = entries
        .iter()
        .map(|entry| entry.primitive.centre())
        .collect::<Vec<_>>();
    let mut low = Vec3::splat(f32::INFINITY);
    let mut high = Vec3::splat(f32::NEG_INFINITY);
    for centre in &centres {
        low = low.min(*centre);
        high = high.max(*centre);
    }
    let span = high - low;
    let quantize = |centre: Vec3, axis: usize| -> u64 {
        let extent = span[axis];
        if extent <= 0.0 || extent.is_nan() {
            return 0;
        }
        let scaled = ((centre[axis] - low[axis]) / extent * 1023.0).floor();
        if scaled.is_finite() {
            spread(scaled.clamp(0.0, 1023.0) as u32)
        } else {
            0
        }
    };
    let mut coded = centres
        .iter()
        .enumerate()
        .map(|(index, centre)| {
            (
                quantize(*centre, 0) | quantize(*centre, 1) << 1 | quantize(*centre, 2) << 2,
                index as u32,
            )
        })
        .collect::<Vec<_>>();
    coded.sort_unstable();
    coded.into_iter().map(|(_, index)| index).collect()
}

fn spread(value: u32) -> u64 {
    let mut code = 0u64;
    for bit in 0..10 {
        code |= u64::from((value >> bit) & 1) << (3 * bit);
    }
    code
}

fn push(stack: &mut [u32; DEPTH], depth: &mut usize, index: u32) {
    assert!(*depth < DEPTH, "the tree is shallower than its stack");
    stack[*depth] = index;
    *depth += 1;
}

fn closest(points: [Vec3; 3], point: Vec3) -> Vec3 {
    let [first, second, third] = points;
    let across = second - first;
    let down = third - first;
    let offset = point - first;
    let d1 = across.dot(offset);
    let d2 = down.dot(offset);
    if d1 <= 0.0 && d2 <= 0.0 {
        return first;
    }
    let offset = point - second;
    let d3 = across.dot(offset);
    let d4 = down.dot(offset);
    if d3 >= 0.0 && d4 <= d3 {
        return second;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let denom = d1 - d3;
        if denom > 0.0 {
            return first + across * (d1 / denom);
        }
        return first;
    }
    let offset = point - third;
    let d5 = across.dot(offset);
    let d6 = down.dot(offset);
    if d6 >= 0.0 && d5 <= d6 {
        return third;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let denom = d2 - d6;
        if denom > 0.0 {
            return first + down * (d2 / denom);
        }
        return first;
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let denom = (d4 - d3) + (d5 - d6);
        if denom > 0.0 {
            return second + (third - second) * ((d4 - d3) / denom);
        }
        return second;
    }
    let denom = va + vb + vc;
    if denom > 0.0 {
        let total = 1.0 / denom;
        let closest = first + across * (vb * total) + down * (vc * total);
        if closest.is_finite() {
            return closest;
        }
    }
    [first, second, third]
        .into_iter()
        .min_by(|left, right| {
            point
                .distance_squared(*left)
                .total_cmp(&point.distance_squared(*right))
        })
        .unwrap_or(first)
}

fn triangle_ray(points: [Vec3; 3], origin: Vec3, direction: Vec3) -> Option<f32> {
    let [first, second, third] = points;
    let edge = second - first;
    let across = third - first;
    let normal = direction.cross(across);
    let determinant = edge.dot(normal);
    if determinant.abs() < PARALLEL {
        return None;
    }
    let inverse = 1.0 / determinant;
    let offset = origin - first;
    let down = offset.dot(normal) * inverse;
    if !(0.0..=1.0).contains(&down) {
        return None;
    }
    let crossing = offset.cross(edge);
    let up = direction.dot(crossing) * inverse;
    if up < 0.0 || down + up > 1.0 {
        return None;
    }
    let distance = across.dot(crossing) * inverse;
    (distance > REACH).then_some(distance)
}

fn box_distance(low: Vec3, high: Vec3, point: Vec3) -> f32 {
    let offset = (low - point).max(point - high).max(Vec3::ZERO);
    offset.length()
}

pub(crate) fn box_span(low: Vec3, high: Vec3, origin: Vec3, direction: Vec3) -> Option<(f32, f32)> {
    let mut entry = f32::NEG_INFINITY;
    let mut exit = f32::INFINITY;
    for axis in 0..3 {
        let step = direction[axis];
        if step.abs() < PARALLEL {
            if origin[axis] < low[axis] || origin[axis] > high[axis] {
                return None;
            }
            continue;
        }
        let inverse = 1.0 / step;
        let first = (low[axis] - origin[axis]) * inverse;
        let second = (high[axis] - origin[axis]) * inverse;
        entry = entry.max(first.min(second));
        exit = exit.min(first.max(second));
    }
    (exit >= entry).then_some((entry, exit))
}

fn box_crossed(low: Vec3, high: Vec3, origin: Vec3, direction: Vec3) -> bool {
    box_span(low, high, origin, direction).is_some_and(|(entry, exit)| exit >= entry.max(0.0))
}
