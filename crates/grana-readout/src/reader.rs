use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;

use openreadout_core::Dataset;

use crate::error::Error;
use crate::open;

const LIMIT_FLOOR: usize = 2;
const LIMIT_CEILING: usize = 24;

pub(crate) fn limit() -> usize {
    thread::available_parallelism()
        .map_or(LIMIT_FLOOR, |available| available.get())
        .clamp(LIMIT_FLOOR, LIMIT_CEILING)
}

struct Budget {
    state: Mutex<usize>,
    ready: Condvar,
    cap: usize,
}

static BUDGET: OnceLock<Arc<Budget>> = OnceLock::new();

fn budget() -> Arc<Budget> {
    BUDGET
        .get_or_init(|| {
            Arc::new(Budget {
                state: Mutex::new(0),
                ready: Condvar::new(),
                cap: limit(),
            })
        })
        .clone()
}

impl Budget {
    fn acquire(&self) {
        let mut state = self.lock();
        while *state >= self.cap {
            state = self.wait(state);
        }
        *state += 1;
    }

    fn release(&self) {
        let mut state = self.lock();
        *state -= 1;
        drop(state);
        self.ready.notify_all();
    }

    fn lock(&self) -> MutexGuard<'_, usize> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn wait<'a>(&self, state: MutexGuard<'a, usize>) -> MutexGuard<'a, usize> {
        self.ready
            .wait(state)
            .unwrap_or_else(|error| error.into_inner())
    }
}

pub(crate) struct Readers {
    path: PathBuf,
    limit: usize,
    pool: Mutex<Pool>,
    ready: Condvar,
}

struct Pool {
    idle: Vec<Box<dyn Dataset>>,
    opened: usize,
}

impl Readers {
    pub(crate) fn new(path: PathBuf, dataset: Box<dyn Dataset>, limit: usize) -> Self {
        assert!(limit > 0, "a reader pool opens at least one dataset");
        Self {
            path,
            limit,
            pool: Mutex::new(Pool {
                idle: vec![dataset],
                opened: 1,
            }),
            ready: Condvar::new(),
        }
    }

    pub(crate) fn with<T>(
        &self,
        read: impl FnOnce(&mut dyn Dataset) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut lease = self.acquire()?;
        read(lease.handle())
    }

    fn acquire(&self) -> Result<Lease<'_>, Error> {
        let slot = Slot::take();
        Ok(Lease::new(self, self.handle()?, slot))
    }

    fn handle(&self) -> Result<Box<dyn Dataset>, Error> {
        loop {
            let mut pool = self.lock();
            if let Some(handle) = pool.idle.pop() {
                drop(pool);
                return Ok(handle);
            }
            if pool.opened < self.limit {
                pool.opened += 1;
                drop(pool);
                let mut opening = Opening {
                    readers: self,
                    armed: true,
                };
                let handle = self.reopen();
                if handle.is_ok() {
                    opening.disarm();
                }
                return handle;
            }
            drop(self.wait(pool));
        }
    }

    fn reopen(&self) -> Result<Box<dyn Dataset>, Error> {
        open::open(&self.path).map(|document| document.dataset)
    }

    fn release(&self, handle: Box<dyn Dataset>) {
        let mut pool = self.lock();
        pool.idle.push(handle);
        drop(pool);
        self.ready.notify_one();
    }

    fn lock(&self) -> MutexGuard<'_, Pool> {
        self.pool.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn wait<'a>(&self, pool: MutexGuard<'a, Pool>) -> MutexGuard<'a, Pool> {
        self.ready
            .wait(pool)
            .unwrap_or_else(|error| error.into_inner())
    }
}

struct Opening<'a> {
    readers: &'a Readers,
    armed: bool,
}

impl Opening<'_> {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.readers.lock().opened -= 1;
            self.readers.ready.notify_one();
        }
    }
}

struct Slot {
    budget: Arc<Budget>,
}

impl Slot {
    fn take() -> Self {
        let budget = budget();
        budget.acquire();
        Self { budget }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.budget.release();
    }
}

struct Lease<'a> {
    readers: &'a Readers,
    handle: Option<Box<dyn Dataset>>,
    slot: Option<Slot>,
}

impl<'a> Lease<'a> {
    fn new(readers: &'a Readers, handle: Box<dyn Dataset>, slot: Slot) -> Self {
        Self {
            readers,
            handle: Some(handle),
            slot: Some(slot),
        }
    }

    fn handle(&mut self) -> &mut dyn Dataset {
        self.handle
            .as_deref_mut()
            .expect("a lease holds its dataset until it is released")
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.readers.release(
            self.handle
                .take()
                .expect("a lease holds its dataset until it is dropped"),
        );
        drop(
            self.slot
                .take()
                .expect("a lease holds its budget slot until it is dropped"),
        );
    }
}
