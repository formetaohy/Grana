use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};

use glam::Vec3;

use super::Skeleton;

const POSITION_EPSILON: f32 = 1.0e-6;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tree {
    pub nodes: Vec<[f32; 4]>,
    pub edges: Vec<[u32; 2]>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Hit {
    pub edge: usize,
    pub t: f32,
    pub point: [f32; 3],
    pub radius: f32,
    pub distance: f32,
}

impl Tree {
    pub(crate) fn from_skeleton(skeleton: &Skeleton) -> Option<Self> {
        let mut positions = HashMap::<[u32; 3], u32>::new();
        let mut nodes = Vec::<[f32; 4]>::new();
        let mut map = Vec::with_capacity(skeleton.nodes().len());
        for node in skeleton.nodes() {
            let key = [node[0].to_bits(), node[1].to_bits(), node[2].to_bits()];
            let index = match positions.get(&key) {
                Some(index) => *index,
                None => {
                    let index = nodes.len() as u32;
                    positions.insert(key, index);
                    nodes.push(*node);
                    index
                }
            };
            map.push(index);
        }
        let mut seen = HashSet::new();
        let mut edges = Vec::new();
        for edge in skeleton.edges() {
            let left = map[edge[0] as usize];
            let right = map[edge[1] as usize];
            if left == right {
                continue;
            }
            let key = (left.min(right), left.max(right));
            if seen.insert(key) {
                edges.push([key.0, key.1]);
            }
        }
        if edges.is_empty() {
            return None;
        }
        let mut tree = Self { nodes, edges };
        tree.compact();
        Some(tree)
    }

    fn compact(&mut self) -> bool {
        let mut used = vec![false; self.nodes.len()];
        for edge in &self.edges {
            used[edge[0] as usize] = true;
            used[edge[1] as usize] = true;
        }
        let mut remap = vec![u32::MAX; self.nodes.len()];
        let mut nodes = Vec::new();
        for (index, node) in self.nodes.iter().enumerate() {
            if used[index] {
                remap[index] = nodes.len() as u32;
                nodes.push(*node);
            }
        }
        let mut edges = Vec::with_capacity(self.edges.len());
        for edge in &self.edges {
            let left = remap[edge[0] as usize];
            let right = remap[edge[1] as usize];
            if left != right {
                edges.push([left, right]);
            }
        }
        self.nodes = nodes;
        self.edges = edges;
        !self.edges.is_empty()
    }

    pub(crate) fn adjacency(&self) -> Vec<Vec<(u32, usize)>> {
        let mut adjacency = vec![Vec::new(); self.nodes.len()];
        for (index, edge) in self.edges.iter().enumerate() {
            adjacency[edge[0] as usize].push((edge[1], index));
            adjacency[edge[1] as usize].push((edge[0], index));
        }
        adjacency
    }

    pub(crate) fn degrees(&self) -> Vec<u32> {
        let mut degrees = vec![0u32; self.nodes.len()];
        for edge in &self.edges {
            degrees[edge[0] as usize] += 1;
            degrees[edge[1] as usize] += 1;
        }
        degrees
    }

    fn length(&self, edge: &[u32; 2]) -> f64 {
        let a = Vec3::from_slice(&self.nodes[edge[0] as usize][..3]);
        let b = Vec3::from_slice(&self.nodes[edge[1] as usize][..3]);
        f64::from(a.distance(b))
    }

    pub(crate) fn distances(&self, start: u32) -> Vec<f64> {
        let adjacency = self.adjacency();
        let mut distance = vec![f64::INFINITY; self.nodes.len()];
        let mut queue = BinaryHeap::new();
        distance[start as usize] = 0.0;
        queue.push(Reverse(Near {
            reach: 0.0,
            node: start,
        }));
        while let Some(Reverse(Near { reach, node })) = queue.pop() {
            if reach > distance[node as usize] {
                continue;
            }
            for (next, edge) in &adjacency[node as usize] {
                let reached = reach + self.length(&self.edges[*edge]);
                if reached < distance[*next as usize] {
                    distance[*next as usize] = reached;
                    queue.push(Reverse(Near {
                        reach: reached,
                        node: *next,
                    }));
                }
            }
        }
        distance
    }

    pub(crate) fn root(&self) -> u32 {
        let first = self.farthest(0);
        self.farthest(first)
    }

    fn farthest(&self, start: u32) -> u32 {
        let distance = self.distances(start);
        distance
            .iter()
            .enumerate()
            .filter(|(_, reach)| reach.is_finite())
            .fold((start, -1.0f64), |held, (node, reach)| {
                match *reach >= held.1 {
                    true => (node as u32, *reach),
                    false => held,
                }
            })
            .0
    }

    pub(crate) fn parents(&self, root: u32) -> Vec<usize> {
        let adjacency = self.adjacency();
        let mut parent = vec![usize::MAX; self.nodes.len()];
        let mut seen = vec![false; self.nodes.len()];
        let mut queue = VecDeque::new();
        seen[root as usize] = true;
        queue.push_back(root);
        while let Some(node) = queue.pop_front() {
            for (next, _) in &adjacency[node as usize] {
                if seen[*next as usize] {
                    continue;
                }
                seen[*next as usize] = true;
                parent[*next as usize] = node as usize;
                queue.push_back(*next);
            }
        }
        parent
    }

    pub(crate) fn nearest(&self, at: [f32; 3]) -> Option<Hit> {
        let target = Vec3::from(at);
        let mut best: Option<Hit> = None;
        for (index, edge) in self.edges.iter().enumerate() {
            let first = &self.nodes[edge[0] as usize];
            let second = &self.nodes[edge[1] as usize];
            let a = Vec3::new(first[0], first[1], first[2]);
            let b = Vec3::new(second[0], second[1], second[2]);
            let delta = b - a;
            let length_squared = delta.length_squared();
            let t = match length_squared > 0.0 {
                true => ((target - a).dot(delta) / length_squared).clamp(0.0, 1.0),
                false => 0.0,
            };
            let point = a + delta * t;
            let distance = point.distance(target);
            if best.is_none_or(|held| distance < held.distance) {
                best = Some(Hit {
                    edge: index,
                    t,
                    point: point.to_array(),
                    radius: first[3] + (second[3] - first[3]) * t,
                    distance,
                });
            }
        }
        best
    }

    pub(crate) fn subdivide(&mut self, hit: &Hit) -> u32 {
        let edge = self.edges[hit.edge];
        if hit.t <= POSITION_EPSILON {
            return edge[0];
        }
        if hit.t >= 1.0 - POSITION_EPSILON {
            return edge[1];
        }
        let node = self.nodes.len() as u32;
        self.nodes
            .push([hit.point[0], hit.point[1], hit.point[2], hit.radius]);
        self.edges[hit.edge] = [edge[0], node];
        self.edges.push([node, edge[1]]);
        node
    }

    pub(crate) fn component_without(&self, start: u32, blocked: u32) -> Vec<bool> {
        let adjacency = self.adjacency();
        let mut seen = vec![false; self.nodes.len()];
        if start == blocked {
            return seen;
        }
        let mut queue = VecDeque::new();
        seen[start as usize] = true;
        queue.push_back(start);
        while let Some(node) = queue.pop_front() {
            for (next, _) in &adjacency[node as usize] {
                if *next == blocked || seen[*next as usize] {
                    continue;
                }
                seen[*next as usize] = true;
                queue.push_back(*next);
            }
        }
        seen
    }

    pub(crate) fn retain(&mut self, keep: &[bool]) -> bool {
        self.edges
            .retain(|edge| keep[edge[0] as usize] && keep[edge[1] as usize]);
        self.compact()
    }

    pub(crate) fn to_skeleton(&self) -> Skeleton {
        Skeleton::new(self.nodes.clone(), self.edges.clone())
    }
}

struct Near {
    reach: f64,
    node: u32,
}

impl PartialEq for Near {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Near {}

impl PartialOrd for Near {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Near {
    fn cmp(&self, other: &Self) -> Ordering {
        self.reach
            .total_cmp(&other.reach)
            .then(self.node.cmp(&other.node))
    }
}
