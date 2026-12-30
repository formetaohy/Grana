use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::thread;

use crate::core::Dataset;
use grana_base::sync::{Condvar, Mutex, MutexGuard};

use crate::readout::error::Error;
use crate::readout::open;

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
    fn acquire(&self) -> Result<(), Error> {
        let mut state = self.lock()?;
        while *state >= self.cap {
            state = self.wait(state)?;
        }
        *state += 1;
        Ok(())
    }

    fn release(&self) -> Result<(), Error> {
        let mut state = self.lock()?;
        *state = state.saturating_sub(1);
        drop(state);
        self.ready.notify_all();
        Ok(())
    }

    fn lock(&self) -> Result<MutexGuard<'_, usize>, Error> {
        self.state
            .lock()
            .map_err(|_| crate::error::Error::poisoned(crate::error::Format::Readout))
    }

    fn wait<'a>(&self, state: MutexGuard<'a, usize>) -> Result<MutexGuard<'a, usize>, Error> {
        self.ready
            .wait(state)
            .map_err(|_| crate::error::Error::poisoned(crate::error::Format::Readout))
    }
}

pub(crate) struct Readers {
    path: PathBuf,
    time_pages: bool,
    limit: usize,
    pool: Mutex<Pool>,
    ready: Condvar,
}

struct Pool {
    idle: Vec<Box<dyn Dataset>>,
    opened: usize,
}

impl Readers {
    pub(crate) fn new(
        path: PathBuf,
        time_pages: bool,
        dataset: Box<dyn Dataset>,
        limit: usize,
    ) -> Self {
        assert!(limit > 0, "a reader pool opens at least one dataset");
        Self {
            path,
            time_pages,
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
        let slot = Slot::take()?;
        Ok(Lease::new(self, self.handle()?, slot))
    }

    fn handle(&self) -> Result<Box<dyn Dataset>, Error> {
        loop {
            let mut pool = self.lock()?;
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
            drop(self.wait(pool)?);
        }
    }

    fn reopen(&self) -> Result<Box<dyn Dataset>, Error> {
        open::open_with(&self.path, self.time_pages).map(|document| document.dataset)
    }

    fn release(&self, handle: Box<dyn Dataset>) {
        match self.lock() {
            Ok(mut pool) => {
                pool.idle.push(handle);
                drop(pool);
                self.ready.notify_one();
            }
            Err(error) => {
                grana_base::alert!("{error}");
                drop(handle);
            }
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, Pool>, Error> {
        self.pool
            .lock()
            .map_err(|_| crate::error::Error::poisoned(crate::error::Format::Readout))
    }

    fn wait<'a>(&self, pool: MutexGuard<'a, Pool>) -> Result<MutexGuard<'a, Pool>, Error> {
        self.ready
            .wait(pool)
            .map_err(|_| crate::error::Error::poisoned(crate::error::Format::Readout))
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
            match self.readers.lock() {
                Ok(mut pool) => {
                    pool.opened = pool.opened.saturating_sub(1);
                    drop(pool);
                    self.readers.ready.notify_one();
                }
                Err(error) => grana_base::alert!("{error}"),
            }
        }
    }
}

struct Slot {
    budget: Arc<Budget>,
}

impl Slot {
    fn take() -> Result<Self, Error> {
        let budget = budget();
        budget.acquire()?;
        Ok(Self { budget })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        match self.budget.release() {
            Ok(()) => {}
            Err(error) => grana_base::alert!("{error}"),
        }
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
