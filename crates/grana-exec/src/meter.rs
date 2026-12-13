use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Meter {
    busy: AtomicU64,
    idle: AtomicU64,
    completed: AtomicU64,
    queued: AtomicU64,
    depth: AtomicU64,
}

impl Meter {
    pub(crate) fn arrival(&self, queued: usize) {
        self.queued.fetch_add(1, Ordering::Relaxed);
        self.depth.fetch_max(queued as u64, Ordering::Relaxed);
    }

    pub(crate) fn busy(&self, span: Duration) {
        self.busy
            .fetch_add(span.as_nanos() as u64, Ordering::Relaxed);
    }

    pub(crate) fn idle(&self, span: Duration) {
        self.idle
            .fetch_add(span.as_nanos() as u64, Ordering::Relaxed);
    }

    pub(crate) fn complete(&self) {
        self.completed.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn telemetry(&self, workers: usize, since: Instant) -> Telemetry {
        let span = since.elapsed();
        let capacity = span.as_nanos() as u64 * workers as u64;
        let busy = self.busy.load(Ordering::Relaxed);
        let idle = self.idle.load(Ordering::Relaxed);
        let measured = busy.saturating_add(idle);
        let utilization = match measured {
            0 => 0.0,
            accounted => busy as f32 / accounted as f32,
        };
        let coverage = match capacity {
            0 => 0.0,
            total => (measured as f64 / total as f64).min(1.0),
        };
        Telemetry {
            workers,
            span,
            busy,
            idle,
            utilization,
            coverage: coverage as f32,
            completed: self.completed.load(Ordering::Relaxed),
            queued: self.queued.load(Ordering::Relaxed),
            depth: self.depth.load(Ordering::Relaxed),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Telemetry {
    workers: usize,
    span: Duration,
    busy: u64,
    idle: u64,
    utilization: f32,
    coverage: f32,
    completed: u64,
    queued: u64,
    depth: u64,
}

impl Telemetry {
    pub fn workers(self) -> usize {
        self.workers
    }

    pub fn span(self) -> Duration {
        self.span
    }

    pub fn utilization(self) -> f32 {
        self.utilization
    }

    pub fn coverage(self) -> f32 {
        self.coverage
    }

    pub fn completed(self) -> u64 {
        self.completed
    }

    pub fn queued(self) -> u64 {
        self.queued
    }

    pub fn depth(self) -> u64 {
        self.depth
    }

    pub fn busy(self) -> Duration {
        Duration::from_nanos(self.busy)
    }

    pub fn idle(self) -> Duration {
        Duration::from_nanos(self.idle)
    }
}
