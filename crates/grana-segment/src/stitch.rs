use std::collections::HashMap;

const OVERLAP_MINIMUM: f64 = 0.5;
const MAHALANOBIS_GATE: f64 = 9.0;
const AREA_RATIO_MAX: f64 = 4.0;

#[derive(Clone, Copy)]
struct Section {
    label: u32,
    plane: usize,
    count: usize,
    centroid: [f64; 2],
    covariance: [[f64; 2]; 2],
    predecessor: Option<usize>,
    successor: Option<usize>,
}

impl Section {
    fn displacement(self, other: Section) -> [f64; 2] {
        [
            other.centroid[0] - self.centroid[0],
            other.centroid[1] - self.centroid[1],
        ]
    }

    fn radius(self) -> f64 {
        let [a, b, d] = [
            self.covariance[0][0],
            self.covariance[0][1],
            self.covariance[1][1],
        ];
        let half_trace = 0.5 * (a + d);
        let deviation = ((0.5 * (a - d)).powi(2) + b * b).sqrt();
        (half_trace + deviation).max(0.0).sqrt()
    }

    fn compatible(self, other: Section) -> bool {
        let ratio = self.count.max(other.count) as f64 / self.count.min(other.count) as f64;
        ratio <= AREA_RATIO_MAX
    }
}

struct Accum {
    count: usize,
    sum: [f64; 2],
    square: [[f64; 2]; 2],
}

pub(crate) fn link(
    labels: &mut [u32],
    width: usize,
    height: usize,
    depth: usize,
    spacing: [f64; 3],
) {
    if depth < 2 {
        return;
    }
    let mut parent = UnionFind::of(labels);
    let mut sections = sections(labels, width, height, depth, spacing);
    let mut index: HashMap<(usize, u32), usize> = HashMap::with_capacity(sections.len());
    for (slot, section) in sections.iter().enumerate() {
        index.insert((section.plane, section.label), slot);
    }
    overlap(
        &mut sections,
        &index,
        labels,
        width,
        height,
        depth,
        &mut parent,
    );
    loop {
        let tripled = triples(&mut sections, depth, spacing, &mut parent);
        let tracked = track(&mut sections, depth, spacing, &mut parent);
        if !tripled && !tracked {
            break;
        }
    }
    for label in labels.iter_mut() {
        if *label > 0 {
            *label = parent.root(*label);
        }
    }
}

fn sections(
    labels: &[u32],
    width: usize,
    height: usize,
    depth: usize,
    spacing: [f64; 3],
) -> Vec<Section> {
    let area = width * height;
    let mut planes: Vec<HashMap<u32, Accum>> = (0..depth).map(|_| HashMap::new()).collect();
    for (offset, label) in labels.iter().enumerate() {
        if *label == 0 {
            continue;
        }
        let plane = offset / area;
        let x = (offset % width) as f64 + 0.5;
        let y = (offset / width % height) as f64 + 0.5;
        let point = [x * spacing[0], y * spacing[1]];
        let accum = planes[plane].entry(*label).or_insert(Accum {
            count: 0,
            sum: [0.0; 2],
            square: [[0.0; 2]; 2],
        });
        accum.count += 1;
        for axis in 0..2 {
            accum.sum[axis] += point[axis];
            for other in 0..2 {
                accum.square[axis][other] += point[axis] * point[other];
            }
        }
    }
    let mut sections = Vec::new();
    for (plane, entries) in planes.iter().enumerate() {
        let mut labels: Vec<u32> = entries.keys().copied().collect();
        labels.sort_unstable();
        for label in labels {
            let accum = &entries[&label];
            let count = accum.count as f64;
            let centroid = [accum.sum[0] / count, accum.sum[1] / count];
            let covariance = [0, 1].map(|row| {
                [0, 1].map(|column| {
                    accum.square[row][column] / count - centroid[row] * centroid[column]
                })
            });
            sections.push(Section {
                label,
                plane,
                count: accum.count,
                centroid,
                covariance,
                predecessor: None,
                successor: None,
            });
        }
    }
    sections
}

fn overlap(
    sections: &mut [Section],
    index: &HashMap<(usize, u32), usize>,
    labels: &[u32],
    width: usize,
    height: usize,
    depth: usize,
    parent: &mut UnionFind,
) {
    let area = width * height;
    for plane in 0..depth - 1 {
        let lower = &labels[plane * area..(plane + 1) * area];
        let upper = &labels[(plane + 1) * area..(plane + 2) * area];
        let mut overlaps: HashMap<(u32, u32), usize> = HashMap::new();
        for (first, second) in lower.iter().zip(upper) {
            if *first > 0 && *second > 0 && first != second {
                *overlaps.entry((*first, *second)).or_insert(0) += 1;
            }
        }
        let mut candidates: Vec<(f64, usize, usize)> = Vec::new();
        for ((first, second), count) in overlaps {
            let (Some(&from), Some(&to)) =
                (index.get(&(plane, first)), index.get(&(plane + 1, second)))
            else {
                continue;
            };
            let fraction = count as f64 / sections[from].count.min(sections[to].count) as f64;
            if fraction >= OVERLAP_MINIMUM {
                candidates.push((fraction, from, to));
            }
        }
        candidates.sort_by(|left, right| right.0.total_cmp(&left.0));
        for (_, from, to) in candidates {
            join(sections, from, to, parent);
        }
    }
}

fn triples(
    sections: &mut [Section],
    depth: usize,
    spacing: [f64; 3],
    parent: &mut UnionFind,
) -> bool {
    if depth < 3 {
        return false;
    }
    let finest = spacing[0].min(spacing[1]).max(f64::MIN_POSITIVE);
    let mut by_plane: Vec<Vec<usize>> = (0..depth).map(|_| Vec::new()).collect();
    for (slot, section) in sections.iter().enumerate() {
        by_plane[section.plane].push(slot);
    }
    let mut linked = false;
    for plane in 0..depth - 2 {
        let mut candidates: Vec<(f64, usize, usize, usize)> = Vec::new();
        for &first in &by_plane[plane] {
            if sections[first].successor.is_some() {
                continue;
            }
            for &middle in &by_plane[plane + 1] {
                if sections[middle].predecessor.is_some() || sections[middle].successor.is_some() {
                    continue;
                }
                if !sections[first].compatible(sections[middle]) {
                    continue;
                }
                let step = sections[first].displacement(sections[middle]);
                for &last in &by_plane[plane + 2] {
                    if sections[last].predecessor.is_some() {
                        continue;
                    }
                    if !sections[middle].compatible(sections[last]) {
                        continue;
                    }
                    let next = sections[middle].displacement(sections[last]);
                    let error = ((step[0] - next[0]).powi(2) + (step[1] - next[1]).powi(2)).sqrt();
                    let tolerance = finest.max(0.5 * sections[middle].radius());
                    if error <= tolerance {
                        candidates.push((error, first, middle, last));
                    }
                }
            }
        }
        candidates.sort_by(|left, right| left.0.total_cmp(&right.0));
        for (_, first, middle, last) in candidates {
            if join(sections, first, middle, parent) {
                join(sections, middle, last, parent);
                linked = true;
            }
        }
    }
    linked
}

fn track(
    sections: &mut [Section],
    depth: usize,
    spacing: [f64; 3],
    parent: &mut UnionFind,
) -> bool {
    let mut by_plane: Vec<Vec<usize>> = (0..depth).map(|_| Vec::new()).collect();
    for (slot, section) in sections.iter().enumerate() {
        by_plane[section.plane].push(slot);
    }
    let mut linked_any = false;
    loop {
        let mut linked = false;
        let finest = spacing[0].min(spacing[1]).max(f64::MIN_POSITIVE);
        for plane in 0..depth - 1 {
            let mut candidates: Vec<(f64, usize, usize)> = Vec::new();
            for &from in &by_plane[plane] {
                let Some(predecessor) = sections[from].predecessor else {
                    continue;
                };
                if sections[from].successor.is_some() {
                    continue;
                }
                let velocity = sections[predecessor].displacement(sections[from]);
                let predicted = [
                    sections[from].centroid[0] + velocity[0],
                    sections[from].centroid[1] + velocity[1],
                ];
                for &to in &by_plane[plane + 1] {
                    if sections[to].predecessor.is_some()
                        || !sections[from].compatible(sections[to])
                    {
                        continue;
                    }
                    let distance = residual(sections[from], sections[to], predicted, finest);
                    if distance <= MAHALANOBIS_GATE {
                        candidates.push((distance, from, to));
                    }
                }
            }
            candidates.sort_by(|left, right| left.0.total_cmp(&right.0));
            for (_, from, to) in candidates {
                if join(sections, from, to, parent) {
                    linked = true;
                }
            }
        }
        for plane in (1..depth).rev() {
            let mut candidates: Vec<(f64, usize, usize)> = Vec::new();
            for &to in &by_plane[plane] {
                let Some(successor) = sections[to].successor else {
                    continue;
                };
                if sections[to].predecessor.is_some() {
                    continue;
                }
                let velocity = sections[to].displacement(sections[successor]);
                let predicted = [
                    sections[to].centroid[0] - velocity[0],
                    sections[to].centroid[1] - velocity[1],
                ];
                for &from in &by_plane[plane - 1] {
                    if sections[from].successor.is_some()
                        || !sections[from].compatible(sections[to])
                    {
                        continue;
                    }
                    let distance = residual(sections[to], sections[from], predicted, finest);
                    if distance <= MAHALANOBIS_GATE {
                        candidates.push((distance, from, to));
                    }
                }
            }
            candidates.sort_by(|left, right| left.0.total_cmp(&right.0));
            for (_, from, to) in candidates {
                if join(sections, from, to, parent) {
                    linked = true;
                }
            }
        }
        linked_any |= linked;
        if !linked {
            break;
        }
    }
    linked_any
}

fn residual(from: Section, to: Section, predicted: [f64; 2], finest: f64) -> f64 {
    let regular = (0.5 * finest).powi(2);
    let sum = [
        [
            from.covariance[0][0] + to.covariance[0][0] + regular,
            from.covariance[0][1] + to.covariance[0][1],
        ],
        [
            from.covariance[1][0] + to.covariance[1][0],
            from.covariance[1][1] + to.covariance[1][1] + regular,
        ],
    ];
    let delta = [to.centroid[0] - predicted[0], to.centroid[1] - predicted[1]];
    let determinant = sum[0][0] * sum[1][1] - sum[0][1] * sum[1][0];
    if determinant <= 0.0 {
        return f64::INFINITY;
    }
    let quadratic = (sum[1][1] * delta[0] * delta[0]
        - (sum[0][1] + sum[1][0]) * delta[0] * delta[1]
        + sum[0][0] * delta[1] * delta[1])
        / determinant;
    quadratic.max(0.0)
}

fn join(sections: &mut [Section], from: usize, to: usize, parent: &mut UnionFind) -> bool {
    if sections[from].successor.is_some() || sections[to].predecessor.is_some() {
        return false;
    }
    sections[from].successor = Some(to);
    sections[to].predecessor = Some(from);
    parent.unite(sections[from].label, sections[to].label);
    true
}

struct UnionFind {
    parent: Vec<u32>,
}

impl UnionFind {
    fn of(labels: &[u32]) -> Self {
        let maximum = labels.iter().copied().max().unwrap_or(0);
        Self {
            parent: (0..=maximum).collect(),
        }
    }

    fn root(&mut self, mut label: u32) -> u32 {
        while self.parent[label as usize] != label {
            let next = self.parent[label as usize];
            self.parent[label as usize] = self.parent[next as usize];
            label = next;
        }
        label
    }

    fn unite(&mut self, first: u32, second: u32) {
        let (left, right) = (self.root(first), self.root(second));
        if left != right {
            let (keep, drop) = (left.min(right), left.max(right));
            self.parent[drop as usize] = keep;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::link;

    const WIDTH: usize = 48;
    const HEIGHT: usize = 48;

    fn blank(depth: usize) -> Vec<u32> {
        vec![0; WIDTH * HEIGHT * depth]
    }

    fn disc(labels: &mut [u32], plane: usize, center: [i64; 2], radius: i64, id: u32) {
        for y in 0..HEIGHT as i64 {
            for x in 0..WIDTH as i64 {
                let delta = [x - center[0], y - center[1]];
                if delta[0] * delta[0] + delta[1] * delta[1] <= radius * radius {
                    let index = x as usize + WIDTH * (y as usize + HEIGHT * plane);
                    labels[index] = id;
                }
            }
        }
    }

    fn at(labels: &[u32], plane: usize, center: [i64; 2]) -> u32 {
        labels[center[0] as usize + WIDTH * (center[1] as usize + HEIGHT * plane)]
    }

    fn tube(centers: &[[i64; 2]], radius: i64) -> Vec<u32> {
        let mut labels = blank(centers.len());
        for (plane, center) in centers.iter().enumerate() {
            disc(&mut labels, plane, *center, radius, plane as u32 + 1);
        }
        labels
    }

    #[test]
    fn a_steeply_tilted_tube_keeps_one_label() {
        let centers: Vec<[i64; 2]> = (0..6).map(|plane| [4 + 5 * plane, 24]).collect();
        let mut labels = tube(&centers, 2);
        let fresh: Vec<u32> = centers
            .iter()
            .enumerate()
            .map(|(plane, center)| at(&labels, plane, *center))
            .collect();
        assert!(
            fresh.windows(2).all(|pair| pair[0] != pair[1]),
            "adjacent sections start disjoint: {fresh:?}"
        );
        link(&mut labels, WIDTH, HEIGHT, centers.len(), [1.0, 1.0, 1.0]);
        let linked: Vec<u32> = centers
            .iter()
            .enumerate()
            .map(|(plane, center)| at(&labels, plane, *center))
            .collect();
        assert!(
            linked.windows(2).all(|pair| pair[0] == pair[1]),
            "the tilted tube stays one object plane to plane: {linked:?}"
        );
    }

    #[test]
    fn a_curving_tube_keeps_one_label() {
        let centers = [[6, 24], [10, 24], [14, 25], [18, 27], [22, 30], [26, 34]];
        let mut labels = tube(&centers, 2);
        link(&mut labels, WIDTH, HEIGHT, centers.len(), [1.0, 1.0, 1.0]);
        let linked: Vec<u32> = centers
            .iter()
            .enumerate()
            .map(|(plane, center)| at(&labels, plane, *center))
            .collect();
        assert!(
            linked.windows(2).all(|pair| pair[0] == pair[1]),
            "the curving tube stays one object plane to plane: {linked:?}"
        );
    }

    #[test]
    fn opposing_tubes_do_not_exchange_labels() {
        let depth = 6;
        let mut labels = blank(depth);
        let mut first = Vec::new();
        let mut second = Vec::new();
        for plane in 0..depth {
            let a = [6 + 4 * plane as i64, 12];
            let b = [42 - 4 * plane as i64, 36];
            disc(&mut labels, plane, a, 2, 2 * plane as u32 + 1);
            disc(&mut labels, plane, b, 2, 2 * plane as u32 + 2);
            first.push(a);
            second.push(b);
        }
        link(&mut labels, WIDTH, HEIGHT, depth, [1.0, 1.0, 1.0]);
        let one = first
            .iter()
            .enumerate()
            .map(|(plane, center)| at(&labels, plane, *center))
            .collect::<Vec<_>>();
        let two = second
            .iter()
            .enumerate()
            .map(|(plane, center)| at(&labels, plane, *center))
            .collect::<Vec<_>>();
        assert!(
            one.windows(2).all(|pair| pair[0] == pair[1]),
            "the first tube stays united: {one:?}"
        );
        assert!(
            two.windows(2).all(|pair| pair[0] == pair[1]),
            "the second tube stays united: {two:?}"
        );
        assert_ne!(one[0], two[0], "the two tubes never merge");
        assert_ne!(one[5], two[5], "the two tubes never merge at the far end");
    }

    #[test]
    fn a_concentric_sphere_keeps_one_label() {
        let radii = [1, 3, 4, 3, 1];
        let mut labels = blank(radii.len());
        for (plane, radius) in radii.iter().enumerate() {
            disc(&mut labels, plane, [24, 24], *radius, plane as u32 + 1);
        }
        link(&mut labels, WIDTH, HEIGHT, radii.len(), [1.0, 1.0, 4.0]);
        let linked: Vec<u32> = (0..radii.len())
            .map(|plane| at(&labels, plane, [24, 24]))
            .collect();
        assert!(
            linked.windows(2).all(|pair| pair[0] == pair[1]),
            "the growing and shrinking sections stay one object: {linked:?}"
        );
    }

    #[test]
    fn a_tilted_tube_links_under_anisotropic_spacing() {
        let centers: Vec<[i64; 2]> = (0..5).map(|plane| [6 + 4 * plane, 24]).collect();
        let mut labels = tube(&centers, 2);
        link(&mut labels, WIDTH, HEIGHT, centers.len(), [2.0, 0.5, 3.0]);
        let linked: Vec<u32> = centers
            .iter()
            .enumerate()
            .map(|(plane, center)| at(&labels, plane, *center))
            .collect();
        assert!(
            linked.windows(2).all(|pair| pair[0] == pair[1]),
            "the tube stays one object in physical coordinates: {linked:?}"
        );
    }

    #[test]
    fn a_minority_overlap_does_not_merge_stacked_objects() {
        let mut labels = vec![0u32; 4 * 4 * 2];
        let plane = |rows: &[&str], id: u32, labels: &mut Vec<u32>, base: usize| {
            for (y, row) in rows.iter().enumerate() {
                for (x, cell) in row.chars().enumerate() {
                    if cell == '#' {
                        labels[base + x + 4 * y] = id;
                    }
                }
            }
        };
        plane(&["####", "....", "....", "...."], 1, &mut labels, 0);
        plane(&["...#", "...#", "...#", "...#"], 2, &mut labels, 16);
        link(&mut labels, 4, 4, 2, [1.0, 1.0, 1.0]);
        assert_ne!(
            labels[3],
            labels[16 + 3],
            "a corner touch is not the same object"
        );
    }

    #[test]
    fn a_half_overlap_keeps_one_label() {
        let mut labels = vec![0u32; 8 * 8 * 2];
        for y in 2..4 {
            for x in 1..3 {
                labels[x + 8 * y] = 1;
            }
            for x in 2..4 {
                labels[64 + x + 8 * y] = 2;
            }
        }
        link(&mut labels, 8, 8, 2, [1.0, 1.0, 1.0]);
        assert_eq!(labels[1 + 8 * 2], labels[64 + 2 + 8 * 2]);
    }
}
