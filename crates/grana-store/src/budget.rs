use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use grana_sync::Mutex;

const PARTS: u64 = 256;

pub struct Budget {
    total: AtomicU64,
    configured: AtomicBool,
}

static LEDGER: Budget = Budget {
    total: AtomicU64::new(0),
    configured: AtomicBool::new(false),
};

static METERS: [Meter; Pool::COUNT] = [
    Meter::new(0),
    Meter::new(1),
    Meter::new(2),
    Meter::new(3),
    Meter::new(4),
];

impl Budget {
    pub fn shared() -> &'static Self {
        &LEDGER
    }

    pub fn set_total(&self, bytes: u64) {
        assert!(bytes > 0, "a cache ledger holds at least one byte");
        assert!(
            !self.configured.swap(true, Ordering::Relaxed),
            "the cache ledger total is set once"
        );
        self.total.store(bytes, Ordering::Relaxed);
    }

    pub fn total(&self) -> u64 {
        let bytes = self.total.load(Ordering::Relaxed);
        assert!(
            bytes > 0,
            "the cache ledger total is set from the physical memory inventory"
        );
        bytes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pool {
    Plane,
    Decode,
    Remote,
    Readout,
    Page,
}

impl Pool {
    pub const COUNT: usize = 5;

    pub const ALL: [Self; Self::COUNT] = [
        Self::Plane,
        Self::Decode,
        Self::Remote,
        Self::Readout,
        Self::Page,
    ];

    pub fn all() -> &'static [Self] {
        &Self::ALL
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Plane => "plane",
            Self::Decode => "decode",
            Self::Remote => "remote",
            Self::Readout => "readout",
            Self::Page => "page",
        }
    }

    pub fn share(self) -> u64 {
        Budget::shared().total().saturating_mul(self.parts()) / PARTS
    }

    pub fn meter(self) -> &'static Meter {
        &METERS[self.index()]
    }

    fn index(self) -> usize {
        match self {
            Self::Plane => 0,
            Self::Decode => 1,
            Self::Remote => 2,
            Self::Readout => 3,
            Self::Page => 4,
        }
    }

    fn parts(self) -> u64 {
        match self {
            Self::Plane => 96,
            Self::Decode => 40,
            Self::Remote => 32,
            Self::Readout => 32,
            Self::Page => 4,
        }
    }
}

#[derive(Default)]
struct Counts {
    hits: AtomicU64,
    misses: AtomicU64,
    evicted: AtomicU64,
    bypassed: AtomicU64,
}

impl Counts {
    fn absorb(&self, counts: &Counts) {
        self.hits
            .fetch_add(counts.hits.load(Ordering::Relaxed), Ordering::Relaxed);
        self.misses
            .fetch_add(counts.misses.load(Ordering::Relaxed), Ordering::Relaxed);
        self.evicted
            .fetch_add(counts.evicted.load(Ordering::Relaxed), Ordering::Relaxed);
        self.bypassed
            .fetch_add(counts.bypassed.load(Ordering::Relaxed), Ordering::Relaxed);
    }
}

struct MeterState {
    retired: Counts,
    threads: Mutex<Vec<Weak<Counts>>>,
}

impl MeterState {
    const fn new() -> Self {
        Self {
            retired: Counts {
                hits: AtomicU64::new(0),
                misses: AtomicU64::new(0),
                evicted: AtomicU64::new(0),
                bypassed: AtomicU64::new(0),
            },
            threads: Mutex::new(Vec::new()),
        }
    }
}

static STATES: [MeterState; Pool::COUNT] = [
    const { MeterState::new() },
    const { MeterState::new() },
    const { MeterState::new() },
    const { MeterState::new() },
    const { MeterState::new() },
];

struct Tally {
    counts: Arc<Counts>,
    meter: usize,
}

impl Drop for Tally {
    fn drop(&mut self) {
        let state = &STATES[self.meter];
        let gone = Arc::as_ptr(&self.counts);
        state
            .threads
            .lock_or_reset(|_| {})
            .retain(|held| held.as_ptr() != gone);
        state.retired.absorb(&self.counts);
    }
}

thread_local! {
    static TALLIES: RefCell<[Option<Tally>; Pool::COUNT]> =
        const { RefCell::new([None, None, None, None, None]) };
}

fn tally(meter: usize, count: impl FnOnce(&Counts)) {
    TALLIES.with(|tallies| {
        let mut tallies = tallies.borrow_mut();
        if tallies[meter].is_none() {
            let counts = Arc::new(Counts::default());
            STATES[meter]
                .threads
                .lock_or_reset(|_| {})
                .push(Arc::downgrade(&counts));
            tallies[meter] = Some(Tally { counts, meter });
        }
        let tally = tallies[meter].as_ref().expect("a tally is registered");
        count(&tally.counts);
    });
}

pub struct Meter {
    meter: usize,
}

impl Meter {
    const fn new(meter: usize) -> Self {
        Self { meter }
    }

    pub fn hit(&self) {
        tally(self.meter, |counts| {
            counts.hits.fetch_add(1, Ordering::Relaxed);
        });
    }

    pub(crate) fn miss(&self) {
        tally(self.meter, |counts| {
            counts.misses.fetch_add(1, Ordering::Relaxed);
        });
    }

    pub fn evict(&self, bytes: u64) {
        if bytes > 0 {
            tally(self.meter, |counts| {
                counts.evicted.fetch_add(bytes, Ordering::Relaxed);
            });
        }
    }

    pub(crate) fn bypass(&self) {
        tally(self.meter, |counts| {
            counts.bypassed.fetch_add(1, Ordering::Relaxed);
        });
    }

    pub fn hits(&self) -> u64 {
        self.gather(|counts| counts.hits.load(Ordering::Relaxed))
    }

    pub fn misses(&self) -> u64 {
        self.gather(|counts| counts.misses.load(Ordering::Relaxed))
    }

    pub fn evicted(&self) -> u64 {
        self.gather(|counts| counts.evicted.load(Ordering::Relaxed))
    }

    pub fn bypassed(&self) -> u64 {
        self.gather(|counts| counts.bypassed.load(Ordering::Relaxed))
    }

    pub fn hit_rate(&self) -> f32 {
        let asked = self.hits() + self.misses();
        if asked == 0 {
            0.0
        } else {
            self.hits() as f32 / asked as f32
        }
    }

    fn gather(&self, read: impl Fn(&Counts) -> u64) -> u64 {
        let state = &STATES[self.meter];
        let mut total = read(&state.retired);
        let threads = state.threads.lock_or_reset(|_| {});
        for weak in threads.iter() {
            if let Some(counts) = weak.upgrade() {
                total = total.saturating_add(read(&counts));
            }
        }
        total
    }
}
