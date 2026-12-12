use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use grana_exec::{Cancel, Executor, Fault, Job, Pipe, Role};

pub use grana_exec::Poll;

const CAPACITY: usize = 32;

pub(crate) struct Task<T> {
    events: Pipe<Result<T, Fault>>,
    job: Option<Job>,
}

impl<T: Send + 'static> Task<T> {
    pub(crate) fn spawn(
        role: Role,
        work: impl FnOnce(&Cancel, &mut dyn FnMut(T)) + Send + 'static,
    ) -> Self {
        let (sender, events) = Pipe::new(CAPACITY);
        let stopped = sender.clone();
        let job = match Executor::lane(role).submit(move |cancel| {
            let mut sink = |event: T| {
                sender.send_until(Ok(event), || cancel.cancelled());
            };
            if let Err(fault) = grana_exec::contain(|| work(cancel, &mut sink)) {
                sender.send_until(Err(fault), || cancel.cancelled());
            }
        }) {
            Ok(job) => Some(job),
            Err(fault) => {
                stopped.send(Err(Fault::named(fault.to_string())));
                None
            }
        };
        Self { events, job }
    }

    pub(crate) fn poll(&self) -> Poll<Result<T, Fault>> {
        self.events.poll()
    }

    pub(crate) fn settle(&mut self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
        loop {
            match self.events.poll() {
                Poll::Closed => break,
                Poll::Event(_) | Poll::Empty => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        }
    }
}

pub(crate) fn folded<X>(
    outcome: Poll<Result<Result<X, grana_i18n::Fault>, Fault>>,
    subject: &str,
) -> Poll<Result<X, grana_i18n::Fault>> {
    match outcome {
        Poll::Event(Ok(outcome)) => Poll::Event(outcome),
        Poll::Event(Err(fault)) => Poll::Event(Err(fault.describe(subject))),
        Poll::Empty => Poll::Empty,
        Poll::Closed => Poll::Closed,
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }
}

pub(crate) struct Progress<T> {
    task: Task<T>,
    done: Arc<AtomicUsize>,
    total: Arc<AtomicUsize>,
    stepped: Arc<AtomicBool>,
}

impl<T: Send + 'static> Progress<T> {
    pub(crate) fn spawn(
        role: Role,
        work: impl FnOnce(&Cancel, &mut dyn FnMut(usize, usize)) -> T + Send + 'static,
    ) -> Self {
        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        let stepped = Arc::new(AtomicBool::new(false));
        let (reported, counted, flagged) =
            (Arc::clone(&done), Arc::clone(&total), Arc::clone(&stepped));
        let task = Task::spawn(role, move |cancel, sink| {
            let outcome = work(cancel, &mut |done, total| {
                reported.store(done, Ordering::Relaxed);
                counted.store(total, Ordering::Relaxed);
                flagged.store(true, Ordering::Relaxed);
            });
            sink(outcome);
        });
        Self {
            task,
            done,
            total,
            stepped,
        }
    }

    pub(crate) fn poll(&mut self) -> Poll<Result<T, Fault>> {
        self.task.poll()
    }

    pub(crate) fn settle(&mut self) {
        self.task.settle();
    }

    pub(crate) fn stepped(&mut self) -> bool {
        self.stepped.swap(false, Ordering::Relaxed)
    }

    pub(crate) fn progress(&self) -> (usize, usize) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }
}
