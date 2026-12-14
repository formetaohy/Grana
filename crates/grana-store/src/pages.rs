use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use grana_sync::{Condvar, Mutex, MutexGuard};

use foldhash::fast::RandomState;

use crate::budget::{Meter, Pool};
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
    hash: RandomState,
    size: fn(&V) -> u64,
    pool: Pool,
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
    pub fn pooled(pool: Pool, size: fn(&V) -> u64) -> Self {
        Self {
            shards: (0..SHARDS)
                .map(|_| {
                    Shard(Mutex::new(Held {
                        rows: Rows::new(),
                        flights: HashMap::new(),
                    }))
                })
                .collect(),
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
            None => share.max(1),
        }
    }

    pub fn capacity(&self) -> u64 {
        (self.share() / SHARDS as u64).max(1)
    }

    pub fn fetch(&self, key: &K) -> Option<Arc<V>> {
        let held = self.lock(key).rows.held(key);
        match &held {
            Some(_) => self.meter().hit(),
            None => self.meter().miss(),
        }
        held
    }

    pub fn publish(&self, key: K, value: V) -> Arc<V> {
        let value = Arc::new(value);
        let bytes = (self.size)(&value);
        if bytes > self.capacity() {
            self.meter().bypass();
            return value;
        }
        let shard = self.index(&key);
        let mut held = self.shards[shard].0.lock_or_reset(|held| {
            held.rows.clear();
            held.flights.clear();
        });
        if let Some(held) = held.rows.held(&key) {
            self.meter().hit();
            return held;
        }
        let budget = self.capacity();
        let evicted = held.rows.insert(key, Arc::clone(&value), bytes, budget);
        drop(held);
        self.meter().evict(evicted);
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
        self.meter().evict(bytes);
        bytes
    }

    pub fn load(&self, key: K, load: impl FnOnce() -> Result<V, E>) -> Result<Arc<V>, E> {
        let board = loop {
            let mut held = self.lock(&key);
            if let Some(value) = held.rows.held(&key) {
                drop(held);
                self.meter().hit();
                return Ok(value);
            }
            self.meter().miss();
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
                let evicted = match bytes > self.capacity() {
                    true => {
                        self.meter().bypass();
                        0
                    }
                    false => leader.embark(Arc::clone(&value), bytes),
                };
                self.meter().evict(evicted);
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
    fn embark(&self, value: Arc<V>, bytes: u64) -> u64 {
        let mut held = self.guard();
        let budget = self.pages.capacity();
        let evicted = held.rows.insert(self.key.clone(), value, bytes, budget);
        held.flights.remove(&self.key);
        evicted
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
