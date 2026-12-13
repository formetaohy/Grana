use std::collections::HashMap;
use std::sync::Arc;

const NONE: u32 = u32::MAX;

struct Node<K, V> {
    key: Option<K>,
    value: Option<Arc<V>>,
    bytes: u64,
    newer: u32,
    older: u32,
}

pub(crate) struct Rows<K, V> {
    slots: HashMap<K, u32>,
    nodes: Vec<Node<K, V>>,
    free: Vec<u32>,
    newest: u32,
    oldest: u32,
    bytes: u64,
}

impl<K, V> Rows<K, V> {
    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.nodes.clear();
        self.free.clear();
        self.newest = NONE;
        self.oldest = NONE;
        self.bytes = 0;
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl<K: Clone + Eq + std::hash::Hash, V> Rows<K, V> {
    pub(crate) fn new() -> Self {
        Self {
            slots: HashMap::new(),
            nodes: Vec::new(),
            free: Vec::new(),
            newest: NONE,
            oldest: NONE,
            bytes: 0,
        }
    }

    pub(crate) fn held(&mut self, key: &K) -> Option<Arc<V>> {
        let slot = *self.slots.get(key)?;
        self.promote(slot);
        self.nodes[slot as usize].value.clone()
    }

    fn promote(&mut self, slot: u32) {
        if slot == self.newest {
            return;
        }
        let node = &self.nodes[slot as usize];
        let (newer, older) = (node.newer, node.older);
        if older != NONE {
            self.nodes[older as usize].newer = newer;
        } else {
            self.oldest = newer;
        }
        if newer != NONE {
            self.nodes[newer as usize].older = older;
        }
        let previous = self.newest;
        self.nodes[slot as usize].newer = NONE;
        self.nodes[slot as usize].older = previous;
        if previous != NONE {
            self.nodes[previous as usize].newer = slot;
        }
        self.newest = slot;
    }

    pub(crate) fn insert(&mut self, key: K, value: Arc<V>, bytes: u64, budget: u64) -> u64 {
        let held_key = key.clone();
        let slot = match self.free.pop() {
            Some(slot) => {
                self.nodes[slot as usize] = Node {
                    key: Some(key),
                    value: Some(value),
                    bytes,
                    newer: NONE,
                    older: self.newest,
                };
                slot
            }
            None => {
                let slot =
                    u32::try_from(self.nodes.len()).expect("a cache holds fewer than 4G values");
                self.nodes.push(Node {
                    key: Some(key),
                    value: Some(value),
                    bytes,
                    newer: NONE,
                    older: self.newest,
                });
                slot
            }
        };
        if self.newest == NONE {
            self.oldest = slot;
        } else {
            self.nodes[self.newest as usize].newer = slot;
        }
        self.newest = slot;
        let replaced = self.slots.insert(held_key, slot);
        if let Some(previous) = replaced.filter(|previous| *previous != slot) {
            self.detach(previous);
        }
        self.bytes += bytes;
        self.evict(budget)
    }

    fn detach(&mut self, slot: u32) -> (Option<K>, u64) {
        let node = &mut self.nodes[slot as usize];
        let (newer, older, bytes) = (node.newer, node.older, node.bytes);
        let key = node.key.take();
        drop(node.value.take());
        if newer != NONE {
            self.nodes[newer as usize].older = older;
        } else {
            self.newest = older;
        }
        if older != NONE {
            self.nodes[older as usize].newer = newer;
        } else {
            self.oldest = newer;
        }
        self.nodes[slot as usize].older = NONE;
        self.nodes[slot as usize].newer = NONE;
        self.nodes[slot as usize].bytes = 0;
        self.free.push(slot);
        self.bytes = self.bytes.saturating_sub(bytes);
        (key, bytes)
    }

    fn evict(&mut self, budget: u64) -> u64 {
        let mut evicted = 0;
        while self.bytes > budget && self.slots.len() > 1 {
            let slot = self.oldest;
            if slot == NONE {
                break;
            }
            let (key, bytes) = self.detach(slot);
            if let Some(key) = key {
                self.slots.remove(&key);
            }
            evicted += bytes;
        }
        evicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eviction_releases_the_value() {
        let mut rows: Rows<u32, u8> = Rows::new();
        let value = Arc::new(9u8);
        let weak = Arc::downgrade(&value);
        rows.insert(1, value, 100, 50);
        rows.insert(2, Arc::new(8u8), 100, 150);
        assert!(weak.upgrade().is_none(), "the evicted value is released");
        assert!(rows.held(&2).is_some());
    }
}
