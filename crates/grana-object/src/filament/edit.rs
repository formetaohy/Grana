use glam::Vec3;
use grana_base::fault::Fault;

use super::Skeleton;
use super::tree::Tree;
use crate::ObjectAnchor;

const EPSILON: f32 = 1.0e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilamentEditKind {
    TrimRoot,
    TrimBranch,
    Extend,
    AddBranch,
    RemoveBranch,
    Draw,
}

impl FilamentEditKind {
    pub fn index(self) -> usize {
        match self {
            Self::TrimRoot => 0,
            Self::TrimBranch => 1,
            Self::Extend => 2,
            Self::AddBranch => 3,
            Self::RemoveBranch => 4,
            Self::Draw => 5,
        }
    }

    pub fn verb(self) -> &'static str {
        match self {
            Self::TrimRoot => "root trim",
            Self::TrimBranch => "branch trim",
            Self::Extend => "extension",
            Self::AddBranch => "branch addition",
            Self::RemoveBranch => "branch removal",
            Self::Draw => "drawing",
        }
    }

    pub fn parse(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::TrimRoot),
            1 => Some(Self::TrimBranch),
            2 => Some(Self::Extend),
            3 => Some(Self::AddBranch),
            4 => Some(Self::RemoveBranch),
            5 => Some(Self::Draw),
            _ => None,
        }
    }

    pub fn drawing(self) -> bool {
        self == Self::Draw
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FilamentEdit {
    frame: u32,
    kind: FilamentEditKind,
    object: Option<ObjectAnchor>,
    at: Option<[f32; 3]>,
    target: Option<[f32; 3]>,
    radius: Option<f32>,
    path: Vec<[f32; 3]>,
}

fn finite(point: &[f32; 3]) -> bool {
    point.iter().all(|value| value.is_finite())
}

fn distance(first: &[f32; 3], second: &[f32; 3]) -> f32 {
    Vec3::from(*first).distance(Vec3::from(*second))
}

impl FilamentEdit {
    pub fn trim_root(frame: u32, object: ObjectAnchor, at: [f32; 3]) -> Self {
        Self::new(
            frame,
            FilamentEditKind::TrimRoot,
            Some(object),
            Some(at),
            None,
            None,
            Vec::new(),
        )
        .expect("a root trim names a finite point")
    }

    pub fn trim_branch(frame: u32, object: ObjectAnchor, at: [f32; 3]) -> Self {
        Self::new(
            frame,
            FilamentEditKind::TrimBranch,
            Some(object),
            Some(at),
            None,
            None,
            Vec::new(),
        )
        .expect("a branch trim names a finite point")
    }

    pub fn extend(frame: u32, object: ObjectAnchor, at: [f32; 3], target: [f32; 3]) -> Self {
        Self::new(
            frame,
            FilamentEditKind::Extend,
            Some(object),
            Some(at),
            Some(target),
            None,
            Vec::new(),
        )
        .expect("an extension names finite points")
    }

    pub fn add_branch(
        frame: u32,
        object: ObjectAnchor,
        at: [f32; 3],
        target: [f32; 3],
        radius: f32,
    ) -> Self {
        Self::new(
            frame,
            FilamentEditKind::AddBranch,
            Some(object),
            Some(at),
            Some(target),
            Some(radius),
            Vec::new(),
        )
        .expect("a branch addition names a finite point and a positive radius")
    }

    pub fn remove_branch(frame: u32, object: ObjectAnchor, at: [f32; 3]) -> Self {
        Self::new(
            frame,
            FilamentEditKind::RemoveBranch,
            Some(object),
            Some(at),
            None,
            None,
            Vec::new(),
        )
        .expect("a branch removal names a finite point")
    }

    pub fn draw(frame: u32, points: Vec<[f32; 3]>, radius: f32) -> Result<Self, Fault> {
        Self::new(
            frame,
            FilamentEditKind::Draw,
            None,
            None,
            None,
            Some(radius),
            points,
        )
    }

    pub fn draw_branch(
        frame: u32,
        object: ObjectAnchor,
        at: [f32; 3],
        points: Vec<[f32; 3]>,
        radius: f32,
    ) -> Result<Self, Fault> {
        Self::new(
            frame,
            FilamentEditKind::Draw,
            Some(object),
            Some(at),
            None,
            Some(radius),
            points,
        )
    }

    pub fn restored(
        frame: u32,
        kind: FilamentEditKind,
        object: Option<ObjectAnchor>,
        at: Option<[f32; 3]>,
        target: Option<[f32; 3]>,
        radius: Option<f32>,
        path: Vec<[f32; 3]>,
    ) -> Result<Self, Fault> {
        Self::new(frame, kind, object, at, target, radius, path)
    }

    fn new(
        frame: u32,
        kind: FilamentEditKind,
        object: Option<ObjectAnchor>,
        at: Option<[f32; 3]>,
        target: Option<[f32; 3]>,
        radius: Option<f32>,
        path: Vec<[f32; 3]>,
    ) -> Result<Self, Fault> {
        let value = || Fault::FilamentEditValue {
            verb: kind.verb().to_string(),
        };
        if at.as_ref().is_some_and(|at| !finite(at))
            || target.as_ref().is_some_and(|target| !finite(target))
            || path.iter().any(|point| !finite(point))
        {
            return Err(value());
        }
        let positive = radius.is_some_and(|radius| radius.is_finite() && radius > 0.0);
        match kind {
            FilamentEditKind::Draw => {
                if target.is_some() || !positive || path.is_empty() {
                    return Err(value());
                }
                if path
                    .windows(2)
                    .any(|pair| distance(&pair[0], &pair[1]) <= EPSILON)
                {
                    return Err(value());
                }
                match (object, at) {
                    (None, None) => {
                        if path.len() < 2 {
                            return Err(value());
                        }
                    }
                    (Some(_), Some(at)) => {
                        if distance(&path[0], &at) <= EPSILON {
                            return Err(value());
                        }
                    }
                    _ => return Err(value()),
                }
            }
            FilamentEditKind::Extend => {
                if object.is_none()
                    || at.is_none()
                    || target.is_none()
                    || radius.is_some()
                    || !path.is_empty()
                {
                    return Err(value());
                }
            }
            FilamentEditKind::AddBranch => {
                if object.is_none()
                    || at.is_none()
                    || target.is_none()
                    || !positive
                    || !path.is_empty()
                {
                    return Err(value());
                }
            }
            FilamentEditKind::TrimRoot
            | FilamentEditKind::TrimBranch
            | FilamentEditKind::RemoveBranch => {
                if object.is_none()
                    || at.is_none()
                    || target.is_some()
                    || radius.is_some()
                    || !path.is_empty()
                {
                    return Err(value());
                }
            }
        }
        Ok(Self {
            frame,
            kind,
            object,
            at,
            target,
            radius,
            path,
        })
    }

    pub fn frame(&self) -> u32 {
        self.frame
    }

    pub fn kind(&self) -> FilamentEditKind {
        self.kind
    }

    pub fn object(&self) -> Option<ObjectAnchor> {
        self.object
    }

    pub fn at(&self) -> Option<[f32; 3]> {
        self.at
    }

    pub fn target(&self) -> Option<[f32; 3]> {
        self.target
    }

    pub fn radius(&self) -> Option<f32> {
        self.radius
    }

    pub fn path(&self) -> &[[f32; 3]] {
        &self.path
    }

    pub fn apply_skeleton(&self, skeleton: &Skeleton) -> Result<Skeleton, Fault> {
        if self.kind == FilamentEditKind::Draw {
            return self.draw_skeleton(skeleton);
        }
        let Some(mut tree) = Tree::from_skeleton(skeleton) else {
            return Err(Fault::FilamentEditBranch {
                verb: self.kind.verb().to_string(),
                frame: self.frame,
            });
        };
        match self.kind {
            FilamentEditKind::TrimRoot => trim_root(&mut tree, self)?,
            FilamentEditKind::TrimBranch => trim_branch(&mut tree, self)?,
            FilamentEditKind::Extend => extend(&mut tree, self)?,
            FilamentEditKind::AddBranch => add_branch(&mut tree, self)?,
            FilamentEditKind::RemoveBranch => remove_branch(&mut tree, self)?,
            FilamentEditKind::Draw => {
                unreachable!("drawing returns before converting the skeleton")
            }
        }
        Ok(tree.to_skeleton())
    }

    fn draw_skeleton(&self, skeleton: &Skeleton) -> Result<Skeleton, Fault> {
        let radius = self.radius.expect("a drawing carries a radius");
        if self.object.is_none() {
            let nodes = self
                .path
                .iter()
                .map(|point| [point[0], point[1], point[2], radius])
                .collect::<Vec<_>>();
            let edges = (0..nodes.len() - 1)
                .map(|index| [index as u32, index as u32 + 1])
                .collect::<Vec<_>>();
            return Ok(Skeleton::new(nodes, edges));
        }
        let Some(mut tree) = Tree::from_skeleton(skeleton) else {
            return Err(branch(self));
        };
        let at = self.at.expect("a drawn branch attaches at a point");
        let hit = tree.nearest(at).ok_or_else(|| branch(self))?;
        let mut junction = tree.subdivide(&hit);
        for point in &self.path {
            let current = &tree.nodes[junction as usize];
            if distance(&[current[0], current[1], current[2]], point) <= EPSILON {
                continue;
            }
            let node = tree.nodes.len() as u32;
            tree.nodes.push([point[0], point[1], point[2], radius]);
            tree.edges.push([junction, node]);
            junction = node;
        }
        Ok(tree.to_skeleton())
    }
}

fn trim_root(tree: &mut Tree, edit: &FilamentEdit) -> Result<(), Fault> {
    let root = tree.root();
    let hit = tree
        .nearest(edit.at.expect("a root trim carries a point"))
        .ok_or_else(|| branch(edit))?;
    let cut = tree.subdivide(&hit);
    if cut == root {
        return Err(empty(edit));
    }
    let root_side = tree.component_without(root, cut);
    if !root_side.iter().any(|side| *side) {
        return Err(empty(edit));
    }
    let keep = root_side.iter().map(|side| !*side).collect::<Vec<_>>();
    if !tree.retain(&keep) {
        return Err(empty(edit));
    }
    Ok(())
}

fn trim_branch(tree: &mut Tree, edit: &FilamentEdit) -> Result<(), Fault> {
    let root = tree.root();
    let hit = tree
        .nearest(edit.at.expect("a branch trim carries a point"))
        .ok_or_else(|| branch(edit))?;
    let cut = tree.subdivide(&hit);
    let root_side = tree.component_without(root, cut);
    let mut keep = root_side;
    keep[cut as usize] = true;
    if keep.iter().all(|kept| *kept) {
        return Err(empty(edit));
    }
    if !tree.retain(&keep) {
        return Err(empty(edit));
    }
    Ok(())
}

fn extend(tree: &mut Tree, edit: &FilamentEdit) -> Result<(), Fault> {
    let degrees = tree.degrees();
    let target = Vec3::from(edit.target.expect("an extension carries a target"));
    let mut best: Option<(f32, u32)> = None;
    for (index, degree) in degrees.iter().enumerate() {
        if *degree != 1 {
            continue;
        }
        let node = &tree.nodes[index];
        let distance = Vec3::new(node[0], node[1], node[2]).distance(target);
        if best.is_none_or(|held| distance < held.0) {
            best = Some((distance, index as u32));
        }
    }
    let Some((_, terminal)) = best else {
        return Err(branch(edit));
    };
    let source = &tree.nodes[terminal as usize];
    if Vec3::new(source[0], source[1], source[2]).distance(target) <= EPSILON {
        return Err(Fault::FilamentEditValue {
            verb: edit.kind.verb().to_string(),
        });
    }
    let node = tree.nodes.len() as u32;
    tree.nodes.push([target.x, target.y, target.z, source[3]]);
    tree.edges.push([terminal, node]);
    Ok(())
}

fn add_branch(tree: &mut Tree, edit: &FilamentEdit) -> Result<(), Fault> {
    let hit = tree
        .nearest(edit.at.expect("a branch addition carries a point"))
        .ok_or_else(|| branch(edit))?;
    let junction = tree.subdivide(&hit);
    let target = Vec3::from(edit.target.expect("a branch addition carries a target"));
    let source = &tree.nodes[junction as usize];
    if Vec3::new(source[0], source[1], source[2]).distance(target) <= EPSILON {
        return Err(Fault::FilamentEditValue {
            verb: edit.kind.verb().to_string(),
        });
    }
    let radius = edit.radius.expect("a branch addition carries a radius");
    let node = tree.nodes.len() as u32;
    tree.nodes.push([target.x, target.y, target.z, radius]);
    tree.edges.push([junction, node]);
    Ok(())
}

fn remove_branch(tree: &mut Tree, edit: &FilamentEdit) -> Result<(), Fault> {
    let root = tree.root();
    let degrees = tree.degrees();
    let parents = tree.parents(root);
    let at = Vec3::from(edit.at.expect("a branch removal carries a point"));
    let mut best: Option<(f32, Vec<usize>)> = None;
    for (leaf, degree) in degrees.iter().enumerate() {
        if *degree != 1 || leaf as u32 == root {
            continue;
        }
        let mut chain = vec![leaf];
        let mut current = leaf;
        let start = loop {
            let parent = parents[current];
            if parent == usize::MAX {
                break None;
            }
            chain.push(parent);
            if degrees[parent] != 2 {
                break Some(parent);
            }
            current = parent;
        };
        let Some(start) = start else {
            continue;
        };
        if start == root as usize || degrees[start] < 3 {
            continue;
        }
        let distance = chain
            .windows(2)
            .map(|pair| segment_distance(at, &tree.nodes[pair[0]], &tree.nodes[pair[1]]))
            .fold(f32::INFINITY, f32::min);
        if best.as_ref().is_none_or(|(held, _)| distance < *held) {
            best = Some((distance, chain));
        }
    }
    let Some((_, chain)) = best else {
        return Err(branch(edit));
    };
    let start = *chain.last().expect("a terminal branch ends at a junction");
    let mut keep = vec![true; tree.nodes.len()];
    for node in chain.iter().take(chain.len() - 1) {
        keep[*node] = false;
    }
    keep[start] = true;
    if !tree.retain(&keep) {
        return Err(empty(edit));
    }
    Ok(())
}

fn segment_distance(at: Vec3, first: &[f32; 4], second: &[f32; 4]) -> f32 {
    let a = Vec3::new(first[0], first[1], first[2]);
    let b = Vec3::new(second[0], second[1], second[2]);
    let delta = b - a;
    let length = delta.length_squared();
    let t = match length > 0.0 {
        true => ((at - a).dot(delta) / length).clamp(0.0, 1.0),
        false => 0.0,
    };
    (a + delta * t).distance(at)
}

fn branch(edit: &FilamentEdit) -> Fault {
    Fault::FilamentEditBranch {
        verb: edit.kind.verb().to_string(),
        frame: edit.frame,
    }
}

fn empty(edit: &FilamentEdit) -> Fault {
    Fault::FilamentEditEmpty {
        verb: edit.kind.verb().to_string(),
        frame: edit.frame,
    }
}
