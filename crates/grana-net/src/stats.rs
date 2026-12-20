use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    cache_hits: u64,
    retries: u64,
    requests: u64,
}

impl Stats {
    pub fn cache_hits(self) -> u64 {
        self.cache_hits
    }

    pub fn retries(self) -> u64 {
        self.retries
    }

    pub fn requests(self) -> u64 {
        self.requests
    }
}

static CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static RETRIES: AtomicU64 = AtomicU64::new(0);
static REQUESTS: AtomicU64 = AtomicU64::new(0);

pub fn stats() -> Stats {
    Stats {
        cache_hits: CACHE_HITS.load(Ordering::Relaxed),
        retries: RETRIES.load(Ordering::Relaxed),
        requests: REQUESTS.load(Ordering::Relaxed),
    }
}

pub(crate) fn hit_cache() {
    CACHE_HITS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn retry() {
    RETRIES.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn request() {
    REQUESTS.fetch_add(1, Ordering::Relaxed);
}
