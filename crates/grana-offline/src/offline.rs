use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use grana_engine::RenderedScene;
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

pub enum Outcome {
    Complete { path: PathBuf },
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
}

impl Offline {
    pub fn headless() -> Result<Self, Fault> {
        let headless = Headless::shared().map_err(|error| Fault::external(error.to_string()))?;
        let pipelines = headless.pipelines().clone();
        let ledger = Arc::clone(headless.graphics().ledger());
        let renderer = Renderer::new(
            &headless.device,
            &headless.queue,
            grana_gpu::HEADLESS_FORMAT,
            &ledger,
            &pipelines,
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
        let Task {
            plan,
            mut scene,
            bricks,
            surfaces,
            language,
        } = task;
        scene.region = plan.region;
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
        if let Destination::Lineage { path, set } = &plan.destination {
            progress(0, 1);
            let surface = crate::surface::Surface {
                device: &self.device,
                queue: &self.queue,
                format: self.format,
                pipelines: &self.pipelines,
            };
            let outcome =
                match crate::lineage::write(&surface, &scene, *set, path, plan.size.to_array()) {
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
        let size = plan.size.to_array();
        let mut demand = grana_engine::demand(&scene);
        demand.set_transparent(demand.transparent() || plan.transparent);
        let needed = match plan::residency(&plan, &pyramid, demand.volume()) {
            Ok(needed) => needed,
            Err(detail) => return Outcome::Failed { detail },
        };
        let footprint = match Footprint::of(&self.device, self.format, size) {
            Ok(footprint) => footprint,
            Err(detail) => return Outcome::Failed { detail },
        };
        let (claim, allowance) = match self.split(size, footprint) {
            Ok(split) => split,
            Err(detail) => return Outcome::Failed { detail },
        };
        if std::env::var_os("GRANA_TRACE").is_some() {
            eprintln!(
                "budget total={:.1}MiB spare={:.1}MiB render={:.1}MiB export={:.1}MiB",
                self.ledger.total() as f64 / (1u64 << 20) as f64,
                self.ledger.spare() as f64 / (1u64 << 20) as f64,
                allowance as f64 / (1u64 << 20) as f64,
                footprint.bytes() as f64 / (1u64 << 20) as f64
            );
        }
        let ceiling = allowance;
        let frame = FrameBudget::new(size, demand);
        let layout_started = std::time::Instant::now();
        let room = match self.renderer.capacity(
            &self.device,
            &pyramid,
            grana_render::Placement::new(
                allowance,
                grana_render::Detail::new(needed.detail.level(), usize::MAX / 4),
                frame,
                0,
                ceiling,
            ),
        ) {
            Ok(room) => room,
            Err(error) => {
                return Outcome::Failed {
                    detail: Fault::external(error.to_string()),
                };
            }
        };
        let mut detail = needed.detail;
        let mut levels = needed.levels.clone();
        let mut hollow = Vec::new();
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
                    scanned
                        .hollow
                        .iter()
                        .map(|(_, _, v)| v.len())
                        .sum::<usize>(),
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
        if let Err(error) = self.renderer.reserve(
            &self.device,
            &pyramid,
            grana_render::Placement::new(allowance, detail, frame, 0, ceiling),
        ) {
            return Outcome::Failed {
                detail: Fault::external(error.to_string()),
            };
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
        let samples = match demand.volume() {
            true => plan.samples.get(),
            false => 1,
        };
        self.renderer.begin_export(samples);
        self.renderer.set_profiling(true);
        self.passes = None;
        self.profiled = 0;
        let mut export = match Export::start(
            plan,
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
        if traced {
            let started = layout_started.elapsed();
            eprintln!(
                "layout capacity={room} reserve={:.1}ms start={:.1}ms",
                reserved.as_secs_f64() * 1.0e3,
                started.saturating_sub(reserved).as_secs_f64() * 1.0e3
            );
        }
        progress(0, export.progress().1);
        let mut prepared: Option<(u32, grana_engine::Targets, u64, RenderedScene)> = None;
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
                                    && let Err(fault) = scene.install_optional(set, pose.time, None)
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
            let targets = match grana_engine::plan_with(&scene, export.lens(), &mut cache) {
                Ok(targets) => targets,
                Err(error) => {
                    export.discard();
                    return Outcome::Failed {
                        detail: Fault::external(error.to_string()),
                    };
                }
            };
            let topology = keys.key(&scene).topology();
            let stale = prepared.as_ref().is_none_or(|(time, cached, key, _)| {
                *time != pose.time || *cached != targets || *key != topology
            });
            if stale {
                let budget = self.renderer.splat_budget();
                match grana_engine::frame(&scene, &targets, &mut cache, budget) {
                    Ok(rendered) => prepared = Some((pose.time, targets, topology, rendered)),
                    Err(error) => {
                        export.discard();
                        return Outcome::Failed {
                            detail: Fault::external(error.to_string()),
                        };
                    }
                }
            }
            let planned = iteration.elapsed();
            let prepped = iteration.saturating_duration_since(wake);
            if let Err(detail) = self.pump(&bricks, &scene, &mut bricks_held) {
                export.discard();
                return Outcome::Failed { detail };
            }
            let pumped = iteration.elapsed();
            if let Some(detail) = self.renderer.degraded() {
                export.discard();
                return Outcome::Failed {
                    detail: Fault::external(detail.to_string()),
                };
            }
            let rendered = &prepared.as_ref().expect("the prepared scene is ready").3;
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

    fn split(&mut self, size: [u32; 2], footprint: Footprint) -> Result<(Claim, u64), Fault> {
        let total = self.ledger.total();
        let export = footprint.bytes();
        let others = self.ledger.claimed(Consumer::Inference);
        if export.saturating_add(others) >= total {
            return Err(Fault::TextureBudget {
                width: size[0],
                height: size[1],
                own: export as f64 / (1u64 << 20) as f64,
                consumers: others as f64 / (1u64 << 20) as f64,
                allowance: total as f64 / (1u64 << 20) as f64,
            });
        }
        let allowance = total - export - others;
        self.renderer
            .rebudget(allowance)
            .map_err(|error| Fault::external(error.to_string()))?;
        let claim = self
            .ledger
            .claim(Consumer::Export, export)
            .expect("an export claims the allowance the split leaves");
        Ok((claim, allowance))
    }

    fn pump(
        &mut self,
        bricks: &Arc<dyn Bricks>,
        scene: &Scene,
        held: &mut probe::Cache,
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
