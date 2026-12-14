use std::collections::HashMap;

use glam::{Mat4, Vec4};

use super::SlotId;

const ITEM_LIMIT: usize = 512;

const HALO: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Invalidation {
    pub(super) time: u32,
    pub(super) low: glam::Vec3,
    pub(super) high: glam::Vec3,
}

pub(super) struct Invalidations {
    items: Vec<Invalidation>,
    consumed: HashMap<SlotId, usize>,
}

impl Invalidations {
    pub(super) fn new() -> Self {
        Self {
            items: Vec::new(),
            consumed: HashMap::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.items.clear();
        self.consumed.clear();
    }

    pub(super) fn push(&mut self, item: Invalidation) {
        if self.items.len() >= ITEM_LIMIT {
            self.items.clear();
            self.consumed.clear();
            self.items.push(Invalidation {
                time: u32::MAX,
                low: glam::Vec3::ZERO,
                high: glam::Vec3::ZERO,
            });
            return;
        }
        if self.items.first().is_some_and(|held| held.time == u32::MAX) {
            return;
        }
        self.items.push(item);
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    #[cfg(test)]
    pub(super) fn first(&self) -> Option<&Invalidation> {
        self.items.first()
    }

    pub(super) fn retire(&mut self, slots: impl Iterator<Item = SlotId>) {
        let pending = slots
            .map(|slot| self.consumed.get(&slot).copied().unwrap_or(0))
            .min()
            .unwrap_or(usize::MAX);
        if pending == 0 {
            return;
        }
        self.items.drain(..pending.min(self.items.len()));
        for count in self.consumed.values_mut() {
            *count = count.saturating_sub(pending);
        }
    }

    pub(super) fn rasterize(
        &mut self,
        slot: SlotId,
        time: u32,
        projection: Mat4,
        size: [u32; 2],
    ) -> Option<Vec<u32>> {
        let start = self.consumed.get(&slot).copied().unwrap_or(0);
        if start >= self.items.len() {
            return None;
        }
        let whole = self.items[start..].iter().any(|item| item.time == u32::MAX);
        if whole {
            self.consumed.insert(slot, self.items.len());
            let tiles = size[0].div_ceil(crate::wavefront::TILE_SIDE) as usize
                * size[1].div_ceil(crate::wavefront::TILE_SIDE) as usize;
            return Some(vec![1u32; tiles]);
        }
        let items = self.items[start..]
            .iter()
            .filter(|item| item.time == time)
            .copied()
            .collect::<Vec<_>>();
        self.consumed.insert(slot, self.items.len());
        if items.is_empty() {
            return None;
        }
        let tiles_x = size[0].div_ceil(crate::wavefront::TILE_SIDE);
        let tiles_y = size[1].div_ceil(crate::wavefront::TILE_SIDE);
        let mut bitmap = vec![0u32; tiles_x as usize * tiles_y as usize];
        for item in items {
            if let Some((low, high)) = footprint(projection, item.low, item.high, size) {
                let first_tile = [
                    (low[0] / crate::wavefront::TILE_SIDE as f32) as u32,
                    (low[1] / crate::wavefront::TILE_SIDE as f32) as u32,
                ];
                let last_tile = [
                    (high[0] / crate::wavefront::TILE_SIDE as f32) as u32,
                    (high[1] / crate::wavefront::TILE_SIDE as f32) as u32,
                ];
                for y in first_tile[1]..=last_tile[1].min(tiles_y - 1) {
                    for x in first_tile[0]..=last_tile[0].min(tiles_x - 1) {
                        bitmap[y as usize * tiles_x as usize + x as usize] = 1;
                    }
                }
            }
        }
        Some(bitmap)
    }
}

fn footprint(
    projection: Mat4,
    low: glam::Vec3,
    high: glam::Vec3,
    size: [u32; 2],
) -> Option<([f32; 2], [f32; 2])> {
    let corners = [
        glam::vec3(low.x, low.y, low.z),
        glam::vec3(high.x, low.y, low.z),
        glam::vec3(low.x, high.y, low.z),
        glam::vec3(high.x, high.y, low.z),
        glam::vec3(low.x, low.y, high.z),
        glam::vec3(high.x, low.y, high.z),
        glam::vec3(low.x, high.y, high.z),
        glam::vec3(high.x, high.y, high.z),
    ];
    let clips = corners.map(|corner| projection * Vec4::new(corner.x, corner.y, corner.z, 1.0));
    let mut minimum = [f32::INFINITY; 2];
    let mut maximum = [f32::NEG_INFINITY; 2];
    let mut visible = false;
    let mut project = |clip: Vec4| {
        if clip.w > 0.0 {
            visible = true;
            let ndc = clip.truncate() / clip.w;
            let x = (ndc.x * 0.5 + 0.5) * size[0] as f32;
            let y = (ndc.y * 0.5 + 0.5) * size[1] as f32;
            minimum[0] = minimum[0].min(x);
            minimum[1] = minimum[1].min(y);
            maximum[0] = maximum[0].max(x);
            maximum[1] = maximum[1].max(y);
        }
    };
    for clip in clips {
        project(clip);
    }
    let edges = [
        (0, 1),
        (2, 3),
        (4, 5),
        (6, 7),
        (0, 2),
        (1, 3),
        (4, 6),
        (5, 7),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for (a, b) in edges {
        let (first, second) = (clips[a], clips[b]);
        if (first.w > 0.0) == (second.w > 0.0) {
            continue;
        }
        let blend = first.w / (first.w - second.w);
        project(first + (second - first) * blend);
    }
    if !visible {
        return None;
    }
    let low = [(minimum[0] - HALO).max(0.0), (minimum[1] - HALO).max(0.0)];
    let high = [
        (maximum[0] + HALO).min(size[0] as f32 - 1.0),
        (maximum[1] + HALO).min(size[1] as f32 - 1.0),
    ];
    if high[0] < low[0] || high[1] < low[1] {
        return None;
    }
    Some((low, high))
}
