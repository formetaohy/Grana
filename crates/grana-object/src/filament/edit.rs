use glam::Vec3;
use grana_i18n::Fault;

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
}

impl FilamentEditKind {
    pub fn index(self) -> usize {
        match self {
            Self::TrimRoot => 0,
            Self::TrimBranch => 1,
            Self::Extend => 2,
            Self::AddBranch => 3,
            Self::RemoveBranch => 4,
        }
    }

    pub fn verb(self) -> &'static str {
        match self {
            Self::TrimRoot => "root trim",
            Self::TrimBranch => "branch trim",
            Self::Extend => "extension",
            Self::AddBranch => "branch addition",
            Self::RemoveBranch => "branch removal",
        }
    }

    pub fn parse(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::TrimRoot),
            1 => Some(Self::TrimBranch),
            2 => Some(Self::Extend),
            3 => Some(Self::AddBranch),
            4 => Some(Self::RemoveBranch),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FilamentEdit {
    frame: u32,
    kind: FilamentEditKind,
    object: ObjectAnchor,
    at: [f32; 3],
    target: Option<[f32; 3]>,
    radius: Option<f32>,
}

impl FilamentEdit {
    pub fn trim_root(frame: u32, object: ObjectAnchor, at: [f32; 3]) -> Self {
        Self::new(frame, FilamentEditKind::TrimRoot, object, at, None, None)
            .expect("a root trim names a finite point")
    }

    pub fn trim_branch(frame: u32, object: ObjectAnchor, at: [f32; 3]) -> Self {
        Self::new(frame, FilamentEditKind::TrimBranch, object, at, None, None)
            .expect("a branch trim names a finite point")
    }

    pub fn extend(frame: u32, object: ObjectAnchor, at: [f32; 3], target: [f32; 3]) -> Self {
        Self::new(
            frame,
            FilamentEditKind::Extend,
            object,
            at,
            Some(target),
            None,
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
            object,
            at,
            Some(target),
            Some(radius),
        )
        .expect("a branch addition names a finite point and a positive radius")
    }

    pub fn remove_branch(frame: u32, object: ObjectAnchor, at: [f32; 3]) -> Self {
        Self::new(
            frame,
            FilamentEditKind::RemoveBranch,
            object,
            at,
            None,
            None,
        )
        .expect("a branch removal names a finite point")
    }

    pub fn restored(
        frame: u32,
        kind: FilamentEditKind,
        object: ObjectAnchor,
        at: [f32; 3],
        target: Option<[f32; 3]>,
        radius: Option<f32>,
    ) -> Result<Self, Fault> {
        Self::new(frame, kind, object, at, target, radius)
    }

    fn new(
        frame: u32,
        kind: FilamentEditKind,
        object: ObjectAnchor,
        at: [f32; 3],
        target: Option<[f32; 3]>,
        radius: Option<f32>,
    ) -> Result<Self, Fault> {
        let value = || Fault::FilamentEditValue {
            verb: kind.verb().to_string(),
        };
        if !at.iter().all(|value| value.is_finite()) {
            return Err(value());
        }
        match kind {
            FilamentEditKind::Extend | FilamentEditKind::AddBranch => {
                let Some(target) = target else {
                    return Err(value());
                };
                if !target.iter().all(|value| value.is_finite()) {
                    return Err(value());
                }
            }
            FilamentEditKind::TrimRoot
            | FilamentEditKind::TrimBranch
            | FilamentEditKind::RemoveBranch => {
                if target.is_some() || radius.is_some() {
                    return Err(value());
                }
            }
        }
        match kind {
            FilamentEditKind::AddBranch => {
                if radius.is_none_or(|radius| !(radius.is_finite() && radius > 0.0)) {
                    return Err(value());
                }
            }
            FilamentEditKind::Extend => {
                if radius.is_some() {
                    return Err(value());
                }
            }
            FilamentEditKind::TrimRoot
            | FilamentEditKind::TrimBranch
            | FilamentEditKind::RemoveBranch => {}
        }
        Ok(Self {
            frame,
            kind,
            object,
            at,
            target,
            radius,
        })
    }

    pub fn frame(&self) -> u32 {
        self.frame
    }

    pub fn kind(&self) -> FilamentEditKind {
        self.kind
    }

    pub fn object(&self) -> ObjectAnchor {
        self.object
    }

    pub fn at(&self) -> [f32; 3] {
        self.at
    }

    pub fn target(&self) -> Option<[f32; 3]> {
        self.target
    }

    pub fn radius(&self) -> Option<f32> {
        self.radius
    }

    pub fn apply_skeleton(&self, skeleton: &Skeleton) -> Result<Skeleton, Fault> {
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
        }
        Ok(tree.to_skeleton())
    }
}

fn trim_root(tree: &mut Tree, edit: &FilamentEdit) -> Result<(), Fault> {
    let root = tree.root();
    let hit = tree.nearest(edit.at).ok_or_else(|| branch(edit))?;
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
    let hit = tree.nearest(edit.at).ok_or_else(|| branch(edit))?;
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
    let hit = tree.nearest(edit.at).ok_or_else(|| branch(edit))?;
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
    let at = Vec3::from(edit.at);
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

#[cfg(test)]
mod tests {
    use grana_geometry::Bounds;

    use super::*;

    fn anchor() -> ObjectAnchor {
        ObjectAnchor::new(
            [5.0, 0.0, 0.0],
            Bounds::new([0.0, -1.0, -1.0], [10.0, 5.0, 1.0]),
        )
    }

    fn path() -> Skeleton {
        Skeleton::new(
            vec![
                [0.0, 0.0, 0.0, 0.5],
                [5.0, 0.0, 0.0, 0.5],
                [10.0, 0.0, 0.0, 0.5],
            ],
            vec![[0, 1], [1, 2]],
        )
    }

    fn branch() -> Skeleton {
        Skeleton::new(
            vec![
                [0.0, 0.0, 0.0, 0.6],
                [10.0, 0.0, 0.0, 0.6],
                [20.0, 0.0, 0.0, 0.6],
                [15.0, 3.0, 0.0, 0.4],
                [15.0, 6.0, 0.0, 1.0],
            ],
            vec![[0, 1], [1, 2], [1, 3], [3, 4]],
        )
    }

    #[test]
    fn trimming_the_root_shortens_the_trunk_from_its_root_side() {
        let trimmed = FilamentEdit::trim_root(0, anchor(), [2.0, 0.0, 0.0])
            .apply_skeleton(&path())
            .expect("the path trims");
        assert!((trimmed.measures().length() - 8.0).abs() < 1.0e-4);
        assert_eq!(trimmed.edges().len(), 2);
    }

    #[test]
    fn trimming_a_branch_removes_the_distal_side() {
        let trimmed = FilamentEdit::trim_branch(0, anchor(), [7.0, 0.0, 0.0])
            .apply_skeleton(&path())
            .expect("the path trims");
        assert!((trimmed.measures().length() - 7.0).abs() < 1.0e-4);
    }

    #[test]
    fn extending_grows_the_nearest_terminal_to_the_target() {
        let extended = FilamentEdit::extend(0, anchor(), [9.8, 0.0, 0.0], [12.0, 0.0, 0.0])
            .apply_skeleton(&path())
            .expect("the path extends");
        assert!((extended.measures().length() - 12.0).abs() < 1.0e-4);
        assert!(
            extended
                .nodes()
                .iter()
                .any(|node| (node[0] - 12.0).abs() < 1.0e-4)
        );
    }

    #[test]
    fn adding_a_branch_splits_the_trunk_at_the_selected_point() {
        let branched = FilamentEdit::add_branch(0, anchor(), [4.0, 0.0, 0.0], [4.0, 4.0, 0.0], 0.4)
            .apply_skeleton(&path())
            .expect("the path branches");
        assert_eq!(branched.edges().len(), 4);
        let tip = branched
            .nodes()
            .iter()
            .find(|node| (node[1] - 4.0).abs() < 1.0e-4)
            .expect("the branch tip exists");
        assert!((tip[3] - 0.4).abs() < 1.0e-6);
    }

    #[test]
    fn removing_a_branch_drops_the_terminal_chain_and_keeps_the_junction() {
        let pruned = FilamentEdit::remove_branch(0, anchor(), [15.0, 4.5, 0.0])
            .apply_skeleton(&branch())
            .expect("the branch removes");
        assert!((pruned.measures().length() - 20.0).abs() < 1.0e-4);
        assert_eq!(pruned.edges().len(), 2);
        assert_eq!(pruned.nodes().len(), 3);
    }

    #[test]
    fn trimming_a_terminal_leaf_leaves_nothing_and_is_rejected() {
        let error = FilamentEdit::trim_branch(0, anchor(), [10.0, 0.0, 0.0])
            .apply_skeleton(&path())
            .expect_err("trimming the tip changes nothing");
        assert!(matches!(error, Fault::FilamentEditEmpty { .. }));
    }
}
