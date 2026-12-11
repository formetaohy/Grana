use std::collections::HashSet;

use super::super::residency::{Resolution, ViewKey, ViewState};
use super::super::signature::digest;
use super::super::view::View;
use super::super::*;
use crate::atlas::Standing;
use crate::schema::{Digest, Versions};
use crate::window::Window;
use grana_volume::{BrickGrid, Reel};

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

fn failed(masks: &[Vec<u64>], level: usize, index: usize) -> bool {
    let word = index / u64::BITS as usize;
    masks
        .get(level)
        .and_then(|words| words.get(word))
        .is_some_and(|held| held & (1u64 << (index % u64::BITS as usize)) != 0)
}

fn fail(masks: &mut [Vec<u64>], level: usize, index: usize, mark: bool) {
    let word = index / u64::BITS as usize;
    let Some(words) = masks.get_mut(level) else {
        return;
    };
    let fitted = word + 1;
    if words.len() < fitted {
        words.resize(fitted, 0);
    }
    let bit = 1u64 << (index % u64::BITS as usize);
    if mark {
        words[word] |= bit;
    } else {
        words[word] &= !bit;
    }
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

fn window_for(pyramid: &Pyramid, target: usize, last: usize, budget: usize) -> Window {
    Window::of(pyramid, target, last, budget)
}

struct MeasuredBrick {
    index: u32,
    low: f32,
    high: f32,
    middle: Vec3,
}

struct Reach<'a> {
    pyramid: &'a Pyramid,
    camera: &'a Camera,
    region: Region,
    aspect: f32,
    height: f32,
    meter: &'a grana_volume::LodMeter,
    target: usize,
    last: usize,
}

fn measure_levels(reach: &Reach<'_>) -> Vec<Vec<MeasuredBrick>> {
    let Reach {
        pyramid,
        camera,
        region,
        aspect,
        height,
        meter,
        target,
        last,
    } = *reach;
    let radius = 0.5 * Vec3::from(pyramid.level(0).world_extent()).length();
    let planes = crate::frame::planes(camera.view_projection(aspect, radius));
    let frustum = crate::culling::Frustum::new(planes, region);
    (target..=last)
        .map(|level| {
            let source = pyramid.level(level);
            let grid = BrickGrid::new(source.extent());
            frustum
                .gather(source)
                .into_iter()
                .map(|index| {
                    let (low, high) = crate::planner::brick_bounds(&source, grid, index as usize);
                    let (union_low, union_high, middle) =
                        crate::planner::brick_measure(meter, camera, height, low, high);
                    MeasuredBrick {
                        index,
                        low: union_low,
                        high: union_high,
                        middle,
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
}

fn fitted_from(
    measured: &[Vec<MeasuredBrick>],
    target: usize,
    last: usize,
    capacity: usize,
) -> usize {
    let mut held = target;
    loop {
        let demand = (held..=last)
            .map(|level| {
                measured[level - target]
                    .iter()
                    .filter(|brick| {
                        crate::planner::level_needed(brick.low, brick.high, (held, last), level)
                    })
                    .count()
            })
            .sum::<usize>();
        if demand <= capacity || held >= last {
            return held;
        }
        held += 1;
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
    pub(crate) time: u32,
    pub(crate) delivery: Delivery,
    pub(crate) pending: &'a HashSet<BrickRequest>,
    pub(crate) held: &'a HashSet<BrickRequest>,
}

#[derive(Clone, Copy, PartialEq)]
struct PollKey {
    time: u32,
    window: Window,
    prefetch: bool,
    generation: u64,
    atlas: u64,
    revision: u64,
    pending: u64,
    held: u64,
    refreshes: u64,
    prefetched: u64,
}

struct Replayed {
    requests: Requests,
    pinned: Vec<u32>,
    inserted: Vec<BrickRequest>,
    absent: usize,
    unfetchable: usize,
}

impl Replayed {
    fn finished(&self) -> Option<Requests> {
        let requests = &self.requests;
        if requests.volume.is_empty()
            && requests.prefetch.is_empty()
            && requests.unavailable.is_empty()
            && requests.wanted.is_empty()
        {
            return None;
        }
        Some(requests.clone())
    }
}

fn mix(set: &HashSet<BrickRequest>) -> u64 {
    let mut xor = 0u64;
    let mut sum = 0u64;
    for request in set {
        let mut value = Digest::new();
        value.mix(u64::from(request.time) | (request.level as u64) << 32);
        value.mix(u64::from(request.coord.x()) | u64::from(request.coord.y()) << 32);
        value.mix(u64::from(request.coord.z()));
        for channel in request.channels.iter() {
            value.mix(channel as u64 + 1);
        }
        let value = value.finish();
        xor ^= value;
        sum = sum.wrapping_add(value);
    }
    digest(&[xor, sum])
}

pub(crate) struct Residence {
    grids: Vec<BrickGrid>,
    visible: Vec<Visible>,
    failed: Vec<Vec<u64>>,
    window: Option<Window>,
    shift: Option<(usize, u32)>,
    key: Option<ViewKey>,
    epoch: u64,
    time: Option<u32>,
    content: u32,
    generation: u64,
    shown: Option<u32>,
    style: Option<u64>,
    passes: Option<Passes>,
    refreshes: HashSet<BrickRequest>,
    prefetched: HashSet<BrickRequest>,
    absent: usize,
    unfetchable: usize,
    visible_total: usize,
    paced: Pacing,
    planned: bool,
    verified: bool,
    plan: Vec<BrickRequest>,
    revision: u64,
    replayed: Option<(PollKey, Replayed)>,
}

impl Residence {
    pub(crate) fn new() -> Self {
        Self {
            grids: Vec::new(),
            visible: Vec::new(),
            failed: Vec::new(),
            window: None,
            shift: None,
            key: None,
            epoch: 0,
            time: None,
            content: 0,
            generation: 0,
            shown: None,
            style: None,
            passes: None,
            refreshes: HashSet::new(),
            prefetched: HashSet::new(),
            absent: 0,
            unfetchable: 0,
            visible_total: 0,
            paced: Pacing::default(),
            planned: false,
            verified: false,
            plan: Vec::new(),
            revision: 0,
            replayed: None,
        }
    }

    pub(crate) fn setup(&mut self, pyramid: &Pyramid) {
        self.grids = pyramid
            .levels()
            .iter()
            .map(|level| BrickGrid::new(level.extent()))
            .collect();
        self.visible = (0..pyramid.level_count())
            .map(|_| Visible::default())
            .collect();
        self.failed = (0..pyramid.level_count()).map(|_| Vec::new()).collect();
        self.epoch += 1;
        self.forget();
    }

    pub(crate) fn bytes(&self) -> u64 {
        0
    }

    pub(crate) fn forget(&mut self) {
        self.replayed = None;
        self.revision = self.revision.wrapping_add(1);
        self.style = None;
        self.content = self.content.wrapping_add(1);
        self.generation = self.generation.wrapping_add(1);
        self.shown = None;
        self.paced.restart();
        self.refreshes.clear();
        self.prefetched.clear();
        self.key = None;
        self.time = None;
        self.planned = false;
        self.shift = None;
        for held in &mut self.visible {
            held.begin(0);
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.content = self.content.wrapping_add(1);
        self.style = None;
        self.shown = None;
        self.paced.restart();
        self.key = None;
        self.time = None;
        self.planned = false;
        self.refreshes.clear();
        self.prefetched.clear();
        self.shift = None;
        for held in &mut self.visible {
            held.begin(0);
        }
        self.bump();
    }

    pub(crate) fn bump(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    pub(crate) fn begin_export(&mut self) {
        self.passes = None;
        self.key = None;
        self.time = None;
        self.shown = None;
        self.paced.restart();
        self.refreshes.clear();
        self.prefetched.clear();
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

    pub(crate) fn arrival(&self, request: &BrickRequest, time: u32) -> Arrival {
        if self.refreshes.contains(request) || self.prefetched.contains(request) {
            return Arrival::Demand;
        }
        if request.time != time || self.time != Some(time) {
            return Arrival::Superseded;
        }
        match self.grids.get(request.level) {
            Some(grid) if self.demanded(request.level, grid.index(request.coord)) => {
                Arrival::Demand
            }
            _ => Arrival::Superseded,
        }
    }

    fn demanded(&self, level: usize, index: usize) -> bool {
        self.visible
            .get(level)
            .is_some_and(|held| held.holds(index as u32))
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
        measured: Option<(&[Vec<MeasuredBrick>], usize)>,
    ) {
        let Adapt {
            pyramid,
            camera,
            region,
            view,
            time,
            atlas,
            ..
        } = *adapt;
        self.revision = self.revision.wrapping_add(1);
        let radius = 0.5 * Vec3::from(pyramid.level(0).world_extent()).length();
        let planes = crate::frame::planes(camera.view_projection(view.aspect, radius));
        let frustum = crate::culling::Frustum::new(planes, region);
        let eye = camera.eye();
        let height = view.height as f32;
        for held in &mut self.visible {
            held.begin(0);
        }
        let mut total = 0usize;
        let meter = grana_volume::LodMeter::new(pyramid);
        for level in descending(window) {
            let grid = self.grids[level];
            let count = grid.count();
            self.visible[level].begin(count);
            let source = pyramid.level(level);
            let mut keyed = Vec::new();
            let premeasured = match measured {
                Some((levels, base)) => level
                    .checked_sub(base)
                    .and_then(|offset| levels.get(offset)),
                None => None,
            };
            match premeasured {
                Some(bricks) => {
                    for brick in bricks {
                        if !crate::planner::level_needed(
                            brick.low,
                            brick.high,
                            (window.target, window.last),
                            level,
                        ) {
                            continue;
                        }
                        let distance = (brick.middle - eye).length();
                        keyed.push((
                            atlas.is_hollow(time, level, brick.index as usize),
                            distance.to_bits(),
                            brick.index,
                        ));
                    }
                }
                None => {
                    for index in frustum.gather(source) {
                        let (low, high) =
                            crate::planner::brick_bounds(&source, grid, index as usize);
                        let (union_low, union_high, middle) =
                            crate::planner::brick_measure(&meter, camera, height, low, high);
                        if !crate::planner::level_needed(
                            union_low,
                            union_high,
                            (window.target, window.last),
                            level,
                        ) {
                            continue;
                        }
                        let distance = (middle - eye).length();
                        keyed.push((
                            atlas.is_hollow(time, level, index as usize),
                            distance.to_bits(),
                            index,
                        ));
                    }
                }
            }
            total += keyed.len();
            if keyed.is_empty() {
                continue;
            }
            keyed.sort_unstable_by_key(|(hollow, distance, _)| (*hollow, *distance));
            let held = &mut self.visible[level];
            for (_, _, index) in keyed {
                if !held.holds(index) {
                    held.push(index);
                }
            }
        }
        self.verified = false;
        self.visible_total = total;
        self.plan.clear();
        for level in descending(window) {
            let grid = self.grids[level];
            for index in &self.visible[level].ranked {
                self.plan.push(BrickRequest::new(
                    self.time.unwrap_or(0),
                    level,
                    grid.coord(*index as usize),
                ));
            }
        }
    }

    pub(crate) fn adapt(&mut self, adapt: Adapt<'_>) -> Outlook {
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
        let spanned = crate::planner::span(pyramid, &meter, camera, height, first);
        let wanted = match (pin, pinned) {
            (Some(level), _) => level.min(spanned.1),
            (None, Some(floor)) => spanned.0.max(floor),
            (None, None) => spanned.0,
        };
        let last = match pin {
            Some(level) => level.min(spanned.1),
            None => spanned.1.max(wanted),
        };
        let shift = match self.shift {
            Some((level, frames)) if level == wanted => frames + 1,
            _ => 1,
        };
        self.shift = Some((wanted, shift));
        let target = match self.window {
            Some(window) if window.target != wanted && shift < SHIFT_FRAMES => window.target,
            _ => wanted,
        };
        let quantum = Resolution::of(pyramid, target, camera, size[1]);
        let input = ViewKey::of(
            self.epoch,
            self.stamp(versions.topology()),
            time,
            ViewState {
                camera,
                size,
                region,
                window: window_for(pyramid, target, last, budget),
                quantum,
            },
        );
        let changed = self.key != Some(input) || self.time != Some(time);
        let capacity = atlas.slots().min(budget);
        let mut measured: Option<(Vec<Vec<MeasuredBrick>>, usize)> = None;
        let window = match changed {
            true => {
                let levels = measure_levels(&Reach {
                    pyramid,
                    camera,
                    region,
                    aspect: view.aspect,
                    height,
                    meter: &meter,
                    target,
                    last,
                });
                let held = fitted_from(&levels, target, last, capacity);
                measured = Some((levels, target));
                window_for(pyramid, held, last, capacity)
            }
            false => self
                .window
                .unwrap_or_else(|| window_for(pyramid, target, last, capacity)),
        };
        let restored = self.window.is_some_and(|held| held.target != window.target);
        if !volume {
            self.planned = false;
        } else if changed || !self.planned {
            self.key = Some(input);
            self.time = Some(time);
            self.window = Some(window);
            self.planned = true;
            self.paced.restart();
            if restored {
                for masks in &mut self.failed {
                    masks.fill(0);
                }
            }
            self.gather(
                &adapt,
                window,
                measured
                    .as_ref()
                    .map(|(levels, base)| (levels.as_slice(), *base)),
            );
        } else if self.window != Some(window) {
            self.window = Some(window);
            self.gather(&adapt, window, None);
        }
        let settled = !volume || self.complete();
        let starved = volume && self.paced.observe(self.absent);
        let truncated = window.target > wanted;
        let shown = !volume || self.shown.is_none_or(|held| held == time);
        let ready = settled || starved || truncated || (!awaits && shown);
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
        self.planned && (!self.verified || self.absent > 0 || !self.refreshes.is_empty())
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

    pub(crate) fn poll(&mut self, mut poll: Poll<'_>) -> Option<Requests> {
        let time = poll.time;
        if self.time != Some(time) || !self.planned {
            return None;
        }
        let window = self.window?;
        poll.atlas.advance_holds();
        self.refreshes.retain(|request| {
            if request.time != time {
                return false;
            }
            match self.grids.get(request.level) {
                Some(grid) => poll
                    .atlas
                    .slot(time, request.level, grid.index(request.coord))
                    .is_some(),
                None => false,
            }
        });
        self.prefetched
            .retain(|request| poll.held.contains(request));
        let key = PollKey {
            time,
            window,
            prefetch: poll.delivery.prefetches(),
            generation: self.generation,
            atlas: poll.atlas.epoch(),
            revision: self.revision,
            pending: mix(poll.pending),
            held: mix(poll.held),
            refreshes: mix(&self.refreshes),
            prefetched: mix(&self.prefetched),
        };
        if let Some((held_key, replayed)) = &self.replayed
            && *held_key == key
        {
            self.absent = replayed.absent;
            self.unfetchable = replayed.unfetchable;
            self.verified = true;
            for &slot in &replayed.pinned {
                poll.atlas.pin_slot(slot);
            }
            for request in &replayed.inserted {
                self.prefetched.insert(*request);
            }
            return replayed.finished();
        }
        let replayed = self.poll_walk(&mut poll, window);
        let finished = replayed.finished();
        self.replayed = Some((key, replayed));
        finished
    }

    fn poll_walk(&mut self, poll: &mut Poll<'_>, window: Window) -> Replayed {
        let time = poll.time;
        let atlas = &mut *poll.atlas;
        let pyramid = poll.pyramid;
        let delivery = poll.delivery;
        let pending = poll.pending;
        let held = poll.held;
        let mut replayed = Replayed {
            requests: Requests {
                time,
                ..Default::default()
            },
            pinned: Vec::new(),
            inserted: Vec::new(),
            absent: 0,
            unfetchable: 0,
        };
        for level in descending(window) {
            let grid = self.grids[level];
            let visible = &self.visible[level];
            let mut missing = Vec::new();
            for index in &visible.ranked {
                let index = *index as usize;
                match atlas.standing(time, level, index) {
                    Standing::Data(slot) => {
                        atlas.pin_slot(slot);
                        replayed.pinned.push(slot);
                        continue;
                    }
                    Standing::Hollow => continue,
                    Standing::Absent => {}
                }
                let coord = grid.coord(index);
                let request = BrickRequest::new(time, level, coord);
                if atlas.is_unavailable(time, level, index) || failed(&self.failed, level, index) {
                    replayed.unfetchable += 1;
                    replayed.requests.unavailable.push(request);
                    continue;
                }
                replayed.absent += 1;
                missing.push(request);
            }
            for request in missing {
                if pending.contains(&request) {
                    continue;
                }
                replayed.requests.volume.push(request);
            }
        }
        self.absent = replayed.absent;
        self.unfetchable = replayed.unfetchable;
        self.verified = true;
        for request in self.refreshes.iter().copied() {
            if !pending.contains(&request) {
                replayed.requests.volume.push(request);
            }
        }
        let mut wanted =
            Vec::with_capacity(self.plan.len() + self.refreshes.len() + self.prefetched.len());
        wanted.extend(self.refreshes.iter().copied());
        wanted.extend(self.plan.iter().copied());
        let spare = atlas.slots() - atlas.occupied();
        if self.prefetch_ready(delivery, spare) {
            let reel = Reel::new(pyramid.frame_count(), time);
            if let Some(next) = reel.carried()
                && next != time
            {
                let mut room = (PREFETCH_LIMIT - self.prefetched.len()).min(spare);
                for level in descending(window) {
                    let grid = self.grids[level];
                    for index in &self.visible[level].ranked {
                        if room == 0 {
                            break;
                        }
                        let index = *index as usize;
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
                        replayed.requests.prefetch.push(request);
                        replayed.inserted.push(request);
                        room -= 1;
                    }
                }
            }
        }
        wanted.extend(self.prefetched.iter().copied());
        replayed.requests.wanted = wanted;
        replayed
    }

    pub(crate) fn supply(&mut self, request: BrickRequest) {
        if self.time != Some(request.time) {
            return;
        }
        self.paced.supplied();
    }

    pub(crate) fn abandoned(&mut self, request: BrickRequest) {
        let Some(grid) = self.grids.get(request.level) else {
            return;
        };
        let index = grid.index(request.coord);
        fail(&mut self.failed, request.level, index, true);
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn retry(&mut self, requests: &[BrickRequest]) {
        for request in requests {
            let Some(grid) = self.grids.get(request.level) else {
                continue;
            };
            let index = grid.index(request.coord);
            fail(&mut self.failed, request.level, index, false);
        }
        if !requests.is_empty() {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub(crate) fn retry_all(&mut self) {
        for masks in &mut self.failed {
            masks.fill(0);
        }
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn sampled(&self, first: usize, counts: &[u32]) -> crate::Sampled {
        let mut base = 0usize;
        let mut bases = vec![0usize; self.grids.len()];
        for level in first..self.grids.len() {
            bases[level] = base;
            base += self.grids[level].count();
        }
        let mut levels = Vec::new();
        let mut total = crate::SampledLevel::default();
        for level in first..self.grids.len() {
            let count = self.grids[level].count();
            let held = &counts[bases[level]..bases[level] + count];
            let visible = &self.visible[level];
            let mut demanded = HashSet::with_capacity(visible.ranked.len());
            for index in &visible.ranked {
                demanded.insert(*index as usize);
            }
            let mut level_stats = crate::SampledLevel {
                demanded: visible.ranked.len() as u32,
                ..Default::default()
            };
            for (index, hits) in held.iter().enumerate() {
                if *hits == 0 {
                    continue;
                }
                level_stats.touched += 1;
                if demanded.contains(&index) {
                    level_stats.overlap += 1;
                } else {
                    level_stats.fallback += 1;
                }
            }
            total.demanded += level_stats.demanded;
            total.touched += level_stats.touched;
            total.overlap += level_stats.overlap;
            total.fallback += level_stats.fallback;
            levels.push(level_stats);
        }
        crate::Sampled { levels, total }
    }
}
