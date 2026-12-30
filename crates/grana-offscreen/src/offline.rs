use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use grana_base::sync::Cancel;
use grana_canvas::Canvas;
use grana_core::{PackedBrick, RequestSet};
use grana_gpu::{Headless, Pipelines};
use grana_render::{Demand, FrameBudget, Renderer};
use grana_scene::Scene;
use grana_video::Timing;
use rayon::prelude::*;
use wgpu::{Device, Queue, TextureFormat};

use grana_base::fault::Fault;

use crate::compose::Composer;
use crate::export::{Export, Footprint, Step};
use crate::plan::{self, Destination};
use crate::probe;
use crate::task::{Bricks, Task};

const READ_BYTES: u64 = 128 << 20;

const STREAM_BYTES: u64 = 4 << 30;

const MAX_ATTEMPTS: usize = 8;

fn evict_decode_cache() -> u64 {
    let freed = grana_format::zarr::clear_decode_cache();
    if freed > 0 {
        grana_artifact::metric::observe_evicted(freed);
    }
    freed
}

pub enum Outcome {
    Complete { path: PathBuf },
    Picture { pixels: Vec<u8>, size: [u32; 2] },
    Failed { detail: Fault },
    Cancelled,
}

pub struct Offline {
    device: Device,
    queue: Queue,
    format: TextureFormat,
    renderer: Renderer,
    composer: Composer,
    pipelines: Pipelines,
    passes: Option<grana_render::Profile>,
    profiled: u32,
    probe_hits: u64,
    probe_misses: u64,
    budget: u64,
    peak_gpu_bytes: u64,
    resumed: u32,
    timing: Timing,
}

impl Offline {
    pub fn headless() -> Result<Self, Fault> {
        Self::headless_with_budget(grana_render::DEFAULT_BUDGET)
    }

    pub fn headless_with_budget(budget: u64) -> Result<Self, Fault> {
        if budget == 0 {
            return Err(Fault::external(
                "the renderer needs a positive texture budget".to_string(),
            ));
        }
        let outcome = (|| {
            let headless =
                Headless::shared().map_err(|error| Fault::external(error.to_string()))?;
            let pipelines = headless.pipelines().clone();
            let renderer = Renderer::new(
                &headless.device,
                &headless.queue,
                grana_gpu::HEADLESS_FORMAT,
                &pipelines,
            )
            .map_err(Fault::external)?;
            let composer = Composer::new(&headless.device, &pipelines);
            Ok(Self {
                device: headless.device,
                queue: headless.queue,
                format: grana_gpu::HEADLESS_FORMAT,
                renderer,
                composer,
                pipelines,
                passes: None,
                profiled: 0,
                probe_hits: 0,
                probe_misses: 0,
                budget,
                peak_gpu_bytes: 0,
                resumed: 0,
                timing: Timing::default(),
            })
        })();
        match grana_gpu::health() {
            Some(report) => Err(Fault::external(format!(
                "the offline renderer ran out of graphics memory: {}",
                report.detail
            ))),
            None => outcome,
        }
    }

    pub fn passes(&self) -> Option<(grana_render::Profile, u32)> {
        let profiled = self.profiled.max(1);
        self.passes
            .map(|total| (total.scaled(1.0 / profiled as f32), self.profiled))
    }

    pub fn statistics(&self) -> grana_render::Statistics {
        self.renderer.statistics()
    }

    pub fn probe_cache(&self) -> (u64, u64) {
        (self.probe_hits, self.probe_misses)
    }

    pub fn peak_gpu_bytes(&self) -> u64 {
        self.peak_gpu_bytes
    }

    pub fn budget(&self) -> u64 {
        self.budget
    }

    pub fn resumed(&self) -> u32 {
        self.resumed
    }

    pub fn timing(&self) -> Timing {
        self.timing
    }

    pub fn run(
        &mut self,
        task: Task,
        cancel: &Cancel,
        progress: &mut dyn FnMut(u32, u32),
    ) -> Outcome {
        let outcome = self.run_inner(task, cancel, progress);
        let outcome = match grana_gpu::health() {
            Some(report) if !matches!(outcome, Outcome::Failed { .. }) => Outcome::Failed {
                detail: Fault::external(format!(
                    "the export ran out of graphics memory: {}",
                    report.detail
                )),
            },
            _ => outcome,
        };
        if matches!(outcome, Outcome::Failed { .. } | Outcome::Cancelled) {
            self.renderer.release();
        }
        outcome
    }

    fn run_inner(
        &mut self,
        task: Task,
        cancel: &Cancel,
        progress: &mut dyn FnMut(u32, u32),
    ) -> Outcome {
        let Task {
            plan,
            mut scene,
            bricks,
            surfaces,
            budget: _,
            memory: memory_budget,
            jobs: _,
        } = task;
        self.peak_gpu_bytes = 0;
        self.resumed = 0;
        self.timing = Timing::default();
        scene.region = plan.region();
        if let Err(detail) = plan::validate(&plan) {
            return Outcome::Failed { detail };
        }
        if let Some(written) = crate::page::write(&plan) {
            progress(0, 1);
            let outcome = match written {
                Ok(path) => {
                    progress(1, 1);
                    Outcome::Complete { path }
                }
                Err(detail) => Outcome::Failed { detail },
            };
            return outcome;
        }
        if let Destination::Lineage { path, set } = plan.destination() {
            progress(0, 1);
            let surface = crate::surface::Surface {
                device: &self.device,
                queue: &self.queue,
                format: self.format,
                pipelines: &self.pipelines,
            };
            let outcome =
                match crate::lineage::write(&surface, &scene, *set, path, plan.size().to_array()) {
                    Ok(path) => Outcome::Complete { path },
                    Err(fault) => Outcome::Failed { detail: fault },
                };
            if matches!(outcome, Outcome::Complete { .. }) {
                progress(1, 1);
            }
            return outcome;
        }
        let traced = std::env::var_os("GRANA_TRACE").is_some();
        self.probe_hits = 0;
        self.probe_misses = 0;
        let pyramid = scene.dataset.pyramid().clone();
        let size = plan.size().to_array();
        let mut demand = plan_demand(&plan, &mut scene);
        demand.set_transparent(demand.transparent() || plan.transparent());
        let needed = match plan::residency(&plan, &pyramid, demand.volume()) {
            Ok(needed) => needed,
            Err(detail) => return Outcome::Failed { detail },
        };
        let footprint = match Footprint::of(&self.device, self.format, size) {
            Ok(footprint) => footprint,
            Err(detail) => return Outcome::Failed { detail },
        };
        let frame = FrameBudget::new(size, demand);
        let samples = match demand.volume() {
            true => plan.samples().get(),
            false => 1,
        };
        let allowance = match allowance(self.budget, size, footprint) {
            Ok(allowance) => allowance,
            Err(detail) => return Outcome::Failed { detail },
        };
        let overlay_plan = {
            let overlays = crate::overlays(&scene);
            match overlays.is_empty() {
                true => 0,
                false => {
                    64 + overlays
                        .iter()
                        .map(|overlay| {
                            let [width, height] = overlay.size();
                            u64::from(width) * u64::from(height) * 4 + 512
                        })
                        .sum::<u64>()
                }
            }
        };
        let mut limit: Option<usize> = None;
        let mut attempts = 0usize;
        let metadata = crate::export::movie_metadata(&plan, &scene);
        'attempt: loop {
            attempts += 1;
            if cancel.cancelled() {
                return Outcome::Cancelled;
            }
            let layout_started = std::time::Instant::now();
            let capacity_detail = grana_render::Detail::new(needed.detail.level(), usize::MAX / 4);
            let room = match self.renderer.capacity(
                &self.device,
                &pyramid,
                grana_render::Placement::new(allowance, capacity_detail, frame, 0)
                    .with_overlays(overlay_plan),
            ) {
                Ok(room) => room,
                Err(error) => {
                    return Outcome::Failed {
                        detail: Fault::external(error),
                    };
                }
            };
            let room = limit.map_or(room, |limit| room.min(limit));
            if std::env::var_os("GRANA_TRACE").is_some() {
                eprintln!(
                    "budget render={:.1}MiB export={:.1}MiB limit={:?}",
                    allowance as f64 / (1u64 << 20) as f64,
                    footprint.bytes() as f64 / (1u64 << 20) as f64,
                    limit
                );
            }
            let mut detail = needed.detail;
            let mut levels = needed.levels.clone();
            let mut hollow = grana_render::BrickMask::default();
            if demand.volume() && pyramid.frame_count() == 1 && scene.drift_warps(0).identity() {
                hollow =
                    grana_render::BrickMask::load(&pyramid, 0, |level| bricks.hollow(level, 0));
                detail = detail.with_bricks(detail.bricks().min(hollow.capacity(&pyramid)));
            }
            let mut bricks_held = probe::Cache::empty();
            if room < detail.bricks() {
                let started = std::time::Instant::now();
                let scanned = match probe::scan(probe::Scan {
                    plan: &plan,
                    pyramid: &pyramid,
                    scene: &scene,
                    bricks: bricks.as_ref(),
                    limit: room,
                    memory: memory_budget,
                    cancel,
                    progress,
                }) {
                    Ok(Some(scanned)) => scanned,
                    Ok(None) => return Outcome::Cancelled,
                    Err(fault) => return Outcome::Failed { detail: fault },
                };
                if std::env::var_os("GRANA_TRACE").is_some() {
                    eprintln!(
                        "scan room={room} wanted={} bricks={} hollow={} took={:.1}ms",
                        detail.bricks(),
                        scanned.detail.bricks(),
                        scanned.hollow.count(),
                        started.elapsed().as_secs_f64() * 1.0e3
                    );
                }
                detail = scanned.detail;
                detail = detail.with_bricks(detail.bricks().min(needed.detail.bricks()));
                hollow = scanned.hollow;
                bricks_held = scanned.cache;
            }
            if room < detail.bricks() {
                let held = match plan::fitted(&plan, &pyramid, room) {
                    Ok(held) => held,
                    Err(detail) => return Outcome::Failed { detail },
                };
                if std::env::var_os("GRANA_TRACE").is_some() {
                    eprintln!(
                        "fitted room={room} level={} bricks={} poses={:?}",
                        held.detail.level(),
                        held.detail.bricks(),
                        held.levels
                    );
                }
                detail = held.detail;
                levels = held.levels;
            }
            if let Err(error) = self.reserve(&pyramid, allowance, detail, frame, overlay_plan) {
                self.renderer.release();
                evict_decode_cache();
                let next = (room / 2)
                    .min(detail.bricks().saturating_sub(1).max(2))
                    .max(2);
                let failure = Fault::external(error);
                if next >= room || room <= 2 || attempts >= MAX_ATTEMPTS {
                    return Outcome::Failed { detail: failure };
                }
                limit = Some(limit.map_or(next, |current| current.min(next)));
                continue 'attempt;
            }
            if self.renderer.streaming() {
                let stream = memory_budget.map_or(STREAM_BYTES, |budget| {
                    STREAM_BYTES.min((budget / 8).max(pyramid.brick_bytes().max(1)))
                });
                bricks_held.grow(stream);
            }
            self.record_peak(footprint.bytes());
            let reserved = layout_started.elapsed();
            self.renderer.seed_hollow(hollow);
            let first = self.renderer.first_level();
            if first > detail.level() {
                return Outcome::Failed {
                    detail: Fault::LevelAddress {
                        level: detail.level(),
                        first,
                    },
                };
            }
            self.renderer.begin_export(samples);
            self.renderer.set_profiling(true);
            self.passes = None;
            self.profiled = 0;
            let mut export = match Export::start(
                &plan,
                crate::export::Setup {
                    device: &self.device,
                    format: self.format,
                    levels,
                    samples,
                    metadata: metadata.as_ref(),
                },
            ) {
                Ok(export) => export,
                Err(detail) => return Outcome::Failed { detail },
            };
            self.resumed = export.resumed();
            self.timing = export.timing();
            if let Some(path) = export.finished() {
                let (frame, total) = export.progress();
                progress(frame, total);
                return Outcome::Complete { path };
            }
            let mut ui: Canvas =
                Canvas::new(&self.device, &self.queue, self.format, &self.pipelines);
            if let Some(report) = grana_gpu::health() {
                export.discard();
                return Outcome::Failed {
                    detail: Fault::external(format!(
                        "the export ran out of graphics memory: {}",
                        report.detail
                    )),
                };
            }
            if traced {
                let started = layout_started.elapsed();
                eprintln!(
                    "layout capacity={room} reserve={:.1}ms start={:.1}ms",
                    reserved.as_secs_f64() * 1.0e3,
                    started.saturating_sub(reserved).as_secs_f64() * 1.0e3
                );
            }
            let (frame, total) = export.progress();
            progress(frame, total);
            let mut frames = crate::SceneCache::new();
            let mut shown: Option<(u32, Vec<bool>)> = None;
            let mut cache = crate::Cache::new();
            let mut keys = crate::KeyCache::new();
            loop {
                let wake = std::time::Instant::now();
                if cancel.cancelled() {
                    export.discard();
                    return Outcome::Cancelled;
                }
                if let Some(report) = grana_gpu::health() {
                    export.discard();
                    return Outcome::Failed {
                        detail: Fault::external(report.detail),
                    };
                }
                let pose = export.pose();
                if let Some(look) = &pose.look {
                    scene.apply_look(look);
                }
                scene.set_time(pose.time);
                let visible = (0..scene.channels.len())
                    .map(|channel| {
                        scene
                            .traced_object(channel)
                            .and_then(|set| scene.objects.get(set))
                            .is_some_and(|set| scene.shown(set))
                    })
                    .collect::<Vec<_>>();
                let marker = (pose.time, visible);
                if shown.as_ref() != Some(&marker) {
                    match surfaces.frame(&scene, pose.time, cancel) {
                        Ok(held) => {
                            let mut installed = vec![false; scene.channels.len()];
                            let mut failure = None;
                            for (channel, frame) in held {
                                if let Some(set) = scene.traced_object(channel) {
                                    match scene.install(set, pose.time, frame) {
                                        Ok(_) => installed[channel] = true,
                                        Err(fault) => {
                                            failure = Some(fault);
                                            break;
                                        }
                                    }
                                }
                            }
                            if failure.is_none() {
                                for (channel, hit) in installed.iter().enumerate() {
                                    let wanted = scene
                                        .traced_object(channel)
                                        .and_then(|set| scene.objects.get(set))
                                        .is_some_and(|set| scene.shown(set));
                                    if *hit || !wanted {
                                        continue;
                                    }
                                    if let Some(set) = scene.traced_object(channel)
                                        && let Err(fault) =
                                            scene.install_optional(set, pose.time, None)
                                    {
                                        failure = Some(fault);
                                        break;
                                    }
                                }
                            }
                            if let Some(fault) = failure {
                                export.discard();
                                return Outcome::Failed { detail: fault };
                            }
                            shown = Some(marker);
                        }
                        Err(fault) => {
                            export.discard();
                            return Outcome::Failed { detail: fault };
                        }
                    }
                    if cancel.cancelled() {
                        export.discard();
                        return Outcome::Cancelled;
                    }
                    if let Some(next) = export.next_surface_time() {
                        surfaces.prefetch(&scene, next);
                    }
                }
                if let Err(fault) = self.enforce_memory(memory_budget, &mut bricks_held) {
                    export.discard();
                    return Outcome::Failed { detail: fault };
                }
                let iteration = std::time::Instant::now();
                let key = keys.key(&scene);
                let budget = self.renderer.splat_budget();
                if let Err(error) = frames.prepare(key, &scene, export.lens(), &mut cache, budget) {
                    export.discard();
                    return Outcome::Failed {
                        detail: Fault::external(error),
                    };
                }
                let planned = iteration.elapsed();
                let prepped = iteration.saturating_duration_since(wake);
                if let Err(detail) = self.pump(&bricks, &scene, &mut bricks_held, cancel) {
                    export.discard();
                    return if cancel.cancelled() {
                        Outcome::Cancelled
                    } else {
                        Outcome::Failed { detail }
                    };
                }
                if let Some(report) = grana_gpu::health() {
                    export.discard();
                    return Outcome::Failed {
                        detail: Fault::external(format!(
                            "the export ran out of graphics memory: {}",
                            report.detail
                        )),
                    };
                }
                let pumped = iteration.elapsed();
                if let Some(detail) = self.renderer.degraded() {
                    let failure = Fault::external(detail.to_string());
                    let installed = self.renderer.slots();
                    export.discard();
                    self.renderer.release();
                    evict_decode_cache();
                    let next = installed
                        .saturating_sub(1)
                        .min(room.saturating_sub(1))
                        .max(2);
                    if next >= room || room <= 2 || attempts >= MAX_ATTEMPTS {
                        return Outcome::Failed { detail: failure };
                    }
                    limit = Some(limit.map_or(next, |current| current.min(next)));
                    continue 'attempt;
                }
                let rendered = frames.rendered().expect("the prepared scene is ready");
                let transferred = self.renderer.statistics();
                let step = export.render(
                    &mut self.renderer,
                    crate::export::Context {
                        device: &self.device,
                        queue: &self.queue,
                        ui: &mut ui,
                        composer: &mut self.composer,
                    },
                    &scene,
                    rendered,
                );
                self.timing = export.timing();
                match step {
                    Step::Running => {}
                    Step::Complete(path) => {
                        let (frame, total) = export.progress();
                        progress(frame, total);
                        return Outcome::Complete { path };
                    }
                    Step::Picture { pixels, size } => {
                        let (frame, total) = export.progress();
                        progress(frame, total);
                        return Outcome::Picture { pixels, size };
                    }
                    Step::Failed(fault) => return Outcome::Failed { detail: fault },
                }
                if traced {
                    let after = self.renderer.statistics();
                    eprintln!(
                        "iteration pre={:.1}ms plan={:.1}ms pump={:.1}ms draw={:.1}ms staged={:.1}MiB payload={:.1}MiB textures={} columns={} bricks={} chunks={} copies={}",
                        prepped.as_secs_f64() * 1.0e3,
                        planned.as_secs_f64() * 1.0e3,
                        pumped.saturating_sub(planned).as_secs_f64() * 1.0e3,
                        iteration.elapsed().saturating_sub(pumped).as_secs_f64() * 1.0e3,
                        (after.staged() - transferred.staged()) as f64 / (1u64 << 20) as f64,
                        (after.payload() - transferred.payload()) as f64 / (1u64 << 20) as f64,
                        after.textures() - transferred.textures(),
                        after.columns() - transferred.columns(),
                        after.bricks() - transferred.bricks(),
                        after.chunks() - transferred.chunks(),
                        after.copies() - transferred.copies(),
                    );
                }
                if let Some(passes) = self.renderer.profile() {
                    match self.passes.as_mut() {
                        Some(total) => total.add(passes),
                        None => self.passes = Some(passes),
                    }
                    self.profiled += 1;
                }
                self.record_peak(footprint.bytes());
                let (frame, total) = export.progress();
                progress(frame, total);
            }
        }
    }

    fn enforce_memory(&self, budget: Option<u64>, held: &mut probe::Cache) -> Result<(), Fault> {
        let Some(budget) = budget else {
            return Ok(());
        };
        let live = grana_base::log::memory::meter().bytes;
        if live <= budget {
            return Ok(());
        }
        evict_decode_cache();
        let next = (held.limit() / 2).max(1);
        let freed = held.shrink_to(next);
        if freed > 0 {
            grana_artifact::metric::observe_evicted(freed);
        }
        let live = grana_base::log::memory::meter().bytes;
        if live > budget {
            return Err(Fault::external(format!(
                "the render exceeded the memory budget: live_bytes={live} budget_bytes={budget}; lower --jobs, raise --memory-budget or reduce the export resolution, then rerun with --resume to continue from verified chunks"
            )));
        }
        Ok(())
    }

    fn record_peak(&mut self, export_bytes: u64) {
        let statistics = self.renderer.statistics();
        let total = statistics.residency().saturating_add(export_bytes);
        self.peak_gpu_bytes = self.peak_gpu_bytes.max(total);
        grana_artifact::metric::observe_gpu(self.peak_gpu_bytes);
    }

    fn reserve(
        &mut self,
        pyramid: &grana_core::Pyramid,
        allowance: u64,
        detail: grana_render::Detail,
        frame: FrameBudget,
        overlays: u64,
    ) -> Result<(), String> {
        self.renderer.reserve(
            &self.device,
            pyramid,
            grana_render::Placement::new(allowance, detail, frame, 0).with_overlays(overlays),
        )
    }

    fn pump(
        &mut self,
        bricks: &Arc<dyn Bricks>,
        scene: &Scene,
        held: &mut probe::Cache,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        let Some(requests) = self
            .renderer
            .poll_requests(&RequestSet::new(), &RequestSet::new())
        else {
            return Ok(());
        };
        let pyramid = scene.dataset.pyramid();
        let brick = pyramid.brick_bytes().max(1);
        let mut bytes = 0u64;
        let mut wanted = Vec::with_capacity(requests.volume.len() + requests.prefetch.len());
        let mut fresh = Vec::new();
        let demanded = requests.volume.len();
        for (index, request) in requests.volume.iter().chain(&requests.prefetch).enumerate() {
            if held.get(request).is_some() {
                self.probe_hits += 1;
                wanted.push(*request);
                continue;
            }
            if index >= demanded && bytes.saturating_add(brick) > READ_BYTES {
                break;
            }
            self.probe_misses += 1;
            bytes += brick;
            wanted.push(*request);
            fresh.push(*request);
        }
        let started = std::time::Instant::now();
        let warps = fresh
            .iter()
            .map(|request| request.time)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(|time| (time, scene.drift_warps(time)))
            .collect::<std::collections::HashMap<_, _>>();
        let order = grana_core::read_order(&fresh);
        let read = order
            .par_iter()
            .map(|request| {
                let at = std::time::Instant::now();
                let data = bricks
                    .read(
                        *request,
                        warps
                            .get(&request.time)
                            .expect("a requested time is warped"),
                        cancel,
                    )
                    .map_err(|error| Fault::external(error.to_string()))?;
                let read = at.elapsed();
                let at = std::time::Instant::now();
                let packed = PackedBrick::of(&data, pyramid, request.channels);
                Ok((*request, packed, read, at.elapsed()))
            })
            .collect::<Result<Vec<_>, Fault>>()?;
        let stream_seconds = started.elapsed().as_secs_f64();
        let read_seconds = read.iter().map(|held| held.2.as_secs_f64()).sum::<f64>();
        let pack_seconds = read.iter().map(|held| held.3.as_secs_f64()).sum::<f64>();
        let fresh = read
            .into_iter()
            .map(|(request, packed, _, _)| (request, packed))
            .collect::<Vec<_>>();
        let mut refused = HashMap::new();
        for (request, packed) in fresh.iter() {
            if held.accepts(packed.bytes()) {
                held.insert(*request, packed.clone());
            } else {
                refused.insert(*request, packed.clone());
            }
        }
        let uploaded = wanted
            .iter()
            .filter_map(|request| {
                held.get(request)
                    .or_else(|| refused.get(request))
                    .map(|packed| (*request, packed))
            })
            .collect::<Vec<_>>();
        if uploaded.is_empty() {
            return Ok(());
        }
        let started = std::time::Instant::now();
        let before = self.renderer.statistics();
        self.renderer.upload(&uploaded);
        let upload_seconds = started.elapsed().as_secs_f64();
        if std::env::var_os("GRANA_TRACE").is_some() {
            let after = self.renderer.statistics();
            eprintln!(
                "pump bricks={} fresh={} stream={:.1}ms read={:.1}ms pack={:.1}ms upload={:.1}ms staged={:.1}MiB payload={:.1}MiB copies={} written={} discarded={} resident={} superseded={}",
                uploaded.len(),
                fresh.len(),
                stream_seconds * 1.0e3,
                read_seconds * 1.0e3,
                pack_seconds * 1.0e3,
                upload_seconds * 1.0e3,
                (after.staged() - before.staged()) as f64 / (1u64 << 20) as f64,
                (after.payload() - before.payload()) as f64 / (1u64 << 20) as f64,
                after.copies() - before.copies(),
                after.uploads() - before.uploads(),
                after.discarded(),
                after.resident(),
                after.superseded()
            );
        }
        Ok(())
    }
}

fn plan_demand(plan: &plan::Plan, scene: &mut Scene) -> Demand {
    let base = scene.look();
    let mut total = Demand::none();
    let mut absorb = |held: Demand| {
        total.set_surfaces(total.surfaces() || held.surfaces());
        total.set_volume(total.volume() || held.volume());
        total.set_transparent(total.transparent() || held.transparent());
        total.set_splats(total.splats() || held.splats());
        total.set_temporal(total.temporal() || held.temporal());
    };
    let mut animated = false;
    for pose in plan.poses() {
        if let Some(look) = &pose.look {
            animated = true;
            scene.apply_look(&base);
            scene.apply_look(look);
        }
        absorb(crate::demand(scene));
        if pose.look.is_some() {
            scene.apply_look(&base);
        }
    }
    if animated {
        scene.apply_look(&base);
    }
    total
}

fn allowance(total: u64, size: [u32; 2], footprint: Footprint) -> Result<u64, Fault> {
    let export = footprint.bytes();
    if export >= total {
        return Err(Fault::TextureBudget {
            width: size[0],
            height: size[1],
            own: export as f64 / (1u64 << 20) as f64,
            consumers: 0.0,
            allowance: total as f64 / (1u64 << 20) as f64,
        });
    }
    Ok(total - export)
}
