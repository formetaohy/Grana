use std::collections::HashSet;

use super::super::residency::{Mode, Resolution, ViewKey, ViewState};
use super::super::signature::digest;
use super::super::view::View;
use super::super::*;
use crate::planner::{TargetView, volume_target};
use crate::schema::Versions;
use crate::slab;
use crate::window::Window;
use grana_volume::{BRICK_SIDE, BrickGrid, Reel};

const STARVE_FRAMES: u32 = 240;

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
    kept: usize,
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
        self.kept = 0;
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
        self.kept = self.ranked.len();
    }

    fn holds(&self, index: u32) -> bool {
        let word = index as usize / u64::BITS as usize;
        self.mask
            .get(word)
            .is_some_and(|held| held & (1u64 << (index % u64::BITS)) != 0)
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
    pub(crate) assured: bool,
    pub(crate) awaits: bool,
    pub(crate) first: usize,
    pub(crate) atlas: &'a Atlas,
    pub(crate) slabs: bool,
    pub(crate) shadow: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Waves {
    pub(crate) count: u32,
    pub(crate) index: u32,
    pub(crate) slab: slab::Slab,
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
    pub(crate) waves: Option<Waves>,
}

pub(crate) struct Poll<'a> {
    pub(crate) atlas: &'a mut Atlas,
    pub(crate) pyramid: &'a Pyramid,
    pub(crate) time: u32,
    pub(crate) delivery: Delivery,
    pub(crate) pending: &'a HashSet<BrickRequest>,
    pub(crate) held: &'a HashSet<BrickRequest>,
}

pub(crate) struct Residence {
    grids: Vec<BrickGrid>,
    visible: Vec<Visible>,
    failed: Vec<Vec<u64>>,
    window: Option<Window>,
    kept: Option<usize>,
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
    lost: usize,
    paced: Pacing,
    planned: bool,
    verified: bool,
    plan: Vec<BrickRequest>,
    stream: Option<slab::Plan>,
    cursor: u32,
    wave: Option<u32>,
}

impl Residence {
    pub(crate) fn new() -> Self {
        Self {
            grids: Vec::new(),
            visible: Vec::new(),
            failed: Vec::new(),
            window: None,
            kept: None,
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
            lost: 0,
            paced: Pacing::default(),
            planned: false,
            verified: false,
            plan: Vec::new(),
            stream: None,
            cursor: 0,
            wave: None,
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
        self.style = None;
        self.content = 0;
        self.generation = 0;
        self.shown = None;
        self.paced.restart();
        self.refreshes.clear();
        self.prefetched.clear();
        self.key = None;
        self.time = None;
        self.planned = false;
        self.kept = None;
        self.stream = None;
        self.cursor = 0;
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
        self.kept = None;
        self.stream = None;
        self.cursor = 0;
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
        self.cursor = 0;
    }

    pub(crate) fn advance(&mut self) {
        self.cursor = self.cursor.saturating_add(1);
    }

    pub(crate) fn restart(&mut self) {
        self.cursor = 0;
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
        let demand = self.visible.iter().map(|held| held.kept).sum::<usize>();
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

    fn slabs(&self, adapt: &Adapt<'_>, window: Window, room: usize) -> Option<slab::Plan> {
        let level = window.target;
        let grid = self.grids[level];
        let visible = &self.visible[level].ranked;
        let occupied = |index: usize| {
            !adapt.atlas.is_hollow(adapt.time, level, index)
                && !adapt.atlas.is_unavailable(adapt.time, level, index)
        };
        let held = visible
            .iter()
            .filter(|index| occupied(**index as usize))
            .count();
        if held <= room {
            return None;
        }
        let source = adapt.pyramid.level(level);
        let extent = source.extent();
        slab::plan(&slab::Request {
            dims: [extent.x(), extent.y(), extent.z()],
            grid: grid.counts(),
            eye: source.voxel_of(adapt.camera.eye().to_array()),
            capacity: room,
            visible,
            occupied: &occupied,
        })
    }

    fn gather(&mut self, adapt: &Adapt<'_>, window: Window, stream: bool) {
        let Adapt {
            pyramid,
            camera,
            region,
            view,
            time,
            atlas,
            ..
        } = *adapt;
        let radius = 0.5 * Vec3::from(pyramid.level(0).world_extent()).length();
        let planes = crate::frame::planes(camera.view_projection(view.aspect, radius));
        let frustum = crate::culling::Frustum::new(planes, region);
        let eye = camera.eye();
        for held in &mut self.visible {
            held.begin(0);
        }
        let mut room = window.capacity;
        let mut total = 0usize;
        let mut available = window.capacity;
        for level in descending(window) {
            let grid = self.grids[level];
            let counts = grid.counts();
            let count = grid.count();
            self.visible[level].begin(count);
            let source = pyramid.level(level);
            let mut ranked = frustum.gather(source);
            total += ranked.len();
            if level == window.target {
                available = room;
            }
            if ranked.is_empty() {
                continue;
            }
            let mut keyed = ranked
                .drain(..)
                .map(|index| {
                    let cell = grid.coord(index as usize);
                    let origin = [
                        cell.x() * BRICK_SIDE,
                        cell.y() * BRICK_SIDE,
                        cell.z() * BRICK_SIDE,
                    ];
                    let far = [
                        (origin[0] + BRICK_SIDE).min(counts[0] * BRICK_SIDE),
                        (origin[1] + BRICK_SIDE).min(counts[1] * BRICK_SIDE),
                        (origin[2] + BRICK_SIDE).min(counts[2] * BRICK_SIDE),
                    ];
                    let (low, high) = source.cell_bounds(origin, far);
                    let middle = 0.5 * (Vec3::from(low) + Vec3::from(high));
                    let distance = (middle - eye).length();
                    (distance.to_bits(), index)
                })
                .collect::<Vec<_>>();
            let hollow = |index: u32| atlas.is_hollow(time, level, index as usize);
            keyed.sort_unstable_by_key(|(distance, index)| (hollow(*index), *distance));
            let total = keyed.len();
            let occupied = keyed.iter().filter(|(_, index)| !hollow(*index)).count();
            let held = &mut self.visible[level];
            for (_, index) in keyed {
                if !held.holds(index) {
                    held.push(index);
                }
            }
            let placed = occupied.min(room);
            held.kept = placed + (total - occupied);
            room -= placed;
        }
        self.stream = match stream {
            true => self.slabs(adapt, window, available),
            false => None,
        };
        let cursor = self.cursor;
        if let Some(plan) = &self.stream {
            let slab = plan.slab(cursor.min(plan.count() as u32 - 1) as usize);
            let grid = self.grids[window.target];
            let held = &mut self.visible[window.target];
            held.ranked
                .retain(|index| slab.holds(grid.coord(*index as usize)));
            held.kept = held.ranked.len();
        }
        self.verified = false;
        self.visible_total = total;
        self.plan.clear();
        for level in descending(window) {
            let grid = self.grids[level];
            for index in &self.visible[level].ranked[..self.visible[level].kept] {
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
            assured,
            awaits,
            first,
            slabs,
            shadow,
            atlas: _,
        } = adapt;
        let target = volume_target(TargetView {
            pyramid,
            camera,
            height: view.height as f32,
            first,
            kept: self.kept,
        });
        self.kept = Some(target);
        let quantum = Resolution::of(pyramid, target, camera, size[1]);
        let aspect = size[0] as f32 / size[1] as f32;
        let stream =
            slabs && crate::planner::volume_count(pyramid, camera, region, aspect, target) > budget;
        let window = match assured {
            true => match stream {
                true => {
                    let last = match shadow {
                        true => Window::shadow(pyramid, target, budget),
                        false => target,
                    };
                    Window::streamed(pyramid, target, budget, last)
                }
                false => Window::assured(pyramid, target, budget),
            },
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
        let changed = self.key != Some(key) || self.time != Some(time);
        let restored = self.window.is_some_and(|held| held.target != window.target);
        let wave = self.cursor;
        if !volume {
            self.planned = false;
        } else if changed || !self.planned || self.wave != Some(wave) {
            if changed || !self.planned {
                self.key = Some(key);
                self.time = Some(time);
                self.window = Some(window);
                self.planned = true;
                self.paced.restart();
                if restored {
                    for masks in &mut self.failed {
                        masks.fill(0);
                    }
                }
            }
            self.wave = Some(wave);
            self.gather(&adapt, window, stream);
        } else if self.window != Some(window) {
            self.window = Some(window);
            self.gather(&adapt, window, stream);
        }
        let settled = !volume || self.complete();
        let starved = volume && self.paced.observe(self.absent);
        let truncated = (window.truncates() || self.lost > 0) && self.stream.is_none();
        let shown = !volume || self.shown.is_none_or(|held| held == time);
        let ready = settled || starved || truncated || (!awaits && shown);
        let awaiting = volume && !settled && !starved && shown;
        let info = self.view(window);
        let waves = self.stream.as_ref().map(|plan| Waves {
            count: plan.count() as u32,
            index: self.cursor.min(plan.count() as u32),
            slab: plan.slab(self.cursor.min(plan.count() as u32 - 1) as usize),
        });
        if std::env::var_os("GRANA_TRACE").is_some() {
            eprintln!(
                "adapt t{time} settled {settled} starved {starved} trunc {truncated} shown {shown} ready {ready} absent {} visible {} {window:?} waves {:?} slab {:?}",
                self.absent,
                info.visible,
                waves.map(|waves| (waves.index, waves.count)),
                waves.map(|waves| (waves.slab.axis, waves.slab.low, waves.slab.high)),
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
            waves,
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

    pub(crate) fn poll(&mut self, poll: Poll<'_>) -> Option<Requests> {
        let Poll {
            atlas,
            pyramid,
            time,
            delivery,
            pending,
            held,
        } = poll;
        if self.time != Some(time) || !self.planned {
            return None;
        }
        let window = self.window?;
        atlas.advance_holds();
        atlas.advance_holds();
        self.refreshes.retain(|request| {
            if request.time != time {
                return false;
            }
            match self.grids.get(request.level) {
                Some(grid) => atlas
                    .slot(time, request.level, grid.index(request.coord))
                    .is_some(),
                None => false,
            }
        });
        self.prefetched.retain(|request| held.contains(request));
        let mut requests = Requests {
            time,
            ..Default::default()
        };
        let mut absent = 0usize;
        let mut unfetchable = 0usize;
        let mut lost = 0usize;
        for level in descending(window) {
            let grid = self.grids[level];
            let visible = &self.visible[level];
            let (kept, cut) = visible.ranked.split_at(visible.kept);
            atlas.touch(time, level, kept.iter().copied());
            for index in cut {
                let index = *index as usize;
                if atlas.slot(time, level, index).is_some() || atlas.is_hollow(time, level, index) {
                    continue;
                }
                lost += 1;
            }
            let mut missing = Vec::new();
            for index in kept {
                let index = *index as usize;
                if atlas.slot(time, level, index).is_some() || atlas.is_hollow(time, level, index) {
                    continue;
                }
                let coord = grid.coord(index);
                let request = BrickRequest::new(time, level, coord);
                if atlas.is_unavailable(time, level, index) || failed(&self.failed, level, index) {
                    unfetchable += 1;
                    requests.unavailable.push(request);
                    continue;
                }
                absent += 1;
                missing.push(request);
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
        self.lost = lost;
        self.verified = true;
        for request in self.refreshes.iter().copied() {
            if !pending.contains(&request) {
                requests.volume.push(request);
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
                        requests.prefetch.push(request);
                        room -= 1;
                    }
                }
            }
        }
        wanted.extend(self.prefetched.iter().copied());
        requests.wanted = wanted;
        if requests.volume.is_empty()
            && requests.prefetch.is_empty()
            && requests.unavailable.is_empty()
            && requests.wanted.is_empty()
        {
            return None;
        }
        Some(requests)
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
    }

    pub(crate) fn retry(&mut self, requests: &[BrickRequest]) {
        for request in requests {
            let Some(grid) = self.grids.get(request.level) else {
                continue;
            };
            let index = grid.index(request.coord);
            fail(&mut self.failed, request.level, index, false);
        }
    }

    pub(crate) fn retry_all(&mut self) {
        for masks in &mut self.failed {
            masks.fill(0);
        }
    }
}
