use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use grana_exec::{Executor, Priority, Role};

const TIMEOUT: Duration = Duration::from_secs(30);

fn await_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !done() {
        assert!(Instant::now() < deadline, "the executor did not progress");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn gated() -> (Executor, mpsc::Sender<()>) {
    let executor = Executor::new(Role::Read, 1);
    let (running, held) = mpsc::channel::<()>();
    let (release, gate) = mpsc::channel::<()>();
    executor
        .submit(move |_cancel| {
            let _ = running.send(());
            let _ = gate.recv();
        })
        .expect("the gate task is queued");
    held.recv_timeout(TIMEOUT)
        .expect("the gate task is running and blocks the only worker");
    (executor, release)
}

fn fill(executor: &Executor) {
    for _ in 0..executor.capacity() {
        executor
            .submit_with(Priority::Background, |_cancel| {})
            .expect("a filling task fits the queue");
    }
}

#[test]
fn batch_runs_every_item_once() {
    let executor = Executor::new(Role::Read, 2);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    let (job, unsent) = executor
        .try_submit_batch(
            Priority::Demand,
            (0..37).collect::<Vec<_>>(),
            4,
            move |_cancel, item| {
                recorded.lock().expect("the record lock is held").push(item);
            },
        )
        .expect("the batch is submitted");
    assert!(
        unsent.is_empty(),
        "an idle executor accepts every batch item"
    );
    await_until(|| seen.lock().expect("the record lock is held").len() == 37);
    let mut got = seen.lock().expect("the record lock is held").clone();
    got.sort_unstable();
    assert_eq!(got, (0..37).collect::<Vec<_>>());
    assert!(!job.cancelled(), "a fresh batch job is not cancelled");
}

#[test]
fn batch_empty_is_accepted() {
    let executor = Executor::new(Role::Read, 1);
    let (_job, unsent) = executor
        .try_submit_batch(Priority::Demand, Vec::<u32>::new(), 2, |_cancel, _item| {})
        .expect("an empty batch is submitted");
    assert!(unsent.is_empty(), "an empty batch leaves nothing unsent");
}

#[test]
fn batch_returns_unsent_items_when_the_queue_is_full() {
    let (executor, release) = gated();
    fill(&executor);
    let ran = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&ran);
    let (_job, unsent) = executor
        .try_submit_batch(
            Priority::Demand,
            (0..9).collect::<Vec<_>>(),
            3,
            move |_cancel, _item| {
                counted.fetch_add(1, Ordering::SeqCst);
            },
        )
        .expect("the batch fits the try submission");
    assert_eq!(unsent, (0..9).collect::<Vec<_>>());
    assert_eq!(
        ran.load(Ordering::SeqCst),
        0,
        "a full queue runs nothing new"
    );
    drop(release);
}

#[test]
fn batch_cancellation_reaches_every_item() {
    let (executor, release) = gated();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    let (job, unsent) = executor
        .try_submit_batch(
            Priority::Demand,
            (0..6).collect::<Vec<_>>(),
            2,
            move |cancel, item| {
                recorded
                    .lock()
                    .expect("the record lock is held")
                    .push((item, cancel.cancelled()));
            },
        )
        .expect("the batch fits the try submission");
    assert!(
        unsent.is_empty(),
        "the gated shard still accepts one small batch"
    );
    job.cancel();
    drop(release);
    await_until(|| seen.lock().expect("the record lock is held").len() == 6);
    let got = seen.lock().expect("the record lock is held").clone();
    assert!(
        got.iter().all(|(_, cancelled)| *cancelled),
        "every batch item observes the shared cancellation"
    );
}

#[test]
fn queued_work_runs_in_priority_order() {
    let (executor, release) = gated();
    let order = Arc::new(Mutex::new(Vec::new()));
    for (priority, label) in [
        (Priority::Background, "background"),
        (Priority::Immediate, "immediate"),
        (Priority::Demand, "demand"),
    ] {
        let recorded = Arc::clone(&order);
        executor
            .submit_with(priority, move |_cancel| {
                recorded
                    .lock()
                    .expect("the record lock is held")
                    .push(label);
            })
            .expect("the labelled task is queued");
    }
    drop(release);
    await_until(|| order.lock().expect("the record lock is held").len() == 3);
    let got = order.lock().expect("the record lock is held").clone();
    assert_eq!(got, ["immediate", "demand", "background"]);
}

#[test]
fn blocked_producers_and_busy_workers_never_starve_each_other() {
    let executor = Arc::new(Executor::new(Role::Read, 4));
    let completed = Arc::new(AtomicUsize::new(0));
    const PRODUCERS: usize = 4;
    const TASKS_PER_PRODUCER: usize = 3 * 1024;
    let mut producers = Vec::new();
    for _ in 0..PRODUCERS {
        let executor = Arc::clone(&executor);
        let completed = Arc::clone(&completed);
        producers.push(std::thread::spawn(move || {
            for _ in 0..TASKS_PER_PRODUCER {
                let completed = Arc::clone(&completed);
                executor
                    .submit_with(Priority::Demand, move |_cancel| {
                        completed.fetch_add(1, Ordering::Relaxed);
                    })
                    .expect("a producer task is eventually queued");
            }
        }));
    }
    for producer in producers {
        producer.join().expect("a producer finishes submitting");
    }
    let total = PRODUCERS * TASKS_PER_PRODUCER;
    await_until(|| completed.load(Ordering::Relaxed) == total);
    let telemetry = executor.telemetry();
    assert_eq!(
        telemetry.completed() as usize,
        total,
        "every queued task completes exactly once"
    );
}
