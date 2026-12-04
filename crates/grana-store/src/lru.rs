use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use foldhash::fast::RandomState;

use crate::budget::{Meter, Pool};

const NONE: u32 = u32::MAX;

const SHARDS: usize = 16;

struct Node<K, V> {
    key: K,
    value: Arc<V>,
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
        Some(Arc::clone(&self.nodes[slot as usize].value))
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
        let slot = match self.free.pop() {
            Some(slot) => {
                self.nodes[slot as usize] = Node {
                    key,
                    value,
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
                    key,
                    value,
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
        let replaced = self
            .slots
            .insert(self.nodes[slot as usize].key.clone(), slot);
        if let Some(previous) = replaced.filter(|previous| *previous != slot) {
            self.detach(previous);
        }
        self.bytes += bytes;
        self.evict(budget)
    }

    fn detach(&mut self, slot: u32) -> u64 {
        let node = &self.nodes[slot as usize];
        let (newer, older, bytes) = (node.newer, node.older, node.bytes);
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
        bytes
    }

    fn evict(&mut self, budget: u64) -> u64 {
        let mut evicted = 0;
        while self.bytes > budget && self.slots.len() > 1 {
            let slot = self.oldest;
            if slot == NONE {
                break;
            }
            let key = self.nodes[slot as usize].key.clone();
            self.slots.remove(&key);
            evicted += self.detach(slot);
        }
        evicted
    }
}

struct Shard<K, V>(Mutex<Rows<K, V>>);

impl<K: Clone + Eq + std::hash::Hash, V> Shard<K, V> {
    fn new() -> Self {
        Self(Mutex::new(Rows::new()))
    }

    fn lock(&self) -> MutexGuard<'_, Rows<K, V>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
}

pub struct LruCache<K, V> {
    shards: Box<[Shard<K, V>]>,
    hash: RandomState,
    size: fn(&V) -> u64,
    pool: Pool,
    scopes: Option<&'static AtomicUsize>,
}

impl<K: Clone + Eq + std::hash::Hash, V> LruCache<K, V> {
    pub fn pooled(pool: Pool, size: fn(&V) -> u64) -> Self {
        Self {
            shards: (0..SHARDS).map(|_| Shard::new()).collect(),
            hash: RandomState::default(),
            size,
            pool,
            scopes: None,
        }
    }

    pub fn scoped(pool: Pool, scopes: &'static AtomicUsize, size: fn(&V) -> u64) -> Self {
        Self {
            scopes: Some(scopes),
            ..Self::pooled(pool, size)
        }
    }

    pub fn pool(&self) -> Pool {
        self.pool
    }

    pub fn meter(&self) -> &'static Meter {
        self.pool.meter()
    }

    pub fn share(&self) -> u64 {
        let share = self.pool.share();
        match self.scopes {
            Some(scopes) => {
                let live = scopes.load(Ordering::Relaxed).max(1) as u64;
                (share / live).max(1)
            }
            None => share,
        }
    }

    pub fn capacity(&self) -> u64 {
        (self.share() / SHARDS as u64).max(1)
    }

    pub fn fetch(&self, key: &K) -> Option<Arc<V>> {
        let held = self.lock(key).held(key);
        match &held {
            Some(_) => self.meter().hit(),
            None => self.meter().miss(),
        }
        held
    }

    pub fn load<E>(&self, key: K, load: impl FnOnce() -> Result<V, E>) -> Result<Arc<V>, E> {
        if let Some(held) = self.fetch(&key) {
            return Ok(held);
        }
        let value = load()?;
        let bytes = (self.size)(&value);
        let value = Arc::new(value);
        let budget = self.capacity();
        let evicted = self
            .lock(&key)
            .insert(key, Arc::clone(&value), bytes, budget);
        self.meter().evict(evicted);
        Ok(value)
    }

    fn lock(&self, key: &K) -> MutexGuard<'_, Rows<K, V>> {
        let index = (self.hash.hash_one(key) as usize) % self.shards.len();
        self.shards[index].lock()
    }
}
