use std::collections::VecDeque;

use glam::Vec3;

use super::Skeleton;
use super::tree::Tree;

#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonBranch {
    root: bool,
    parent: Option<usize>,
    points: Vec<[f32; 4]>,
    length: f64,
    terminal: bool,
}

impl SkeletonBranch {
    pub fn root(&self) -> bool {
        self.root
    }

    pub fn parent(&self) -> Option<usize> {
        self.parent
    }

    pub fn points(&self) -> &[[f32; 4]] {
        &self.points
    }

    pub fn length(&self) -> f64 {
        self.length
    }

    pub fn terminal(&self) -> bool {
        self.terminal
    }

    pub fn start(&self) -> [f32; 3] {
        [self.points[0][0], self.points[0][1], self.points[0][2]]
    }

    pub fn end(&self) -> [f32; 3] {
        let last = self
            .points
            .last()
            .expect("a skeleton branch holds at least one point");
        [last[0], last[1], last[2]]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FilamentBranches {
    branches: Vec<SkeletonBranch>,
}

impl FilamentBranches {
    pub fn branches(&self) -> &[SkeletonBranch] {
        &self.branches
    }

    pub fn root(&self) -> &SkeletonBranch {
        &self.branches[0]
    }
}

impl Skeleton {
    pub fn branches(&self) -> Option<FilamentBranches> {
        let tree = Tree::from_skeleton(self)?;
        let root = tree.root();
        let adjacency = tree.adjacency();
        let mut parents = vec![usize::MAX; tree.nodes.len()];
        let mut order = Vec::with_capacity(tree.nodes.len());
        let mut seen = vec![false; tree.nodes.len()];
        let mut queue = VecDeque::new();
        seen[root as usize] = true;
        queue.push_back(root);
        while let Some(node) = queue.pop_front() {
            order.push(node as usize);
            for (next, _) in &adjacency[node as usize] {
                if seen[*next as usize] {
                    continue;
                }
                seen[*next as usize] = true;
                parents[*next as usize] = node as usize;
                queue.push_back(*next);
            }
        }
        let mut children = vec![Vec::new(); tree.nodes.len()];
        for node in &order {
            let parent = parents[*node];
            if parent != usize::MAX {
                children[parent].push(*node);
            }
        }
        let mut branches = Vec::new();
        let mut pending = VecDeque::new();
        let root_children = &children[root as usize];
        match root_children.len() {
            0 => {
                branches.push(SkeletonBranch {
                    root: true,
                    parent: None,
                    points: vec![tree.nodes[root as usize]],
                    length: 0.0,
                    terminal: true,
                });
            }
            1 => pending.push_back((root as usize, root_children[0], true, None)),
            _ => {
                for (index, child) in root_children.iter().enumerate() {
                    pending.push_back((root as usize, *child, index == 0, None));
                }
            }
        }
        while let Some((start, next, is_root, parent)) = pending.pop_front() {
            let mut points = vec![tree.nodes[start], tree.nodes[next]];
            let mut current = next;
            while children[current].len() == 1 {
                let child = children[current][0];
                points.push(tree.nodes[child]);
                current = child;
            }
            let length = points
                .windows(2)
                .map(|pair| {
                    let a = Vec3::new(pair[0][0], pair[0][1], pair[0][2]);
                    let b = Vec3::new(pair[1][0], pair[1][1], pair[1][2]);
                    f64::from(a.distance(b))
                })
                .sum();
            let terminal = children[current].is_empty();
            let index = branches.len();
            branches.push(SkeletonBranch {
                root: is_root,
                parent,
                points,
                length,
                terminal,
            });
            for child in &children[current] {
                pending.push_back((current, *child, false, Some(index)));
            }
        }
        Some(FilamentBranches { branches })
    }
}
