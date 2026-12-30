use super::allocate;
use super::arrival::{Footprint, Renewal, Stream};
use super::draw;
use super::plan::{self, Adapt};
use super::resolve;
use super::signature::channel_style;
use super::timing::{self, Begin};
use super::view::View;
use super::*;
use crate::profile::{self, Marks, Profiler};
use glam::{Mat4, Vec3};

const MARCH_SUBMISSION_MS: f32 = 500.0;

#[derive(Clone, Copy)]
pub(super) struct Shot {
    pub(super) view: View,
    pub(super) slice: bool,
    pub(super) transparent: bool,
    pub(super) translucent: bool,
    pub(super) surfaces: bool,
    pub(super) splats: bool,
    pub(super) volume: bool,
}

impl Shot {
    pub(super) fn of(frame: &Frame<'_, '_>, transparent: bool) -> Self {
        let slice = frame.camera.slice().is_some();
        Self {
            view: View::new(frame.viewport, frame.size),
            slice,
            transparent,
            translucent: transparent && !slice,
            surfaces: !frame.scene.layers.is_empty(),
            splats: !frame.scene.splats.is_empty(),
            volume: frame
                .scene
                .channels
                .iter()
                .any(|row| row.visible && row.opacity > 0.0),
        }
    }

    pub(super) fn demand(self) -> budget::Demand {
        budget::Demand {
            surfaces: self.surfaces,
            volume: self.volume,
            transparent: self.transparent,
            splats: self.splats,
            temporal: true,
        }
    }
}

struct Prepared {
    shot: Shot,
    data: FrameData,
    started: timing::Started,
    shadow: plan::ShadowPlan,
    rebuilt: bool,
    ready: bool,
    stamp: u64,
}

enum Halt {
    Blank,
    Hold(Box<FrameInfo>),
    Fail(String),
}

impl Renderer {
    pub(super) fn render(
        &mut self,
        device: &Device,
        queue: &Queue,
        target: &mut FrameTarget,
        frame: Frame<'_, '_>,
        shot: Shot,
    ) -> Result<FrameInfo, String> {
        self.render_with(device, queue, target, frame, shot)
    }

    fn render_with(
        &mut self,
        device: &Device,
        queue: &Queue,
        target: &mut FrameTarget,
        frame: Frame<'_, '_>,
        shot: Shot,
    ) -> Result<FrameInfo, String> {
        let started = std::time::Instant::now();
        let outcome = self.render_inner(device, queue, target, frame, shot);
        self.cadence.total += started.elapsed().as_secs_f64();
        outcome
    }

    fn render_inner(
        &mut self,
        device: &Device,
        queue: &Queue,
        target: &mut FrameTarget,
        frame: Frame<'_, '_>,
        shot: Shot,
    ) -> Result<FrameInfo, String> {
        if let Some(report) = grana_gpu::health() {
            return Err(report.detail);
        }
        let watchdog = self.profiler.as_ref().map_or_default(Profiler::watchdog);
        self.info_mut().submissions = 0;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.frame"),
        });
        profile::begin(self.profiler.as_mut(), &mut encoder);
        self.transfer.encode(&mut encoder);
        self.info_mut().drawn = false;
        self.info_mut().composed = false;
        self.info_mut().samples = 0;
        self.info_mut().stamp = 0;
        self.info_mut().limit = frame.delivery.samples();
        self.info_mut().presented = self.residence.shown();
        let preparing = std::time::Instant::now();
        let prepared = match self.prepare(device, &mut encoder, target, &frame, shot) {
            Ok(prepared) => prepared,
            Err(Halt::Blank) => {
                blank(&mut encoder, frame.target);
                let (counters, _) = self.transfer.submit(encoder, queue)?;
                self.transferred += counters;
                return Ok(self.info());
            }
            Err(Halt::Hold(info)) => {
                self.waits += 1;
                let (counters, _) = self.transfer.submit(encoder, queue)?;
                self.transferred += counters;
                return Ok(*info);
            }
            Err(Halt::Fail(detail)) => {
                self.transfer.submit(encoder, queue)?;
                return Err(detail);
            }
        };
        self.cadence.prepared += preparing.elapsed().as_secs_f64();
        self.info_mut().stamp = prepared.stamp;
        let mut footprint = std::mem::take(&mut self.footprint);
        let renewal = self.renew(target, &prepared, &mut footprint);
        self.info_mut().accumulated = target.reported();
        let traced = (renewal.global || renewal.masked || prepared.started.regenerated)
            && std::env::var_os("GRANA_TRACE").is_some();
        if traced {
            eprintln!(
                "renew acc={} fresh={} phase={} refresh={} changed={} moved={} regenerated={} masked={}",
                target.accumulated,
                target.fresh,
                target.phase,
                prepared.started.refresh,
                prepared.started.changed,
                prepared.started.moved,
                prepared.started.regenerated,
                renewal.masked
            );
        }
        let remaining = frame.delivery.samples().saturating_sub(target.reported());
        if remaining == 0 {
            self.footprint = footprint;
            self.info_mut().drawn = true;
            self.info_mut().composed = true;
            self.info_mut().accumulated = target.reported();
            self.info_mut().stamp = prepared.stamp;
            self.show(device, &mut encoder, target, &frame, prepared.ready);
            self.residence.mark_shown(frame.time);
            self.info_mut().presented = Some(frame.time);
            let (counters, submitted) = self.transfer.submit(encoder, queue)?;
            self.transferred += counters;
            self.info_mut().submissions += 1;
            self.pending.push_back(submitted);
            while self.pending.len() > crate::renderer::RUNAHEAD {
                let oldest = self
                    .pending
                    .pop_front()
                    .expect("an overlong runahead holds an oldest frame");
                grana_gpu::drain_with(device, Some(oldest), watchdog)?;
            }
            return Ok(self.info());
        }
        let encoding = std::time::Instant::now();
        if let Some(profiler) = self.profiler.as_mut() {
            profiler.mark(&mut encoder);
        }
        let mut encoder = self.record(device, queue, encoder, target, &frame, &prepared)?;
        let dirty = renewal
            .masked
            .then(|| (footprint.words(), footprint.tiles()));
        self.accumulate(device, &mut encoder, target, renewal.global, dirty);
        self.footprint = footprint;
        if let Some(profiler) = self.profiler.as_mut() {
            profiler.mark(&mut encoder);
        }
        self.show(device, &mut encoder, target, &frame, prepared.ready);
        if let Some(profiler) = self.profiler.as_mut() {
            profiler.mark(&mut encoder);
        }
        let encoded = encoding.elapsed().as_secs_f64();
        self.info_mut().submissions += 1;
        let submitting = std::time::Instant::now();
        let (counters, submitted) = self.transfer.submit(encoder, queue)?;
        self.transferred += counters;
        let submitted_in = submitting.elapsed().as_secs_f64();
        self.pending.push_back(submitted);
        while self.pending.len() > crate::renderer::RUNAHEAD {
            let oldest = self
                .pending
                .pop_front()
                .expect("an overlong runahead holds an oldest frame");
            let waiting = std::time::Instant::now();
            grana_gpu::drain_with(device, Some(oldest), watchdog)?;
            self.cadence.waited += waiting.elapsed().as_secs_f64();
            self.cadence.drained += 1;
        }
        self.cadence.quanta += 1;
        self.cadence.encode += encoded;
        self.cadence.submit += submitted_in;
        self.info_mut().accumulated = target.reported();
        profile::resolve(self.profiler.as_mut(), device, queue);

        if std::env::var_os("GRANA_TRACE").is_some() {
            eprintln!(
                "sample acc={} gen={} history={} settled={}",
                self.info().accumulated,
                self.residence.generation(),
                self.info().history,
                self.info().settled,
            );
        }
        Ok(self.info())
    }

    pub(super) fn transparency(&mut self, frame: &Frame<'_, '_>) -> bool {
        if !frame.scene.splats.is_empty() {
            return true;
        }
        let version = frame.scene.versions.appearance();
        if let Some((held, transparent)) = self.transparency
            && held == version
        {
            return transparent;
        }
        let transparent = frame
            .scene
            .layers
            .iter()
            .flat_map(|layer| layer.styles.iter())
            .any(|style| style.visible() && style.transparent());
        self.transparency = Some((version, transparent));
        transparent
    }

    fn prepare(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        frame: &Frame<'_, '_>,
        shot: Shot,
    ) -> Result<Prepared, Halt> {
        let view = shot.view;
        let switched = self.times.get(&frame.slot) != Some(&frame.time);
        self.times.insert(frame.slot, frame.time);
        self.delivery = frame.delivery;
        self.viewports.insert(self.current, frame.viewport);
        self.regions.insert(self.current, view.region);
        self.sequence = self.sequence.wrapping_add(1);
        let content = u64::from(self.residence.content());
        let splat_budget = self.splat_budget();
        let current = self.current;
        let Self {
            layouts,
            resources,
            gtao,
            meshes,
            splats,
            sections,
            sliced,
            export_level,
            pin,
            infos,
            residence,
            pipelines,
            layers: layer_limit,
            transfer,
            ..
        } = self;
        let info = infos.entry(current).or_default();
        let Some(resources) = resources.as_mut() else {
            return Err(Halt::Blank);
        };
        let scene = frame.scene;
        assert_eq!(
            scene.channels.len(),
            resources.channels,
            "the scene carries one row per channel"
        );
        assert!(
            frame.time < resources.pyramid.frame_count(),
            "the requested frame lies inside the time series"
        );
        sliced.insert(current, shot.slice);
        let section_placement = frame.camera.slice().map(|slice| {
            let level = resources.pyramid.level(0);
            let index = level.slice_index(slice.axis(), frame.camera.pivot().to_array());
            SectionPlacement {
                plane: slice.plane(Vec3::from(level.slice_center(slice.axis(), index))),
                axis: u8::try_from(slice.axis()).expect("a slice follows one of three voxel axes"),
                index,
            }
        });
        let slice_plane = section_placement.map(|placement| placement.plane);
        let section_probe = std::time::Instant::now();
        let section_before = transfer.pending().payload;
        sections.prepare(device, transfer, layouts, encoder, scene, section_placement);
        let section_time = section_probe.elapsed();
        let section_payload = transfer.pending().payload - section_before;
        let forgotten = resources.atlas.remember(frame.time);
        resources.drop_hollows(&forgotten);
        let probe = std::time::Instant::now();
        let outlook = residence.adapt(
            frame.slot,
            Adapt {
                volume: shot.volume,
                pyramid: &resources.pyramid,
                camera: frame.camera,
                region: frame.region,
                view,
                budget: resources.atlas.slots(),
                size: frame.size,
                time: frame.time,
                versions: scene.versions,
                awaits: frame.delivery.awaits(),
                level: *export_level,
                pin: *pin,
                first: resources.arena.first(),
                atlas: &resources.atlas,
            },
        );
        resources.retire(frame.time, outlook.window.target);
        let pins = residence.pins();
        resources.atlas.protect(&pins);
        let channel = channel_style(scene.channels);
        if residence.style_outdated(channel) {
            resources.scene.publish(
                device,
                transfer,
                encoder,
                &resources.pyramid,
                scene.channels,
            );
            residence.set_style(channel);
        }
        let stale = residence.passes_outdated(scene.versions);
        info.settled = outlook.settled;
        info.awaiting = outlook.awaiting;
        info.view = outlook.view;
        info.truncated = outlook.truncated;
        info.starved = outlook.starved;
        info.surfaces = SurfaceInfo::default();
        let adapt_time = probe.elapsed();
        let planned = std::time::Instant::now();
        plan::prepare(plan::Tables {
            bricks: &mut resources.bricks,
            pyramid: &resources.pyramid,
            window: outlook.window,
            atlas: &resources.atlas,
            arena: &resources.arena,
            time: frame.time,
            content: residence.content(),
        });
        resources.publish(transfer, encoder);
        let plan_time = planned.elapsed();
        let counters = transfer.pending();
        if std::env::var_os("GRANA_TRACE").is_some() {
            let (cut_seconds, write_seconds, hits, misses) = sections.probe();
            eprintln!(
                "prepare adapt={:.1}ms plan={:.1}ms section={:.1}ms cut={:.1}ms write={:.1}ms hits={} misses={} payload={:.1}MiB section_payload={:.1}MiB copies={} bricks={}",
                adapt_time.as_secs_f64() * 1.0e3,
                plan_time.as_secs_f64() * 1.0e3,
                section_time.as_secs_f64() * 1.0e3,
                cut_seconds * 1.0e3,
                write_seconds * 1.0e3,
                hits,
                misses,
                counters.payload as f64 / (1u64 << 20) as f64,
                section_payload as f64 / (1u64 << 20) as f64,
                counters.copies,
                counters.bricks,
            );
        }
        let table = plan::table(&resources.bricks, outlook.window);
        let march = plan::ray(frame.camera, table, view.height);
        if let Err(detail) = allocate::targets(
            device,
            layouts,
            gtao,
            target,
            frame.size,
            shot,
            *layer_limit,
        ) {
            return Err(Halt::Fail(detail));
        }
        if frame.delivery.holds() && !outlook.settled && !outlook.truncated {
            info.rebuilt = false;
            return Err(Halt::Hold(Box::new(*info)));
        }
        let planned = plan::shadow(plan::ShadowFrame {
            scene,
            pyramid: &resources.pyramid,
            versions: scene.versions,
            summary: &mut resources.summary,
        });
        let ray = crate::frame::Ray {
            step: march.step,
            bound: march.bound,
            channels: resources.channels,
        };
        let data = plan::data(plan::Frame {
            camera: frame.camera,
            region: frame.region,
            clip: frame.clip,
            slice: slice_plane,
            view,
            time: frame.time,
            ladder: plan::ladder(&resources.bricks, outlook.window),
            scene,
            ray,
            space: planned.space,
            translucent: shot.translucent,
            content: residence.content(),
            occupancy: resources.occupancy.stride(),
            channels: &resources.scene,
            oit: target.oit.as_ref(),
        });
        let signature = Signature {
            data: &data,
            versions: scene.versions,
            channels: channel,
            content,
        };
        let stamp = signature.frame(
            outlook.window,
            frame.time,
            frame.size,
            frame.viewport,
            frame.exposure,
            shot.transparent,
        );
        self.stamps.insert(current, stamp);
        info.stamp = stamp;
        let started = timing::begin(Begin {
            target,
            window: outlook.window,
            switched,
            content: signature.content,
            generation: residence.generation(),
            march: signature.march(),
            composite: signature.composite(),
            shadowing: signature.shadowing(),
            splats: scene.versions.splats(),
            lens: signature::lens(&data),
            camera: Mat4::from_cols_array_2d(&data.view_projection),
        });
        if stale || started.remarched || started.recomposited {
            if shot.surfaces {
                meshes
                    .get_or_insert_with(|| {
                        MeshPasses::new(device, layouts, resources.surface_bytes(), pipelines)
                    })
                    .set(device, transfer, encoder, layouts, scene);
            } else if let Some(passes) = meshes.as_mut() {
                passes.clear();
            }
        }
        if started.resplatted || started.remarched || started.recomposited {
            if shot.splats {
                splats
                    .get_or_insert_with(|| SplatPasses::new(device, layouts, pipelines))
                    .set(
                        device,
                        transfer,
                        encoder,
                        layouts,
                        scene.splats,
                        splat_budget,
                    );
            } else if let Some(passes) = splats.as_mut() {
                passes.clear();
            }
        }
        if stale {
            residence.load_passes(scene.versions);
        }
        info.surfaces = match shot.surfaces && !shot.slice {
            true => meshes.as_ref().map_or_else(
                || SurfaceInfo::absent(scene.layers.len()),
                MeshPasses::surface,
            ),
            false => SurfaceInfo::default(),
        };
        Ok(Prepared {
            shot,
            data,
            started,
            shadow: planned,
            rebuilt: stale,
            ready: outlook.ready,
            stamp,
        })
    }

    fn record(
        &mut self,
        device: &Device,
        queue: &Queue,
        encoder: CommandEncoder,
        target: &mut FrameTarget,
        frame: &Frame<'_, '_>,
        prepared: &Prepared,
    ) -> Result<CommandEncoder, String> {
        let current = self.current;
        let Self {
            layouts,
            resources,
            volume,
            surface: surface_pass,
            oit_resolve,
            meshes,
            splats,
            sections,
            infos,
            residence,
            dummy_ao,
            dummy_oit,
            profiler,
            transfer,
            transferred,
            ..
        } = self;
        let info = infos.entry(current).or_default();
        let Some(resources) = resources.as_mut() else {
            return Ok(encoder);
        };
        let shot = prepared.shot;
        let view = shot.view;
        let phase = target.phase;
        let offset = crate::sobol::offset(phase / 2, phase % 2);
        let mut data = prepared.data;
        data.march[3] = crate::frame::STEP_SCALE;
        data.jitter = [offset.x, offset.y, 0.0, (phase % 2) as f32];
        data.tag[1] = phase;
        data.lens = crate::frame::lens(
            frame.camera,
            phase % crate::temporal::APERTURE_PHASE,
            crate::temporal::APERTURE_PHASE,
            view.aspect,
        );
        data.tag[2] = splats.as_ref().map_or(0, SplatPasses::count);
        let mut encoder = encoder;
        resources.scene.write_frame(transfer, &mut encoder, data);
        info.rebuilt = prepared.rebuilt;
        if let Some(passes) = meshes.as_mut() {
            passes.write_uniforms(transfer, &mut encoder, &data, frame.scene.shading);
        }
        if let Some(passes) = splats.as_mut() {
            passes.cull_volume(transfer, &mut encoder, resources.scene.group(), &data);
        }
        if !shot.slice
            && let Some(passes) = meshes.as_mut()
        {
            passes.cull(transfer, &mut encoder, resources.scene.group(), &data);
        }
        let features = draw::Features {
            region: view.region,
            slice: shot.slice,
            translucent: shot.translucent,
            volume: shot.volume,
            surfaces: shot.surfaces,
            depth: true,
            march: true,
        };
        let plan = volume.plan(view.region);
        let marching = features.march
            && features.volume
            && !features.slice
            && target.volume.is_some()
            && plan.bands() > 0;
        let bands = marching.then(|| volume.bands(device, queue, &plan));
        let measured = profiler
            .as_ref()
            .and_then(|profiler| profiler.worst_march());
        let chunks = if marching {
            plan.chunks(
                measured,
                MARCH_SUBMISSION_MS,
                volume.submission_workgroups(),
            )
        } else {
            Vec::new()
        };
        let split = chunks.len() > 1;
        {
            let mut marks = Marks::of(profiler.as_mut());
            draw::prelude(
                draw::Prelude {
                    encoder: &mut encoder,
                    target,
                    scene: frame.scene,
                    shadow: Some(&mut resources.shadow),
                    keys: prepared.shadow,
                    meshes: meshes.as_ref(),
                    features,
                },
                &mut marks,
            );
        }
        if split {
            let (counters, _) = transfer.submit(encoder, queue)?;
            *transferred += counters;
            info.submissions += 1;
            let bands = bands.as_ref().expect("a marching frame holds its bands");
            for range in chunks {
                let mut part = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("grana.frame.march"),
                });
                {
                    let mut marks = Marks::of(profiler.as_mut());
                    draw::march(
                        draw::March {
                            encoder: &mut part,
                            target: &*target,
                            table: &resources.scene,
                            level: &resources.level_group,
                            atlas: resources.atlas.group(),
                            occupancy: &resources.occupancy_group,
                            volume_pass: &*volume,
                            data: &data,
                            features,
                        },
                        &plan,
                        bands,
                        range,
                        &mut marks,
                    );
                }
                queue.submit([part.finish()]);
                info.submissions += 1;
            }
            encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("grana.frame.post"),
            });
        } else if marching {
            let bands = bands.as_ref().expect("a marching frame holds its bands");
            let range = chunks
                .into_iter()
                .next()
                .expect("a marching frame holds a march chunk");
            let mut marks = Marks::of(profiler.as_mut());
            draw::march(
                draw::March {
                    encoder: &mut encoder,
                    target: &*target,
                    table: &resources.scene,
                    level: &resources.level_group,
                    atlas: resources.atlas.group(),
                    occupancy: &resources.occupancy_group,
                    volume_pass: &*volume,
                    data: &data,
                    features,
                },
                &plan,
                bands,
                range,
                &mut marks,
            );
        }
        {
            let mut marks = Marks::of(profiler.as_mut());
            draw::post(
                draw::Post {
                    device,
                    transfer,
                    layouts,
                    encoder: &mut encoder,
                    target,
                    table: &resources.scene,
                    level: &resources.level_group,
                    atlas: resources.atlas.group(),
                    shadow: Some(&resources.shadow),
                    volume_pass: &*volume,
                    surface: surface_pass,
                    oit_resolve,
                    meshes: meshes.as_ref(),
                    splats: splats.as_ref(),
                    sections,
                    data: &data,
                    features,
                    sample: phase,
                    dummy_ao,
                    dummy_oit,
                },
                &mut marks,
            );
        }
        target.accumulated = target.accumulated.saturating_add(1);
        target.fresh = target.fresh.saturating_add(1);
        target.phase = target.phase.wrapping_add(1);
        info.drawn = true;
        info.accumulated = target.reported();
        info.samples = info.samples.saturating_add(1);
        info.composed = true;
        info.presented = Some(frame.time);
        residence.mark_shown(frame.time);
        Ok(encoder)
    }

    fn renew(
        &self,
        target: &mut FrameTarget,
        prepared: &Prepared,
        footprint: &mut Footprint,
    ) -> Renewal {
        let renewal = footprint.renew(Stream {
            reset: prepared.started.resets_accumulation(),
            regenerated: prepared.started.regenerated,
            previous: target.arrival,
            epoch: self.arrival_epoch,
            flood: self.arrival_flood,
            bounds: &self.arrivals,
            projection: Mat4::from_cols_array_2d(&prepared.data.view_projection),
            region: prepared.shot.view.region,
        });
        target.arrival = Some(self.arrival_epoch);
        if renewal.global {
            target.accumulated = 0;
            target.fresh = 0;
        } else if renewal.masked {
            target.fresh = 0;
        }
        renewal
    }

    fn accumulate(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        global: bool,
        dirty: Option<(&[u32], [u32; 2])>,
    ) {
        let current = self.current;
        let Self {
            temporal,
            resources,
            infos,
            transfer,
            ..
        } = self;
        let info = infos.entry(current).or_default();
        let Some(resources) = resources.as_ref() else {
            return;
        };
        if target.temporal.is_none() {
            info.history = false;
            return;
        }
        let valid = !global;
        let region = self.regions[&current];
        resolve::accumulate(resolve::Accumulate {
            device,
            transfer,
            encoder,
            temporal,
            scene: resources.scene.group(),
            target,
            region,
            valid,
            dirty,
        });
        info.history = true;
        info.accumulated = target.reported();
    }

    fn show(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        frame: &Frame<'_, '_>,
        ready: bool,
    ) {
        if !ready || !self.info().drawn {
            return;
        }
        let Self {
            present,
            overlay,
            transparent,
            transfer,
            ..
        } = self;
        let view = View::new(frame.viewport, frame.size);
        resolve::present(resolve::Present {
            device,
            transfer,
            encoder,
            pass: present,
            target,
            overlay,
            overlays: frame.scene.overlays,
            surface: frame.target,
            region: view.region,
            exposure: frame.exposure,
            transparent: *transparent,
            direct: frame.scene.direct_color(),
        });
    }
}

fn blank(encoder: &mut CommandEncoder, target: &TextureView) {
    let _ = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some("grana.blank"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: LoadOp::Clear(wgpu::Color::BLACK),
                store: StoreOp::Store,
            },
        })],
        ..Default::default()
    });
}
