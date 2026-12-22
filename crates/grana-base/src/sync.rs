use std::fmt;
use std::sync;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub use sync::{MutexGuard, RwLockReadGuard, RwLockWriteGuard, WaitTimeoutResult};

#[derive(Clone, Debug, Default)]
pub struct Cancel {
    flag: Arc<AtomicBool>,
}

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn trigger(&self) {
        self.flag.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.flag.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Poisoned;

impl fmt::Display for Poisoned {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the lock was poisoned by a panicked holder")
    }
}

impl std::error::Error for Poisoned {}

impl<T> From<sync::PoisonError<T>> for Poisoned {
    fn from(_: sync::PoisonError<T>) -> Self {
        Poisoned
    }
}

pub struct Mutex<T>(sync::Mutex<T>);

impl<T> Mutex<T> {
    pub const fn new(value: T) -> Self {
        Self(sync::Mutex::new(value))
    }

    pub fn lock(&self) -> Result<MutexGuard<'_, T>, Poisoned> {
        self.0.lock().map_err(Poisoned::from)
    }

    pub fn lock_or_reset(&self, reset: impl FnOnce(&mut T)) -> MutexGuard<'_, T> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(error) => {
                let mut guard = error.into_inner();
                reset(&mut guard);
                self.0.clear_poison();
                guard
            }
        }
    }

    pub fn get_mut(&mut self) -> Result<&mut T, Poisoned> {
        self.0.get_mut().map_err(Poisoned::from)
    }
}

impl<T: Default> Default for Mutex<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: fmt::Debug> fmt::Debug for Mutex<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Mutex").finish_non_exhaustive()
    }
}

pub struct RwLock<T>(sync::RwLock<T>);

impl<T> RwLock<T> {
    pub const fn new(value: T) -> Self {
        Self(sync::RwLock::new(value))
    }

    pub fn read(&self) -> Result<RwLockReadGuard<'_, T>, Poisoned> {
        self.0.read().map_err(Poisoned::from)
    }

    pub fn write(&self) -> Result<RwLockWriteGuard<'_, T>, Poisoned> {
        self.0.write().map_err(Poisoned::from)
    }

    pub fn read_or_reset(&self, reset: impl FnOnce(&mut T)) -> RwLockReadGuard<'_, T> {
        match self.0.read() {
            Ok(guard) => guard,
            Err(error) => {
                drop(error.into_inner());
                match self.0.write() {
                    Ok(mut guard) => reset(&mut guard),
                    Err(error) => {
                        let mut guard = error.into_inner();
                        reset(&mut guard);
                        self.0.clear_poison();
                    }
                }
                self.0.read().unwrap_or_else(|error| error.into_inner())
            }
        }
    }

    pub fn write_or_reset(&self, reset: impl FnOnce(&mut T)) -> RwLockWriteGuard<'_, T> {
        match self.0.write() {
            Ok(guard) => guard,
            Err(error) => {
                let mut guard = error.into_inner();
                reset(&mut guard);
                self.0.clear_poison();
                guard
            }
        }
    }

    pub fn get_mut(&mut self) -> Result<&mut T, Poisoned> {
        self.0.get_mut().map_err(Poisoned::from)
    }
}

impl<T: Default> Default for RwLock<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: fmt::Debug> fmt::Debug for RwLock<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("RwLock").finish_non_exhaustive()
    }
}

pub struct Condvar(sync::Condvar);

impl Default for Condvar {
    fn default() -> Self {
        Self::new()
    }
}

impl Condvar {
    pub const fn new() -> Self {
        Self(sync::Condvar::new())
    }

    pub fn notify_one(&self) {
        self.0.notify_one();
    }

    pub fn notify_all(&self) {
        self.0.notify_all();
    }

    pub fn wait<'a, T>(&self, guard: MutexGuard<'a, T>) -> Result<MutexGuard<'a, T>, Poisoned> {
        self.0.wait(guard).map_err(Poisoned::from)
    }

    pub fn wait_timeout<'a, T>(
        &self,
        guard: MutexGuard<'a, T>,
        duration: std::time::Duration,
    ) -> Result<(MutexGuard<'a, T>, WaitTimeoutResult), Poisoned> {
        self.0.wait_timeout(guard, duration).map_err(Poisoned::from)
    }
}

impl fmt::Debug for Condvar {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Condvar").finish_non_exhaustive()
    }
}
