use glam::Vec3;
use grana_volume::Stretch;

use crate::filament::Skeleton;

const SHOLL_STEPS: usize = 128;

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
        let links = Links::new(self, Stretch::UNITY);
        if links.links.iter().all(Vec::is_empty) {
            return None;
        }
        let tree = links.rooted(links.root());
        Some(Branching {
            depth: tree.depth(),
            strahler: tree.strahler(),
        })
    }

    pub fn sholl(&self, stretch: Stretch, step: f32) -> Option<Sholl> {
        assert!(
            step.is_finite() && step > 0.0,
            "a Sholl analysis steps a positive radius"
        );
        let links = Links::new(self, stretch);
        if links.links.iter().all(Vec::is_empty) {
            return None;
        }
        let distance = links.distances(links.root());
        let reach = distance
            .iter()
            .copied()
            .filter(|value| value.is_finite())
            .fold(0.0, f64::max);
        if reach <= 0.0 {
            return None;
        }
        let count = ((reach / f64::from(step)).ceil() as usize).clamp(1, SHOLL_STEPS);
        let step = reach / count as f64;
        let radii = (1..=count)
            .map(|index| (index as f64 * step) as f32)
            .collect::<Vec<_>>();
        let mut edges = vec![0i64; count + 1];
        for edge in self.edges() {
            let (first, second) = (distance[edge[0] as usize], distance[edge[1] as usize]);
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
    degree: Vec<u32>,
}

impl Links {
    fn new(skeleton: &Skeleton, stretch: Stretch) -> Self {
        let nodes = skeleton.nodes();
        let mut links = vec![Vec::new(); nodes.len()];
        let mut degree = vec![0u32; nodes.len()];
        for edge in skeleton.edges() {
            let [first, second] = [edge[0] as usize, edge[1] as usize];
            let delta = Vec3::from_array([nodes[second][0], nodes[second][1], nodes[second][2]])
                - Vec3::from_array([nodes[first][0], nodes[first][1], nodes[first][2]]);
            let reach = stretch.dot(delta.to_array());
            let length = Vec3::from_array(reach).length();
            let length = match length.is_finite() && length > 0.0 {
                true => f64::from(length),
                false => 1.0,
            };
            links[first].push((second, length));
            links[second].push((first, length));
            degree[first] += 1;
            degree[second] += 1;
        }
        Self { links, degree }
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

    fn node(x: f32, y: f32) -> [f32; 4] {
        [x, y, 0.0, 1.0]
    }

    #[test]
    fn numbers_a_fork_by_depth_and_strahler() {
        let skeleton = Skeleton::new(
            vec![
                node(0.0, 0.0),
                node(1.0, 0.0),
                node(2.0, 0.0),
                node(3.0, 0.0),
                node(2.0, 1.0),
            ],
            vec![[0, 1], [1, 2], [2, 3], [2, 4]],
        );
        let branching = skeleton.branching().expect("the fork holds a tree");
        assert_eq!(
            branching.depth(),
            2,
            "one branch point deepens the tree once"
        );
        assert_eq!(
            branching.strahler(),
            2,
            "two equal endings at one fork raise the Strahler number once"
        );
        let sholl = skeleton
            .sholl(Stretch::UNITY, 1.0)
            .expect("the fork crosses the shells of the analysis");
        assert_eq!(
            sholl.radii(),
            &[1.0, 2.0, 3.0],
            "the analysis steps the radius it was asked for"
        );
        assert_eq!(
            sholl.intersections(),
            &[1, 1, 2],
            "the two arms cross the shell beyond the fork twice"
        );
        assert_eq!(
            sholl.peak(),
            Some((3.0, 2)),
            "the sharpest shell stands where the arms run together"
        );
    }

    #[test]
    fn keeps_a_chain_at_one() {
        let skeleton = Skeleton::new(
            vec![node(0.0, 0.0), node(1.0, 0.0), node(2.0, 0.0)],
            vec![[0, 1], [1, 2]],
        );
        let branching = skeleton.branching().expect("the chain holds a tree");
        assert_eq!(branching.depth(), 1, "a chain holds no branch point");
        assert_eq!(branching.strahler(), 1, "a chain is one order of branching");
        let sholl = skeleton
            .sholl(Stretch::UNITY, 0.5)
            .expect("the chain crosses the shells of the analysis");
        assert_eq!(
            sholl.intersections(),
            &[1, 1, 1, 1],
            "a chain crosses every shell of the analysis once"
        );
        assert_eq!(
            skeleton
                .sholl(Stretch::UNITY, 1.0)
                .map(|sholl| sholl.radii().to_vec()),
            Some(vec![1.0, 2.0]),
            "the analysis steps the radius it was asked for"
        );
        assert_eq!(
            Skeleton::default().branching(),
            None,
            "a skeleton without edges holds no branching"
        );
    }
}
