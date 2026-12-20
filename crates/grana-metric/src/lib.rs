use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};

static START: OnceLock<Instant> = OnceLock::new();
static PEAK_GPU_BYTES: AtomicU64 = AtomicU64::new(0);
static EVICTED_BYTES: AtomicU64 = AtomicU64::new(0);
static RETRIES: AtomicU64 = AtomicU64::new(0);

pub fn start() {
    let _ = START.get_or_init(Instant::now);
}

pub fn observe_gpu(bytes: u64) {
    PEAK_GPU_BYTES.fetch_max(bytes, Ordering::Relaxed);
}

pub fn retry() {
    RETRIES.fetch_add(1, Ordering::Relaxed);
}

pub fn observe_evicted(bytes: u64) {
    EVICTED_BYTES.fetch_add(bytes, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metrics {
    elapsed_ms: f64,
    peak_memory_bytes: u64,
    peak_gpu_bytes: u64,
    cache_hits: u64,
    retries: u64,
    #[serde(default)]
    evicted_bytes: u64,
}

impl Metrics {
    pub fn capture() -> Self {
        let started = START.get_or_init(Instant::now);
        let network = grana_net::stats();
        Self {
            elapsed_ms: started.elapsed().as_secs_f64() * 1.0e3,
            peak_memory_bytes: grana_log::memory::meter().peak,
            peak_gpu_bytes: PEAK_GPU_BYTES.load(Ordering::Relaxed),
            cache_hits: network.cache_hits(),
            retries: network
                .retries()
                .saturating_add(RETRIES.load(Ordering::Relaxed)),
            evicted_bytes: EVICTED_BYTES.load(Ordering::Relaxed),
        }
    }

    pub fn elapsed_ms(&self) -> f64 {
        self.elapsed_ms
    }

    pub fn peak_memory_bytes(&self) -> u64 {
        self.peak_memory_bytes
    }

    pub fn peak_gpu_bytes(&self) -> u64 {
        self.peak_gpu_bytes
    }

    pub fn cache_hits(&self) -> u64 {
        self.cache_hits
    }

    pub fn retries(&self) -> u64 {
        self.retries
    }

    pub fn evicted_bytes(&self) -> u64 {
        self.evicted_bytes
    }

    pub fn event(&self) -> String {
        format!(
            "elapsed_ms={:.1} peak_memory_bytes={} peak_gpu_bytes={} cache_hits={} retries={} evicted_bytes={}",
            self.elapsed_ms,
            self.peak_memory_bytes,
            self.peak_gpu_bytes,
            self.cache_hits,
            self.retries,
            self.evicted_bytes
        )
    }
}
