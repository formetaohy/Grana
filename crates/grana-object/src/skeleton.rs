use glam::Vec3;

use crate::filament::Skeleton;
use crate::filament::tree::Tree as GraphTree;

const SHOLL_STEPS: usize = 128;

fn reach(
    nodes: &[[f32; 4]],
    degrees: &[u32],
    children: &[Vec<usize>],
    parent: usize,
    start: usize,
) -> f64 {
    let first = &nodes[parent];
    let next = &nodes[start];
    let initial =
        f64::from(Vec3::new(next[0] - first[0], next[1] - first[1], next[2] - first[2]).length());
    let mut stack = vec![(start, initial)];
    let mut best = 0.0f64;
    while let Some((node, distance)) = stack.pop() {
        if degrees[node] <= 1 && distance > best {
            best = distance;
        }
        for child in &children[node] {
            let a = &nodes[node];
            let b = &nodes[*child];
            let step = f64::from(Vec3::new(b[0] - a[0], b[1] - a[1], b[2] - a[2]).length());
            stack.push((*child, distance + step));
        }
    }
    best
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpineKind {
    Stubby,
    Thin,
    Mushroom,
    Filopodium,
}

impl SpineKind {
    pub const ALL: [Self; 4] = [Self::Stubby, Self::Thin, Self::Mushroom, Self::Filopodium];

    pub fn label(self) -> &'static str {
        match self {
            Self::Stubby => "stubby",
            Self::Thin => "thin",
            Self::Mushroom => "mushroom",
            Self::Filopodium => "filopodium",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Stubby => 0,
            Self::Thin => 1,
            Self::Mushroom => 2,
            Self::Filopodium => 3,
        }
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub fn classify(length: f64, head_diameter: f32, neck_diameter: f32) -> Self {
        let ratio = length / f64::from(head_diameter);
        if ratio <= 1.5 {
            Self::Stubby
        } else if head_diameter >= 1.3 * neck_diameter && ratio <= 4.0 {
            Self::Mushroom
        } else if ratio <= 4.0 {
            Self::Thin
        } else {
            Self::Filopodium
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spine {
    kind: SpineKind,
    length: f64,
    head_diameter: f32,
    neck_diameter: f32,
    position: [f32; 3],
    points: Vec<[f32; 4]>,
}

impl Spine {
    pub fn kind(&self) -> SpineKind {
        self.kind
    }

    pub fn length(&self) -> f64 {
        self.length
    }

    pub fn head_diameter(&self) -> f32 {
        self.head_diameter
    }

    pub fn neck_diameter(&self) -> f32 {
        self.neck_diameter
    }

    pub fn position(&self) -> [f32; 3] {
        self.position
    }

    pub fn points(&self) -> &[[f32; 4]] {
        &self.points
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpineAnalysis {
    spines: Vec<Spine>,
    length: f64,
}

impl SpineAnalysis {
    pub fn spines(&self) -> &[Spine] {
        &self.spines
    }

    pub fn count(&self) -> usize {
        self.spines.len()
    }

    pub fn density(&self) -> f64 {
        match self.length > 0.0 {
            true => self.spines.len() as f64 / self.length,
            false => 0.0,
        }
    }

    pub fn mean_length(&self) -> Option<f64> {
        mean(self.spines.iter().map(|spine| spine.length))
    }

    pub fn mean_head_diameter(&self) -> Option<f32> {
        mean(
            self.spines
                .iter()
                .map(|spine| f64::from(spine.head_diameter)),
        )
        .map(|value| value as f32)
    }

    pub fn mean_neck_diameter(&self) -> Option<f32> {
        mean(
            self.spines
                .iter()
                .map(|spine| f64::from(spine.neck_diameter)),
        )
        .map(|value| value as f32)
    }

    pub fn count_of(&self, kind: SpineKind) -> usize {
        self.spines
            .iter()
            .filter(|spine| spine.kind == kind)
            .count()
    }
}

fn mean(values: impl Iterator<Item = f64> + Clone) -> Option<f64> {
    let mut count = 0usize;
    let mut total = 0.0f64;
    for value in values.clone() {
        if value.is_finite() {
            count += 1;
            total += value;
        }
    }
    (count > 0).then_some(total / count as f64)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sholl {
    radii: Vec<f32>,
    intersections: Vec<u32>,
}

impl Sholl {
    pub fn radii(&self) -> &[f32] {
        &self.radii
    }

    pub fn intersections(&self) -> &[u32] {
        &self.intersections
    }

    pub fn peak(&self) -> Option<(f32, u32)> {
        let (index, count) = self
            .intersections
            .iter()
            .enumerate()
            .max_by_key(|(_, count)| **count)?;
        Some((self.radii[index], *count))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Branching {
    depth: u32,
    strahler: u32,
}

impl Branching {
    pub fn depth(self) -> u32 {
        self.depth
    }

    pub fn strahler(self) -> u32 {
        self.strahler
    }
}

impl Skeleton {
    pub fn branching(&self) -> Option<Branching> {
        let links = Links::new(self);
        if links.links.iter().all(Vec::is_empty) {
            return None;
        }
        let tree = links.rooted(links.root());
        Some(Branching {
            depth: tree.depth(),
            strahler: tree.strahler(),
        })
    }

    pub fn spines(&self) -> Option<SpineAnalysis> {
        let tree = GraphTree::from_skeleton(self)?;
        let root = tree.root();
        let degrees = tree.degrees();
        let parents = tree.parents(root);
        let mut children = vec![Vec::new(); tree.nodes.len()];
        for (node, parent) in parents.iter().enumerate() {
            if *parent != usize::MAX {
                children[*parent].push(node);
            }
        }
        let edge_length = |first: usize, second: usize| -> f64 {
            let a = &tree.nodes[first];
            let b = &tree.nodes[second];
            f64::from(Vec3::new(b[0] - a[0], b[1] - a[1], b[2] - a[2]).length())
        };
        let mut spines = Vec::new();
        for (junction, degree) in degrees.iter().enumerate() {
            if *degree < 3 {
                continue;
            }
            let mut branches = Vec::new();
            for child in &children[junction] {
                let mut chain = vec![junction, *child];
                let mut current = *child;
                while degrees[current] == 2 {
                    let Some(next) = children[current].first().copied() else {
                        break;
                    };
                    chain.push(next);
                    current = next;
                }
                let terminal = degrees[current] == 1;
                let reach = reach(&tree.nodes, &degrees, &children, junction, *child);
                let length = chain
                    .windows(2)
                    .map(|pair| edge_length(pair[0], pair[1]))
                    .sum::<f64>();
                branches.push((chain, terminal, reach, length));
            }
            let continuation = branches
                .iter()
                .enumerate()
                .max_by(|(left_index, left), (right_index, right)| {
                    left.2.total_cmp(&right.2).then(right_index.cmp(left_index))
                })
                .map(|(index, _)| index);
            for (index, (chain, terminal, _, length)) in branches.iter().enumerate() {
                if Some(index) == continuation || !*terminal {
                    continue;
                }
                if !(length.is_finite() && *length > 0.0) {
                    continue;
                }
                let mid = (chain.len() / 2).max(1).min(chain.len() - 1);
                let neck_radius = chain[..mid]
                    .iter()
                    .map(|node| tree.nodes[*node][3])
                    .fold(f32::INFINITY, f32::min);
                let head_radius = chain[mid..]
                    .iter()
                    .map(|node| tree.nodes[*node][3])
                    .fold(0.0f32, f32::max);
                let head_diameter = 2.0 * head_radius;
                let neck_diameter = 2.0 * neck_radius;
                if !(head_diameter.is_finite()
                    && head_diameter > 0.0
                    && neck_diameter.is_finite()
                    && neck_diameter > 0.0)
                {
                    continue;
                }
                let kind = SpineKind::classify(*length, head_diameter, neck_diameter);
                let tip = &tree.nodes[*chain.last().expect("a spine branch ends at its tip")];
                let points = chain.iter().map(|node| tree.nodes[*node]).collect();
                spines.push(Spine {
                    kind,
                    length: *length,
                    head_diameter,
                    neck_diameter,
                    position: [tip[0], tip[1], tip[2]],
                    points,
                });
            }
        }
        Some(SpineAnalysis {
            spines,
            length: self.measures().length(),
        })
    }

    pub fn sholl(&self, step: f32) -> Option<Sholl> {
        assert!(
            step.is_finite() && step > 0.0,
            "a Sholl analysis steps a positive radius"
        );
        let links = Links::new(self);
        if links.links.iter().all(Vec::is_empty) {
            return None;
        }
        let nodes = self.nodes();
        let root = (0..nodes.len())
            .max_by(|left, right| {
                nodes[*left][3]
                    .total_cmp(&nodes[*right][3])
                    .then(right.cmp(left))
            })
            .expect("a skeleton with edges holds a node");
        let centre = Vec3::from_array([nodes[root][0], nodes[root][1], nodes[root][2]]);
        let distance = nodes
            .iter()
            .map(|node| f64::from(Vec3::new(node[0], node[1], node[2]).distance(centre)))
            .collect::<Vec<_>>();
        let reach = distance.iter().copied().fold(0.0, f64::max);
        if reach <= 0.0 {
            return None;
        }
        let count = ((reach / f64::from(step)).ceil() as usize).clamp(1, SHOLL_STEPS);
        let step = reach / count as f64;
        let radii = (1..=count)
            .map(|index| (index as f64 * step) as f32)
            .collect::<Vec<_>>();
        let mut edges = vec![0i64; count + 1];
        for edge in &links.edges {
            let (first, second) = (distance[edge[0]], distance[edge[1]]);
            if !first.is_finite() || !second.is_finite() {
                continue;
            }
            let (low, high) = (first.min(second), first.max(second));
            let first = ((low / step).floor() as usize + 1).max(1);
            let last = (high / step).floor() as usize;
            if first > last || first > count {
                continue;
            }
            let last = last.min(count);
            edges[first - 1] += 1;
            edges[last] -= 1;
        }
        let mut intersections = Vec::with_capacity(count);
        let mut open = 0i64;
        for reach in edges.iter().take(count) {
            open += reach;
            intersections.push(open.max(0) as u32);
        }
        Some(Sholl {
            radii,
            intersections,
        })
    }
}

struct Near(f64, usize);

impl Near {
    fn new(reach: f64, node: usize) -> Self {
        Self(reach, node)
    }
}

impl PartialEq for Near {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == std::cmp::Ordering::Equal
    }
}

impl Eq for Near {}

impl PartialOrd for Near {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Near {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0).then(self.1.cmp(&other.1))
    }
}

struct Links {
    links: Vec<Vec<(usize, f64)>>,
    edges: Vec<[usize; 2]>,
    degree: Vec<u32>,
}

impl Links {
    fn new(skeleton: &Skeleton) -> Self {
        let nodes = skeleton.nodes();
        let mut positions = std::collections::HashMap::<[u32; 3], usize>::new();
        let mut map = Vec::with_capacity(nodes.len());
        let mut points = Vec::new();
        for node in nodes {
            let key = [node[0].to_bits(), node[1].to_bits(), node[2].to_bits()];
            let index = *positions.entry(key).or_insert_with(|| {
                let index = points.len();
                points.push([node[0], node[1], node[2]]);
                index
            });
            map.push(index);
        }
        let mut links = Vec::new();
        links.resize_with(points.len(), Vec::new);
        let mut degree = vec![0u32; points.len()];
        let mut edges = Vec::new();
        let mut seen = std::collections::HashSet::<(usize, usize)>::new();
        for edge in skeleton.edges() {
            let [first, second] = [map[edge[0] as usize], map[edge[1] as usize]];
            if first == second || !seen.insert((first.min(second), first.max(second))) {
                continue;
            }
            let delta = Vec3::from_array(points[second]) - Vec3::from_array(points[first]);
            let reach = delta.length();
            let length = match reach.is_finite() && reach > 0.0 {
                true => f64::from(reach),
                false => 1.0,
            };
            links[first].push((second, length));
            links[second].push((first, length));
            degree[first] += 1;
            degree[second] += 1;
            edges.push([first, second]);
        }
        Self {
            links,
            edges,
            degree,
        }
    }

    fn root(&self) -> usize {
        let start = (0..self.links.len())
            .find(|node| !self.links[*node].is_empty())
            .expect("a skeleton with edges holds a node");
        self.farthest(self.farthest(start))
    }

    fn farthest(&self, start: usize) -> usize {
        let distance = self.distances(start);
        distance
            .iter()
            .enumerate()
            .filter(|(_, reach)| reach.is_finite())
            .fold((start, 0.0f64), |held, (node, reach)| {
                match *reach >= held.1 {
                    true => (node, *reach),
                    false => held,
                }
            })
            .0
    }

    fn distances(&self, start: usize) -> Vec<f64> {
        let mut distance = vec![f64::INFINITY; self.links.len()];
        let mut queue = std::collections::BinaryHeap::new();
        distance[start] = 0.0;
        queue.push(std::cmp::Reverse(Near::new(0.0, start)));
        while let Some(std::cmp::Reverse(Near(reach, node))) = queue.pop() {
            if reach > distance[node] {
                continue;
            }
            for (next, length) in &self.links[node] {
                let reached = reach + length;
                if reached < distance[*next] {
                    distance[*next] = reached;
                    queue.push(std::cmp::Reverse(Near::new(reached, *next)));
                }
            }
        }
        distance
    }

    fn rooted(&self, root: usize) -> Tree {
        let mut parent = vec![usize::MAX; self.links.len()];
        let mut order = vec![0u32; self.links.len()];
        let mut walked = Vec::with_capacity(self.links.len());
        let mut seen = vec![false; self.links.len()];
        let mut queue = std::collections::VecDeque::new();
        seen[root] = true;
        queue.push_back(root);
        while let Some(node) = queue.pop_front() {
            walked.push(node);
            for (next, _) in &self.links[node] {
                if seen[*next] {
                    continue;
                }
                seen[*next] = true;
                parent[*next] = node;
                order[*next] = match self.degree[node] > 2 {
                    true => order[node] + 1,
                    false => order[node],
                };
                queue.push_back(*next);
            }
        }
        Tree {
            root,
            parent,
            order,
            walked,
        }
    }
}

struct Tree {
    root: usize,
    parent: Vec<usize>,
    order: Vec<u32>,
    walked: Vec<usize>,
}

impl Tree {
    fn depth(&self) -> u32 {
        self.walked
            .iter()
            .map(|node| self.order[*node])
            .max()
            .expect("a rooted skeleton walks a node")
            + 1
    }

    fn strahler(&self) -> u32 {
        let mut value = vec![0u32; self.parent.len()];
        let mut children = vec![0u32; self.parent.len()];
        let mut peak = vec![0u32; self.parent.len()];
        let mut peaks = vec![0u32; self.parent.len()];
        for node in self.walked.iter().rev() {
            let node = *node;
            value[node] = match children[node] {
                0 => 1,
                _ => peak[node] + u32::from(peaks[node] > 1),
            };
            let parent = self.parent[node];
            if parent == usize::MAX {
                continue;
            }
            children[parent] += 1;
            let at = value[node];
            if at > peak[parent] {
                peak[parent] = at;
                peaks[parent] = 1;
            } else if at == peak[parent] {
                peaks[parent] += 1;
            }
        }
        value[self.root]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sholl_shells_follow_euclidean_radius_from_the_soma() {
        let skeleton = Skeleton::new(
            vec![
                [0.0, 0.0, 0.0, 2.0],
                [4.0, 0.0, 0.0, 1.0],
                [4.0, 4.0, 0.0, 1.0],
            ],
            vec![[0, 1], [1, 2]],
        );
        let sholl = skeleton.sholl(1.0).unwrap();
        let reach = sholl.radii().last().copied().unwrap();
        assert!((reach - 32.0_f32.sqrt()).abs() < 0.2);
        assert_eq!(sholl.peak().unwrap().1, 1);
    }
}
