use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use grana_store::{Decode, Payload, SpillStore, Stored};
use grana_volume::{BrickRequest, PackedBrick};

const RESIDENT: u64 = 96 << 20;

const TOTAL: u64 = 128 << 20;

const TIME: u64 = 32 << 20;

struct BrickPage(PackedBrick);

impl Payload for BrickPage {
    fn encode(&self) -> Vec<u8> {
        self.0.encode()
    }

    fn stored_bytes(&self) -> u64 {
        self.0.stored_bytes()
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

impl Decode for BrickPage {
    fn decode(bytes: &[u8]) -> Option<Self> {
        PackedBrick::decode(bytes).map(Self)
    }
}

struct Held {
    page: Stored<BrickPage>,
    bytes: u64,
}

struct Slot {
    time: u32,
    held: HashMap<BrickRequest, Held>,
    bytes: u64,
}

impl Slot {
    fn new(time: u32) -> Self {
        Self {
            time,
            held: HashMap::new(),
            bytes: 0,
        }
    }

    fn insert(&mut self, request: BrickRequest, page: Stored<BrickPage>, bytes: u64) {
        self.held.insert(request, Held { page, bytes });
        self.bytes = self.bytes.saturating_add(bytes);
    }

    fn remove(&mut self, request: &BrickRequest) -> Option<(BrickRequest, Held)> {
        let request = *request;
        let held = self.held.remove(&request)?;
        self.bytes = self.bytes.saturating_sub(held.bytes);
        Some((request, held))
    }

    fn pop(&mut self) -> Option<(BrickRequest, Held)> {
        let request = *self.held.keys().next()?;
        self.remove(&request)
    }
}

pub struct Shelf {
    store: Arc<SpillStore>,
    total: u64,
    time: u64,
    slots: Vec<Slot>,
    carried: Option<u32>,
    prior: Option<u32>,
    held: HashSet<BrickRequest>,
    prefetch: HashSet<BrickRequest>,
    prefetched_holds: u64,
    prefetch_hits: u64,
    hits: u64,
    bytes: u64,
}

impl Default for Shelf {
    fn default() -> Self {
        Self::with_budget(TOTAL, TIME, RESIDENT)
    }
}

impl Shelf {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn with_budget(total: u64, time: u64, resident: u64) -> Self {
        assert!(
            total >= time && time > 0,
            "a shelf shares its bytes among the times it keeps"
        );
        Self {
            store: SpillStore::temporary(resident).expect("the shelf brings its own spill file"),
            total,
            time,
            slots: Vec::new(),
            carried: None,
            prior: None,
            held: HashSet::new(),
            prefetch: HashSet::new(),
            prefetched_holds: 0,
            prefetch_hits: 0,
            hits: 0,
            bytes: 0,
        }
    }

    pub fn enter(&mut self, time: u32, carried: Option<u32>) {
        if self.slots.first().map(|slot| slot.time) != Some(time) {
            self.prior = self.slots.first().map(|slot| slot.time);
            let slot = self.take(time).unwrap_or_else(|| Slot::new(time));
            self.slots.insert(0, slot);
        }
        let carried = carried.filter(|carried| *carried != time);
        self.carried = carried;
        if let Some(carried) = carried
            && !self.slots.iter().any(|slot| slot.time == carried)
        {
            self.slots.push(Slot::new(carried));
        }
        self.prune();
    }

    pub fn hold(&mut self, request: BrickRequest, brick: &PackedBrick) {
        self.keep(request, brick, false);
    }

    pub fn hold_prefetched(&mut self, request: BrickRequest, brick: &PackedBrick) {
        if self.keep(request, brick, true) {
            self.prefetched_holds = self.prefetched_holds.saturating_add(1);
            self.prefetch.insert(request);
        }
    }

    pub fn get(&mut self, request: &BrickRequest) -> Option<PackedBrick> {
        let held = self
            .slots
            .iter()
            .find(|slot| slot.time == request.time)?
            .held
            .get(request)?;
        let page = held.page.load().expect("the shelf decodes a brick it kept");
        self.hits = self.hits.saturating_add(1);
        if self.prefetch.remove(request) {
            self.prefetch_hits = self.prefetch_hits.saturating_add(1);
        }
        Some(page.0.clone())
    }

    pub fn holds(&self, request: &BrickRequest) -> bool {
        self.held.contains(request)
    }

    pub fn held(&self) -> &HashSet<BrickRequest> {
        &self.held
    }

    pub fn hits(&self) -> u64 {
        self.hits
    }

    pub fn prefetched(&self) -> u64 {
        self.prefetched_holds
    }

    pub fn prefetch_hits(&self) -> u64 {
        self.prefetch_hits
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn resident(&self) -> u64 {
        self.store.stats().resident()
    }

    pub fn spilled(&self) -> u64 {
        self.store.stats().spilled()
    }

    pub fn clear(&mut self) {
        self.slots.clear();
        self.carried = None;
        self.prior = None;
        self.held.clear();
        self.prefetch.clear();
        self.bytes = 0;
    }

    fn keep(&mut self, request: BrickRequest, brick: &PackedBrick, prefetched: bool) -> bool {
        let Some(mut position) = self.slots.iter().position(|slot| slot.time == request.time)
        else {
            return false;
        };
        if self.slots[position].held.contains_key(&request) {
            return false;
        }
        let bytes = brick.stored_bytes();
        assert!(
            bytes <= self.time,
            "a brick fits the bytes a shelf time may hold"
        );
        self.make_room(position, bytes);
        position = self
            .slots
            .iter()
            .position(|slot| slot.time == request.time)
            .expect("a shelf keeps the time it shares bytes with");
        let page = Stored::paged(&self.store, BrickPage(brick.clone()))
            .expect("the shelf stores a brick it keeps");
        self.slots[position].insert(request, page, bytes);
        self.held.insert(request);
        self.bytes = self.bytes.saturating_add(bytes);
        if !prefetched {
            self.prefetch.remove(&request);
        }
        true
    }

    fn make_room(&mut self, position: usize, bytes: u64) {
        while self.slots[position].bytes.saturating_add(bytes) > self.time {
            let Some((request, held)) = self.slots[position].pop() else {
                break;
            };
            self.forget(request, held);
        }
        while self.bytes.saturating_add(bytes) > self.total {
            let Some(position) = self.victim() else {
                break;
            };
            let Some((request, held)) = self.slots[position].pop() else {
                break;
            };
            self.forget(request, held);
        }
    }

    fn forget(&mut self, request: BrickRequest, held: Held) {
        self.bytes = self.bytes.saturating_sub(held.bytes);
        self.held.remove(&request);
        self.prefetch.remove(&request);
        drop(held);
    }

    fn victim(&self) -> Option<usize> {
        let current = self.slots.first()?.time;
        let prior = self.prior;
        let carried = self.carried;
        let special = |slot: &Slot| {
            slot.time == current || Some(slot.time) == prior || Some(slot.time) == carried
        };
        let older = self
            .slots
            .iter()
            .rposition(|slot| !slot.held.is_empty() && !special(slot));
        let carried = carried
            .filter(|carried| Some(*carried) != prior)
            .and_then(|carried| {
                self.slots
                    .iter()
                    .position(|slot| slot.time == carried && !slot.held.is_empty())
            });
        let current = self
            .slots
            .iter()
            .position(|slot| slot.time == current && !slot.held.is_empty());
        let prior = prior.and_then(|prior| {
            self.slots
                .iter()
                .position(|slot| slot.time == prior && !slot.held.is_empty())
        });
        older.or(carried).or(current).or(prior)
    }

    fn take(&mut self, time: u32) -> Option<Slot> {
        let position = self.slots.iter().position(|slot| slot.time == time)?;
        Some(self.slots.remove(position))
    }

    fn prune(&mut self) {
        let current = self.slots.first().map(|slot| slot.time);
        let prior = self.prior;
        let carried = self.carried;
        self.slots.retain(|slot| {
            !slot.held.is_empty()
                || Some(slot.time) == current
                || Some(slot.time) == prior
                || Some(slot.time) == carried
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_volume::{Channel, ChannelSet, Extent, Spacing, Volume, VoxelData};

    fn brick(volume: &Volume, grid: grana_volume::BrickGrid, index: usize) -> PackedBrick {
        let data = volume.brick(&grid, grid.coord(index));
        PackedBrick::of(&data, &volume.pyramid(), ChannelSet::ALL)
    }

    #[test]
    fn a_spilled_shelf_serves_its_bricks_and_evicts_by_age() {
        let extent = Extent::new(64, 64, 64);
        let volume = Volume::new(
            extent,
            Spacing::new(1.0, 1.0, 1.0),
            vec![Channel::new(
                "signal",
                [0.3, 0.6, 1.0],
                VoxelData::U16(
                    (0..extent.voxel_count())
                        .map(|voxel| (voxel as u16).wrapping_mul(31).wrapping_add(7))
                        .collect(),
                ),
            )],
        );
        let grid = grana_volume::BrickGrid::new(extent);
        let sample = brick(&volume, grid, 0);
        let bytes = sample.stored_bytes();
        let mut shelf = Shelf::with_budget(4 * bytes, 4 * bytes, 1);
        let request = |time: u32, index: usize| BrickRequest::new(time, 0, grid.coord(index));
        shelf.enter(0, Some(1));
        let first = request(0, 0);
        shelf.hold_prefetched(first, &sample);
        assert_eq!(
            shelf.spilled(),
            bytes,
            "the store spills the brick it keeps"
        );
        let loaded = shelf
            .get(&first)
            .expect("a spilled brick decodes back from the shelf");
        assert_eq!(
            loaded.encode(),
            sample.encode(),
            "a spilled brick keeps every byte it held"
        );
        assert_eq!(
            shelf.prefetched(),
            1,
            "the shelf counts the brick it prefetched"
        );
        assert_eq!(
            shelf.prefetch_hits(),
            1,
            "a prefetched brick counts the visit it serves"
        );
        shelf.enter(1, None);
        shelf.enter(2, Some(3));
        let prior = request(1, 0);
        let drawn = request(2, 0);
        let carried = request(3, 0);
        shelf.hold(prior, &brick(&volume, grid, 1));
        shelf.hold(drawn, &brick(&volume, grid, 2));
        shelf.hold(carried, &brick(&volume, grid, 3));
        assert_eq!(shelf.bytes(), 4 * bytes, "four times fill the shelf");
        shelf.hold(request(2, 1), &brick(&volume, grid, 4));
        assert!(
            !shelf.holds(&first) && shelf.get(&first).is_none(),
            "the oldest time leaves the shelf first"
        );
        assert_eq!(shelf.bytes(), 4 * bytes);
        shelf.hold(request(2, 2), &brick(&volume, grid, 5));
        assert!(
            !shelf.holds(&carried),
            "the carried time leaves before the time it will draw"
        );
        assert_eq!(shelf.bytes(), 4 * bytes);
        shelf.hold(request(2, 3), &brick(&volume, grid, 6));
        assert_eq!(
            shelf
                .held()
                .iter()
                .filter(|request| request.time == 2)
                .count(),
            3,
            "the drawn time leaves before the time it left"
        );
        assert!(shelf.holds(&prior));
        assert_eq!(shelf.bytes(), 4 * bytes);
        shelf.hold(request(1, 1), &brick(&volume, grid, 7));
        assert!(
            shelf.holds(&prior) && shelf.holds(&request(1, 1)),
            "the time just left leaves the shelf last"
        );
        assert_eq!(
            shelf
                .held()
                .iter()
                .filter(|request| request.time == 2)
                .count(),
            2
        );
        assert_eq!(shelf.bytes(), 4 * bytes);
    }
}
