use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use crate::sync::{Cancel, Condvar, Mutex, MutexGuard};

use crate::exec::meter::Meter;
use crate::exec::shape::Shape;

pub use crate::exec::meter::Telemetry;

const WORKER_CAPACITY: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Background,
    Demand,
    Immediate,
}

impl Priority {
    fn lane(self) -> usize {
        match self {
            Self::Background => 0,
            Self::Demand => 1,
            Self::Immediate => 2,
        }
    }
}

type Work = Box<dyn FnOnce(&Cancel) + Send + 'static>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Read,
    Compute,
    Write,
}

impl Role {
    const ALL: [Role; 3] = [Role::Read, Role::Compute, Role::Write];

    fn index(self) -> usize {
        match self {
            Self::Read => 0,
            Self::Compute => 1,
            Self::Write => 2,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Compute => "compute",
            Self::Write => "write",
        }
    }

    fn threads(self, shape: Shape) -> usize {
        match self {
            Self::Read => shape.read(),
            Self::Write => shape.write(),
            Self::Compute => shape.compute(),
        }
    }
}

pub struct Job {
    cancel: Cancel,
}

impl Job {
    pub fn cancel(&self) {
        self.cancel.trigger();
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.cancelled()
    }

    pub fn token(&self) -> Cancel {
        self.cancel.clone()
    }
}

pub enum Submission {
    Sent(Job),
    Full,
}

struct Task {
    cancel: Cancel,
    work: Work,
}

#[derive(Default)]
struct Queue {
    lanes: [VecDeque<Task>; 3],
}

impl Queue {
    fn push(&mut self, priority: Priority, task: Task) {
        self.lanes[priority.lane()].push_back(task);
    }

    fn pop(&mut self) -> Option<Task> {
        self.lanes
            .iter_mut()
            .rev()
            .find_map(|lane| lane.pop_front())
    }

    fn len(&self) -> usize {
        self.lanes.iter().map(VecDeque::len).sum()
    }

    fn clear(&mut self) {
        for lane in &mut self.lanes {
            lane.clear();
        }
    }
}

fn poisoned() -> crate::fault::Fault {
    crate::fault::Fault::InternalFault {
        subject: "the executor".to_string(),
        detail: "a lock was poisoned by a panicked holder".to_string(),
    }
}

fn shut() -> crate::fault::Fault {
    crate::fault::Fault::InternalFault {
        subject: "the executor".to_string(),
        detail: "the executor is shut down".to_string(),
    }
}

#[derive(Default)]
struct State {
    queue: Queue,
    idle: usize,
}

struct Inner {
    state: Mutex<State>,
    capacity: usize,
    ready: Condvar,
    space: Condvar,
    closed: AtomicBool,
    meter: Meter,
    birth: Instant,
}

impl Inner {
    fn lock_state(&self) -> MutexGuard<'_, State> {
        self.state.lock_or_reset(|state| {
            let lost = state.queue.len();
            state.queue.clear();
            state.idle = 0;
            if lost > 0 {
                crate::alert!(
                    "the executor discarded {lost} queued tasks after a lock was poisoned"
                );
            }
        })
    }
}

pub struct Executor {
    inner: Arc<Inner>,
    workers: Vec<std::thread::JoinHandle<()>>,
}

impl Executor {
    pub fn new(role: Role, threads: usize) -> Self {
        assert!(threads > 0, "an executor runs at least one worker");
        let inner = Arc::new(Inner {
            state: Mutex::new(State::default()),
            capacity: threads * WORKER_CAPACITY,
            ready: Condvar::new(),
            space: Condvar::new(),
            closed: AtomicBool::new(false),
            meter: Meter::default(),
            birth: Instant::now(),
        });
        let mut workers = Vec::with_capacity(threads);
        for index in 0..threads {
            let inner = Arc::clone(&inner);
            workers.push(
                std::thread::Builder::new()
                    .name(format!("grana-{}-{index}", role.name()))
                    .spawn(move || serve(&inner))
                    .expect("an executor worker starts"),
            );
        }
        Self { inner, workers }
    }

    pub fn lane(role: Role) -> &'static Executor {
        static LANES: OnceLock<[Executor; 3]> = OnceLock::new();
        let lanes = LANES.get_or_init(|| {
            let shape = Shape::tuned();
            std::array::from_fn(|index| {
                let role = Role::ALL[index];
                Executor::new(role, role.threads(shape))
            })
        });
        &lanes[role.index()]
    }

    pub fn capacity(&self) -> usize {
        self.inner.capacity
    }

    pub fn telemetry(&self) -> Telemetry {
        self.inner
            .meter
            .telemetry(self.workers.len(), self.inner.birth)
    }

    pub fn submit(
        &self,
        work: impl FnOnce(&Cancel) + Send + 'static,
    ) -> Result<Job, crate::fault::Fault> {
        self.submit_with(Priority::Immediate, work)
    }

    pub fn submit_with(
        &self,
        priority: Priority,
        work: impl FnOnce(&Cancel) + Send + 'static,
    ) -> Result<Job, crate::fault::Fault> {
        let cancel = Cancel::new();
        let mut work = Some(work);
        let mut state = self.lock()?;
        loop {
            if self.inner.closed.load(Ordering::Relaxed) {
                return Err(shut());
            }
            if state.queue.len() < self.inner.capacity {
                state.queue.push(
                    priority,
                    Task {
                        cancel: cancel.clone(),
                        work: Box::new(work.take().expect("a queued task is still held")),
                    },
                );
                self.inner.meter.arrival(state.queue.len());
                if state.idle > 0 {
                    self.inner.ready.notify_one();
                }
                return Ok(Job { cancel });
            }
            state = match self.inner.space.wait(state) {
                Ok(state) => state,
                Err(_) => {
                    crate::alert!("{}", poisoned());
                    self.inner.lock_state()
                }
            };
        }
    }

    pub fn try_submit(
        &self,
        priority: Priority,
        work: impl FnOnce(&Cancel) + Send + 'static,
    ) -> Result<Submission, crate::fault::Fault> {
        if self.inner.closed.load(Ordering::Relaxed) {
            return Err(shut());
        }
        let cancel = Cancel::new();
        let mut state = self.lock()?;
        if self.inner.closed.load(Ordering::Relaxed) {
            return Err(shut());
        }
        if state.queue.len() >= self.inner.capacity {
            return Ok(Submission::Full);
        }
        state.queue.push(
            priority,
            Task {
                cancel: cancel.clone(),
                work: Box::new(work),
            },
        );
        self.inner.meter.arrival(state.queue.len());
        if state.idle > 0 {
            self.inner.ready.notify_one();
        }
        Ok(Submission::Sent(Job { cancel }))
    }

    pub fn try_submit_batch<T, F>(
        &self,
        priority: Priority,
        items: Vec<T>,
        size: usize,
        work: F,
    ) -> Result<(Job, Vec<T>), crate::fault::Fault>
    where
        T: Send + 'static,
        F: Fn(&Cancel, T) + Send + Sync + 'static,
    {
        assert!(size > 0, "a batch task runs at least one item");
        let cancel = Cancel::new();
        if items.is_empty() {
            return Ok((Job { cancel }, Vec::new()));
        }
        if self.inner.closed.load(Ordering::Relaxed) {
            return Err(shut());
        }
        let work = Arc::new(work);
        let mut rest = items;
        let mut unsent = Vec::new();
        while !rest.is_empty() {
            let held = rest.len().min(size);
            let part = rest.drain(..held).collect::<Vec<T>>();
            let mut state = self.lock()?;
            if state.queue.len() < self.inner.capacity {
                let work = Arc::clone(&work);
                let token = cancel.clone();
                state.queue.push(
                    priority,
                    Task {
                        cancel: token,
                        work: Box::new(move |cancel| {
                            for item in part {
                                work(cancel, item);
                            }
                        }),
                    },
                );
                self.inner.meter.arrival(state.queue.len());
                if state.idle > 0 {
                    self.inner.ready.notify_one();
                }
            } else {
                unsent.extend(part);
            }
        }
        Ok((Job { cancel }, unsent))
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, crate::fault::Fault> {
        self.inner.state.lock().map_err(|_| poisoned())
    }
}

impl Drop for Executor {
    fn drop(&mut self) {
        self.inner.closed.store(true, Ordering::Relaxed);
        {
            let _held = self.inner.lock_state();
            self.inner.ready.notify_all();
            self.inner.space.notify_all();
        }
        for worker in self.workers.drain(..) {
            if worker.join().is_err() {
                crate::alert!("an executor worker panicked outside a task");
            }
        }
    }
}

fn serve(inner: &Inner) {
    while let Some(Task { cancel, work }) = take(inner) {
        let started = Instant::now();
        let outcome = crate::exec::fault::contain(move || work(&cancel));
        inner.meter.busy(started.elapsed());
        inner.meter.complete();
        if let Err(fault) = outcome {
            let detail = fault.describe("a background task");
            crate::error!(target: "grana::exec", "{detail}");
            crate::alert!("{detail}");
        }
    }
}

fn take(inner: &Inner) -> Option<Task> {
    let mut state = inner.lock_state();
    loop {
        if inner.closed.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(task) = state.queue.pop() {
            inner.space.notify_all();
            return Some(task);
        }
        state.idle += 1;
        let idled = Instant::now();
        state = match inner.ready.wait(state) {
            Ok(mut state) => {
                inner.meter.idle(idled.elapsed());
                state.idle -= 1;
                state
            }
            Err(_) => {
                crate::alert!("{}", poisoned());
                inner.meter.idle(idled.elapsed());
                inner.lock_state()
            }
        };
    }
}
