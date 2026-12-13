use std::collections::HashMap;
use std::time::{Duration, Instant};

use grana_exec::Cancel;
use grana_volume::{BrickRequest, RequestSet};

pub(crate) const MAX_IN_FLIGHT: usize = 8192;

pub(crate) const MAX_PREFETCH: usize = MAX_IN_FLIGHT / 4;

pub(crate) const DEMAND_BYTES: u64 = 256 << 20;

pub(crate) const PREFETCH_BYTES: u64 = DEMAND_BYTES / 4;

const RETRY_FLOOR: Duration = Duration::from_millis(250);

const RETRY_CEILING: Duration = Duration::from_secs(60);

const RETRY_STEPS: u32 = 8;

const RETRY_ATTEMPTS: u32 = 8;

const WINDOW_DEPTH_FACTOR: usize = 8;

fn window_floor() -> usize {
    grana_exec::Executor::lane(grana_exec::Role::Read)
        .telemetry()
        .workers()
        .saturating_mul(WINDOW_DEPTH_FACTOR)
        .max(1)
}

#[derive(Clone, Copy)]
pub(crate) enum Backoff {
    Waiting { attempts: u32, at: Instant },
    Halted,
}

impl Backoff {
    fn backoff(attempts: u32) -> Duration {
        RETRY_FLOOR
            .saturating_mul(1 << attempts.saturating_sub(1).min(RETRY_STEPS))
            .min(RETRY_CEILING)
    }

    pub(crate) fn due(&self, now: Instant) -> bool {
        matches!(self, Self::Waiting { at, .. } if *at <= now)
    }

    pub(crate) fn failed(previous: Option<Self>, now: Instant, retryable: bool) -> Self {
        let attempts = match previous {
            None => 1,
            Some(Self::Waiting { attempts, .. }) => attempts.saturating_add(1),
            Some(Self::Halted) => return Self::Halted,
        };
        if !retryable || attempts >= RETRY_ATTEMPTS {
            return Self::Halted;
        }
        Self::Waiting {
            attempts,
            at: now + Self::backoff(attempts),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    Demand,
    Prefetch,
}

impl Class {
    fn eviction_rank(self) -> usize {
        match self {
            Self::Prefetch => 1,
            Self::Demand => 0,
        }
    }

    fn submission_rank(self) -> usize {
        match self {
            Self::Demand => 0,
            Self::Prefetch => 1,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Account {
    held: usize,
    bytes: u64,
}

impl Account {
    fn holds(&self, cost: u64, ceiling: u64, limit: usize) -> bool {
        self.held < limit && self.bytes.saturating_add(cost) <= ceiling
    }

    fn add(&mut self, cost: u64) {
        self.held += 1;
        self.bytes = self.bytes.saturating_add(cost);
    }

    fn remove(&mut self, cost: u64) {
        self.held = self.held.saturating_sub(1);
        self.bytes = self.bytes.saturating_sub(cost);
    }
}

enum Phase {
    Ready,
    Reading(Cancel),
    Waiting(Instant),
    Halted,
}

impl Phase {
    fn queued(&self) -> bool {
        matches!(self, Self::Ready | Self::Reading(_))
    }

    fn eviction_rank(&self) -> usize {
        match self {
            Self::Ready => 1,
            Self::Reading(_) | Self::Waiting(_) | Self::Halted => 0,
        }
    }
}

struct Entry {
    class: Class,
    bytes: u64,
    attempts: u32,
    rank: usize,
    phase: Phase,
}

impl Entry {
    fn eviction_key(&self) -> (usize, usize, usize) {
        (
            self.class.eviction_rank(),
            self.rank,
            self.phase.eviction_rank(),
        )
    }
}

pub(crate) enum Admission {
    Admitted { evicted: usize },
    Tracked,
    Capped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Untracked,
    Waiting { prefetched: bool, first: bool },
    Halted { prefetched: bool, first: bool },
}

pub(crate) struct Feed {
    entries: HashMap<BrickRequest, Entry>,
    in_flight: RequestSet,
    demand: Account,
    prefetch: Account,
    window: usize,
    progress: usize,
}

impl Default for Feed {
    fn default() -> Self {
        Self::new()
    }
}

impl Feed {
    pub(crate) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            in_flight: RequestSet::new(),
            demand: Account::default(),
            prefetch: Account::default(),
            window: window_floor(),
            progress: 0,
        }
    }

    pub(crate) fn clear(&mut self) {
        for entry in self.entries.values() {
            if let Phase::Reading(cancel) = &entry.phase {
                cancel.trigger();
            }
        }
        self.entries.clear();
        self.in_flight.clear();
        self.demand = Account::default();
        self.prefetch = Account::default();
        self.window = window_floor();
        self.progress = 0;
    }

    pub(crate) fn retain_live(&mut self, live: impl Fn(&BrickRequest) -> bool) {
        let mut dead = Vec::new();
        for (request, entry) in &self.entries {
            if !live(request) {
                if let Phase::Reading(cancel) = &entry.phase {
                    cancel.trigger();
                }
                dead.push(*request);
            }
        }
        for request in dead {
            self.remove(&request);
        }
    }

    pub(crate) fn rekey(&mut self, positions: &HashMap<BrickRequest, usize>) {
        let mut absent = Vec::new();
        for (request, entry) in &mut self.entries {
            match positions.get(request) {
                Some(position) => entry.rank = *position,
                None => match entry.phase {
                    Phase::Ready | Phase::Reading(_) => {
                        if let Phase::Reading(cancel) = &entry.phase {
                            cancel.trigger();
                        }
                        absent.push(*request);
                    }
                    Phase::Waiting(_) | Phase::Halted => {}
                },
            }
        }
        for request in absent {
            self.remove(&request);
        }
    }

    pub(crate) fn tracked(&self, request: &BrickRequest) -> bool {
        self.entries.contains_key(request)
    }

    pub(crate) fn upgrade(&mut self, request: &BrickRequest) {
        let Some(entry) = self.entries.get_mut(request) else {
            return;
        };
        if entry.class != Class::Prefetch {
            return;
        }
        let bytes = entry.bytes;
        entry.class = Class::Demand;
        if self.in_flight.contains(request) {
            self.prefetch.remove(bytes);
            self.demand.add(bytes);
        }
    }

    pub(crate) fn occupancy(&self) -> usize {
        self.in_flight.len()
    }

    pub(crate) fn in_flight(&self) -> &RequestSet {
        &self.in_flight
    }

    pub(crate) fn window(&self) -> usize {
        self.window
    }

    pub(crate) fn admit(
        &mut self,
        request: BrickRequest,
        class: Class,
        bytes: u64,
        rank: usize,
        now: Instant,
    ) -> Admission {
        if let Some(entry) = self.entries.get(&request) {
            let due = match &entry.phase {
                Phase::Waiting(deadline) => *deadline <= now,
                Phase::Ready | Phase::Reading(_) | Phase::Halted => false,
            };
            if !due {
                return Admission::Tracked;
            }
        }
        let (ceiling, limit) = match class {
            Class::Demand => (DEMAND_BYTES, MAX_IN_FLIGHT),
            Class::Prefetch => (PREFETCH_BYTES, MAX_PREFETCH),
        };
        let candidate = (class.eviction_rank(), rank, 1);
        let mut evicted = 0;
        loop {
            let account = match class {
                Class::Demand => self.demand,
                Class::Prefetch => self.prefetch,
            };
            if account.holds(bytes, ceiling, limit) && self.in_flight.len() < self.window {
                break;
            }
            let Some(victim) = self.victim(candidate) else {
                return Admission::Capped;
            };
            self.remove(&victim);
            evicted += 1;
        }
        let attempts = self.entries.get(&request).map_or(0, |entry| entry.attempts);
        let entry = Entry {
            class,
            bytes,
            attempts,
            rank,
            phase: Phase::Ready,
        };
        self.entries.insert(request, entry);
        self.in_flight.insert(request);
        match class {
            Class::Demand => self.demand.add(bytes),
            Class::Prefetch => self.prefetch.add(bytes),
        }
        Admission::Admitted { evicted }
    }

    fn victim(&self, candidate: (usize, usize, usize)) -> Option<BrickRequest> {
        self.entries
            .iter()
            .filter(|(_, entry)| entry.phase.queued())
            .filter(|(_, entry)| entry.eviction_key() > candidate)
            .max_by_key(|(_, entry)| entry.eviction_key())
            .map(|(request, _)| *request)
    }

    pub(crate) fn ready(&self) -> Vec<(BrickRequest, Class)> {
        let mut ready = self
            .entries
            .iter()
            .filter(|(_, entry)| matches!(entry.phase, Phase::Ready))
            .map(|(request, entry)| (*request, entry.class, entry.rank))
            .collect::<Vec<_>>();
        ready.sort_by_key(|(_, class, rank)| (class.submission_rank(), *rank));
        ready
            .into_iter()
            .map(|(request, class, _)| (request, class))
            .collect()
    }

    pub(crate) fn reading(&mut self, request: &BrickRequest, cancel: Cancel) {
        let entry = self
            .entries
            .get_mut(request)
            .expect("a submitted brick is tracked by the feed");
        assert!(
            matches!(entry.phase, Phase::Ready),
            "a submitted brick waits in the ready phase"
        );
        entry.phase = Phase::Reading(cancel);
    }

    pub(crate) fn congested(&mut self) {
        self.window = (self.window / 2).max(window_floor());
        self.progress = 0;
    }

    pub(crate) fn delivered(&mut self, request: &BrickRequest) -> Option<Class> {
        let entry = self.entries.get(request)?;
        if !matches!(entry.phase, Phase::Reading(_) | Phase::Ready) {
            return None;
        }
        let class = entry.class;
        self.remove(request);
        self.progress += 1;
        if self.progress >= self.window {
            self.window = (self.window * 2).min(MAX_IN_FLIGHT);
            self.progress = 0;
        }
        Some(class)
    }

    pub(crate) fn failed(
        &mut self,
        request: &BrickRequest,
        retryable: bool,
        now: Instant,
    ) -> Failure {
        let Some(entry) = self.entries.get_mut(request) else {
            return Failure::Untracked;
        };
        if !matches!(entry.phase, Phase::Reading(_) | Phase::Ready) {
            return Failure::Untracked;
        }
        entry.attempts = entry.attempts.saturating_add(1);
        let first = entry.attempts == 1;
        let prefetched = entry.class == Class::Prefetch;
        let halted = !retryable || entry.attempts >= RETRY_ATTEMPTS;
        entry.phase = if halted {
            Phase::Halted
        } else {
            Phase::Waiting(now + Backoff::backoff(entry.attempts))
        };
        let bytes = entry.bytes;
        let class = entry.class;
        self.in_flight.remove(request);
        match class {
            Class::Demand => self.demand.remove(bytes),
            Class::Prefetch => self.prefetch.remove(bytes),
        }
        if halted {
            Failure::Halted { prefetched, first }
        } else {
            self.congested();
            Failure::Waiting { prefetched, first }
        }
    }

    pub(crate) fn due(&self, now: Instant) -> Vec<BrickRequest> {
        self.entries
            .iter()
            .filter(
                |(_, entry)| matches!(&entry.phase, Phase::Waiting(deadline) if *deadline <= now),
            )
            .map(|(request, _)| *request)
            .collect()
    }

    pub(crate) fn retry_wait(&self, now: Instant) -> Option<Duration> {
        self.entries
            .values()
            .filter_map(|entry| match &entry.phase {
                Phase::Waiting(deadline) if *deadline > now => Some(*deadline - now),
                _ => None,
            })
            .min()
    }

    fn remove(&mut self, request: &BrickRequest) {
        let Some(entry) = self.entries.remove(request) else {
            return;
        };
        if let Phase::Reading(cancel) = &entry.phase {
            cancel.trigger();
        }
        if self.in_flight.remove(request) {
            match entry.class {
                Class::Demand => self.demand.remove(entry.bytes),
                Class::Prefetch => self.prefetch.remove(entry.bytes),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_volume::BrickCoord;

    fn brick(seed: u32) -> BrickRequest {
        BrickRequest::new(0, 0, BrickCoord::new(seed, 0, 0))
    }

    fn positions(requests: &[BrickRequest]) -> HashMap<BrickRequest, usize> {
        requests
            .iter()
            .enumerate()
            .map(|(position, request)| (*request, position))
            .collect()
    }

    fn cost() -> u64 {
        1 << 20
    }

    #[test]
    fn admission_is_capped_by_the_window() {
        let now = Instant::now();
        let mut feed = Feed::new();
        for seed in 0..feed.window() as u32 {
            let request = brick(seed);
            assert!(matches!(
                feed.admit(request, Class::Demand, cost(), seed as usize, now),
                Admission::Admitted { evicted: 0 }
            ));
        }
        let overflow = brick(u32::MAX);
        assert!(matches!(
            feed.admit(overflow, Class::Demand, cost(), usize::MAX - 1, now),
            Admission::Capped
        ));
    }

    #[test]
    fn a_better_request_evicts_the_worst_tracked_request() {
        let now = Instant::now();
        let mut feed = Feed::new();
        let mut held = Vec::new();
        for seed in 0..feed.window() as u32 {
            let request = brick(seed);
            held.push(request);
            feed.admit(request, Class::Demand, cost(), seed as usize, now);
        }
        let urgent = brick(u32::MAX - 1);
        match feed.admit(urgent, Class::Demand, cost(), 0, now) {
            Admission::Admitted { evicted } => assert_eq!(evicted, 1),
            _ => panic!("an urgent request fits by evicting the worst brick"),
        }
        let worst = held[feed.window() - 1];
        assert!(!feed.tracked(&worst), "the worst brick was evicted");
        assert!(feed.tracked(&urgent), "the urgent brick was admitted");
        for earlier in &held[..feed.window() - 1] {
            assert!(
                feed.tracked(earlier),
                "better bricks survive an eviction scan"
            );
        }
    }

    #[test]
    fn delivery_doubles_the_window_after_a_full_window_of_arrivals() {
        let now = Instant::now();
        let mut feed = Feed::new();
        let floor = feed.window();
        let mut seeded = Vec::new();
        for seed in 0..floor as u32 {
            let request = brick(seed);
            feed.admit(request, Class::Demand, cost(), seed as usize, now);
            feed.reading(&request, Cancel::new());
            seeded.push(request);
        }
        for request in &seeded[..floor - 1] {
            feed.delivered(request);
        }
        assert_eq!(feed.window(), floor, "a partial window does not amplify");
        feed.delivered(&seeded[floor - 1]);
        assert_eq!(
            feed.window(),
            floor * 2,
            "a full window of arrivals doubles the window"
        );
    }

    #[test]
    fn a_retryable_failure_halves_the_window_and_backs_off() {
        let now = Instant::now();
        let mut feed = Feed::new();
        let floor = feed.window();
        let mut grown = Vec::new();
        for seed in 0..floor as u32 {
            let request = brick(seed + 100);
            feed.admit(request, Class::Demand, cost(), seed as usize, now);
            feed.reading(&request, Cancel::new());
            grown.push(request);
        }
        for request in &grown {
            feed.delivered(request);
        }
        let window = feed.window();
        assert!(window > floor, "the window grew before the failure");
        let request = brick(1);
        feed.admit(request, Class::Demand, cost(), 0, now);
        feed.reading(&request, Cancel::new());
        assert_eq!(
            feed.failed(&request, true, now),
            Failure::Waiting {
                prefetched: false,
                first: true
            }
        );
        assert_eq!(feed.window(), window / 2, "a failure halves the window");
        assert!(!feed.in_flight().contains(&request));
        assert!(matches!(
            feed.admit(request, Class::Demand, cost(), 0, now),
            Admission::Tracked
        ));
        let later = now + Backoff::backoff(1) + Duration::from_millis(1);
        assert!(matches!(
            feed.admit(request, Class::Demand, cost(), 0, later),
            Admission::Admitted { evicted: 0 }
        ));
    }

    #[test]
    fn repeated_failures_halt_the_request() {
        let mut now = Instant::now();
        let mut feed = Feed::new();
        let request = brick(2);
        let mut last = Failure::Untracked;
        for _ in 0..8 {
            assert!(matches!(
                feed.admit(request, Class::Demand, cost(), 0, now),
                Admission::Admitted { .. }
            ));
            feed.reading(&request, Cancel::new());
            last = feed.failed(&request, true, now);
            now += Duration::from_secs(61);
        }
        assert!(matches!(last, Failure::Halted { .. }));
        assert!(matches!(
            feed.admit(request, Class::Demand, cost(), 0, now),
            Admission::Tracked
        ));
    }

    #[test]
    fn absent_entries_are_withdrawn_and_cancelled() {
        let now = Instant::now();
        let mut feed = Feed::new();
        let kept = brick(3);
        let dropped = brick(4);
        feed.admit(kept, Class::Demand, cost(), 0, now);
        feed.admit(dropped, Class::Demand, cost(), 1, now);
        feed.reading(&kept, Cancel::new());
        let token = Cancel::new();
        feed.reading(&dropped, token.clone());
        feed.rekey(&positions(&[kept]));
        assert!(feed.tracked(&kept));
        assert!(!feed.tracked(&dropped));
        assert!(token.cancelled(), "a withdrawn read is cancelled");
    }

    #[test]
    fn ready_entries_submit_in_priority_order() {
        let now = Instant::now();
        let mut feed = Feed::new();
        let far = brick(10);
        let near = brick(11);
        let prefetch = brick(12);
        feed.admit(far, Class::Demand, cost(), 5, now);
        feed.admit(near, Class::Demand, cost(), 1, now);
        feed.admit(prefetch, Class::Prefetch, cost(), 0, now);
        let order = feed
            .ready()
            .into_iter()
            .map(|(request, _)| request)
            .collect::<Vec<_>>();
        assert_eq!(order, vec![near, far, prefetch]);
    }

    #[test]
    fn a_prefetch_entry_upgrades_to_demand() {
        let now = Instant::now();
        let mut feed = Feed::new();
        let request = brick(8);
        feed.admit(request, Class::Prefetch, cost(), 0, now);
        assert_eq!(feed.demand.held, 0);
        feed.upgrade(&request);
        assert_eq!(feed.prefetch.held, 0, "the prefetch account is released");
        assert_eq!(feed.demand.held, 1, "the demand account takes over");
        feed.upgrade(&request);
        assert_eq!(feed.demand.held, 1, "an upgrade is idempotent");
    }

    #[test]
    fn dead_times_are_dropped_from_every_phase() {
        let now = Instant::now();
        let mut feed = Feed::new();
        let mut timed = brick(6);
        timed.time = 7;
        feed.admit(timed, Class::Demand, cost(), 0, now);
        feed.reading(&timed, Cancel::new());
        feed.retain_live(|request| request.time == 0);
        assert!(!feed.tracked(&timed));
        assert_eq!(feed.occupancy(), 0);
    }
}
