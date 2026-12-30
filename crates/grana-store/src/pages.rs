use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use grana_base::sync::{Condvar, Mutex, MutexGuard};

use foldhash::fast::RandomState;

use crate::lru::Rows;

const SHARDS: usize = 16;

enum Flight<E, V> {
    Loading,
    Loaded(Arc<V>),
    Failed(E),
    Panicked,
}

struct Board<E, V> {
    state: Mutex<Flight<E, V>>,
    ready: Condvar,
}

struct Held<K, V, E> {
    rows: Rows<K, V>,
    flights: HashMap<K, Arc<Board<E, V>>>,
}

struct Shard<K, V, E>(Mutex<Held<K, V, E>>);

pub struct Pages<K, V, E> {
    shards: Box<[Shard<K, V, E>]>,
    large: Mutex<Rows<K, V>>,
    hash: RandomState,
    size: fn(&V) -> u64,
    capacity: u64,
    scopes: Option<&'static AtomicUsize>,
}

impl<E, V> Board<E, V> {
    fn new() -> Self {
        Self {
            state: Mutex::new(Flight::Loading),
            ready: Condvar::new(),
        }
    }

    fn settle(&self) -> MutexGuard<'_, Flight<E, V>> {
        let mut state = self.state.lock_or_reset(|state| *state = Flight::Panicked);
        while matches!(*state, Flight::Loading) {
            state = match self.ready.wait(state) {
                Ok(guard) => guard,
                Err(_) => self.state.lock_or_reset(|state| *state = Flight::Panicked),
            };
        }
        state
    }

    fn finish(&self, flight: Flight<E, V>) {
        let mut state = self.state.lock_or_reset(|state| *state = Flight::Panicked);
        *state = flight;
        self.ready.notify_all();
    }
}

impl<K, V, E> Pages<K, V, E>
where
    K: Clone + Eq + std::hash::Hash + Send + Sync,
    V: Send + Sync,
    E: Clone + Send + Sync,
{
    pub fn new(capacity: u64, size: fn(&V) -> u64) -> Self {
        Self::sharded(capacity, size, SHARDS)
    }

    pub fn sharded(capacity: u64, size: fn(&V) -> u64, shards: usize) -> Self {
        assert!(capacity > 0, "a page cache holds at least one byte");
        assert!(shards > 0, "a page cache holds at least one shard");
        Self {
            shards: (0..shards)
                .map(|_| {
                    Shard(Mutex::new(Held {
                        rows: Rows::new(),
                        flights: HashMap::new(),
                    }))
                })
                .collect(),
            large: Mutex::new(Rows::new()),
            hash: RandomState::default(),
            size,
            capacity,
            scopes: None,
        }
    }

    pub fn scoped(capacity: u64, scopes: &'static AtomicUsize, size: fn(&V) -> u64) -> Self {
        let mut held = Self::new(capacity, size);
        held.scopes = Some(scopes);
        held
    }

    pub fn capacity(&self) -> u64 {
        match self.scopes {
            Some(scopes) => {
                let live = scopes.load(Ordering::Relaxed).max(1) as u64;
                (self.capacity / live).max(1)
            }
            None => self.capacity,
        }
    }

    fn share(&self) -> u64 {
        (self.capacity() / (self.shards.len() as u64 * 2)).max(1)
    }

    fn large_capacity(&self) -> u64 {
        self.capacity()
            .saturating_sub(self.share().saturating_mul(self.shards.len() as u64))
            .max(self.share())
    }

    pub fn fetch(&self, key: &K) -> Option<Arc<V>> {
        if let Some(value) = self.large.lock_or_reset(|held| held.clear()).held(key) {
            return Some(value);
        }
        self.lock(key).rows.held(key)
    }

    pub fn remove(&self, key: &K) -> bool {
        if self.large.lock_or_reset(|held| held.clear()).remove(key) {
            return true;
        }
        self.lock(key).rows.remove(key)
    }

    pub fn publish(&self, key: K, value: V) -> Arc<V> {
        let value = Arc::new(value);
        let bytes = (self.size)(&value);
        if bytes > self.capacity() {
            return value;
        }
        if let Some(held) = self.large.lock_or_reset(|held| held.clear()).held(&key) {
            return held;
        }
        if bytes > self.share() {
            let budget = self.large_capacity();
            let mut held = self.large.lock_or_reset(|held| held.clear());
            if let Some(held) = held.held(&key) {
                return held;
            }
            held.insert(key, Arc::clone(&value), bytes, budget);
            return value;
        }
        let shard = self.index(&key);
        let mut held = self.shards[shard].0.lock_or_reset(|held| {
            held.rows.clear();
            held.flights.clear();
        });
        if let Some(held) = held.rows.held(&key) {
            return held;
        }
        let capacity = self.share();
        held.rows.insert(key, Arc::clone(&value), bytes, capacity);
        value
    }

    pub fn drain(&self) -> u64 {
        let mut bytes = 0;
        for shard in self.shards.iter() {
            let mut held = shard.0.lock_or_reset(|held| {
                held.rows.clear();
                held.flights.clear();
            });
            bytes += held.rows.bytes();
            held.rows.clear();
        }
        let mut large = self.large.lock_or_reset(|held| held.clear());
        bytes += large.bytes();
        large.clear();
        bytes
    }

    pub fn load(&self, key: K, load: impl FnOnce() -> Result<V, E>) -> Result<Arc<V>, E> {
        let board = loop {
            if let Some(value) = self.large.lock_or_reset(|held| held.clear()).held(&key) {
                return Ok(value);
            }
            let mut held = self.lock(&key);
            if let Some(value) = held.rows.held(&key) {
                return Ok(value);
            }
            let Some(board) = held.flights.get(&key).map(Arc::clone) else {
                let board = Arc::new(Board::new());
                held.flights.insert(key.clone(), Arc::clone(&board));
                drop(held);
                break board;
            };
            drop(held);
            let state = board.settle();
            let outcome = match &*state {
                Flight::Loaded(value) => Some(Ok(Arc::clone(value))),
                Flight::Failed(error) => Some(Err(error.clone())),
                Flight::Loading | Flight::Panicked => None,
            };
            drop(state);
            if let Some(outcome) = outcome {
                return outcome;
            }
        };
        let leader = Leader {
            pages: self,
            index: self.index(&key),
            key,
            board: Arc::clone(&board),
            settled: false,
        };
        match load() {
            Ok(value) => {
                let value = Arc::new(value);
                let bytes = (self.size)(&value);
                if bytes <= self.capacity() {
                    leader.embark(Arc::clone(&value), bytes);
                }
                leader.done(Flight::Loaded(Arc::clone(&value)));
                Ok(value)
            }
            Err(error) => {
                let flight = Flight::Failed(error.clone());
                leader.done(flight);
                Err(error)
            }
        }
    }

    fn index(&self, key: &K) -> usize {
        (self.hash.hash_one(key) as usize) % self.shards.len()
    }

    fn lock(&self, key: &K) -> MutexGuard<'_, Held<K, V, E>> {
        self.shards[self.index(key)].0.lock_or_reset(|held| {
            held.rows.clear();
            held.flights.clear();
        })
    }
}

struct Leader<'a, K: Eq + std::hash::Hash, V, E> {
    pages: &'a Pages<K, V, E>,
    index: usize,
    key: K,
    board: Arc<Board<E, V>>,
    settled: bool,
}

impl<K, V, E> Leader<'_, K, V, E>
where
    K: Clone + Eq + std::hash::Hash + Send + Sync,
    V: Send + Sync,
    E: Clone + Send + Sync,
{
    fn embark(&self, value: Arc<V>, bytes: u64) {
        if bytes > self.pages.share() {
            let capacity = self.pages.large_capacity();
            let mut large = self.pages.large.lock_or_reset(|held| held.clear());
            large.insert(self.key.clone(), value, bytes, capacity);
            drop(large);
            let mut held = self.guard();
            held.flights.remove(&self.key);
            return;
        }
        let mut held = self.guard();
        let capacity = self.pages.share();
        held.rows.insert(self.key.clone(), value, bytes, capacity);
        held.flights.remove(&self.key);
    }

    fn done(mut self, flight: Flight<E, V>) {
        {
            let mut held = self.guard();
            held.flights.remove(&self.key);
        }
        self.settled = true;
        self.board.finish(flight);
    }
}

impl<K: Eq + std::hash::Hash, V, E> Leader<'_, K, V, E> {
    fn guard(&self) -> MutexGuard<'_, Held<K, V, E>> {
        self.pages.shards[self.index].0.lock_or_reset(|held| {
            held.rows.clear();
            held.flights.clear();
        })
    }
}

impl<K: Eq + std::hash::Hash, V, E> Drop for Leader<'_, K, V, E> {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        {
            let mut held = self.guard();
            held.flights.remove(&self.key);
        }
        self.board.finish(Flight::Panicked);
    }
}
