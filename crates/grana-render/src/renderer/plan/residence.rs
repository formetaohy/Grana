use std::collections::{HashMap, HashSet};

use super::super::residency::{Mode, Resolution, ViewKey, ViewState};
use super::super::signature::digest;
use super::super::view::View;
use super::super::*;
use crate::planner::{Demand, decode_plan};
use crate::schema::Versions;
use crate::window::Window;
use grana_volume::Reel;

const PREFETCH_LIMIT: usize = 1024;

const TAIL_BUCKET: u32 = crate::planner::BUCKET_COUNT as u32;

const RESTORE_BUCKET: u32 = 1;

const STARVE_FRAMES: u32 = 240;

const TAIL_BATCH: usize = 256;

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

pub(crate) struct Poll<'a> {
    pub(crate) device: &'a Device,
    pub(crate) pyramid: &'a Pyramid,
    pub(crate) planner: &'a Planner,
    pub(crate) atlas: &'a mut Atlas,
    pub(crate) time: u32,
    pub(crate) delivery: Delivery,
    pub(crate) pending: &'a HashSet<BrickRequest>,
    pub(crate) held: &'a HashSet<BrickRequest>,
}

pub(crate) struct ResidencyDemand {
    pub(crate) key: ViewKey,
    pub(crate) demand: Demand,
}

impl ResidencyDemand {
    pub(crate) fn covers(&self, key: &ViewKey) -> bool {
        self.key.same_view(key)
    }
}

pub(crate) struct Residence {
    feedback: Option<Readback>,
    frames: Vec<Option<ViewKey>>,
    words: usize,
    bytes: u64,
    epoch: u64,
    shown: Option<u32>,
    pacing: Pacing,
    style: Option<u64>,
    content: u32,
    generation: u64,
    visible: u64,
    prefetched: HashSet<BrickRequest>,
    digest: Option<u64>,
    refreshes: HashSet<BrickRequest>,
    planned: Option<ViewKey>,
    current: Option<ViewKey>,
    delivery: Delivery,
    prefetch_due: bool,
    demand: Option<ResidencyDemand>,
    missing: Missing,
    restaged: bool,
    passes: Option<Passes>,
    grids: Vec<BrickGrid>,
    kept: Option<usize>,
}

#[derive(Default)]
struct Missing {
    time: Option<u32>,
    window: Option<Window>,
    epoch: u32,
    demanded: HashMap<usize, Vec<Word>>,
    viewed: HashMap<usize, Vec<Word>>,
    wanted: HashMap<(usize, u32), Wanted>,
    tail: HashSet<(usize, u32)>,
    scanned: HashSet<usize>,
    order: Vec<BrickRequest>,
    ordered: bool,
    absent: usize,
    tail_wants: usize,
    unfetchable: HashMap<usize, usize>,
    marked: Vec<BrickRequest>,
}

#[derive(Clone, Copy, Default)]
struct Word {
    epoch: u32,
    bits: u64,
}

#[derive(Clone, Copy)]
struct Wanted {
    bucket: u32,
    request: BrickRequest,
}

impl Missing {
    fn begin(&mut self, time: Option<u32>, window: Option<Window>) {
        self.time = time;
        self.window = window;
        self.epoch = self.epoch.wrapping_add(1);
        self.demanded.clear();
        self.viewed.clear();
        self.wanted.clear();
        self.tail.clear();
        self.scanned.clear();
        self.order.clear();
        self.ordered = true;
        self.absent = 0;
        self.tail_wants = 0;
        self.unfetchable.clear();
        self.marked.clear();
    }

    fn clear(&mut self) {
        self.begin(None, None);
    }

    fn apply(&mut self, demand: &ResidencyDemand, atlas: &Atlas, pyramid: &Pyramid) {
        let key = &demand.key;
        let time = key.time;
        let window = key.window;
        let continued = self.time == Some(time) && self.window == Some(window);
        if !continued {
            self.begin(Some(time), Some(window));
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.unfetchable.clear();
        self.marked.clear();
        for level in &demand.demand.levels {
            for index in &level.indices {
                self.demands(level.level, *index);
                self.view(level.level, *index);
            }
        }
        self.gather(window, pyramid, atlas);
        for level in &demand.demand.levels {
            for (position, (index, bucket)) in level.missing.iter().enumerate() {
                if atlas.slot(time, level.level, *index as usize).is_some()
                    || atlas.is_hollow(time, level.level, *index as usize)
                {
                    self.supply(level.level, *index);
                    continue;
                }
                if atlas.is_unavailable(time, level.level, *index as usize) {
                    self.unfetchable_mark(level.level, *index);
                    self.marked.push(level.requests[position]);
                    continue;
                }
                self.want(*bucket, level.level, *index, level.requests[position]);
            }
        }
        self.prune();
    }

    fn gather(&mut self, window: Window, pyramid: &Pyramid, atlas: &Atlas) {
        let time = self.time.expect("a demand names its frame");
        for level in window.levels().filter(|level| window.pinned(*level)) {
            if !self.scanned.insert(level) {
                continue;
            }
            let grid = BrickGrid::new(pyramid.level(level).extent());
            for index in 0..grid.count() {
                if atlas.slot(time, level, index).is_some() || atlas.is_hollow(time, level, index) {
                    continue;
                }
                self.tail.insert((level, index as u32));
            }
        }
        let tail = self.tail.iter().copied().collect::<Vec<_>>();
        for (level, index) in tail {
            if atlas.is_unavailable(time, level, index as usize) {
                self.unfetchable_mark(level, index);
                continue;
            }
            self.demands(level, index);
            let grid = BrickGrid::new(pyramid.level(level).extent());
            let request = BrickRequest::new(time, level, grid.coord(index as usize));
            self.want(TAIL_BUCKET, level, index, request);
        }
    }

    fn unfetchable(&self, level: usize) -> usize {
        self.unfetchable.get(&level).copied().unwrap_or(0)
    }

    fn unfetchable_mark(&mut self, level: usize, index: u32) {
        if let Some(held) = self.wanted.remove(&(level, index)) {
            match held.bucket == TAIL_BUCKET {
                true => self.tail_wants = self.tail_wants.saturating_sub(1),
                false => self.absent = self.absent.saturating_sub(1),
            }
            self.ordered = false;
        }
        *self.unfetchable.entry(level).or_default() += 1;
    }

    fn demands(&mut self, level: usize, index: u32) {
        mark(&mut self.demanded, self.epoch, level, index);
    }

    fn demanded(&self, level: usize, index: u32) -> bool {
        holds(&self.demanded, self.epoch, level, index)
    }

    fn view(&mut self, level: usize, index: u32) {
        mark(&mut self.viewed, self.epoch, level, index);
    }

    fn viewed(&self, level: usize, index: u32) -> bool {
        holds(&self.viewed, self.epoch, level, index)
    }

    fn want(&mut self, bucket: u32, level: usize, index: u32, request: BrickRequest) {
        let tail = bucket == TAIL_BUCKET;
        let previous = match self.wanted.entry((level, index)) {
            std::collections::hash_map::Entry::Occupied(mut held) => {
                let previous = held.get().bucket;
                if previous == bucket || (tail && previous != TAIL_BUCKET) {
                    return;
                }
                held.get_mut().bucket = bucket;
                Some(previous)
            }
            std::collections::hash_map::Entry::Vacant(held) => {
                held.insert(Wanted { bucket, request });
                None
            }
        };
        match previous {
            None if tail => self.tail_wants += 1,
            None => self.absent += 1,
            Some(previous) if (previous == TAIL_BUCKET) != tail => {
                if tail {
                    self.tail_wants += 1;
                    self.absent = self.absent.saturating_sub(1);
                } else {
                    self.absent += 1;
                    self.tail_wants = self.tail_wants.saturating_sub(1);
                }
            }
            Some(_) => {}
        }
        self.ordered = false;
    }

    fn supply(&mut self, level: usize, index: u32) {
        if let Some(held) = self.wanted.remove(&(level, index)) {
            match held.bucket == TAIL_BUCKET {
                true => self.tail_wants = self.tail_wants.saturating_sub(1),
                false => self.absent = self.absent.saturating_sub(1),
            }
            self.ordered = false;
        }
        self.tail.remove(&(level, index));
    }

    fn recount(&mut self) {
        let tail = self
            .wanted
            .values()
            .filter(|held| held.bucket == TAIL_BUCKET)
            .count();
        self.tail_wants = tail;
        self.absent = self.wanted.len() - tail;
        self.ordered = false;
    }

    fn prune(&mut self) {
        let before = self.wanted.len();
        let epoch = self.epoch;
        let demanded = &self.demanded;
        self.wanted.retain(|(level, index), _| {
            let word = *index as usize / u64::BITS as usize;
            demanded.get(level).is_some_and(|words| {
                words.get(word).is_some_and(|stamp| {
                    stamp.epoch == epoch && stamp.bits & (1 << (*index % u64::BITS)) != 0
                })
            })
        });
        if self.wanted.len() == before {
            return;
        }
        self.recount();
    }

    fn requests(&mut self) -> &[BrickRequest] {
        if !self.ordered {
            let mut pairs = self
                .wanted
                .values()
                .map(|held| (held.bucket, held.request))
                .collect::<Vec<_>>();
            pairs.sort_unstable_by_key(|(bucket, request)| {
                (
                    u8::from(*bucket == TAIL_BUCKET),
                    usize::MAX - request.level,
                    *bucket,
                    request.coord.z(),
                    request.coord.y(),
                    request.coord.x(),
                )
            });
            let mut room = match self.absent == 0 {
                true => TAIL_BATCH,
                false => 0,
            };
            self.order.clear();
            self.order
                .extend(pairs.into_iter().filter_map(|(bucket, request)| {
                    if bucket != TAIL_BUCKET {
                        return Some(request);
                    }
                    if room == 0 {
                        return None;
                    }
                    room -= 1;
                    Some(request)
                }));
            debug_assert!(
                self.order.len()
                    >= self
                        .wanted
                        .values()
                        .filter(|held| held.bucket != TAIL_BUCKET)
                        .count(),
                "a demand brick is never withheld behind the tail"
            );
            self.ordered = true;
        }
        &self.order
    }
}

fn mark(mask: &mut HashMap<usize, Vec<Word>>, epoch: u32, level: usize, index: u32) {
    let word = index as usize / u64::BITS as usize;
    let words = mask.entry(level).or_default();
    let fitted = word + 1;
    if words.len() < fitted {
        words.resize(fitted, Word::default());
    }
    let stamp = &mut words[word];
    if stamp.epoch != epoch {
        *stamp = Word { epoch, bits: 0 };
    }
    stamp.bits |= 1 << (index % u64::BITS);
}

fn holds(mask: &HashMap<usize, Vec<Word>>, epoch: u32, level: usize, index: u32) -> bool {
    let word = index as usize / u64::BITS as usize;
    mask.get(&level).is_some_and(|words| {
        words.get(word).is_some_and(|stamp| {
            stamp.epoch == epoch && stamp.bits & (1 << (index % u64::BITS)) != 0
        })
    })
}

pub(crate) struct Adapt<'a> {
    pub(crate) volume: bool,
    pub(crate) pyramid: &'a Pyramid,
    pub(crate) camera: &'a Camera,
    pub(crate) region: Region,
    pub(crate) view: View,
    pub(crate) arena: &'a BrickArena,
    pub(crate) budget: usize,
    pub(crate) size: [u32; 2],
    pub(crate) time: u32,
    pub(crate) versions: Versions,
    pub(crate) assured: bool,
    pub(crate) awaits: bool,
}

pub(crate) struct Outlook {
    pub(crate) window: Window,
    pub(crate) key: ViewKey,
    pub(crate) replan: bool,
    pub(crate) settled: bool,
    pub(crate) awaiting: bool,
    pub(crate) truncated: bool,
    pub(crate) starved: bool,
    pub(crate) ready: bool,
    pub(crate) view: ViewInfo,
}

impl Residence {
    pub(crate) fn new() -> Self {
        Self {
            feedback: None,
            frames: Vec::new(),
            words: 0,
            bytes: 0,
            epoch: 0,
            shown: None,
            pacing: Pacing::default(),
            style: None,
            content: 0,
            generation: 0,
            visible: 0,
            prefetched: HashSet::new(),
            digest: None,
            refreshes: HashSet::new(),
            planned: None,
            current: None,
            delivery: Delivery::Immediate,
            prefetch_due: false,
            demand: None,
            missing: Missing::default(),
            restaged: false,
            passes: None,
            grids: Vec::new(),
            kept: None,
        }
    }

    pub(crate) fn setup(&mut self, device: &Device, slots: usize, pyramid: &Pyramid) {
        self.words = planner::plan_words(slots);
        self.bytes = (self.words * size_of::<u32>()) as u64;
        self.feedback = Some(Readback::new(
            device,
            "grana.feedback",
            self.bytes,
            planner::READBACK_SLOTS,
        ));
        self.frames = vec![None; planner::READBACK_SLOTS];
        self.grids = pyramid
            .levels()
            .iter()
            .map(|level| BrickGrid::new(level.extent()))
            .collect();
        self.epoch += 1;
        self.forget();
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.feedback.as_ref().map_or(0, Readback::bytes)
    }

    pub(crate) fn forget(&mut self) {
        self.frames.fill(None);
        self.style = None;
        self.content = 0;
        self.generation = 0;
        self.visible = 0;
        self.shown = None;
        self.pacing.restart();
        self.prefetched.clear();
        self.digest = None;
        self.refreshes.clear();
        self.planned = None;
        self.current = None;
        self.demand = None;
        self.missing.clear();
        self.restaged = false;
        self.passes = None;
        self.kept = None;
    }

    pub(crate) fn invalidate(&mut self) {
        self.content = self.content.wrapping_add(1);
        self.style = None;
        self.shown = None;
        self.pacing.restart();
        self.frames.fill(None);
        self.planned = None;
        self.current = None;
        self.demand = None;
        self.missing.clear();
        self.restaged = false;
        self.prefetched.clear();
        self.digest = None;
        self.refreshes.clear();
        self.passes = None;
        self.kept = None;
        self.bump();
    }

    pub(crate) fn bump(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    pub(crate) fn begin_export(&mut self) {
        self.passes = None;
        self.demand = None;
        self.missing.clear();
        self.restaged = false;
        self.planned = None;
        self.current = None;
        self.shown = None;
        self.pacing.restart();
        self.prefetched.clear();
        self.digest = None;
        self.refreshes.clear();
        self.frames.fill(None);
    }

    pub(crate) fn content(&self) -> u32 {
        self.content
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) fn shown(&self) -> Option<u32> {
        self.shown
    }

    pub(crate) fn mark_shown(&mut self, time: u32) {
        self.shown = Some(time);
    }

    pub(crate) fn arrival(&self, request: &BrickRequest, time: u32) -> Arrival {
        if self.refreshes.contains(request) {
            return Arrival::Demand;
        }
        let demanded = self
            .grids
            .get(request.level)
            .filter(|_| self.missing.time == Some(request.time))
            .is_some_and(|grid| {
                let counts = grid.counts();
                let coord = request.coord;
                coord.x() < counts[0]
                    && coord.y() < counts[1]
                    && coord.z() < counts[2]
                    && self
                        .missing
                        .demanded(request.level, grid.index(coord) as u32)
            });
        if demanded {
            return Arrival::Demand;
        }
        if self.prefetched.contains(request) && request.time == time {
            return Arrival::Demand;
        }
        Arrival::Superseded
    }

    fn complete(&self, key: &ViewKey) -> bool {
        let Some(demand) = self.demand.as_ref() else {
            return false;
        };
        demand.covers(key) && self.missing.absent == 0
    }

    fn view(&self, window: Window) -> ViewInfo {
        let Some(demand) = self.demand.as_ref() else {
            return ViewInfo {
                level: window.target,
                capacity: window.capacity,
                ..Default::default()
            };
        };
        let unfetchable = window
            .levels()
            .map(|level| self.missing.unfetchable(level))
            .sum::<usize>();
        ViewInfo {
            level: demand.key.window.target,
            visible: demand.demand.counts.visible,
            demand: demand.demand.counts.demand,
            resident: demand
                .demand
                .counts
                .demand
                .saturating_sub(self.missing.absent + unfetchable),
            unavailable: unfetchable,
            capacity: window.capacity,
        }
    }

    pub(crate) fn streams(&mut self) -> (&mut HashSet<BrickRequest>, &mut HashSet<BrickRequest>) {
        (&mut self.prefetched, &mut self.refreshes)
    }

    pub(crate) fn set_generation(&mut self, generation: u64) {
        self.generation = generation;
    }

    pub(crate) fn clear_prefetch(&mut self) {
        self.prefetched.clear();
    }

    pub(crate) fn refreshes(&mut self) -> &mut HashSet<BrickRequest> {
        &mut self.refreshes
    }

    pub(crate) fn discard(&mut self, requests: &[BrickRequest]) {
        for request in requests {
            self.prefetched.remove(request);
            self.refreshes.remove(request);
        }
    }

    pub(crate) fn style_outdated(&self, style: u64) -> bool {
        self.style != Some(style)
    }

    pub(crate) fn set_style(&mut self, style: u64) {
        self.style = Some(style);
    }

    pub(crate) fn stamp(&self, data: u64) -> u64 {
        digest(&[data, self.generation, u64::from(self.content)])
    }

    pub(crate) fn visible_stamp(&self, data: u64) -> u64 {
        digest(&[data, self.visible, u64::from(self.content)])
    }

    pub(crate) fn bump_visible(&mut self, bricks: u64) {
        self.visible = self.visible.wrapping_add(bricks);
    }

    pub(crate) fn is_visible(&self, request: &BrickRequest) -> bool {
        if self
            .demand
            .as_ref()
            .is_none_or(|demand| demand.demand.counts.demand == 0)
        {
            return true;
        }
        self.grids.get(request.level).is_some_and(|grid| {
            let counts = grid.counts();
            let coord = request.coord;
            coord.x() < counts[0]
                && coord.y() < counts[1]
                && coord.z() < counts[2]
                && self.missing.time == Some(request.time)
                && self.missing.viewed(request.level, grid.index(coord) as u32)
        })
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

    pub(crate) fn adapt(&mut self, adapt: Adapt<'_>) -> Outlook {
        let Adapt {
            volume,
            pyramid,
            camera,
            region,
            view,
            arena,
            budget,
            size,
            time,
            versions,
            assured,
            awaits,
        } = adapt;
        let target = volume_target(TargetView {
            pyramid,
            camera,
            height: view.height as f32,
            first: arena.first(),
            kept: self.kept,
        });
        self.kept = Some(target);
        let quantum = Resolution::of(pyramid, target, camera, size[1]);
        let window = match assured {
            true => Window::assured(pyramid, target, budget),
            false => Window::progressive(pyramid, target, budget),
        };
        let key = ViewKey::of(
            self.epoch,
            self.stamp(versions.topology()),
            Mode { assured },
            time,
            ViewState {
                camera,
                size,
                region,
                window,
                quantum,
            },
        );
        let same = self.current.is_some_and(|held| held.same_view(&key));
        if !same {
            self.pacing.restart();
        }
        self.current = Some(key);
        let replan = self.planned.as_ref() != Some(&key);
        let covered = self
            .demand
            .as_ref()
            .is_some_and(|demand| demand.covers(&key));
        let settled = !volume || self.complete(&key);
        let starved = volume && self.pacing.observe(self.missing.absent);
        let satisfied = settled && !window.truncates();
        let shown = !volume || self.shown.is_none_or(|held| held == time);
        let ready = satisfied || starved || window.truncates() || (!awaits && shown);
        let awaiting = volume && covered && !satisfied && !starved;
        let info = match covered {
            true => self.view(window),
            false => ViewInfo {
                level: window.target,
                capacity: window.capacity,
                ..Default::default()
            },
        };
        if std::env::var_os("GRANA_TRACE").is_some() {
            eprintln!(
                "adapt t{} settled {settled} starved {starved} trunc {} shown {shown} ready {ready} absent {} tail {} demand {} visible {} {window:?}",
                key.time,
                window.truncates(),
                self.missing.absent,
                self.missing.tail_wants,
                info.demand,
                info.visible,
            );
        }
        Outlook {
            window,
            key,
            replan,
            settled,
            awaiting,
            truncated: window.truncates()
                || self.demand.as_ref().is_some_and(|demand| {
                    demand.demand.counts.demand < demand.demand.counts.visible
                }),
            starved,
            ready,
            view: info,
        }
    }

    pub(crate) fn reserve(&mut self, replan: bool) -> Option<usize> {
        if replan {
            self.feedback.as_mut().and_then(Readback::reserve)
        } else {
            None
        }
    }

    pub(crate) fn stage(
        &mut self,
        encoder: &mut CommandEncoder,
        slot: usize,
        planner: &Planner,
        key: ViewKey,
    ) {
        if let Some(feedback) = self.feedback.as_ref() {
            feedback.stage(encoder, slot, 0, planner.plan.buffer(), self.bytes);
        }
        self.frames[slot] = Some(key);
        self.planned = Some(key);
        if self.demand.as_ref().is_none_or(|held| !held.covers(&key)) {
            self.demand = None;
        }
    }

    pub(crate) fn register(&mut self) {
        if let Some(feedback) = self.feedback.as_mut() {
            feedback.register();
        }
    }

    pub(crate) fn pending(&self) -> bool {
        self.feedback.as_ref().is_some_and(Readback::pending)
    }

    pub(crate) fn poll(&mut self, stage: Poll<'_>) -> Result<Option<Requests>, String> {
        let Poll {
            device,
            pyramid,
            planner,
            atlas,
            time,
            delivery,
            pending,
            held,
        } = stage;
        self.delivery = delivery;
        while let Some((key, demand)) = self.decode(device, pyramid, planner)? {
            self.accept(key, demand, atlas, pyramid);
        }
        Ok(self.emit(pyramid, atlas, time, pending, held))
    }

    fn decode(
        &mut self,
        device: &Device,
        pyramid: &Pyramid,
        planner: &Planner,
    ) -> Result<Option<(ViewKey, Demand)>, String> {
        let Self {
            feedback, frames, ..
        } = self;
        let Some(feedback) = feedback.as_mut() else {
            return Ok(None);
        };
        let decoded = feedback.take_with(device, |slot, bytes| {
            let key = frames[slot].take()?;
            let demand = decode_plan(
                bytes,
                planner.plan.capacity(),
                key.time,
                key.window,
                pyramid,
            )?;
            Some((key, demand))
        })?;
        Ok(decoded.flatten())
    }

    fn accept(&mut self, key: ViewKey, demand: Demand, atlas: &mut Atlas, pyramid: &Pyramid) {
        if key.epoch != self.epoch {
            return;
        }
        atlas.advance_holds();
        for level in &demand.levels {
            atlas.touch(key.time, level.level, level.indices.iter().copied());
        }
        let demand = ResidencyDemand { key, demand };
        self.missing.apply(&demand, atlas, pyramid);
        self.demand = Some(demand);
        let digest = key.view_digest();
        if self.digest != Some(digest) {
            self.digest = Some(digest);
            self.prefetched.clear();
        }
        self.restaged = false;
    }

    fn prefetch_budget(&self) -> usize {
        PREFETCH_LIMIT.saturating_sub(self.prefetched.len())
    }

    fn carried_left(
        &self,
        atlas: &Atlas,
        pyramid: &Pyramid,
        time: u32,
        held: &HashSet<BrickRequest>,
    ) -> bool {
        let Some(next) = Reel::new(pyramid.frame_count(), time).carried() else {
            return false;
        };
        let Some(demand) = self.demand.as_ref() else {
            return false;
        };
        let window = demand.key.window;
        window.levels().any(|level| {
            let grid = BrickGrid::new(pyramid.level(level).extent());
            window_indices(window, level, demand, pyramid)
                .iter()
                .any(|index| {
                    let request = BrickRequest::new(next, level, grid.coord(*index as usize));
                    atlas.slot(next, level, *index as usize).is_none()
                        && !atlas.is_hollow(next, level, *index as usize)
                        && !atlas.is_unavailable(next, level, *index as usize)
                        && !self.prefetched.contains(&request)
                        && !held.contains(&request)
                })
        })
    }

    fn prefetch_ready(
        &self,
        atlas: &Atlas,
        pyramid: &Pyramid,
        time: u32,
        held: &HashSet<BrickRequest>,
    ) -> bool {
        if self.delivery == Delivery::Assured || self.missing.absent != 0 {
            return false;
        }
        let Some(demand) = self.demand.as_ref() else {
            return false;
        };
        if self.current.as_ref().is_none_or(|key| !demand.covers(key)) {
            return false;
        }
        if Reel::new(pyramid.frame_count(), time).carried().is_none() {
            return false;
        }
        self.prefetch_budget() > 0 && self.carried_left(atlas, pyramid, time, held)
    }

    pub(crate) fn prefetch_pending(&self) -> bool {
        self.prefetch_due
    }

    fn observe(&mut self, reel: Reel) {
        self.prefetched.retain(|request| reel.live(request.time));
        let Some(demand) = self.demand.as_ref() else {
            return;
        };
        for level in &demand.demand.levels {
            for request in &level.requests {
                self.prefetched.remove(request);
            }
        }
    }

    fn emit(
        &mut self,
        pyramid: &Pyramid,
        atlas: &Atlas,
        time: u32,
        pending: &HashSet<BrickRequest>,
        held: &HashSet<BrickRequest>,
    ) -> Option<Requests> {
        if self
            .demand
            .as_ref()
            .is_none_or(|demand| demand.key.time != time)
        {
            self.prefetch_due = false;
            return None;
        }
        if self.restaged {
            let Self {
                demand,
                missing,
                restaged,
                ..
            } = self;
            if let Some(demand) = demand.as_ref() {
                missing.apply(demand, atlas, pyramid);
            }
            *restaged = false;
        }
        let reel = Reel::new(pyramid.frame_count(), time);
        self.observe(reel);
        self.prefetched.retain(|request| pending.contains(request));
        let prefetch = self.prefetch_ready(atlas, pyramid, time, held);
        self.prefetch_due = prefetch;
        let demand = self.demand.as_ref().expect("the demand is staged");
        let mut requests = Requests {
            time: demand.key.time,
            unavailable: self.missing.marked.clone(),
            ..Default::default()
        };
        self.refreshes.retain(|request| {
            let grid = BrickGrid::new(pyramid.level(request.level).extent());
            let index = grid.index(request.coord);
            atlas.slot(request.time, request.level, index).is_some()
        });
        let mut emitted = pending.clone();
        for request in self.refreshes.iter().copied() {
            if emitted.insert(request) {
                requests.volume.push(request);
            }
        }
        for request in self.missing.requests() {
            if emitted.insert(*request) {
                requests.volume.push(*request);
            }
        }
        if prefetch && let Some(next) = reel.carried() {
            let budget = self.prefetch_budget();
            if budget > 0 {
                let prefetch = Prefetch {
                    budget,
                    atlas,
                    time: next,
                    demand,
                    pyramid,
                    held,
                };
                let issued = prefetch_requests(&prefetch, &mut self.prefetched);
                if !issued.is_empty() {
                    requests.prefetch = issued;
                }
            }
        }
        let mut wanted = self.refreshes.iter().copied().collect::<Vec<_>>();
        wanted.extend(self.missing.requests().iter().copied());
        wanted.extend(self.prefetched.iter().copied());
        requests.wanted = wanted;
        Some(requests)
    }

    pub(crate) fn supply(&mut self, request: BrickRequest) {
        if self.missing.time != Some(request.time) {
            return;
        }
        let Some(grid) = self.grids.get(request.level) else {
            return;
        };
        self.pacing.supplied();
        self.missing
            .supply(request.level, grid.index(request.coord) as u32);
    }

    pub(crate) fn abandoned(&mut self, request: BrickRequest) {
        if self.missing.time != Some(request.time) {
            return;
        }
        let Some(grid) = self.grids.get(request.level) else {
            return;
        };
        self.missing
            .unfetchable_mark(request.level, grid.index(request.coord) as u32);
    }

    pub(crate) fn release(&mut self, pyramid: &Pyramid, time: u32, level: usize, index: usize) {
        if self.missing.time != Some(time) {
            return;
        }
        if !self.missing.demanded(level, index as u32) {
            return;
        }
        if self.missing.wanted.contains_key(&(level, index as u32)) {
            return;
        }
        let Some(demand) = self.demand.as_ref() else {
            return;
        };
        if !demand.key.window.holds(level) {
            return;
        }
        let grid = BrickGrid::new(pyramid.level(level).extent());
        let request = BrickRequest::new(time, level, grid.coord(index));
        self.missing
            .want(RESTORE_BUCKET, level, index as u32, request);
    }

    pub(crate) fn revalidate(&mut self) {
        self.restaged = true;
    }
}

struct Prefetch<'a> {
    budget: usize,
    atlas: &'a Atlas,
    time: u32,
    demand: &'a ResidencyDemand,
    pyramid: &'a Pyramid,
    held: &'a HashSet<BrickRequest>,
}

fn window_indices(
    window: Window,
    level: usize,
    demand: &ResidencyDemand,
    pyramid: &Pyramid,
) -> Vec<u32> {
    if window.pinned(level) {
        let grid = BrickGrid::new(pyramid.level(level).extent());
        (0..grid.count() as u32).collect()
    } else {
        demand
            .demand
            .level(level)
            .map(|held| held.indices.clone())
            .unwrap_or_default()
    }
}

fn prefetch_requests(
    prefetch: &Prefetch<'_>,
    issued: &mut HashSet<BrickRequest>,
) -> Vec<BrickRequest> {
    let Prefetch {
        budget,
        atlas,
        time,
        demand,
        pyramid,
        held,
    } = *prefetch;
    let window = demand.key.window;
    let mut budget = budget.min(PREFETCH_LIMIT);
    let mut requests = Vec::new();
    if budget == 0 {
        return requests;
    }
    for level in window.levels() {
        if budget == 0 {
            break;
        }
        let grid = BrickGrid::new(pyramid.level(level).extent());
        for index in window_indices(window, level, demand, pyramid) {
            if budget == 0 {
                break;
            }
            if atlas.slot(time, level, index as usize).is_some()
                || atlas.is_hollow(time, level, index as usize)
                || atlas.is_unavailable(time, level, index as usize)
            {
                continue;
            }
            let request = BrickRequest::new(time, level, grid.coord(index as usize));
            if held.contains(&request) || !issued.insert(request) {
                continue;
            }
            requests.push(request);
            budget -= 1;
        }
    }
    requests
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_that_stops_receiving_bricks_reports_itself_starved() {
        let mut pacing = Pacing::default();
        for frame in 0..STARVE_FRAMES {
            assert!(
                !pacing.observe(3),
                "frame {frame} reports a starve before its budget runs out"
            );
        }
        assert!(pacing.observe(3), "a stalled view never reports a starve");
        pacing.supplied();
        assert!(
            pacing.observe(3),
            "the starve latches until the view completes"
        );
        assert!(!pacing.observe(0), "a complete view is not starved");
        assert!(
            !pacing.observe(3),
            "a completed view restarts the stall budget"
        );
    }

    #[test]
    fn a_view_that_keeps_receiving_bricks_never_reports_a_starve() {
        let mut pacing = Pacing::default();
        for _ in 0..(STARVE_FRAMES * 4) {
            pacing.supplied();
            assert!(!pacing.observe(7), "a streaming view reports a starve");
        }
    }
}
