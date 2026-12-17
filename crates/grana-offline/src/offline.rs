use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use grana_gpu::{Claim, Consumer, Headless, Pipelines};
use grana_render::{FrameBudget, Renderer};
use grana_scene::Scene;
use grana_sync::Cancel;
use grana_ui::Ui;
use grana_volume::{PackedBrick, RequestSet};
use rayon::prelude::*;
use wgpu::{Device, Queue, TextureFormat};

use grana_i18n::Fault;

use crate::compose::Composer;
use crate::export::{Export, Footprint, Step};
use crate::plan::{self, Destination};
use crate::probe;
use crate::task::{Bricks, Task};

const READ_BYTES: u64 = 128 << 20;

const STREAM_BYTES: u64 = 4 << 30;

const MAX_ATTEMPTS: usize = 8;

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
    ledger: Arc<grana_gpu::Ledger>,
    renderer: Renderer,
    composer: Composer,
    pipelines: Pipelines,
    passes: Option<grana_render::Profile>,
    profiled: u32,
    #[cfg(test)]
    fail_reservation: bool,
    #[cfg(test)]
    initial_limit: Option<usize>,
    #[cfg(test)]
    retries: usize,
    #[cfg(test)]
    retry_limit: Option<usize>,
    #[cfg(test)]
    released_claim: Option<u64>,
}

impl Offline {
    pub fn headless() -> Result<Self, Fault> {
        grana_gpu::attributed(Consumer::Export, || {
            let outcome = (|| {
                let headless =
                    Headless::shared().map_err(|error| Fault::external(error.to_string()))?;
                let pipelines = headless.pipelines().clone();
                let ledger = Arc::clone(headless.graphics().ledger());
                let renderer = Renderer::new(
                    &headless.device,
                    &headless.queue,
                    grana_gpu::HEADLESS_FORMAT,
                    &ledger,
                    &pipelines,
                    Consumer::Export,
                )
                .map_err(Fault::external)?;
                let composer = Composer::new(&headless.device, &pipelines);
                Ok(Self {
                    device: headless.device,
                    queue: headless.queue,
                    format: grana_gpu::HEADLESS_FORMAT,
                    ledger,
                    renderer,
                    composer,
                    pipelines,
                    passes: None,
                    profiled: 0,
                    #[cfg(test)]
                    fail_reservation: false,
                    #[cfg(test)]
                    initial_limit: None,
                    #[cfg(test)]
                    retries: 0,
                    #[cfg(test)]
                    retry_limit: None,
                    #[cfg(test)]
                    released_claim: None,
                })
            })();
            match grana_gpu::relieve(Consumer::Export) {
                Some(report) => Err(Fault::external(format!(
                    "the offline renderer ran out of graphics memory: {}",
                    report.detail
                ))),
                None => outcome,
            }
        })
    }

    pub fn passes(&self) -> Option<(grana_render::Profile, u32)> {
        let profiled = self.profiled.max(1);
        self.passes
            .map(|total| (total.scaled(1.0 / profiled as f32), self.profiled))
    }

    pub fn run(
        &mut self,
        task: Task,
        cancel: &Cancel,
        progress: &mut dyn FnMut(u32, u32),
    ) -> Outcome {
        let outcome =
            grana_gpu::attributed(Consumer::Export, || self.run_inner(task, cancel, progress));
        let outcome = match grana_gpu::relieve(Consumer::Export) {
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
            self.ledger.refresh();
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
            language,
        } = task;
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
        let pyramid = scene.dataset.pyramid().clone();
        let size = plan.size().to_array();
        let mut demand = grana_engine::demand(&scene);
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
        let mut limit = self.initial_limit();
        let mut attempts = 0usize;
        'attempt: loop {
            attempts += 1;
            if cancel.cancelled() {
                return Outcome::Cancelled;
            }
            let (claim, allowance) = match self.split(size, footprint) {
                Ok(split) => split,
                Err(detail) => return Outcome::Failed { detail },
            };
            let ceiling = allowance;
            let layout_started = std::time::Instant::now();
            let capacity_detail = grana_render::Detail::new(needed.detail.level(), usize::MAX / 4);
            let room = match self.renderer.capacity(
                &self.device,
                &pyramid,
                grana_render::Placement::new(allowance, capacity_detail, frame, 0, ceiling),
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
                    "budget total={:.1}MiB spare={:.1}MiB render={:.1}MiB export={:.1}MiB limit={:?}",
                    self.ledger.total() as f64 / (1u64 << 20) as f64,
                    self.ledger.spare() as f64 / (1u64 << 20) as f64,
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
            if let Err(error) = self.reserve(&pyramid, allowance, detail, frame, ceiling) {
                drop(claim);
                self.renderer.release();
                self.ledger.refresh();
                let next = (room / 2)
                    .min(detail.bricks().saturating_sub(1).max(2))
                    .max(2);
                let failure = Fault::external(error);
                if next >= room || room <= 2 || attempts >= MAX_ATTEMPTS {
                    return Outcome::Failed { detail: failure };
                }
                limit = Some(limit.map_or(next, |current| current.min(next)));
                #[cfg(test)]
                {
                    self.retries += 1;
                    self.retry_limit = limit;
                    self.released_claim = Some(self.renderer.claimed());
                }
                continue 'attempt;
            }
            if self.renderer.streaming() {
                bricks_held.grow(STREAM_BYTES);
            }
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
                    claim,
                    footprint,
                    language,
                    samples,
                },
            ) {
                Ok(export) => export,
                Err(detail) => return Outcome::Failed { detail },
            };
            let mut ui: Ui<()> = Ui::new(&self.device, &self.queue, self.format, &self.pipelines);
            ui.resize(export.size());
            if let Some(fault) = export_pressure() {
                export.discard();
                return Outcome::Failed { detail: fault };
            }
            if traced {
                let started = layout_started.elapsed();
                eprintln!(
                    "layout capacity={room} reserve={:.1}ms start={:.1}ms",
                    reserved.as_secs_f64() * 1.0e3,
                    started.saturating_sub(reserved).as_secs_f64() * 1.0e3
                );
            }
            progress(0, export.progress().1);
            let mut frames = grana_engine::SceneCache::new();
            let mut shown: Option<u32> = None;
            let mut cache = grana_engine::Cache::new();
            let mut keys = grana_engine::KeyCache::new();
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
                if let Some(fault) = export_pressure() {
                    export.discard();
                    return Outcome::Failed { detail: fault };
                }
                let pose = export.pose();
                scene.set_time(pose.time);
                if shown != Some(pose.time) {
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
                            shown = Some(pose.time);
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
                if let Some(fault) = export_pressure() {
                    export.discard();
                    return Outcome::Failed { detail: fault };
                }
                let pumped = iteration.elapsed();
                if let Some(detail) = self.renderer.degraded() {
                    let failure = Fault::external(detail.to_string());
                    let installed = self.renderer.slots();
                    export.discard();
                    self.renderer.release();
                    self.ledger.refresh();
                    let next = installed
                        .saturating_sub(1)
                        .min(room.saturating_sub(1))
                        .max(2);
                    if next >= room || room <= 2 || attempts >= MAX_ATTEMPTS {
                        return Outcome::Failed { detail: failure };
                    }
                    limit = Some(limit.map_or(next, |current| current.min(next)));
                    #[cfg(test)]
                    {
                        self.retries += 1;
                        self.retry_limit = limit;
                        self.released_claim = Some(self.renderer.claimed());
                    }
                    continue 'attempt;
                }
                let rendered = frames.rendered().expect("the prepared scene is ready");
                let transferred = self.renderer.statistics();
                match export.render(
                    &mut self.renderer,
                    crate::export::Context {
                        device: &self.device,
                        queue: &self.queue,
                        ui: &mut ui,
                        composer: &mut self.composer,
                    },
                    &scene,
                    rendered,
                ) {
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
                let (frame, total) = export.progress();
                progress(frame, total);
            }
        }
    }

    fn initial_limit(&self) -> Option<usize> {
        #[cfg(test)]
        {
            self.initial_limit
        }
        #[cfg(not(test))]
        {
            None
        }
    }

    fn reserve(
        &mut self,
        pyramid: &grana_volume::Pyramid,
        allowance: u64,
        detail: grana_render::Detail,
        frame: FrameBudget,
        ceiling: u64,
    ) -> Result<(), String> {
        #[cfg(test)]
        if self.fail_reservation {
            self.fail_reservation = false;
            return Err("the graphics device is short of memory".to_string());
        }
        self.renderer.reserve(
            &self.device,
            pyramid,
            grana_render::Placement::new(allowance, detail, frame, 0, ceiling),
        )
    }

    fn split(&mut self, size: [u32; 2], footprint: Footprint) -> Result<(Claim, u64), Fault> {
        self.ledger.refresh();
        let total = self.ledger.total();
        let export = footprint.bytes();
        let owned = self.renderer.claimed();
        let others = self
            .ledger
            .claimed(Consumer::Render)
            .saturating_sub(owned)
            .saturating_add(self.ledger.claimed(Consumer::Inference))
            .saturating_add(self.ledger.claimed(Consumer::Restore))
            .saturating_add(self.ledger.claimed(Consumer::Export));
        let available = total.saturating_sub(others);
        if export >= available {
            return Err(Fault::TextureBudget {
                width: size[0],
                height: size[1],
                own: export as f64 / (1u64 << 20) as f64,
                consumers: others as f64 / (1u64 << 20) as f64,
                allowance: total as f64 / (1u64 << 20) as f64,
            });
        }
        let allowance = available - export;
        let claim =
            self.ledger
                .claim(Consumer::Export, export)
                .ok_or_else(|| Fault::TextureBudget {
                    width: size[0],
                    height: size[1],
                    own: export as f64 / (1u64 << 20) as f64,
                    consumers: others as f64 / (1u64 << 20) as f64,
                    allowance: total as f64 / (1u64 << 20) as f64,
                })?;
        if let Err(error) = self.renderer.rebudget(allowance) {
            drop(claim);
            return Err(Fault::external(error));
        }
        Ok((claim, allowance))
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
                wanted.push(*request);
                continue;
            }
            if index >= demanded && bytes.saturating_add(brick) > READ_BYTES {
                break;
            }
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
        let order = grana_volume::read_order(&fresh);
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

fn export_pressure() -> Option<Fault> {
    grana_gpu::relieve(Consumer::Export).map(|report| {
        Fault::external(format!(
            "the export ran out of graphics memory: {}",
            report.detail
        ))
    })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::sync::Arc;

    use grana_display::{Camera, OutputSize};
    use grana_scene::{Dataset, Scene};
    use grana_volume::{
        BrickData, BrickRequest, Calibration, ChannelInfo, Extent, Intensity, Level, NoData,
        PADDED_SIDE, Pyramid, Spacing, Statistics, VoxelData, VoxelFormat,
    };
    use grana_warp::Warps;

    use super::*;
    use crate::plan::Pose;
    use crate::task::{Bricks, NoSurfaces, Task};

    static GRAPHICS_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn graphics_tests() -> std::sync::MutexGuard<'static, ()> {
        GRAPHICS_TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    struct Synthetic;

    impl Bricks for Synthetic {
        fn read(&self, _: BrickRequest, _: &Warps, _: &Cancel) -> Result<BrickData, String> {
            let side = PADDED_SIDE as usize;
            let mut values = vec![0u8; side * side * side];
            for z in 0..side {
                for y in 0..side {
                    for x in 0..side {
                        values[(z * side + y) * side + x] =
                            (32 + ((x * 3 + y * 5 + z * 7) % 224)) as u8;
                    }
                }
            }
            Ok(BrickData::new(vec![VoxelData::U8(values)]))
        }

        fn empty(&self, _: BrickRequest, _: &Warps) -> Result<Option<NoData>, String> {
            Ok(None)
        }
    }

    struct CancelOnRead {
        cancel: Cancel,
    }

    impl Bricks for CancelOnRead {
        fn read(&self, _: BrickRequest, _: &Warps, _: &Cancel) -> Result<BrickData, String> {
            self.cancel.trigger();
            Ok(BrickData::new(vec![VoxelData::U8(vec![
                32u8;
                (PADDED_SIDE
                    as usize)
                    .pow(3)
            ])]))
        }

        fn empty(&self, _: BrickRequest, _: &Warps) -> Result<Option<NoData>, String> {
            Ok(None)
        }
    }

    fn task_with(size: [u32; 2], bricks: Arc<dyn Bricks>) -> Task {
        let levels = vec![
            Level::new(Extent::new(256, 256, 64), Spacing::new(1.0, 1.0, 1.0)),
            Level::new(Extent::new(128, 128, 32), Spacing::new(2.0, 2.0, 2.0)),
            Level::new(Extent::new(64, 64, 16), Spacing::new(4.0, 4.0, 4.0)),
            Level::new(Extent::new(32, 32, 8), Spacing::new(8.0, 8.0, 8.0)),
        ];
        let channel = ChannelInfo::new(
            "signal",
            [1.0, 1.0, 1.0],
            Statistics::of(Intensity::new(0.0, 255.0), 256),
            VoxelFormat::U8,
        )
        .with_window(Intensity::new(0.0, 255.0));
        let pyramid = Pyramid::new(levels, 1, vec![channel], 1, 1.0, Calibration::Recorded);
        let scene = Scene::new(Dataset::tiff("synthetic", pyramid));
        let mut camera = Camera::new(35.0);
        camera.fit(scene.dataset.world_size(), 1.0);
        let plan = crate::plan::Plan::picture(
            OutputSize::of(size[0], size[1]),
            Pose {
                time: 0,
                camera: camera.state(),
            },
            scene.region,
            NonZeroU32::new(1).expect("a picture draws one sample"),
        );
        Task {
            plan,
            scene,
            bricks,
            surfaces: Arc::new(NoSurfaces),
            language: grana_i18n::Language::English,
        }
    }

    fn task(size: [u32; 2]) -> Task {
        task_with(size, Arc::new(Synthetic))
    }

    fn picture(offline: &mut Offline, size: [u32; 2]) -> Vec<u8> {
        let cancel = Cancel::new();
        match offline.run(task(size), &cancel, &mut |_, _| {}) {
            Outcome::Picture { pixels, size: held } => {
                assert_eq!(held, size);
                assert!(pixels.iter().any(|value| *value != 0));
                pixels
            }
            Outcome::Complete { .. } => panic!("a picture destination completes a bare picture"),
            Outcome::Failed { detail } => panic!("the picture export failed: {detail}"),
            Outcome::Cancelled => panic!("the picture export is not cancelled"),
        }
    }

    #[test]
    fn failed_residency_replans_and_matches_a_direct_export() {
        let _guard = graphics_tests();
        let size = [256, 256];
        let Ok(mut failing) = Offline::headless() else {
            return;
        };
        failing.initial_limit = Some(20);
        failing.fail_reservation = true;
        let pixels = picture(&mut failing, size);
        assert_eq!(failing.retries, 1, "the failed reservation retried once");
        let limit = failing.retry_limit;
        assert!(limit.is_some(), "the retry chose a smaller capacity");
        drop(failing);
        let Ok(mut direct) = Offline::headless() else {
            return;
        };
        direct.initial_limit = limit;
        let expected = picture(&mut direct, size);
        assert_eq!(direct.retries, 0, "the direct export never retried");
        assert_eq!(
            pixels, expected,
            "a retried export renders the detail the available memory fits"
        );
    }

    #[test]
    fn a_reused_renderer_releases_its_residency_under_other_consumer_pressure() {
        let _guard = graphics_tests();
        let size = [256, 256];
        let Ok(headless) = Headless::shared() else {
            return;
        };
        let ledger = Arc::clone(headless.ledger());
        let Ok(mut offline) = Offline::headless() else {
            return;
        };
        let _ = picture(&mut offline, size);
        let previous = offline.renderer.claimed();
        assert!(previous > 1, "the first export holds a brick residency");
        assert_eq!(
            ledger.claimed(Consumer::Render),
            previous,
            "the ledger records the residency of the first export"
        );
        let spare = ledger.spare();
        let leave = (spare / 4).clamp(16 << 20, 96 << 20);
        if spare <= leave {
            return;
        }
        let _pressure = ledger
            .claim(Consumer::Render, spare - leave)
            .expect("another renderer claims the spare allowance");
        let available = ledger
            .total()
            .saturating_sub(ledger.claimed(Consumer::Render) - previous);
        offline.fail_reservation = true;
        offline.initial_limit = None;
        let pixels = picture(&mut offline, size);
        assert_eq!(offline.retries, 1, "the failed residency retried once");
        let released = offline
            .released_claim
            .expect("the failed reservation released its claim");
        assert!(
            released < previous,
            "the failed reservation released the old residency: {released} < {previous}"
        );
        let retired = offline.renderer.claimed();
        assert!(
            retired <= available,
            "the retried renderer converged inside the available allowance"
        );
        let limit = offline
            .retry_limit
            .expect("the retry chose a smaller capacity");
        drop(offline);
        let Ok(mut direct) = Offline::headless() else {
            return;
        };
        direct.initial_limit = Some(limit);
        let expected = picture(&mut direct, size);
        assert_eq!(direct.retries, 0, "the direct export never retried");
        assert_eq!(
            pixels, expected,
            "the reused renderer matches a direct export at the same capacity byte for byte"
        );
        drop(direct);
        drop(_pressure);
    }

    #[test]
    fn a_crowded_ledger_reports_a_texture_budget_instead_of_panicking() {
        let _guard = graphics_tests();
        let size = [512, 512];
        let Ok(headless) = Headless::shared() else {
            return;
        };
        let ledger = Arc::clone(headless.ledger());
        let Ok(mut offline) = Offline::headless() else {
            return;
        };
        let baseline = offline.renderer.claimed();
        let spare = ledger.spare();
        if spare <= (1 << 20) {
            return;
        }
        let _pressure = ledger
            .claim(Consumer::Restore, spare - (1 << 10))
            .expect("the restore claim consumes the spare allowance");
        let cancel = Cancel::new();
        let outcome = offline.run(task(size), &cancel, &mut |_, _| {});
        match outcome {
            Outcome::Failed {
                detail: grana_i18n::Fault::TextureBudget { .. },
            } => {}
            Outcome::Complete { .. } => panic!("a crowded ledger cannot complete an export"),
            Outcome::Picture { .. } => panic!("a crowded ledger cannot render a picture"),
            Outcome::Failed { detail } => {
                panic!("a crowded ledger reports its texture budget, not {detail}")
            }
            Outcome::Cancelled => panic!("an uncancelled export was cancelled"),
        }
        assert_eq!(offline.renderer.claimed(), baseline);
        assert!(grana_gpu::health().is_none());
        drop(_pressure);
        let pixels = picture(&mut offline, size);
        assert!(pixels.iter().any(|value| *value != 0));
        assert_eq!(ledger.claimed(Consumer::Export), 0);
        assert!(grana_gpu::health().is_none());
    }

    #[test]
    fn a_cancelled_export_releases_its_claim_and_the_device_stays_healthy() {
        let _guard = graphics_tests();
        let Ok(headless) = Headless::shared() else {
            return;
        };
        let ledger = Arc::clone(headless.ledger());
        let Ok(mut offline) = Offline::headless() else {
            return;
        };
        let baseline = offline.renderer.claimed();
        let cancel = Cancel::new();
        let task = task_with(
            [256, 256],
            Arc::new(CancelOnRead {
                cancel: cancel.clone(),
            }),
        );
        let outcome = offline.run(task, &cancel, &mut |_, _| {});
        assert!(
            matches!(outcome, Outcome::Cancelled),
            "the cancelled export reports cancellation"
        );
        assert_eq!(offline.renderer.claimed(), baseline);
        assert_eq!(ledger.claimed(Consumer::Export), 0);
        assert!(grana_gpu::health().is_none());
        let pixels = picture(&mut offline, [256, 256]);
        assert!(pixels.iter().any(|value| *value != 0));
    }
}
