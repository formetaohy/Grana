use grana_geometry::{Bounds, Reframe};
use grana_volume::{Spacing, Stretch};

const SNAP_VOXELS: f32 = 3.0;
const SNAP_SHARE: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectAnchor {
    position: [f32; 3],
    bounds: Bounds,
}

impl ObjectAnchor {
    pub fn new(position: [f32; 3], bounds: Bounds) -> Self {
        assert!(
            position.iter().all(|value| value.is_finite()),
            "an object anchor names a finite position"
        );
        Self { position, bounds }
    }

    pub fn position(self) -> [f32; 3] {
        self.position
    }

    pub fn bounds(self) -> Bounds {
        self.bounds
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        Self::new(stretch.dot(self.position), self.bounds.scaled(stretch))
    }

    pub fn rebased(self, reframe: &Reframe<'_>) -> Self {
        Self::new(reframe.point(self.position), reframe.bounds(self.bounds))
    }

    pub fn scale(self, voxel: Spacing) -> f32 {
        let size = voxel.voxels(self.bounds.size());
        (size[0] + size[1] + size[2]) / 6.0
    }

    pub fn distance(self, point: [f32; 3], voxel: Spacing) -> f32 {
        voxel.length(displacement(self.position, point))
    }

    pub fn clearance(self, other: &Self, voxel: Spacing) -> f32 {
        self.clearance_of(other.position, voxel)
            .min(other.clearance_of(self.position, voxel))
    }

    pub(crate) fn clearance_of(self, point: [f32; 3], voxel: Spacing) -> f32 {
        let low = self.bounds.min();
        let high = self.bounds.max();
        let gap = [0, 1, 2].map(|axis| {
            let below = low[axis] - point[axis];
            let above = point[axis] - high[axis];
            below.max(above).max(0.0)
        });
        voxel.length(gap)
    }
}

fn displacement(from: [f32; 3], to: [f32; 3]) -> [f32; 3] {
    [from[0] - to[0], from[1] - to[1], from[2] - to[2]]
}

fn tolerance(record: f32, candidate: f32) -> f32 {
    SNAP_VOXELS + SNAP_SHARE * record.min(candidate)
}

pub fn match_anchor(anchors: &[ObjectAnchor], position: [f32; 3], voxel: Spacing) -> Option<usize> {
    let mut best: Option<(f32, f32, usize)> = None;
    for (index, anchor) in anchors.iter().enumerate() {
        let scale = anchor.scale(voxel);
        let limit = tolerance(scale, scale);
        let clearance = anchor.clearance_of(position, voxel);
        if clearance > limit {
            continue;
        }
        let distance = anchor.distance(position, voxel);
        if best.is_none_or(|(best_clearance, best_distance, _)| {
            (clearance, distance) < (best_clearance, best_distance)
        }) {
            best = Some((clearance, distance, index));
        }
    }
    best.map(|(_, _, index)| index)
}

pub fn assign(
    records: &[ObjectAnchor],
    anchors: &[ObjectAnchor],
    voxel: Spacing,
) -> Vec<Option<usize>> {
    let mut candidates = Vec::new();
    for (record_index, record) in records.iter().enumerate() {
        let scale = record.scale(voxel);
        for (anchor_index, anchor) in anchors.iter().enumerate() {
            let limit = tolerance(scale, anchor.scale(voxel));
            let clearance = record.clearance(anchor, voxel);
            if clearance > limit {
                continue;
            }
            candidates.push((
                clearance / limit,
                record.distance(anchor.position(), voxel),
                record_index,
                anchor_index,
            ));
        }
    }
    candidates.sort_unstable_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then(left.1.total_cmp(&right.1))
            .then(left.2.cmp(&right.2))
            .then(left.3.cmp(&right.3))
    });
    let mut assigned = vec![None; records.len()];
    let mut taken = vec![false; anchors.len()];
    for (_, _, record, anchor) in candidates {
        if assigned[record].is_some() || taken[anchor] {
            continue;
        }
        assigned[record] = Some(anchor);
        taken[anchor] = true;
    }
    assigned
}
