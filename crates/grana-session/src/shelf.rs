use std::collections::HashMap;

use grana_volume::{BrickRequest, PackedBrick};

const SHARE: u64 = 128 << 20;

const TIMES: usize = 2;

struct Slot {
    time: u32,
    bricks: HashMap<BrickRequest, PackedBrick>,
    bytes: u64,
}

impl Slot {
    fn new(time: u32) -> Self {
        Self {
            time,
            bricks: HashMap::new(),
            bytes: 0,
        }
    }

    fn hold(&mut self, request: BrickRequest, brick: &PackedBrick) {
        if self.bricks.contains_key(&request) {
            return;
        }
        let bytes = brick.bytes();
        if self.bytes.saturating_add(bytes) > SHARE {
            return;
        }
        self.bricks.insert(request, brick.clone());
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

#[derive(Default)]
pub struct Shelf {
    visited: Vec<Slot>,
    carried: Option<Slot>,
    hits: u64,
}

impl Shelf {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enter(&mut self, time: u32, carried: Option<u32>) {
        if self.visited.first().is_none_or(|slot| slot.time != time) {
            let held = match self.carried.as_ref() {
                Some(slot) if slot.time == time => self.carried.take(),
                _ => None,
            };
            let held = held
                .or_else(|| self.remove(time))
                .unwrap_or_else(|| Slot::new(time));
            self.visited.insert(0, held);
            self.visited.truncate(TIMES);
        }
        let carried = carried.filter(|carried| *carried != time);
        if self.carried.as_ref().map(|slot| slot.time) != carried {
            self.carried = carried.map(|carried| match self.remove(carried) {
                Some(held) => held,
                None => Slot::new(carried),
            });
        }
    }

    pub fn hold(&mut self, request: BrickRequest, brick: &PackedBrick) {
        if let Some(slot) = self.slot(request.time) {
            slot.hold(request, brick);
        }
    }

    pub fn get(&mut self, request: &BrickRequest) -> Option<PackedBrick> {
        let slot = self.slot(request.time)?;
        let held = slot.bricks.get(request)?;
        let held = held.clone();
        self.hits = self.hits.saturating_add(1);
        Some(held)
    }

    pub fn hits(&self) -> u64 {
        self.hits
    }

    pub fn clear(&mut self) {
        self.visited.clear();
        self.carried = None;
    }

    fn slot(&mut self, time: u32) -> Option<&mut Slot> {
        if let Some(position) = self.visited.iter().position(|slot| slot.time == time) {
            return self.visited.get_mut(position);
        }
        self.carried.as_mut().filter(|slot| slot.time == time)
    }

    fn remove(&mut self, time: u32) -> Option<Slot> {
        let position = self.visited.iter().position(|slot| slot.time == time)?;
        Some(self.visited.remove(position))
    }
}
