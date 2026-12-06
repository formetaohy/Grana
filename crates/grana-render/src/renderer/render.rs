use super::allocate::{self, Needed};
use super::draw;
use super::plan::{self, Adapt};
use super::resolve;
use super::signature::channel_style;
use super::timing::{self, Begin};
use super::view::View;
use super::*;
use crate::frame::Solid;
use crate::profile::{self, Marks};
use glam::Mat4;

#[derive(Clone, Copy)]
pub(super) struct Shot {
    pub(super) view: View,
    pub(super) assured: bool,
    pub(super) slice: bool,
    pub(super) transparent: bool,
    pub(super) translucent: bool,
    pub(super) surfaces: bool,
    pub(super) splats: bool,
    pub(super) volume: bool,
    pub(super) projection: bool,
}

impl Shot {
    pub(super) fn of(frame: &Frame<'_, '_>, transparent: bool) -> Self {
        let slice = frame.camera.slice().is_some();
        let rows = frame.scene.channels.iter();
        Self {
            view: View::new(frame.viewport, frame.size),
            assured: frame.delivery.assures(),
            slice,
            transparent,
            translucent: transparent && !slice,
            surfaces: !frame.scene.layers.is_empty(),
            splats: !frame.scene.splats.is_empty(),
            volume: rows.clone().any(|row| row.visible && row.opacity > 0.0),
            projection: rows
                .filter(|row| row.visible && row.opacity > 0.0)
                .any(|row| row.volume.mode() == grana_volume::VolumeMode::Maximum),
        }
    }

    pub(super) fn demand(self) -> budget::Demand {
        budget::Demand {
            surfaces: self.surfaces,
            volume: self.volume,
            projection: self.projection,
            transparent: self.transparent,
            splats: self.splats,
            temporal: true,
        }
    }
}

struct Prepared {
    shot: Shot,
    data: FrameData,
    shadow_data: FrameData,
    started: timing::Started,
    shadow: plan::ShadowPlan,
    rebuilt: bool,
    ready: bool,
    stride: u32,
    reach: f32,
    batch: Option<Batch>,
    sweeping: bool,
    projection: bool,
    tau: Option<wgpu::Buffer>,
    streamed: bool,
    lanes: u32,
}

#[derive(Clone, Copy)]
struct Batch {
    slab: Option<crate::slab::Slab>,
    step: crate::sweep::Step,
    more: bool,
}

enum Halt {
    Blank,
    Hold(FrameInfo),
    Fail(String),
}

impl Renderer {
    fn sample_budget(delivery: Delivery) -> u32 {
        delivery
            .samples()
            .map_or(crate::temporal::SAMPLE_BUDGET, |samples| samples.get())
    }

    pub(super) fn render(
        &mut self,
        device: &Device,
        queue: &Queue,
        target: &mut FrameTarget,
        frame: Frame<'_, '_>,
        shot: Shot,
    ) -> Result<FrameInfo, String> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.frame"),
        });
        self.info.drawn = false;
        self.info.composed = false;
        self.info.samples = 0;
        self.info.presented = self.residence.shown();
        profile::begin(self.profiler.as_mut(), &mut encoder);
        let mut prepared = match self.prepare(device, queue, &mut encoder, target, &frame, shot) {
            Ok(prepared) => prepared,
            Err(Halt::Blank) => {
                blank(&mut encoder, frame.target);
                queue.submit([encoder.finish()]);
                return Ok(self.info);
            }
            Err(Halt::Hold(info)) => {
                self.waits += 1;
                queue.submit([encoder.finish()]);
                return Ok(info);
            }
            Err(Halt::Fail(detail)) => {
                queue.submit([encoder.finish()]);
                return Err(detail);
            }
        };
        if prepared.batch.is_some() {
            self.march(device, queue, &mut encoder, target, &frame, &mut prepared);
            if let Some(profiler) = self.profiler.as_mut() {
                profiler.close(&mut encoder);
            }
            queue.submit([encoder.finish()]);
            profile::resolve(self.profiler.as_mut(), device, queue);
            self.advance(&prepared);
            self.register();
            return Ok(self.info);
        }
        if let Some(profiler) = self.profiler.as_mut() {
            profiler.mark(&mut encoder);
        }
        queue.submit([encoder.finish()]);
        let stride = prepared.stride;
        if prepared.started.resets_age() {
            target.age = 0;
        }
        for _ in 0..stride {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("grana.sample"),
            });
            self.record(device, queue, &mut encoder, target, &frame, &mut prepared);
            self.accumulate(device, queue, &mut encoder, target, &frame, &prepared);
            if let Some(profiler) = self.profiler.as_mut() {
                profiler.mark(&mut encoder);
            }
            queue.submit([encoder.finish()]);
        }
        if frame.delivery.judges()
            && let Err(detail) = self.judge(device, queue, target, &frame, &prepared)
        {
            self.register();
            return Err(detail);
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.present"),
        });
        if let Some(profiler) = self.profiler.as_mut() {
            profiler.mark(&mut encoder);
        }
        self.show(device, queue, &mut encoder, target, &frame, prepared.ready);
        if let Some(profiler) = self.profiler.as_mut() {
            profiler.mark(&mut encoder);
        }
        queue.submit([encoder.finish()]);
        profile::resolve(self.profiler.as_mut(), device, queue);
        self.register();
        Ok(self.info)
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
        queue: &Queue,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        frame: &Frame<'_, '_>,
        shot: Shot,
    ) -> Result<Prepared, Halt> {
        let view = shot.view;
        let switched = self.time != frame.time;
        self.time = frame.time;
        self.delivery = frame.delivery;
        self.viewport = Some(frame.viewport);
        self.present_region = Some(view.region);
        self.sequence = self.sequence.wrapping_add(1);
        let content = self.residence.generation();
        let stride = if self.profiling() {
            1
        } else {
            match frame.delivery.samples() {
                Some(samples) => samples.get(),
                None => self.convergence.stride(target.age),
            }
        };
        let sweeping = self.sweeping(shot.volume) && !shot.slice;
        let tau = match sweeping {
            true => Some(
                self.sweep_state(device, frame.size)
                    .map_err(Halt::Fail)?
                    .buffer()
                    .clone(),
            ),
            false => None,
        };
        let shift = self.sweep_shift;
        let total_samples = self.export_samples;
        let fragments = self.fragment_allowance(frame.size);
        let splat_budget = self.splat_budget();
        let Self {
            layouts,
            present,
            resources,
            gtao,
            meshes,
            splats,
            sections,
            sliced,
            fade,
            exporting,
            streaming,
            info,
            residence,
            pipelines,
            transfer,
            dummy_sweep,
            layers: layer_limit,
            ..
        } = self;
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
        *sliced = shot.slice;
        sections.prepare(
            device,
            queue,
            layouts,
            scene,
            frame
                .camera
                .slice()
                .map(|slice| slice.plane(frame.camera.pivot())),
        );
        let forgotten = resources.atlas.remember(frame.time);
        resources.drop_hollows(&forgotten);
        if switched {
            resources.evict_other_times(frame.time);
        }
        let projection = resources.scene.packs()[2] != 0;
        let probe = std::time::Instant::now();
        let outlook = residence.adapt(Adapt {
            volume: shot.volume,
            pyramid: &resources.pyramid,
            camera: frame.camera,
            region: frame.region,
            view,
            budget: resources.atlas.slots(),
            size: frame.size,
            time: frame.time,
            versions: scene.versions,
            assured: shot.assured,
            awaits: frame.delivery.awaits(),
            first: resources.arena.first(),
            atlas: &resources.atlas,
            slabs: *streaming && shot.assured && !shot.slice,
            shadow: scene.shading.shadows > 0.0,
        });
        let streamed = outlook.waves.is_some();
        let slab = outlook.waves.filter(|waves| waves.index < waves.count);
        let marching = sweeping && shift < total_samples && (slab.is_some() || !streamed);
        let accumulate = shift > 0 || slab.is_some_and(|waves| waves.index > 0);
        let batch = marching.then(|| Batch {
            slab: slab.map(|waves| waves.slab),
            step: crate::sweep::Step {
                shift,
                count: crate::sweep::count(frame.size, total_samples.saturating_sub(shift)),
                total: total_samples,
                accumulate,
                resumed: slab.is_some_and(|waves| waves.index > 0),
            },
            more: slab.is_some_and(|waves| waves.index + 1 < waves.count),
        });
        resources.retire(frame.time, outlook.window.target);
        resources.atlas.pin(outlook.window.pin);
        let channel = channel_style(scene.channels);
        if residence.style_outdated(channel) {
            resources.scene.publish(
                device,
                queue,
                &mut resources.upload,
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
            upload: &mut resources.upload,
            time: frame.time,
            content: residence.content(),
        });
        let plan_time = planned.elapsed();
        let flushing = std::time::Instant::now();
        let counters = resources.upload.flush(queue);
        transfer.add(counters);
        let flushed = flushing.elapsed();
        if std::env::var_os("GRANA_TRACE").is_some() {
            eprintln!(
                "prepare adapt={:.1}ms plan={:.1}ms flush={:.1}ms staged={:.1}MiB payload={:.1}MiB copies={} chunks={} bricks={}",
                adapt_time.as_secs_f64() * 1.0e3,
                plan_time.as_secs_f64() * 1.0e3,
                flushed.as_secs_f64() * 1.0e3,
                counters.staged as f64 / (1u64 << 20) as f64,
                counters.payload as f64 / (1u64 << 20) as f64,
                counters.copies,
                counters.chunks,
                counters.bricks,
            );
        }
        let table = plan::table(&resources.bricks, outlook.window);
        let reach = crate::frame::reach(frame.camera, table);

        let solid = scene
            .channels
            .iter()
            .enumerate()
            .fold(None, |held, (index, row)| {
                if !row.visible || row.opacity <= 0.0 {
                    return held;
                }
                match (
                    resources.pyramid.channels()[index].indexed(),
                    row.volume.mode() == grana_volume::VolumeMode::Isosurface,
                ) {
                    (_, true) => Some(Solid::Isosurface),
                    (true, false) => held.or(Some(Solid::Categorical)),
                    (false, false) => held,
                }
            });
        let march = plan::ray(frame.camera, table, scene.step_scale, view.height, solid);
        let layers = shot.transparent.then_some(*layer_limit);
        if let Err(detail) = allocate::targets(
            device,
            layouts,
            gtao,
            encoder,
            target,
            dummy_sweep,
            Needed {
                surfaces: shot.surfaces,
                slice: shot.slice,
                volume: shot.volume,
                sweep: tau.clone(),
                carry: sweeping,
                peaks: sweeping && projection && shot.volume,
                lanes: resources.channels.next_multiple_of(PACK),
                layers,
                fragments,
            },
        ) {
            return Err(Halt::Fail(detail));
        }
        if frame.delivery.holds() && !outlook.arrived {
            info.rebuilt = false;
            info.fading = false;
            return Err(Halt::Hold(*info));
        }
        let shadow_window = match streamed {
            true => crate::window::Window::assured(
                &resources.pyramid,
                outlook.window.last,
                resources.atlas.slots(),
            ),
            false => outlook.window,
        };
        let planned = plan::shadow(plan::ShadowFrame {
            scene,
            pyramid: &resources.pyramid,
            window: shadow_window,
            versions: scene.versions,
            summary: &mut resources.summary,
            channel,
            time: frame.time,
            content: residence.content(),
        });
        let shadow = &mut resources.shadow;
        if scene.shading.shadows > 0.0 && !shot.slice {
            let voxel = resources.pyramid.level(planned.window.target).voxel();
            let unit = voxel.into_iter().fold(f32::INFINITY, f32::min);
            shadow.resize(device, layouts, shadow::extent(&planned.space, unit));
        }
        let ray = crate::frame::Ray {
            step: march.step,
            solid: march.solid,
            bounds: march.bounds,
            channels: resources.channels,
        };
        let data = plan::data(plan::Frame {
            camera: frame.camera,
            region: frame.region,
            clip: frame.clip,
            view,
            time: frame.time,
            ladder: plan::ladder(&resources.bricks, outlook.window),
            scene,
            ray,
            space: planned.space,
            translucent: shot.translucent,
            content: residence.content(),
            channels: &resources.scene,
            oit: target.oit.as_ref(),
        });
        let shadow_data = match streamed {
            true => plan::data(plan::Frame {
                camera: frame.camera,
                region: frame.region,
                clip: frame.clip,
                view,
                time: frame.time,
                ladder: plan::ladder(&resources.bricks, shadow_window),
                scene,
                ray,
                space: planned.space,
                translucent: shot.translucent,
                content: residence.content(),
                channels: &resources.scene,
                oit: target.oit.as_ref(),
            }),
            false => data,
        };
        let signature = Signature {
            data: &data,
            versions: scene.versions,
            channels: channel,
            step: scene.step_scale,
            content,
        };
        let started = timing::begin(Begin {
            target,
            window: outlook.window,
            switched,
            content: signature.content,
            classification: signature.classification(),
            appearance: signature.appearance(),
            splats: scene.versions.splats(),
            lens: signature::lens(&data),
            camera: Mat4::from_cols_array_2d(&data.view_projection),
            exporting: *exporting,
            assured: shot.assured,
            fade,
        });
        if started.snapshot {
            target.fade_group(device, present);
            target.snapshot(encoder, view.region);
            *fade = Some(Fade { weight: 0.0 });
        }
        if stale || started.restaged || started.restyled {
            if shot.surfaces {
                meshes
                    .get_or_insert_with(|| {
                        MeshPasses::new(device, layouts, resources.surface_bytes(), pipelines)
                    })
                    .set(device, queue, layouts, scene);
            } else if let Some(passes) = meshes.as_mut() {
                passes.clear();
            }
        }
        if started.resplatted || started.restaged || started.restyled {
            if shot.splats {
                splats
                    .get_or_insert_with(|| SplatPasses::new(device, layouts, pipelines))
                    .set(device, queue, layouts, scene.splats, splat_budget);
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
            shadow_data,
            started,
            shadow: planned,
            rebuilt: stale,
            ready: outlook.ready,
            stride,
            reach,
            batch,
            sweeping,
            projection,
            tau,
            streamed,
            lanes: resources.channels.next_multiple_of(PACK) as u32,
        })
    }

    fn record(
        &mut self,
        device: &Device,
        queue: &Queue,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        frame: &Frame<'_, '_>,
        prepared: &mut Prepared,
    ) {
        let Self {
            layouts,
            resources,
            volume,
            surface: surface_pass,
            oit_resolve,
            meshes,
            splats,
            sections,
            info,
            residence,
            dummy_ao,
            dummy_oit,
            dummy_normal,
            dummy_volume,
            profiler,
            pipelines,
            ..
        } = self;
        let Some(resources) = resources.as_mut() else {
            return;
        };
        let shot = prepared.shot;
        let view = shot.view;
        let phase = target.phase;
        let offset = crate::jitter::offset(phase, [view.region[2], view.region[3]]);
        let peak = [
            u32::from(prepared.sweeping && prepared.projection),
            prepared.lanes,
            0,
            0,
        ];
        let data = &mut prepared.data;
        data.march[3] = frame.scene.step_scale.max(1.0e-3);
        data.jitter = [offset.x, offset.y, phase as f32, 0.0];
        data.peak = peak;
        data.lens = crate::frame::lens(
            frame.camera,
            phase % crate::temporal::APERTURE_PHASE,
            crate::temporal::APERTURE_PHASE,
            view.aspect,
        );
        data.tag[2] = splats.as_ref().map_or(0, SplatPasses::count);
        resources.scene.write_frame(queue, *data);
        info.rebuilt = prepared.rebuilt;
        if !prepared.ready {
            return;
        }
        if let Some(passes) = meshes.as_mut() {
            passes.write_uniforms(queue, data, frame.scene.shading);
        }
        if let Some(passes) = splats.as_mut() {
            passes.cull_volume(queue, encoder, resources.scene.group(), data);
        }
        if !shot.slice
            && let Some(passes) = meshes.as_mut()
        {
            passes.cull(queue, encoder, resources.scene.group(), data);
        }
        let peak = target
            .peak
            .as_ref()
            .map_or_else(|| resources.peak_dummy.clone(), crate::peak::Peak::write);
        let peak_read = target.peak.as_ref().map_or_else(
            || resources.peak_dummy_read.clone(),
            crate::peak::Peak::read,
        );
        draw::encode(
            draw::Stage {
                device,
                queue,
                layouts,
                encoder,
                target,
                scene: frame.scene,
                table: &resources.scene,
                groups: draw::Groups {
                    level: &resources.level_group,
                    atlas: resources.atlas.group(),
                    occupancy: &resources.occupancy_group,
                },
                shadow: Some(&mut resources.shadow),
                keys: prepared.shadow,
                bricks: &resources.bricks,
                volume_pass: volume,
                pipelines,
                surface: surface_pass,
                oit_resolve,
                meshes: meshes.as_ref(),
                splats: splats.as_ref(),
                sections,
                data,
                shadow_data: &prepared.shadow_data,
                peak: &peak,
                peak_read: &peak_read,
                features: draw::Features {
                    region: view.region,
                    slice: shot.slice,
                    translucent: shot.translucent,
                    volume: shot.volume,
                    surfaces: shot.surfaces,
                    depth: true,
                    march: !prepared.sweeping,
                    sweep: false,
                    shade: true,
                },
                sample: phase,
                dummy_ao,
                dummy_oit,
                dummy_normal,
                dummy_volume,
            },
            &mut Marks::of(profiler.as_mut()),
        );
        target.age = target.age.saturating_add(1);
        target.phase = target.phase.wrapping_add(1);
        info.exhausted = target.age >= Self::sample_budget(self.delivery);
        if prepared.streamed {
            residence.restart();
        }
        info.drawn = true;
        info.age = target.age;
        info.samples = info.samples.saturating_add(1);
        info.composed = true;
        info.presented = Some(frame.time);
        residence.mark_shown(frame.time);
    }

    fn advance(&mut self, prepared: &Prepared) {
        let Some(batch) = prepared.batch else {
            return;
        };
        self.sweep_shift = self
            .sweep_shift
            .saturating_add(batch.step.count)
            .min(batch.step.total);
        if self.sweep_shift >= batch.step.total && batch.more {
            self.sweep_shift = 0;
            self.residence.advance();
        }
    }

    fn march(
        &mut self,
        device: &Device,
        queue: &Queue,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        frame: &Frame<'_, '_>,
        prepared: &mut Prepared,
    ) {
        let Self {
            layouts,
            resources,
            volume,
            surface: surface_pass,
            oit_resolve,
            meshes,
            splats,
            sections,
            info,
            dummy_ao,
            dummy_oit,
            dummy_normal,
            dummy_volume,
            profiler,
            pipelines,
            ..
        } = self;
        let (Some(resources), Some(batch)) = (resources.as_mut(), prepared.batch) else {
            return;
        };
        let shot = prepared.shot;
        let view = shot.view;
        let phase = target.phase;
        let offset = crate::jitter::offset(phase, [view.region[2], view.region[3]]);
        let data = &mut prepared.data;
        data.march[3] = frame.scene.step_scale.max(1.0e-3);
        data.jitter = [offset.x, offset.y, phase as f32, 0.0];
        data.lens = crate::frame::lens(
            frame.camera,
            phase % crate::temporal::APERTURE_PHASE,
            crate::temporal::APERTURE_PHASE,
            view.aspect,
        );
        data.slab(batch.slab, batch.step.accumulate);
        data.peak = [1, prepared.lanes, 0, 0];
        data.sweep(batch.step);
        for index in 0..batch.step.count as usize {
            let sampled = batch.step.shift + index as u32;
            data.sweep_sample(
                index,
                sampled,
                crate::jitter::offset(sampled, [view.region[2], view.region[3]]),
                crate::frame::lens(
                    frame.camera,
                    sampled % crate::temporal::APERTURE_PHASE,
                    crate::temporal::APERTURE_PHASE,
                    view.aspect,
                ),
            );
        }
        resources.scene.write_frame(queue, *data);
        info.rebuilt = prepared.rebuilt;
        if !prepared.ready {
            return;
        }
        let opening = !batch.step.accumulate;
        if opening && let Some(passes) = meshes.as_mut() {
            passes.write_uniforms(queue, data, frame.scene.shading);
        }
        if opening {
            if let Some(tau) = prepared.tau.as_ref() {
                encoder.clear_buffer(tau, 0, None);
            }
            if let Some(temporal) = target.temporal.as_mut() {
                temporal.invalidate();
            }
        }
        if batch.step.accumulate
            && let Some(staged) = target.volume.as_ref()
        {
            staged.copy_to_carry(encoder);
        }
        if opening && let Some(peak) = target.peak.as_ref() {
            peak.clear(encoder);
        }
        let peak = target
            .peak
            .as_ref()
            .map_or_else(|| resources.peak_dummy.clone(), crate::peak::Peak::write);
        let peak_read = target.peak.as_ref().map_or_else(
            || resources.peak_dummy_read.clone(),
            crate::peak::Peak::read,
        );
        draw::encode(
            draw::Stage {
                device,
                queue,
                layouts,
                encoder,
                target,
                scene: frame.scene,
                table: &resources.scene,
                groups: draw::Groups {
                    level: &resources.level_group,
                    atlas: resources.atlas.group(),
                    occupancy: &resources.occupancy_group,
                },
                shadow: Some(&mut resources.shadow),
                keys: prepared.shadow,
                bricks: &resources.bricks,
                volume_pass: volume,
                pipelines,
                surface: surface_pass,
                oit_resolve,
                meshes: meshes.as_ref(),
                splats: splats.as_ref(),
                sections,
                data,
                shadow_data: &prepared.shadow_data,
                peak: &peak,
                peak_read: &peak_read,
                features: draw::Features {
                    region: view.region,
                    slice: shot.slice,
                    translucent: shot.translucent,
                    volume: shot.volume,
                    surfaces: shot.surfaces,
                    depth: !batch.step.accumulate,
                    march: true,
                    sweep: true,
                    shade: false,
                },
                sample: phase,
                dummy_ao,
                dummy_oit,
                dummy_normal,
                dummy_volume,
            },
            &mut Marks::of(profiler.as_mut()),
        );
    }

    fn accumulate(
        &mut self,
        device: &Device,
        queue: &Queue,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        frame: &Frame<'_, '_>,
        prepared: &Prepared,
    ) {
        let Self {
            layouts,
            temporal,
            convergence,
            resources,
            info,
            dummy_normal,
            dummy_volume,
            ..
        } = self;
        let (Some(resources), true) = (resources.as_ref(), prepared.ready) else {
            info.fading = false;
            return;
        };
        if target.temporal.is_none() {
            info.history = false;
            info.fading = false;
            return;
        }
        let view = prepared.shot.view;
        let restarted = target.age == 1;
        let intact = resolve::accumulate(resolve::Accumulate {
            device,
            queue,
            encoder,
            layouts,
            temporal,
            convergence,
            scene: resources.scene.group(),
            target,
            data: &prepared.data,
            region: view.region,
            exposure: frame.exposure,
            volume: prepared.shot.volume,
            reset: prepared.started.refresh && restarted,
            clamp: prepared.started.clamps_history(),
            reach: prepared.reach,
            dummy_normal,
            dummy_volume,
        });
        info.history = intact;
        info.age = target.age;
    }

    fn judge(
        &mut self,
        device: &Device,
        queue: &Queue,
        target: &mut FrameTarget,
        frame: &Frame<'_, '_>,
        prepared: &Prepared,
    ) -> Result<(), String> {
        let Self {
            convergence, info, ..
        } = self;
        if !prepared.ready
            || !info.drawn
            || convergence.converged()
            || frame.delivery.samples().is_some()
            || target.age < crate::temporal::SAMPLE_FLOOR
        {
            return Ok(());
        }
        let Some(history) = target.temporal.as_ref() else {
            return Ok(());
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.judge"),
        });
        convergence.evaluate(
            device,
            queue,
            &mut encoder,
            history,
            prepared.shot.view.region,
            frame.exposure,
        );
        queue.submit([encoder.finish()]);
        convergence.poll(device)?;
        info.residual = convergence.residual();
        info.converged = convergence.converged();
        Ok(())
    }

    fn register(&mut self) {
        self.convergence.register();
    }

    fn show(
        &mut self,
        device: &Device,
        queue: &Queue,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        frame: &Frame<'_, '_>,
        ready: bool,
    ) {
        if !ready || !self.info.drawn {
            return;
        }
        let Self {
            present,
            fade,
            info,
            overlay,
            transparent,
            ..
        } = self;
        let view = View::new(frame.viewport, frame.size);
        let blend = timing::fade(fade);
        resolve::present(resolve::Present {
            device,
            queue,
            encoder,
            pass: present,
            target,
            overlay,
            overlays: frame.scene.overlays,
            surface: frame.target,
            fade: blend,
            region: view.region,
            exposure: frame.exposure,
            transparent: *transparent,
        });
        if blend.is_none() {
            target.drop_fade();
        }
        info.fading = blend.is_some();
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
