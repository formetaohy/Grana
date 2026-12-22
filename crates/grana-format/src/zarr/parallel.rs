use grana_base::sync::Cancel;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

const REPORT: Duration = Duration::from_millis(40);
const THREAD_FLOOR: usize = 2;
const THREAD_CEILING: usize = 8;

struct Active<'a>(&'a AtomicUsize);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(THREAD_FLOOR, |available| available.get())
        .clamp(THREAD_FLOOR, THREAD_CEILING)
}

pub(crate) fn write_each(
    count: usize,
    progress: &mut dyn FnMut(usize, usize),
    write: impl Fn(usize) -> Result<u64, String> + Sync,
) -> Result<u64, String> {
    write_each_threads(count, threads(), progress, write)
}

pub(crate) fn write_each_threads(
    count: usize,
    threads: usize,
    progress: &mut dyn FnMut(usize, usize),
    write: impl Fn(usize) -> Result<u64, String> + Sync,
) -> Result<u64, String> {
    assert!(count > 0, "a written level holds at least one chunk");
    let threads = threads.max(1).min(count);
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let bytes = AtomicU64::new(0);
    let active = AtomicUsize::new(threads);
    let stopped = Cancel::new();
    let failure = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            handles.push(scope.spawn(|| -> Result<(), String> {
                let _active = Active(&active);
                while !stopped.cancelled() {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= count {
                        break;
                    }
                    match write(index) {
                        Ok(written) => {
                            bytes.fetch_add(written, Ordering::Relaxed);
                            done.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(detail) => {
                            stopped.trigger();
                            return Err(detail);
                        }
                    }
                }
                Ok(())
            }));
        }
        loop {
            progress(done.load(Ordering::Relaxed), count);
            if active.load(Ordering::Relaxed) == 0 {
                break;
            }
            std::thread::sleep(REPORT);
        }
        let mut failure = None;
        for handle in handles {
            match handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(detail)) => {
                    if failure.is_none() {
                        failure = Some(detail);
                    }
                }
                Err(payload) => std::panic::resume_unwind(payload),
            }
        }
        failure
    });
    progress(done.load(Ordering::Relaxed), count);
    match failure {
        Some(detail) => Err(detail),
        None => Ok(bytes.load(Ordering::Relaxed)),
    }
}
