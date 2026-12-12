use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use grana_sync::{Cancel, Condvar, Mutex, MutexGuard};

const READ_THREADS: usize = 8;
const WRITE_THREADS: usize = 2;
const COMPUTE_CEILING: usize = 8;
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

    fn threads(self) -> usize {
        match self {
            Self::Read => READ_THREADS,
            Self::Write => WRITE_THREADS,
            Self::Compute => std::thread::available_parallelism()
                .map_or(2, |count| count.get().clamp(2, COMPUTE_CEILING)),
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

fn poisoned() -> grana_i18n::Fault {
    grana_i18n::Fault::InternalFault {
        subject: "the executor".to_string(),
        detail: "a lock was poisoned by a panicked holder".to_string(),
    }
}

fn shut() -> grana_i18n::Fault {
    grana_i18n::Fault::InternalFault {
        subject: "the executor".to_string(),
        detail: "the executor is shut down".to_string(),
    }
}

struct Inner {
    queue: Mutex<Queue>,
    capacity: usize,
    sleeper: Mutex<()>,
    ready: Condvar,
    space: Condvar,
    idle: AtomicUsize,
    closed: AtomicBool,
}

impl Inner {
    fn lock_serve(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock_or_reset(|queue| {
            let lost = queue.len();
            queue.clear();
            if lost > 0 {
                grana_log::alert!(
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
            queue: Mutex::new(Queue::default()),
            capacity: threads * WORKER_CAPACITY,
            sleeper: Mutex::new(()),
            ready: Condvar::new(),
            space: Condvar::new(),
            idle: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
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
            std::array::from_fn(|index| {
                let role = Role::ALL[index];
                Executor::new(role, role.threads())
            })
        });
        &lanes[role.index()]
    }

    pub fn capacity(&self) -> usize {
        self.inner.capacity
    }

    pub fn submit(
        &self,
        work: impl FnOnce(&Cancel) + Send + 'static,
    ) -> Result<Job, grana_i18n::Fault> {
        self.submit_with(Priority::Immediate, work)
    }

    pub fn submit_with(
        &self,
        priority: Priority,
        work: impl FnOnce(&Cancel) + Send + 'static,
    ) -> Result<Job, grana_i18n::Fault> {
        let cancel = Cancel::new();
        let mut work = Some(work);
        loop {
            if self.inner.closed.load(Ordering::Relaxed) {
                return Err(shut());
            }
            {
                let mut queue = self.lock()?;
                if self.inner.closed.load(Ordering::Relaxed) {
                    return Err(shut());
                }
                if queue.len() < self.inner.capacity {
                    queue.push(
                        priority,
                        Task {
                            cancel: cancel.clone(),
                            work: Box::new(work.take().expect("a queued task is still held")),
                        },
                    );
                    drop(queue);
                    self.wake();
                    return Ok(Job { cancel });
                }
            }
            wait_space(&self.inner);
        }
    }

    pub fn try_submit(
        &self,
        priority: Priority,
        work: impl FnOnce(&Cancel) + Send + 'static,
    ) -> Result<Submission, grana_i18n::Fault> {
        if self.inner.closed.load(Ordering::Relaxed) {
            return Err(shut());
        }
        let cancel = Cancel::new();
        let mut queue = self.lock()?;
        if self.inner.closed.load(Ordering::Relaxed) {
            return Err(shut());
        }
        if queue.len() >= self.inner.capacity {
            return Ok(Submission::Full);
        }
        queue.push(
            priority,
            Task {
                cancel: cancel.clone(),
                work: Box::new(work),
            },
        );
        drop(queue);
        self.wake();
        Ok(Submission::Sent(Job { cancel }))
    }

    pub fn try_submit_batch<T, F>(
        &self,
        priority: Priority,
        items: Vec<T>,
        size: usize,
        work: F,
    ) -> Result<(Job, Vec<T>), grana_i18n::Fault>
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
            let queued = {
                let mut queue = self.lock()?;
                if queue.len() < self.inner.capacity {
                    let work = Arc::clone(&work);
                    let token = cancel.clone();
                    queue.push(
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
                    true
                } else {
                    unsent.extend(part);
                    false
                }
            };
            if queued {
                self.wake();
            }
        }
        Ok((Job { cancel }, unsent))
    }

    fn lock(&self) -> Result<MutexGuard<'_, Queue>, grana_i18n::Fault> {
        self.inner.queue.lock().map_err(|_| poisoned())
    }

    fn wake(&self) {
        if self.inner.idle.load(Ordering::Relaxed) == 0 {
            return;
        }
        let _held = sleeper_guard(&self.inner);
        self.inner.ready.notify_all();
    }
}

fn sleeper_guard(inner: &Inner) -> MutexGuard<'_, ()> {
    match inner.sleeper.lock() {
        Ok(guard) => guard,
        Err(_) => {
            grana_log::alert!("{}", poisoned());
            inner.sleeper.lock_or_reset(|held| *held = ())
        }
    }
}

fn wait_space(inner: &Inner) {
    let held = sleeper_guard(inner);
    match inner
        .space
        .wait_timeout(held, std::time::Duration::from_millis(1))
    {
        Ok((guard, _)) => drop(guard),
        Err(_) => grana_log::alert!("{}", poisoned()),
    }
}

fn notify_space(inner: &Inner) {
    let _held = sleeper_guard(inner);
    inner.space.notify_all();
}

impl Drop for Executor {
    fn drop(&mut self) {
        self.inner.closed.store(true, Ordering::Relaxed);
        {
            let _held = sleeper_guard(&self.inner);
            self.inner.ready.notify_all();
            self.inner.space.notify_all();
        }
        for worker in self.workers.drain(..) {
            if worker.join().is_err() {
                grana_log::alert!("an executor worker panicked outside a task");
            }
        }
    }
}

fn serve(inner: &Inner) {
    while let Some(Task { cancel, work }) = take(inner) {
        if let Err(fault) = crate::fault::contain(move || work(&cancel)) {
            let detail = fault.describe("a background task");
            grana_log::error!(target: "grana::exec", "{detail}");
            grana_log::alert!("{detail}");
        }
    }
}

fn take(inner: &Inner) -> Option<Task> {
    loop {
        if inner.closed.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(task) = inner.lock_serve().pop() {
            notify_space(inner);
            return Some(task);
        }
        inner.idle.fetch_add(1, Ordering::SeqCst);
        let held = sleeper_guard(inner);
        if inner.closed.load(Ordering::Relaxed) {
            inner.idle.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        if let Some(task) = inner.lock_serve().pop() {
            inner.idle.fetch_sub(1, Ordering::SeqCst);
            drop(held);
            notify_space(inner);
            return Some(task);
        }
        match inner.ready.wait(held) {
            Ok(guard) => drop(guard),
            Err(_) => grana_log::alert!("{}", poisoned()),
        }
        inner.idle.fetch_sub(1, Ordering::SeqCst);
    }
}
