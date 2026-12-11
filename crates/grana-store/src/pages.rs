use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use foldhash::fast::RandomState;

use crate::budget::{Meter, Pool};
use crate::lru::Rows;

const SHARDS: usize = 16;

enum Flight<E> {
    Loading,
    Loaded,
    Failed(E),
    Panicked,
}

struct Board<E> {
    state: Mutex<Flight<E>>,
    ready: Condvar,
}

struct Held<K, V, E> {
    rows: Rows<K, V>,
    flights: HashMap<K, Arc<Board<E>>>,
}

struct Shard<K, V, E>(Mutex<Held<K, V, E>>);

pub struct Pages<K, V, E> {
    shards: Box<[Shard<K, V, E>]>,
    hash: RandomState,
    size: fn(&V) -> u64,
    pool: Pool,
    scopes: Option<&'static AtomicUsize>,
}

impl<E> Board<E> {
    fn new() -> Self {
        Self {
            state: Mutex::new(Flight::Loading),
            ready: Condvar::new(),
        }
    }

    fn settle(&self) -> MutexGuard<'_, Flight<E>> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        while matches!(*state, Flight::Loading) {
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
        state
    }

    fn finish(&self, flight: Flight<E>) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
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
            let failure = match &*state {
                Flight::Failed(error) => Some(error.clone()),
                Flight::Loading => unreachable!("a settled flight left the loading state"),
                Flight::Loaded | Flight::Panicked => None,
            };
            drop(state);
            if let Some(error) = failure {
                return Err(error);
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
                leader.done(Flight::Loaded);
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
        self.shards[self.index(key)]
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }
}

struct Leader<'a, K: Eq + std::hash::Hash, V, E> {
    pages: &'a Pages<K, V, E>,
    index: usize,
    key: K,
    board: Arc<Board<E>>,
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
        held.flights.remove(&self.key);
        let budget = self.pages.capacity();
        held.rows.insert(self.key.clone(), value, bytes, budget)
    }

    fn done(mut self, flight: Flight<E>) {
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
        self.pages.shards[self.index]
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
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
