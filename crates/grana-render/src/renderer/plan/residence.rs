use std::collections::{HashMap, HashSet};

use super::super::residency::{Resolution, ViewKey, ViewState};
use super::super::signature::digest;
use super::super::view::View;
use super::super::*;
use crate::atlas::Standing;
use crate::schema::Versions;
use crate::window::Window;
use grana_volume::{BrickGrid, Reel, RequestSet};

const STARVE_FRAMES: u32 = 240;

const SHIFT_FRAMES: u32 = 8;

const PREFETCH_LIMIT: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arrival {
    Demand,
    Superseded,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Passes {
    layers: u64,
}

#[derive(Default)]
pub(crate) struct Pacing {
    arrivals: u32,
    stall: u32,
    starved: bool,
}

impl Pacing {
    pub(crate) fn supplied(&mut self) {
        self.arrivals = self.arrivals.saturating_add(1);
    }

    pub(crate) fn restart(&mut self) {
        self.arrivals = 0;
        self.stall = 0;
        self.starved = false;
    }

    pub(crate) fn observe(&mut self, absent: usize) -> bool {
        let progressed = std::mem::take(&mut self.arrivals) > 0;
        if absent == 0 {
            self.stall = 0;
            self.starved = false;
            return false;
        }
        if self.starved {
            return true;
        }
        if progressed {
            self.stall = 0;
            return false;
        }
        self.stall = self.stall.saturating_add(1);
        self.starved = self.stall > STARVE_FRAMES;
        self.starved
    }
}

#[derive(Default)]
struct Visible {
    ranked: Vec<u32>,
    mask: Vec<u64>,
}

fn descending(window: Window) -> impl Iterator<Item = usize> {
    window.levels_descending()
}

impl Visible {
    fn begin(&mut self, count: usize) {
        self.ranked.clear();
        let words = count.div_ceil(u64::BITS as usize);
        self.mask.clear();
        self.mask.resize(words, 0);
    }

    fn push(&mut self, index: u32) {
        let word = index as usize / u64::BITS as usize;
        let bit = 1u64 << (index % u64::BITS);
        if self.mask[word] & bit != 0 {
            return;
        }
        self.mask[word] |= bit;
        self.ranked.push(index);
    }

    fn holds(&self, index: u32) -> bool {
        let word = index as usize / u64::BITS as usize;
        self.mask
            .get(word)
            .is_some_and(|held| held & (1u64 << (index % u64::BITS)) != 0)
    }
}

fn window_for(pyramid: &Pyramid, target: usize, budget: usize) -> Window {
    Window::of(pyramid, target, budget)
}

use crate::demand::MeasuredBrick;

fn measure_into<'a>(
    scratch: &mut Vec<Vec<MeasuredBrick>>,
    measure: crate::demand::ViewMeasure<'a>,
) {
    let target = measure.target;
    let last = measure.last;
    while scratch.len() < last + 1 {
        scratch.push(Vec::new());
    }
    let measured = crate::demand::measure(&measure);
    for (offset, bricks) in measured.into_iter().enumerate() {
        scratch[target + offset] = bricks;
    }
}

fn hollow_propagated(
    grids: &[BrickGrid],
    own: &dyn Fn(usize, usize) -> bool,
    level: usize,
    index: usize,
) -> bool {
    if own(level, index) {
        return true;
    }
    let Some(fine) = level.checked_sub(1).map(|below| grids[below]) else {
        return false;
    };
    if level >= grids.len() {
        return false;
    }
    let coord = grids[level].coord(index);
    let counts = fine.counts();
    for dz in 0..2 {
        for dy in 0..2 {
            for dx in 0..2 {
                let child = grana_volume::BrickCoord::new(
                    coord.x() * 2 + dx,
                    coord.y() * 2 + dy,
                    coord.z() * 2 + dz,
                );
                if child.x() >= counts[0] || child.y() >= counts[1] || child.z() >= counts[2] {
                    continue;
                }
                if !own(level - 1, fine.index(child)) {
                    return false;
                }
            }
        }
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fitted {
    level: usize,
    fits: bool,
}

fn fitted_from(
    measured: &[Vec<MeasuredBrick>],
    target: usize,
    last: usize,
    capacity: usize,
) -> Fitted {
    let margin = grana_volume::LEVEL_MARGIN;
    let span = last + 1;
    let mut wide = vec![0usize; span];
    let mut only = vec![0usize; span];
    for level in target..=last {
        let level_f = level as f32;
        for brick in &measured[level - target] {
            if brick.hollow {
                continue;
            }
            let admitted = (brick.low - margin <= level_f) || (brick.low - margin > last as f32);
            if !admitted {
                continue;
            }
            only[level] += 1;
            if brick.high + margin >= level_f {
                wide[level] += 1;
            }
        }
    }
    let mut suffix = 0usize;
    let mut demand = vec![0usize; span];
    for level in (target..=last).rev() {
        demand[level] = suffix + only[level];
        suffix += wide[level];
    }
    match (target..=last).find(|&held| demand[held] <= capacity) {
        Some(level) => Fitted { level, fits: true },
        None => Fitted {
            level: last,
            fits: false,
        },
    }
}

pub(crate) struct Adapt<'a> {
    pub(crate) volume: bool,
    pub(crate) pyramid: &'a Pyramid,
    pub(crate) camera: &'a Camera,
    pub(crate) region: Region,
    pub(crate) view: View,
    pub(crate) budget: usize,
    pub(crate) size: [u32; 2],
    pub(crate) time: u32,
    pub(crate) versions: Versions,
    pub(crate) awaits: bool,
    pub(crate) level: Option<usize>,
    pub(crate) pin: Option<usize>,
    pub(crate) first: usize,
    pub(crate) atlas: &'a Atlas,
}

pub(crate) struct Outlook {
    pub(crate) window: Window,
    pub(crate) arrived: bool,
    pub(crate) settled: bool,
    pub(crate) awaiting: bool,
    pub(crate) truncated: bool,
    pub(crate) starved: bool,
    pub(crate) ready: bool,
    pub(crate) view: ViewInfo,
}

pub(crate) struct Poll<'a> {
    pub(crate) atlas: &'a mut Atlas,
    pub(crate) pyramid: &'a Pyramid,
    pub(crate) delivery: Delivery,
    pub(crate) pending: &'a RequestSet,
    pub(crate) held: &'a RequestSet,
}

#[derive(Clone, Copy, PartialEq)]
struct PollKey {
    time: u32,
    window: Window,
    sharing: usize,
    prefetch: bool,
    generation: u64,
    atlas: u64,
    journal: u64,
    revision: u64,
    pending: u64,
    held: u64,
    refreshes: u64,
    prefetched: u64,
}

struct Replayed {
    requests: Arc<Requests>,
    inserted: Arc<[BrickRequest]>,
    absent: usize,
    unfetchable: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Resident(u32),
    Hollow,
    Absent,
    Unfetchable,
}

fn bit_set(words: &mut [u64], index: usize) {
    let word = index / u64::BITS as usize;
    if word < words.len() {
        words[word] |= 1u64 << (index % u64::BITS as usize);
    }
}

fn bit_clear(words: &mut [u64], index: usize) {
    let word = index / u64::BITS as usize;
    if word < words.len() {
        words[word] &= !(1u64 << (index % u64::BITS as usize));
    }
}

fn bit_holds(words: &[u64], index: usize) -> bool {
    words
        .get(index / u64::BITS as usize)
        .is_some_and(|word| word & (1u64 << (index % u64::BITS as usize)) != 0)
}

impl Replayed {
    fn finished(&self) -> Option<Arc<Requests>> {
        let requests = &self.requests;
        if requests.volume.is_empty()
            && requests.prefetch.is_empty()
            && requests.unavailable.is_empty()
            && requests.wanted.is_empty()
        {
            return None;
        }
        Some(Arc::clone(&self.requests))
    }
}

#[derive(Default)]
pub(crate) struct SlotPlan {
    visible: Vec<Visible>,
    absent_bits: Vec<Vec<u64>>,
    unfetch_bits: Vec<Vec<u64>>,
    resident_slots: Vec<u32>,
    slot_pos: Vec<u32>,
    mirrors_stale: bool,
    window: Option<Window>,
    shift: Option<(usize, u32)>,
    key: Option<ViewKey>,
    time: Option<u32>,
    shown: Option<u32>,
    absent: usize,
    unfetchable: usize,
    visible_total: usize,
    paced: Pacing,
    planned: bool,
    verified: bool,
    hollow_fitted: u64,
    fitted: Option<Fitted>,
    plan: Vec<BrickRequest>,
    replayed: Option<(PollKey, Replayed)>,
}

impl SlotPlan {
    fn sized(levels: usize) -> Self {
        Self {
            visible: (0..levels).map(|_| Visible::default()).collect(),
            absent_bits: (0..levels).map(|_| Vec::new()).collect(),
            unfetch_bits: (0..levels).map(|_| Vec::new()).collect(),
            ..Self::default()
        }
    }

    fn incomplete(&self) -> bool {
        self.planned && (!self.verified || self.absent > 0)
    }

    fn demanded(&self, level: usize, index: usize) -> bool {
        self.visible
            .get(level)
            .is_some_and(|held| held.holds(index as u32))
    }
}

pub(crate) struct Residence {
    grids: Vec<BrickGrid>,
    measured: Vec<Vec<MeasuredBrick>>,
    failed: HashSet<BrickRequest>,
    epoch: u64,
    content: u32,
    generation: u64,
    style: Option<u64>,
    passes: Option<Passes>,
    refreshes: RequestSet,
    prefetched: RequestSet,
    revision: u64,
    active: SlotPlan,
    saved: HashMap<SlotId, SlotPlan>,
    active_slot: Option<SlotId>,
    plans: u64,
    prefetch_issued: u64,
    prefetch_hits: u64,
    prefetch_ready: HashSet<BrickRequest>,
    seen_volume: HashSet<BrickRequest>,
    seen_prefetch: HashSet<BrickRequest>,
    seen_unavailable: HashSet<BrickRequest>,
    seen_wanted: HashSet<BrickRequest>,
}

impl std::ops::Deref for Residence {
    type Target = SlotPlan;

    fn deref(&self) -> &SlotPlan {
        &self.active
    }
}

impl std::ops::DerefMut for Residence {
    fn deref_mut(&mut self) -> &mut SlotPlan {
        &mut self.active
    }
}

impl Residence {
    pub(crate) fn new() -> Self {
        Self {
            grids: Vec::new(),
            measured: Vec::new(),
            failed: HashSet::new(),
            epoch: 0,
            content: 0,
            generation: 0,
            style: None,
            passes: None,
            refreshes: RequestSet::new(),
            prefetched: RequestSet::new(),
            revision: 0,
            active: SlotPlan::default(),
            saved: HashMap::new(),
            active_slot: None,
            plans: 0,
            prefetch_issued: 0,
            prefetch_hits: 0,
            prefetch_ready: HashSet::new(),
            seen_volume: HashSet::new(),
            seen_prefetch: HashSet::new(),
            seen_unavailable: HashSet::new(),
            seen_wanted: HashSet::new(),
        }
    }

    fn slots(&self) -> Vec<SlotId> {
        let mut slots = self.saved.keys().copied().collect::<Vec<SlotId>>();
        if let Some(active) = self.active_slot {
            slots.push(active);
        }
        slots.sort_unstable();
        slots.dedup();
        slots
    }

    fn activate(&mut self, slot: SlotId) {
        if self.active_slot == Some(slot) {
            return;
        }
        let incoming = self
            .saved
            .remove(&slot)
            .unwrap_or_else(|| SlotPlan::sized(self.grids.len()));
        let outgoing = std::mem::replace(&mut self.active, incoming);
        if let Some(old) = self.active_slot {
            self.saved.insert(old, outgoing);
        }
        self.active_slot = Some(slot);
    }

    pub(crate) fn drop_slot(&mut self, slot: SlotId) {
        self.saved.remove(&slot);
        if self.active_slot == Some(slot) {
            self.active_slot = None;
            self.active = SlotPlan::sized(self.grids.len());
        }
    }

    fn mark_mirrors_stale(&mut self) {
        self.active.mirrors_stale = true;
        for plan in self.saved.values_mut() {
            plan.mirrors_stale = true;
        }
    }

    pub(crate) fn setup(&mut self, pyramid: &Pyramid) {
        self.grids = pyramid
            .levels()
            .iter()
            .map(|level| BrickGrid::new(level.extent()))
            .collect();
        self.failed.clear();
        self.epoch += 1;
        self.active = SlotPlan::sized(pyramid.level_count());
        self.saved.clear();
        self.active_slot = None;
        self.forget();
    }

    pub(crate) fn forget(&mut self) {
        self.saved.clear();
        self.active_slot = None;
        self.replayed = None;
        self.revision = self.revision.wrapping_add(1);
        self.style = None;
        self.content = self.content.wrapping_add(1);
        self.generation = self.generation.wrapping_add(1);
        self.shown = None;
        self.paced.restart();
        self.refreshes.clear();
        self.prefetched.clear();
        self.prefetch_ready.clear();
        self.key = None;
        self.time = None;
        self.planned = false;
        self.shift = None;
        self.clear_mirrors();
        for held in &mut self.visible {
            held.begin(0);
        }
    }

    fn clear_mirrors(&mut self) {
        for words in &mut self.absent_bits {
            words.clear();
        }
        for words in &mut self.unfetch_bits {
            words.clear();
        }
        self.resident_slots.clear();
        self.slot_pos.fill(u32::MAX);
        self.mirrors_stale = false;
    }

    pub(crate) fn invalidate(&mut self) {
        self.saved.clear();
        self.content = self.content.wrapping_add(1);
        self.style = None;
        self.shown = None;
        self.paced.restart();
        self.key = None;
        self.time = None;
        self.planned = false;
        self.refreshes.clear();
        self.prefetched.clear();
        self.prefetch_ready.clear();
        self.shift = None;
        self.clear_mirrors();
        for held in &mut self.visible {
            held.begin(0);
        }
        self.bump();
    }

    pub(crate) fn bump(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    pub(crate) fn begin_export(&mut self) {
        self.activate(SlotId::PRIMARY);
        self.passes = None;
        self.key = None;
        self.time = None;
        self.shown = None;
        self.paced.restart();
        self.refreshes.clear();
        self.prefetched.clear();
        self.prefetch_ready.clear();
        self.planned = false;
    }

    pub(crate) fn content(&self) -> u32 {
        self.content
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn shown(&self) -> Option<u32> {
        self.shown
    }

    pub(crate) fn mark_shown(&mut self, time: u32) {
        self.shown = Some(time);
    }

    fn covers(&self, time: u32) -> bool {
        self.saved
            .values()
            .chain(std::iter::once(&self.active))
            .any(|plan| plan.time == Some(time))
    }

    pub(crate) fn arrival(&self, request: &BrickRequest) -> Arrival {
        if self.refreshes.contains(request) || self.prefetched.contains(request) {
            return Arrival::Demand;
        }
        if !self.covers(request.time) {
            return Arrival::Superseded;
        }
        let demanded = self
            .saved
            .values()
            .chain(std::iter::once(&self.active))
            .filter(|plan| plan.time == Some(request.time))
            .any(|plan| {
                self.grids
                    .get(request.level)
                    .is_some_and(|grid| plan.demanded(request.level, grid.index(request.coord)))
            });
        match demanded {
            true => Arrival::Demand,
            false => Arrival::Superseded,
        }
    }

    fn view(&self, window: Window) -> ViewInfo {
        let demand = self
            .visible
            .iter()
            .map(|held| held.ranked.len())
            .sum::<usize>();
        ViewInfo {
            level: window.target,
            visible: self.visible_total,
            demand,
            resident: demand.saturating_sub(self.absent + self.unfetchable),
            unavailable: self.unfetchable,
            capacity: window.capacity,
        }
    }

    pub(crate) fn pins(&self) -> Vec<(u32, usize)> {
        let mut pins = Vec::new();
        let mut floor = usize::MAX;
        for plan in self.saved.values().chain(std::iter::once(&self.active)) {
            let (Some(time), Some(window)) = (plan.time, plan.window) else {
                continue;
            };
            if plan.planned {
                pins.push((time, window.pin));
                floor = floor.min(window.pin);
            }
        }
        if floor != usize::MAX {
            let mut times = self
                .prefetched
                .iter()
                .map(|request| request.time)
                .collect::<Vec<_>>();
            times.sort_unstable();
            times.dedup();
            for time in times {
                pins.push((time, floor));
            }
        }
        pins
    }

    pub(crate) fn streams(&mut self) -> (&mut RequestSet, &mut RequestSet) {
        (&mut self.prefetched, &mut self.refreshes)
    }

    pub(crate) fn set_generation(&mut self, generation: u64) {
        self.generation = generation;
    }

    pub(crate) fn clear_prefetch(&mut self) {
        self.prefetched.clear();
        self.prefetch_ready.clear();
    }

    pub(crate) fn plans(&self) -> u64 {
        self.plans
    }

    pub(crate) fn prefetch_counts(&self) -> (u64, u64) {
        (self.prefetch_issued, self.prefetch_hits)
    }

    pub(crate) fn prefetch_arrived(&mut self, requests: Vec<BrickRequest>) {
        self.prefetch_ready.extend(requests);
    }

    pub(crate) fn refreshes(&mut self) -> &mut RequestSet {
        &mut self.refreshes
    }

    pub(crate) fn discard(&mut self, requests: &[BrickRequest]) {
        for request in requests {
            self.prefetched.remove(request);
            self.refreshes.remove(request);
            self.prefetch_ready.remove(request);
        }
    }

    pub(crate) fn style_outdated(&self, style: u64) -> bool {
        self.style != Some(style)
    }

    pub(crate) fn set_style(&mut self, style: u64) {
        self.style = Some(style);
    }

    pub(crate) fn stamp(&self, data: u64) -> u64 {
        digest(&[data, u64::from(self.content)])
    }

    pub(crate) fn passes_outdated(&self, versions: Versions) -> bool {
        self.passes
            != Some(Passes {
                layers: versions.topology(),
            })
    }

    pub(crate) fn load_passes(&mut self, versions: Versions) {
        self.passes = Some(Passes {
            layers: versions.topology(),
        });
    }

    fn gather(
        &mut self,
        adapt: &Adapt<'_>,
        window: Window,
        measured: (&[Vec<MeasuredBrick>], usize),
    ) {
        let Adapt {
            camera,
            time,
            atlas,
            ..
        } = *adapt;
        self.revision = self.revision.wrapping_add(1);
        let (levels, base) = measured;
        let eye = camera.eye();
        for held in &mut self.visible {
            held.begin(0);
        }
        let mut total = 0usize;
        for level in descending(window) {
            let grid = self.grids[level];
            let count = grid.count();
            self.visible[level].begin(count);
            let bricks = level
                .checked_sub(base)
                .and_then(|offset| levels.get(offset))
                .expect("the measured scratch covers the window");
            let mut keyed = Vec::with_capacity(bricks.len());
            for brick in bricks {
                if brick.hollow
                    || atlas.is_hollow(time, level, brick.index as usize)
                    || !crate::demand::admitted(
                        brick,
                        level,
                        window.target,
                        window.last,
                        window.pin,
                    )
                {
                    continue;
                }
                let distance = (brick.middle - eye).length();
                keyed.push((distance.to_bits(), brick.index));
            }
            total += keyed.len();
            if keyed.is_empty() {
                continue;
            }
            keyed.sort_unstable_by_key(|(distance, _)| *distance);
            let held = &mut self.visible[level];
            for (_, index) in keyed {
                if !held.holds(index) {
                    held.push(index);
                }
            }
        }
        self.verified = false;
        self.visible_total = total;
        self.plan.clear();
        let shown_time = self.time.unwrap_or(0);
        for level in descending(window) {
            let grid = self.grids[level];
            for position in 0..self.visible[level].ranked.len() {
                let index = self.visible[level].ranked[position];
                self.plan.push(BrickRequest::new(
                    shown_time,
                    level,
                    grid.coord(index as usize),
                ));
            }
        }
        self.rebuild_mirrors(window, time, atlas);
        let mut hits = 0u64;
        let mut ready = std::mem::take(&mut self.prefetch_ready);
        ready.retain(|request| {
            let Some(grid) = self.grids.get(request.level) else {
                return false;
            };
            let index = grid.index(request.coord);
            if atlas.slot(request.time, request.level, index).is_none() {
                return false;
            }
            if request.time != time {
                return true;
            }
            if self.demanded(request.level, index) {
                hits += 1;
                false
            } else {
                true
            }
        });
        self.prefetch_ready = ready;
        self.prefetch_hits = self.prefetch_hits.wrapping_add(hits);
    }

    fn categorize(&self, atlas: &Atlas, time: u32, level: usize, index: usize) -> Category {
        match atlas.standing(time, level, index) {
            Standing::Data(slot) => Category::Resident(slot),
            Standing::Hollow => Category::Hollow,
            Standing::Absent => {
                let request = BrickRequest::new(time, level, self.grids[level].coord(index));
                if atlas.is_unavailable(time, level, index) || self.failed.contains(&request) {
                    Category::Unfetchable
                } else {
                    Category::Absent
                }
            }
        }
    }

    fn ensure_slot_pos(&mut self, capacity: usize) {
        if self.slot_pos.len() < capacity {
            self.slot_pos.resize(capacity, u32::MAX);
        }
    }

    fn remove_resident(&mut self, slot: u32) {
        let Some(position) = self
            .slot_pos
            .get(slot as usize)
            .copied()
            .filter(|held| *held != u32::MAX)
        else {
            return;
        };
        let position = position as usize;
        if position >= self.resident_slots.len() || self.resident_slots[position] != slot {
            if (slot as usize) < self.slot_pos.len() {
                self.slot_pos[slot as usize] = u32::MAX;
            }
            return;
        }
        let last = self
            .resident_slots
            .pop()
            .expect("a resident slot is listed");
        if position < self.resident_slots.len() {
            self.resident_slots[position] = last;
            if (last as usize) < self.slot_pos.len() {
                self.slot_pos[last as usize] = position as u32;
            }
        }
        if (slot as usize) < self.slot_pos.len() {
            self.slot_pos[slot as usize] = u32::MAX;
        }
    }

    fn rebuild_mirrors(&mut self, window: Window, time: u32, atlas: &Atlas) {
        self.ensure_slot_pos(atlas.slots());
        self.slot_pos.fill(u32::MAX);
        self.resident_slots.clear();
        let mut absent = 0usize;
        let mut unfetchable = 0usize;
        for level in 0..self.visible.len() {
            let words = self.grids[level].count().div_ceil(u64::BITS as usize);
            self.absent_bits[level].clear();
            self.absent_bits[level].resize(words, 0);
            self.unfetch_bits[level].clear();
            self.unfetch_bits[level].resize(words, 0);
        }
        for level in window.levels() {
            for position in 0..self.visible[level].ranked.len() {
                let index = self.visible[level].ranked[position] as usize;
                match self.categorize(atlas, time, level, index) {
                    Category::Resident(slot) => {
                        self.slot_pos[slot as usize] = self.resident_slots.len() as u32;
                        self.resident_slots.push(slot);
                    }
                    Category::Absent => {
                        absent += 1;
                        bit_set(&mut self.absent_bits[level], index);
                    }
                    Category::Unfetchable => {
                        unfetchable += 1;
                        bit_set(&mut self.unfetch_bits[level], index);
                    }
                    Category::Hollow => {}
                }
            }
        }
        self.absent = absent;
        self.unfetchable = unfetchable;
        self.mirrors_stale = false;
    }

    fn apply_journal(
        &mut self,
        entries: &[crate::atlas::Journaled],
        window: Window,
        time: u32,
        atlas: &Atlas,
    ) {
        self.ensure_slot_pos(atlas.slots());
        for entry in entries.iter().copied() {
            if entry.time != time
                || entry.level < window.target
                || entry.level > window.last
                || !self.demanded(entry.level, entry.index)
            {
                continue;
            }
            let level = entry.level;
            let index = entry.index;
            match self.categorize(atlas, time, level, index) {
                Category::Resident(slot) => {
                    bit_clear(&mut self.absent_bits[level], index);
                    bit_clear(&mut self.unfetch_bits[level], index);
                    let held = self
                        .slot_pos
                        .get(slot as usize)
                        .copied()
                        .filter(|held| *held != u32::MAX);
                    let stale = held.is_some_and(|position| {
                        self.resident_slots.get(position as usize).copied() != Some(slot)
                            || atlas.brick_of(slot)
                                != Some(crate::atlas::ResidentBrick { time, level, index })
                    });
                    if stale {
                        self.remove_resident(slot);
                    }
                    if self
                        .slot_pos
                        .get(slot as usize)
                        .is_none_or(|position| *position == u32::MAX)
                    {
                        self.slot_pos[slot as usize] = self.resident_slots.len() as u32;
                        self.resident_slots.push(slot);
                    }
                }
                Category::Hollow => {
                    bit_clear(&mut self.absent_bits[level], index);
                    bit_clear(&mut self.unfetch_bits[level], index);
                    if let Some(slot) = entry.slot {
                        self.remove_resident(slot);
                    }
                }
                Category::Absent => {
                    bit_set(&mut self.absent_bits[level], index);
                    bit_clear(&mut self.unfetch_bits[level], index);
                    if let Some(slot) = entry.slot {
                        self.remove_resident(slot);
                    }
                }
                Category::Unfetchable => {
                    bit_clear(&mut self.absent_bits[level], index);
                    bit_set(&mut self.unfetch_bits[level], index);
                    if let Some(slot) = entry.slot {
                        self.remove_resident(slot);
                    }
                }
            }
        }
        self.absent = window
            .levels()
            .map(|level| {
                self.absent_bits[level]
                    .iter()
                    .map(|word| word.count_ones() as usize)
                    .sum::<usize>()
            })
            .sum();
        self.unfetchable = window
            .levels()
            .map(|level| {
                self.unfetch_bits[level]
                    .iter()
                    .map(|word| word.count_ones() as usize)
                    .sum::<usize>()
            })
            .sum();
    }

    pub(crate) fn adapt(&mut self, slot: SlotId, adapt: Adapt<'_>) -> Outlook {
        self.activate(slot);
        let Adapt {
            volume,
            pyramid,
            camera,
            region,
            view,
            budget,
            size,
            time,
            versions,
            awaits,
            level: pinned,
            pin,
            first,
            atlas,
        } = adapt;
        let height = view.height as f32;
        let meter = grana_volume::LodMeter::new(pyramid);
        let floor = if awaits { 0 } else { first };
        let spanned = crate::planner::span(pyramid, &meter, camera, height, floor);
        let wanted = match (pin, pinned) {
            (Some(level), _) => level.min(spanned.1),
            (None, Some(floor)) => spanned.0.max(floor),
            (None, None) => spanned.0,
        };
        let last = pyramid.level_count() - 1;
        let shift = match self.shift {
            Some((level, frames)) if level == wanted => frames + 1,
            _ => 1,
        };
        self.shift = Some((wanted, shift));
        let hollow_digest = atlas.hollow_digest_at(time);
        let refit = hollow_digest != self.hollow_fitted
            && self.complete()
            && self.window.is_some_and(|window| window.target > wanted);
        let hint = match self.window {
            Some(window) if window.target != wanted && shift < SHIFT_FRAMES => window.target,
            _ => wanted,
        }
        .min(last);
        let hint = if refit { wanted.min(hint) } else { hint };
        let quantum = Resolution::of(pyramid, hint, camera, size[1]);
        let input = ViewKey::of(
            self.epoch,
            self.stamp(versions.topology()),
            time,
            ViewState {
                camera,
                size,
                region,
                window: window_for(pyramid, hint, budget),
                quantum,
            },
        );
        let changed = self.key != Some(input) || self.time != Some(time) || refit;
        let capacity = atlas.slots().min(budget);
        let mut scratch = std::mem::take(&mut self.measured);
        let mut fitted = self.fitted.unwrap_or(Fitted {
            level: hint,
            fits: true,
        });
        let window = if changed || scratch.len() <= last {
            measure_into(
                &mut scratch,
                crate::demand::ViewMeasure {
                    pyramid,
                    camera,
                    region,
                    aspect: view.aspect,
                    height,
                    target: hint,
                    last,
                    hollow: &|level, index| {
                        hollow_propagated(
                            &self.grids,
                            &|held, brick| atlas.is_hollow(time, held, brick),
                            level,
                            index,
                        )
                    },
                },
            );
            fitted = fitted_from(&scratch[hint..=last], hint, last, capacity);
            self.fitted = Some(fitted);
            self.hollow_fitted = hollow_digest;
            if std::env::var_os("GRANA_TRACE").is_some() {
                let measured = scratch[hint..=last]
                    .iter()
                    .map(|level| level.len())
                    .collect::<Vec<_>>();
                eprintln!(
                    "fit hint {hint} wanted {wanted} measured {measured:?} capacity {capacity} fitted {} fits {}",
                    fitted.level, fitted.fits,
                );
            }
            window_for(pyramid, fitted.level, capacity)
        } else {
            self.window
                .unwrap_or_else(|| window_for(pyramid, hint, capacity))
        };
        if !volume {
            self.planned = false;
        } else if changed || !self.planned {
            self.key = Some(input);
            self.time = Some(time);
            self.window = Some(window);
            self.planned = true;
            self.paced.restart();
            self.gather(&adapt, window, (&scratch[hint..=last], hint));
        } else if self.window != Some(window) {
            self.window = Some(window);
            self.gather(&adapt, window, (&scratch[hint..=last], hint));
        }
        self.measured = scratch;
        let settled = !volume || self.complete();
        let absent = self.absent;
        let starved = volume && self.paced.observe(absent);
        let truncated = window.target > wanted || !fitted.fits;
        let shown = !volume || self.shown.is_none_or(|held| held == time);
        let ready = settled || truncated || (starved && !awaits) || (!awaits && shown);
        let awaiting = volume && !settled && !starved && shown;
        let info = self.view(window);
        if std::env::var_os("GRANA_TRACE").is_some() {
            eprintln!(
                "adapt t{time} settled {settled} starved {starved} trunc {truncated} shown {shown} ready {ready} absent {} visible {} {window:?}",
                self.absent, info.visible,
            );
        }
        Outlook {
            window,
            arrived: settled || starved || truncated,
            settled,
            awaiting,
            truncated,
            starved,
            ready,
            view: info,
        }
    }

    fn complete(&self) -> bool {
        self.planned && self.verified && self.absent == 0
    }

    pub(crate) fn pending(&self) -> bool {
        self.active.incomplete()
            || self.saved.values().any(SlotPlan::incomplete)
            || (self.planned && !self.refreshes.is_empty())
    }

    fn prefetch_ready(&self, delivery: Delivery, spare: usize) -> bool {
        delivery.prefetches()
            && self.absent == 0
            && self.prefetched.len() < PREFETCH_LIMIT
            && spare > self.prefetched.len()
    }

    pub(crate) fn prefetch_pending(&self) -> bool {
        !self.prefetched.is_empty()
    }

    pub(crate) fn poll(&mut self, mut poll: Poll<'_>) -> Option<Arc<Requests>> {
        let slots = self.slots();
        if slots.len() > 1 {
            return self.poll_union(&mut poll, slots);
        }
        let slot = slots.first().copied()?;
        self.activate(slot);
        self.poll_one(&mut poll)
    }

    fn poll_union(&mut self, poll: &mut Poll<'_>, slots: Vec<SlotId>) -> Option<Arc<Requests>> {
        poll.atlas.advance_holds();
        self.refreshes
            .retain(|request| match self.grids.get(request.level) {
                Some(grid) => poll
                    .atlas
                    .slot(request.time, request.level, grid.index(request.coord))
                    .is_some(),
                None => false,
            });
        self.prefetched
            .retain(|request| poll.held.contains(request));
        let (entries, reset) = poll.atlas.take_journal();
        let sharing = slots.len().max(1);
        let mut union = Requests::default();
        self.seen_volume.clear();
        self.seen_prefetch.clear();
        self.seen_unavailable.clear();
        self.seen_wanted.clear();
        for slot in slots {
            self.activate(slot);
            let Some(time) = self.time.filter(|_| self.planned) else {
                continue;
            };
            let Some(window) = self.window else {
                continue;
            };
            if reset || self.mirrors_stale {
                self.rebuild_mirrors(window, time, poll.atlas);
            } else if !entries.is_empty() {
                self.apply_journal(&entries, window, time, poll.atlas);
            }
            for resident in &self.resident_slots {
                poll.atlas.pin_slot(*resident);
            }
            if let Some(requests) = self.replay_poll(poll, time, window, sharing) {
                for &request in &requests.volume {
                    if self.seen_volume.insert(request) {
                        union.volume.push(request);
                    }
                }
                for &request in &requests.prefetch {
                    if self.seen_prefetch.insert(request) {
                        union.prefetch.push(request);
                    }
                }
                for &request in &requests.unavailable {
                    if self.seen_unavailable.insert(request) {
                        union.unavailable.push(request);
                    }
                }
                for &request in &requests.wanted {
                    if self.seen_wanted.insert(request) {
                        union.wanted.push(request);
                    }
                }
            }
        }
        if union.volume.is_empty()
            && union.prefetch.is_empty()
            && union.unavailable.is_empty()
            && union.wanted.is_empty()
        {
            None
        } else {
            Some(Arc::new(union))
        }
    }

    fn poll_one(&mut self, poll: &mut Poll<'_>) -> Option<Arc<Requests>> {
        let time = self.time.filter(|_| self.planned)?;
        let window = self.window?;
        poll.atlas.advance_holds();
        self.refreshes
            .retain(|request| match self.grids.get(request.level) {
                Some(grid) => poll
                    .atlas
                    .slot(request.time, request.level, grid.index(request.coord))
                    .is_some(),
                None => false,
            });
        self.prefetched
            .retain(|request| poll.held.contains(request));
        let (entries, reset) = poll.atlas.take_journal();
        if reset || self.mirrors_stale {
            self.rebuild_mirrors(window, time, poll.atlas);
        } else if !entries.is_empty() {
            self.apply_journal(&entries, window, time, poll.atlas);
        }
        for &slot in &self.resident_slots {
            poll.atlas.pin_slot(slot);
        }
        self.replay_poll(poll, time, window, 1)
    }

    fn replay_poll(
        &mut self,
        poll: &mut Poll<'_>,
        time: u32,
        window: Window,
        sharing: usize,
    ) -> Option<Arc<Requests>> {
        let key = PollKey {
            time,
            window,
            sharing,
            prefetch: poll.delivery.prefetches(),
            generation: self.generation,
            atlas: poll.atlas.epoch(),
            journal: poll.atlas.journal_seq(),
            revision: self.revision,
            pending: poll.pending.digest(),
            held: poll.held.digest(),
            refreshes: self.refreshes.digest(),
            prefetched: self.prefetched.digest(),
        };
        let hit = match &self.replayed {
            Some((held_key, replayed)) if *held_key == key => Some((
                replayed.absent,
                replayed.unfetchable,
                Arc::clone(&replayed.inserted),
                replayed.finished(),
            )),
            _ => None,
        };
        if let Some((absent, unfetchable, inserted, finished)) = hit {
            self.absent = absent;
            self.unfetchable = unfetchable;
            self.verified = true;
            for request in inserted.iter() {
                self.prefetched.insert(*request);
            }
            return finished;
        }
        let replayed = self.poll_walk(poll, time, window, sharing);
        let finished = replayed.finished();
        self.replayed = Some((key, replayed));
        finished
    }

    fn poll_walk(
        &mut self,
        poll: &mut Poll<'_>,
        time: u32,
        window: Window,
        sharing: usize,
    ) -> Replayed {
        self.plans = self.plans.wrapping_add(1);
        let atlas = &mut *poll.atlas;
        let pyramid = poll.pyramid;
        let delivery = poll.delivery;
        let pending = poll.pending;
        let held = poll.held;
        let capacity = (window.capacity / sharing.max(1)).max(1);
        let mut requests = Requests::default();
        let mut inserted: Vec<BrickRequest> = Vec::new();
        let mut absent = 0usize;
        let mut unfetchable = 0usize;
        let mut entries = 0usize;
        for level in descending(window) {
            let grid = self.grids[level];
            let visible = &self.visible[level];
            let mut missing = Vec::new();
            for index in &visible.ranked {
                let index = *index as usize;
                if entries >= capacity {
                    break;
                }
                if bit_holds(&self.unfetch_bits[level], index) {
                    unfetchable += 1;
                    entries += 1;
                    requests
                        .unavailable
                        .push(BrickRequest::new(time, level, grid.coord(index)));
                    continue;
                }
                if bit_holds(&self.absent_bits[level], index) {
                    absent += 1;
                    missing.push(BrickRequest::new(time, level, grid.coord(index)));
                }
                entries += 1;
            }
            for request in missing {
                if pending.contains(&request) {
                    continue;
                }
                requests.volume.push(request);
            }
        }
        self.absent = absent;
        self.unfetchable = unfetchable;
        self.verified = true;
        for request in self.refreshes.iter().copied() {
            if !pending.contains(&request) {
                requests.volume.push(request);
            }
        }
        let mut wanted =
            Vec::with_capacity(capacity + self.refreshes.len() + self.prefetched.len());
        wanted.extend(self.refreshes.iter().copied());
        wanted.extend(self.plan.iter().take(capacity).copied());
        let spare = atlas.slots() - atlas.occupied();
        if self.prefetch_ready(delivery, spare) {
            let reel = Reel::new(pyramid.frame_count(), time);
            if let Some(next) = reel.carried()
                && next != time
            {
                let mut room = (PREFETCH_LIMIT - self.prefetched.len()).min(spare);
                for level in descending(window) {
                    let grid = self.grids[level];
                    for position in 0..self.visible[level].ranked.len() {
                        if room == 0 {
                            break;
                        }
                        let index = self.visible[level].ranked[position] as usize;
                        if atlas.slot(next, level, index).is_some()
                            || atlas.is_hollow(next, level, index)
                            || atlas.is_unavailable(next, level, index)
                        {
                            continue;
                        }
                        let request = BrickRequest::new(next, level, grid.coord(index));
                        if held.contains(&request) || !self.prefetched.insert(request) {
                            continue;
                        }
                        self.prefetch_issued = self.prefetch_issued.wrapping_add(1);
                        requests.prefetch.push(request);
                        inserted.push(request);
                        room -= 1;
                    }
                }
            }
        }
        wanted.extend(self.prefetched.iter().copied());
        requests.wanted = wanted;
        Replayed {
            requests: Arc::new(requests),
            inserted: Arc::from(inserted),
            absent,
            unfetchable,
        }
    }

    pub(crate) fn supply(&mut self, request: BrickRequest) {
        if self.covers(request.time) {
            self.paced.supplied();
        }
    }

    pub(crate) fn abandoned(&mut self, request: BrickRequest) {
        self.failed.insert(request);
        self.mark_mirrors_stale();
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn retry(&mut self, requests: &[BrickRequest]) {
        let mut retried = false;
        for request in requests {
            retried |= self.failed.remove(request);
        }
        if retried || !requests.is_empty() {
            self.mark_mirrors_stale();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub(crate) fn retry_all(&mut self) {
        self.failed.clear();
        self.mark_mirrors_stale();
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bricks(level: usize, count: usize) -> Vec<MeasuredBrick> {
        (0..count)
            .map(|index| MeasuredBrick {
                index: index as u32,
                low: level as f32,
                high: level as f32,
                middle: glam::Vec3::ZERO,
                hollow: false,
            })
            .collect()
    }

    fn hollow_bricks(level: usize, present: usize, count: usize) -> Vec<MeasuredBrick> {
        (0..count)
            .map(|index| MeasuredBrick {
                index: index as u32,
                low: level as f32,
                high: level as f32,
                middle: glam::Vec3::ZERO,
                hollow: index >= present,
            })
            .collect()
    }

    #[test]
    fn a_level_that_outgrows_capacity_is_not_admitted_alone() {
        let measured = vec![bricks(0, 64)];
        let fitted = fitted_from(&measured, 0, 0, 32);
        assert!(
            !fitted.fits,
            "the only measured level exceeds the residency and cannot claim to fit"
        );
        assert_eq!(fitted.level, 0);
    }

    #[test]
    fn a_brick_whose_children_are_all_hollow_is_hollow() {
        let grids = [
            BrickGrid::new(grana_volume::Extent::new(64, 64, 64)),
            BrickGrid::new(grana_volume::Extent::new(32, 32, 32)),
        ];
        assert_eq!(grids[0].count(), 8);
        assert_eq!(grids[1].count(), 1);
        let none = |_: usize, _: usize| false;
        assert!(
            !hollow_propagated(&grids, &none, 1, 0),
            "a parent with present children is present"
        );
        let seven = |level: usize, index: usize| level == 0 && index != 7;
        assert!(
            !hollow_propagated(&grids, &seven, 1, 0),
            "one present child keeps the parent present"
        );
        let all = |level: usize, index: usize| level == 0 && index < 8;
        assert!(
            hollow_propagated(&grids, &all, 1, 0),
            "eight hollow children leave the parent hollow"
        );
        assert!(
            !hollow_propagated(&grids, &seven, 0, 7),
            "the finest level has no children to propagate from"
        );
    }

    #[test]
    fn hollow_bricks_do_not_consume_residency() {
        let measured = vec![
            hollow_bricks(0, 8, 64),
            hollow_bricks(1, 8, 8),
            hollow_bricks(2, 1, 1),
        ];
        let fitted = fitted_from(&measured, 0, 2, 32);
        assert!(
            fitted.fits,
            "eight present bricks at the finest level fit the residency once the hollow rest is free"
        );
        assert_eq!(
            fitted.level, 0,
            "the finest level is admitted on its present bricks alone"
        );
    }

    #[test]
    fn capacity_falls_back_to_a_coarser_level_that_fits() {
        let measured = vec![bricks(0, 64), bricks(1, 8), bricks(2, 1)];
        let fitted = fitted_from(&measured, 0, 2, 32);
        assert!(fitted.fits);
        assert_eq!(
            fitted.level, 1,
            "level zero exceeds capacity, while level one fits"
        );
    }

    #[test]
    fn pending_unions_the_saved_slot_plans() {
        let mut residence = Residence::new();
        assert!(!residence.pending());
        residence.saved.insert(
            SlotId::new(1),
            SlotPlan {
                planned: true,
                verified: false,
                ..SlotPlan::default()
            },
        );
        assert!(residence.pending(), "a saved incomplete plan is pending");
        if let Some(plan) = residence.saved.get_mut(&SlotId::new(1)) {
            plan.verified = true;
        }
        assert!(
            !residence.pending(),
            "a completed saved plan is not pending"
        );
    }
}
