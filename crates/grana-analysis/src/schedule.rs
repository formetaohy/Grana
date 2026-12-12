use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use grana_i18n::Fault;
use grana_sync::{Cancel, Condvar, Mutex};
use rayon::{ThreadPool, ThreadPoolBuilder};

pub(crate) const WORKER_LIMIT: usize = 16;

const POLL: Duration = Duration::from_millis(20);

fn pool() -> &'static ThreadPool {
    static POOL: OnceLock<ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        ThreadPoolBuilder::new()
            .num_threads(workers(0))
            .thread_name(|index| format!("grana-worker-{index}"))
            .build()
            .expect("the analysis worker pool starts")
    })
}

pub fn parallel<'scope, R>(body: impl FnOnce(&rayon::Scope<'scope>) -> R) -> R {
    pool().in_place_scope(body)
}

pub fn workers(requested: usize) -> usize {
    match requested {
        0 => std::thread::available_parallelism().map_or(1, |value| value.get()),
        value => value,
    }
    .clamp(1, WORKER_LIMIT)
}

pub enum Delivery<T> {
    Progress {
        unit: usize,
        done: usize,
        total: usize,
    },
    Unit {
        index: usize,
        value: T,
    },
}

pub struct Run<'a> {
    pub total: usize,
    pub workers: usize,
    pub cancel: &'a Cancel,
}

enum Message<T> {
    Unit { index: usize, value: T },
    Failed(Fault),
}

fn poisoned() -> Fault {
    Fault::InternalFault {
        subject: "the ordered scheduler".to_string(),
        detail: "the scheduler lock was poisoned by a panicked holder".to_string(),
    }
}

struct Held {
    slots: Mutex<usize>,
    ready: Condvar,
}

impl Held {
    fn new(slots: usize) -> Self {
        assert!(slots > 0, "an assembly holds at least one unit");
        Self {
            slots: Mutex::new(slots),
            ready: Condvar::new(),
        }
    }

    fn take(&self, stopped: &dyn Fn() -> bool) -> Result<bool, Fault> {
        let mut slots = self.slots.lock().map_err(|_| poisoned())?;
        while *slots == 0 {
            if stopped() {
                return Ok(false);
            }
            let (guard, _) = self
                .ready
                .wait_timeout(slots, POLL)
                .map_err(|_| poisoned())?;
            slots = guard;
        }
        *slots = slots.saturating_sub(1);
        Ok(!stopped())
    }

    fn put(&self) -> Result<(), Fault> {
        let mut slots = self.slots.lock().map_err(|_| poisoned())?;
        *slots += 1;
        drop(slots);
        self.ready.notify_all();
        Ok(())
    }

    fn wake(&self) {
        self.ready.notify_all();
    }
}

pub fn ordered<L, T>(
    run: Run<'_>,
    window: usize,
    local: impl Fn() -> L + Sync,
    work: impl Fn(&mut L, usize, &mut dyn FnMut(usize, usize)) -> Result<T, Fault> + Sync,
    deliver: impl FnMut(Delivery<T>) -> Result<(), Fault>,
    mut finish: impl FnMut(L),
) -> Result<bool, Fault>
where
    L: Send,
    T: Send,
{
    let mut states = Vec::new();
    let outcome = ordered_into(run, window, &mut states, local, work, deliver);
    for state in states {
        finish(state);
    }
    outcome
}

pub(crate) fn ordered_into<L, T>(
    run: Run<'_>,
    window: usize,
    states: &mut Vec<L>,
    local: impl Fn() -> L,
    work: impl Fn(&mut L, usize, &mut dyn FnMut(usize, usize)) -> Result<T, Fault> + Sync,
    mut deliver: impl FnMut(Delivery<T>) -> Result<(), Fault>,
) -> Result<bool, Fault>
where
    L: Send,
    T: Send,
{
    let Run {
        total,
        workers,
        cancel,
    } = run;
    if total == 0 {
        return Ok(true);
    }
    let window = window.clamp(1, total);
    let running = workers.clamp(1, total).min(window);
    let next = AtomicUsize::new(0);
    let halted = AtomicBool::new(false);
    let held = Held::new(window);
    let (results, received) = mpsc::sync_channel::<Message<T>>(window);
    let (reports, reported) = mpsc::sync_channel::<(usize, usize, usize)>(running * 4);
    states.truncate(running);
    while states.len() < running {
        states.push(local());
    }
    let (installed, failure, denied) = std::thread::scope(|scope| {
        let work = &work;
        let held = &held;
        for state in states.iter_mut() {
            let results = results.clone();
            let reports = reports.clone();
            let next = &next;
            let halted = &halted;
            scope.spawn(move || {
                let stop = || cancel.cancelled() || halted.load(Ordering::Relaxed);
                loop {
                    match held.take(&stop) {
                        Ok(true) => {}
                        Ok(false) => return,
                        Err(detail) => {
                            let _ = results.send(Message::Failed(detail));
                            return;
                        }
                    }
                    if stop() {
                        return;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= total {
                        return;
                    }
                    let mut notify = |done: usize, units: usize| {
                        let _ = reports.send((index, done, units));
                    };
                    let message = match grana_exec::contain(|| work(state, index, &mut notify)) {
                        Ok(Ok(value)) => Message::Unit { index, value },
                        Ok(Err(detail)) => Message::Failed(detail),
                        Err(fault) => Message::Failed(
                            fault.describe(&format!("unit {index} of the ordered analysis")),
                        ),
                    };
                    if results.send(message).is_err() {
                        return;
                    }
                }
            });
        }
        drop(results);
        drop(reports);
        let mut pending = BTreeMap::new();
        let mut installed = 0usize;
        let mut failure = None;
        let mut denied = None;
        'assembly: while installed < total {
            while let Ok((unit, done, units)) = reported.try_recv() {
                if let Err(detail) = deliver(Delivery::Progress {
                    unit,
                    done,
                    total: units,
                }) {
                    denied = Some(detail);
                    break 'assembly;
                }
            }
            if cancel.cancelled() {
                break;
            }
            match received.recv_timeout(POLL) {
                Ok(Message::Unit { index, value }) => {
                    pending.insert(index, value);
                    while let Some(value) = pending.remove(&installed) {
                        if let Err(detail) = deliver(Delivery::Unit {
                            index: installed,
                            value,
                        }) {
                            denied = Some(detail);
                            break 'assembly;
                        }
                        if let Err(detail) = held.put() {
                            failure = Some(detail);
                            break 'assembly;
                        }
                        installed += 1;
                    }
                }
                Ok(Message::Failed(detail)) => {
                    failure = Some(detail);
                    break;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        halted.store(true, Ordering::Relaxed);
        held.wake();
        while received.recv_timeout(POLL).is_ok() {}
        (installed, failure, denied)
    });
    if let Some(detail) = denied {
        return Err(detail);
    }
    if installed == total {
        return Ok(true);
    }
    if let Some(detail) = failure {
        return Err(detail);
    }
    if cancel.cancelled() {
        return Ok(false);
    }
    Err(Fault::InternalFault {
        subject: "the analysis scheduler".to_string(),
        detail: "a worker stopped before its unit of work was completed".to_string(),
    })
}

pub(crate) fn map<T, R>(items: &[T], workers: usize, work: impl Fn(&T) -> R + Sync) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    if items.is_empty() {
        return Vec::new();
    }
    let workers = workers.clamp(1, WORKER_LIMIT).min(items.len());
    if workers == 1 {
        return items.iter().map(&work).collect();
    }
    let chunk = items.len().div_ceil(workers);
    let mut slots = (0..items.len()).map(|_| None).collect::<Vec<_>>();
    parallel(|scope| {
        let work = &work;
        for (block, (slot, group)) in slots.chunks_mut(chunk).zip(items.chunks(chunk)).enumerate() {
            scope.spawn(move |_| {
                for (position, (target, item)) in slot.iter_mut().zip(group.iter()).enumerate() {
                    let index = block * chunk + position;
                    match grana_exec::contain(|| work(item)) {
                        Ok(value) => *target = Some(value),
                        Err(fault) => panic!(
                            "unit {index} of the parallel map panicked: {}",
                            fault.detail()
                        ),
                    }
                }
            });
        }
    });
    slots
        .into_iter()
        .map(|value| value.expect("every item is mapped"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panicking_unit_fails_ordered_delivery_after_earlier_units() {
        let cancel = grana_exec::Cancel::new();
        let mut states = Vec::new();
        let mut delivered = Vec::new();
        let outcome = ordered_into(
            Run {
                total: 8,
                workers: 1,
                cancel: &cancel,
            },
            1,
            &mut states,
            || (),
            |_, index, _| -> Result<usize, Fault> {
                if index == 1 {
                    panic!("a panicking unit");
                }
                Ok(index * 10)
            },
            |delivery| {
                if let Delivery::Unit { index, value } = delivery {
                    delivered.push((index, value));
                }
                Ok(())
            },
        );
        assert_eq!(delivered, vec![(0, 0)]);
        let Err(Fault::InternalFault { subject, detail }) = outcome else {
            panic!("a panicking unit fails the ordered delivery");
        };
        assert!(subject.contains("unit 1"), "the failing unit is named");
        assert!(
            detail.contains("a panicking unit"),
            "the panic message is preserved"
        );
    }

    #[test]
    fn a_finished_batch_delivers_every_unit_in_order() {
        let cancel = grana_exec::Cancel::new();
        let mut states = Vec::new();
        let mut delivered = Vec::new();
        let outcome = ordered_into(
            Run {
                total: 4,
                workers: 2,
                cancel: &cancel,
            },
            2,
            &mut states,
            || (),
            |_, index, _| Ok::<usize, Fault>(index * 10),
            |delivery| {
                if let Delivery::Unit { index, value } = delivery {
                    delivered.push((index, value));
                }
                Ok(())
            },
        );
        assert!(matches!(outcome, Ok(true)));
        assert_eq!(delivered, vec![(0, 0), (1, 10), (2, 20), (3, 30)]);
    }
}
