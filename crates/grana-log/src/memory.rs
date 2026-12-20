use std::alloc::{GlobalAlloc, Layout};
use std::sync::atomic::{AtomicU64, Ordering};

use mimalloc::MiMalloc;

static BACKEND: MiMalloc = MiMalloc;

static LIVE: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicU64 = AtomicU64::new(0);
static COUNT: AtomicU64 = AtomicU64::new(0);
static TOTAL: AtomicU64 = AtomicU64::new(0);

pub struct Track;

#[derive(Clone, Copy)]
pub struct Meter {
    pub bytes: u64,
    pub peak: u64,
    pub allocations: u64,
    pub allocated: u64,
}

impl Meter {
    pub fn since(self, base: Meter) -> Meter {
        Meter {
            bytes: self.bytes,
            peak: self.peak,
            allocations: self.allocations.saturating_sub(base.allocations),
            allocated: self.allocated.saturating_sub(base.allocated),
        }
    }
}

pub fn meter() -> Meter {
    Meter {
        bytes: LIVE.load(Ordering::Relaxed),
        peak: PEAK.load(Ordering::Relaxed),
        allocations: COUNT.load(Ordering::Relaxed),
        allocated: TOTAL.load(Ordering::Relaxed),
    }
}

pub fn reset_peak() {
    PEAK.store(LIVE.load(Ordering::Relaxed), Ordering::Relaxed);
}

pub fn observe_peak(bytes: u64) {
    PEAK.fetch_max(bytes, Ordering::Relaxed);
}

fn grow(bytes: u64) {
    COUNT.fetch_add(1, Ordering::Relaxed);
    TOTAL.fetch_add(bytes, Ordering::Relaxed);
    let live = LIVE.fetch_add(bytes, Ordering::Relaxed) + bytes;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

fn shrink(bytes: u64) {
    LIVE.fetch_sub(bytes, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Track {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { BACKEND.alloc(layout) };
        if !pointer.is_null() {
            grow(layout.size() as u64);
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { BACKEND.alloc_zeroed(layout) };
        if !pointer.is_null() {
            grow(layout.size() as u64);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        shrink(layout.size() as u64);
        unsafe { BACKEND.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let next = unsafe { BACKEND.realloc(pointer, layout, size) };
        if next.is_null() {
            return next;
        }
        if size > layout.size() {
            grow((size - layout.size()) as u64);
        } else if size < layout.size() {
            shrink((layout.size() - size) as u64);
        }
        next
    }
}
