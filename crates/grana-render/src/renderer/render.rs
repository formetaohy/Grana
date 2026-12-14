use super::allocate;
use super::draw;
use super::invalidation::Invalidation;
use super::plan::{self, Adapt};
use super::resolve;
use super::signature::channel_style;
use super::timing::{self, Begin};
use super::view::View;
use super::*;
use crate::profile::{self, Marks};
use glam::{Mat4, Vec3};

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
    pub(super) lanes: u32,
}

impl Shot {
    pub(super) fn of(frame: &Frame<'_, '_>, transparent: bool) -> Self {
        let slice = frame.camera.slice().is_some();
        Self {
            view: View::new(frame.viewport, frame.size),
            assured: frame.delivery.assures(),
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
            lanes: frame.scene.channels.len() as u32,
        }
    }

    pub(super) fn demand(self) -> budget::Demand {
        budget::Demand {
            surfaces: self.surfaces,
            volume: self.volume,
            transparent: self.transparent,
            splats: self.splats,
            temporal: true,
            lanes: self.lanes,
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
    invalidate: bool,
    restyled: bool,
    lanes: u32,
    rays: u32,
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
        self.info_mut().submissions = 0;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.frame"),
        });
        self.transfer.encode(&mut encoder);
        self.info_mut().drawn = false;
        self.info_mut().composed = false;
        self.info_mut().samples = 0;
        self.info_mut().stamp = 0;
        self.info_mut().refinement = crate::Refinement::default();
        self.info_mut().presented = self.residence.shown();
        let preparing = std::time::Instant::now();
        let prepared = match self.prepare(device, &mut encoder, target, &frame, shot) {
            Ok(prepared) => prepared,
            Err(Halt::Blank) => {
                blank(&mut encoder, frame.target);
                self.transfer.submit(encoder, queue);
                return Ok(self.info());
            }
            Err(Halt::Hold(info)) => {
                self.waits += 1;
                self.transfer.submit(encoder, queue);
                return Ok(*info);
            }
            Err(Halt::Fail(detail)) => {
                self.transfer.submit(encoder, queue);
                return Err(detail);
            }
        };
        self.cadence.prepared += preparing.elapsed().as_secs_f64();
        self.info_mut().stamp = prepared.stamp;
        self.info_mut().accumulated = target.accumulated;
        if frame.delivery.judges()
            && !prepared.started.resets_accumulation()
            && let Some(refinement) =
                self.conclude(device, frame.delivery.budget(), prepared.stamp)?
        {
            if std::env::var_os("GRANA_TRACE").is_some() {
                eprintln!(
                    "concluded acc={} gen={} refinement={:?}",
                    self.info().accumulated,
                    self.residence.generation(),
                    refinement
                );
            }
            self.info_mut().drawn = true;
            self.info_mut().composed = true;
            self.info_mut().refinement = refinement;
            if frame.delivery.interactive() {
                target.evacuate();
            }
            let (counters, _) = self.transfer.submit(encoder, queue);
            self.transferred += counters;
            self.info_mut().submissions += 1;
            return Ok(self.info());
        }
        if prepared.started.resets_accumulation() {
            if std::env::var_os("GRANA_TRACE").is_some() {
                eprintln!(
                    "restart acc={} phase={} refresh={} changed={} moved={}",
                    target.accumulated,
                    target.phase,
                    prepared.started.refresh,
                    prepared.started.changed,
                    prepared.started.moved
                );
            }
            target.accumulated = 0;
            if let Some(resources) = self.resources.as_mut()
                && frame.delivery.holds()
            {
                let bytes = crate::brick::sample_size(resources.arena.records());
                encoder.clear_buffer(resources.arena.samples(), 0, Some(bytes));
            }
        }
        let quantum = match prepared.started.resets_accumulation() {
            true => 1,
            false => {
                let base = match frame.delivery.interactive() && frame.delivery.judges() {
                    true => match self.residual().live() {
                        Some((pixels, live)) => {
                            let batch = pixels.checked_div(u64::from(live.max(1))).unwrap_or(8);
                            batch.clamp(1, crate::table::SAMPLE_SLOTS as u64) as u32
                        }
                        None => frame.delivery.quantum(),
                    },
                    false => frame.delivery.quantum(),
                };
                base.min(frame.delivery.budget().saturating_sub(target.accumulated))
            }
        };
        if quantum == 0 {
            self.info_mut().drawn = true;
            self.info_mut().composed = true;
            self.info_mut().accumulated = target.accumulated;
            self.info_mut().refinement = self.residual().exhausted(frame.delivery.budget());
            if self.info().refinement.terminal() && frame.delivery.interactive() {
                target.evacuate();
            }
            let (counters, _) = self.transfer.submit(encoder, queue);
            self.transferred += counters;
            self.info_mut().submissions += 1;
            return Ok(self.info());
        }
        assert!(
            quantum as usize <= crate::table::SAMPLE_SLOTS,
            "a sample quantum fits the uniform ring"
        );
        let encoding = std::time::Instant::now();
        let mut judged = false;
        let valid = !prepared.started.resets_accumulation();
        let measuring =
            frame.delivery.judges() && target.accumulated >= crate::residual::SCAN_FLOOR;
        for done in 1..=quantum {
            let last = done == quantum;
            let slot = done - 1;
            if last {
                profile::begin(self.profiler.as_mut(), &mut encoder);
                if let Some(profiler) = self.profiler.as_mut() {
                    profiler.mark(&mut encoder);
                }
            }
            if done == 1 && valid && prepared.invalidate {
                self.invalidate_wavefront(device, &mut encoder, target, slot);
            }
            self.record(device, &mut encoder, target, &frame, &prepared, slot);
            self.accumulate(device, &mut encoder, target, &frame, &prepared, slot);
            if last && valid && measuring {
                self.scan_wavefront(device, &mut encoder, target, slot);
            }
            judged |= frame.delivery.judges()
                && self.judge(device, &mut encoder, target, &frame, prepared.stamp);
            if let Some(profiler) = self.profiler.as_mut() {
                profiler.mark(&mut encoder);
            }
            if last {
                self.show(device, &mut encoder, target, &frame, prepared.ready);
                if let Some(profiler) = self.profiler.as_mut() {
                    profiler.mark(&mut encoder);
                }
            }
        }
        let encoded = encoding.elapsed().as_secs_f64();
        self.info_mut().submissions += 1;
        let submitting = std::time::Instant::now();
        let (counters, submitted) = self.transfer.submit(encoder, queue);
        self.transferred += counters;
        let submitted_in = submitting.elapsed().as_secs_f64();
        if judged {
            self.residual().submitted(submitted.clone());
            self.residual().register();
        }
        self.pending.push_back(submitted);
        while self.pending.len() > crate::renderer::RUNAHEAD {
            let oldest = self
                .pending
                .pop_front()
                .expect("an overlong runahead holds an oldest frame");
            let waiting = std::time::Instant::now();
            grana_gpu::drain(device, Some(oldest))?;
            self.cadence.waited += waiting.elapsed().as_secs_f64();
            self.cadence.drained += 1;
        }
        self.cadence.quanta += 1;
        self.cadence.encode += encoded;
        self.cadence.submit += submitted_in;
        let refinement = match frame.delivery.judges() {
            true => self.residual().refinement(frame.delivery.budget()),
            false => match target.accumulated >= frame.delivery.budget() {
                true => self.residual().exhausted(frame.delivery.budget()),
                false => crate::Refinement::default(),
            },
        };
        self.info_mut().refinement = refinement;
        if refinement.terminal() && frame.delivery.interactive() {
            target.evacuate();
        }
        let frozen = self.residual().frozen();
        self.info_mut().frozen = frozen;
        profile::resolve(self.profiler.as_mut(), device, queue);

        if std::env::var_os("GRANA_TRACE").is_some() {
            eprintln!(
                "judge acc={} gen={} history={} settled={} frozen={} refinement={:?}",
                self.info().accumulated,
                self.residence.generation(),
                self.info().history,
                self.info().settled,
                self.info().frozen,
                self.info().refinement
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
            present,
            resources,
            gtao,
            meshes,
            splats,
            sections,
            sliced,
            fades,
            exporting,
            export_level,
            pin,
            infos,
            residence,
            pipelines,
            layers: layer_limit,
            rays: self_rays,
            transfer,
            volume,
            ..
        } = self;
        let info = infos.entry(current).or_default();
        let fade = fades.entry(current).or_insert(None);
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
            transfer,
            encoder,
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
        let lanes = resources.channels;
        let manifest = crate::budget::Manifest::of(
            frame.size,
            shot.demand(),
            shot.slice,
            *layer_limit,
            *self_rays,
        );
        if let Err(detail) = allocate::targets(device, layouts, gtao, target, manifest) {
            return Err(Halt::Fail(detail));
        }
        let world = Vec3::from(resources.pyramid.level(0).world_extent());
        if frame.delivery.holds() && !outlook.arrived {
            info.rebuilt = false;
            info.fading = false;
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
            bounds: march.bounds,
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
            march: signature.march(),
            composite: signature.composite(),
            shadowing: signature.shadowing(),
            splats: scene.versions.splats(),
            lens: signature::lens(&data),
            camera: Mat4::from_cols_array_2d(&data.view_projection),
            exporting: *exporting,
            assured: shot.assured,
            fade,
        });
        let quiet = !started.resets_accumulation();
        if started.recomposited {
            target
                .restyle
                .diff_meshes(frame.time, scene.layers, &mut self.invalidations, quiet);
        }
        if started.resplatted {
            target
                .restyle
                .diff_splats(frame.time, scene.splats, &mut self.invalidations, quiet);
        }
        let restyled = started.recomposited || started.resplatted || started.reshadowed;
        if quiet && started.reshadowed {
            let (low, high) = resources.pyramid.level(0).bounds();
            self.invalidations.push(Invalidation {
                time: frame.time,
                low: Vec3::from(low),
                high: Vec3::from(high),
            });
        }
        let projection = frame
            .camera
            .view_projection(shot.view.aspect, 0.5 * world.length());
        let invalidations =
            self.invalidations
                .rasterize(self.current, frame.time, projection, frame.size);
        if target.evacuated
            && (!quiet
                || invalidations.is_some()
                || self
                    .residuals
                    .get(&current)
                    .and_then(crate::residual::Residual::stamp)
                    != Some(stamp))
        {
            allocate::rematerialize(device, layouts, target, manifest);
            if manifest.temporal && target.wavefront.is_some() && target.lane.is_some() {
                let stats = target.stats(device, layouts);
                let settle = target.settle(device, layouts);
                let wavefront = target
                    .wavefront
                    .as_ref()
                    .expect("a rematerialized frame holds its wavefront");
                volume.reunite(
                    encoder,
                    resources.scene.group(0),
                    &stats,
                    &settle,
                    wavefront,
                );
            }
        }
        let invalidate = match (invalidations, target.wavefront.as_ref()) {
            (Some(bitmap), Some(wavefront)) => {
                transfer.buffer(
                    encoder,
                    wavefront.invalidations(),
                    0,
                    bytemuck::cast_slice(&bitmap),
                );
                true
            }
            _ => false,
        };
        if started.snapshot {
            target.fade_group(device, present);
            target.snapshot(encoder, view.region);
            *fade = Some(Fade { weight: 0.0 });
        }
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
            invalidate,
            restyled,
            lanes: lanes as u32,
            rays: *self_rays as u32,
            stamp,
        })
    }

    fn record(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        frame: &Frame<'_, '_>,
        prepared: &Prepared,
        slot: u32,
    ) {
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
            ..
        } = self;
        let info = infos.entry(current).or_default();
        let Some(resources) = resources.as_mut() else {
            return;
        };
        let shot = prepared.shot;
        let view = shot.view;
        let phase = target.phase;
        let offset = crate::sobol::offset(phase / 2, phase % 2);
        let mut data = prepared.data;
        data.march[3] = crate::frame::STEP_SCALE;
        let continuing = !prepared.started.resets_accumulation();
        data.jitter = [
            offset.x,
            offset.y,
            f32::from(u8::from(continuing && frame.delivery.judges())),
            (phase % 2) as f32,
        ];
        data.tag[1] = phase / 2;
        data.window[2] = u32::from(frame.delivery.holds());
        data.lane = [prepared.lanes, prepared.rays, 0, 0];
        data.lens = crate::frame::lens(
            frame.camera,
            phase % crate::temporal::APERTURE_PHASE,
            crate::temporal::APERTURE_PHASE,
            view.aspect,
        );
        data.tag[2] = splats.as_ref().map_or(0, SplatPasses::count);
        data.settle = [
            crate::residual::code_values(self.present.format()),
            frame.exposure,
            crate::residual::target(),
            0.0,
        ];
        data.flags = [
            f32::from(u8::from(shot.transparent)),
            f32::from(u8::from(continuing)),
            0.0,
            0.0,
        ];
        resources
            .scene
            .write_frame(transfer, encoder, slot as usize, data);
        info.rebuilt = prepared.rebuilt;
        if target.temporal.is_some() && target.wavefront.is_some() && data.jitter[2] < 0.5 {
            let stats = target.stats(device, layouts);
            let settle = target.settle(device, layouts);
            let wavefront = target
                .wavefront
                .as_ref()
                .expect("a wavefront frame holds its wavefront");
            volume.fill(
                encoder,
                resources.scene.group(slot as usize),
                &stats,
                &settle,
                wavefront,
            );
        }
        if let Some(passes) = meshes.as_mut() {
            passes.write_uniforms(transfer, encoder, slot as usize, &data, frame.scene.shading);
        }
        if let Some(passes) = splats.as_mut() {
            passes.cull_volume(
                transfer,
                encoder,
                resources.scene.group(slot as usize),
                &data,
            );
        }
        if !shot.slice
            && let Some(passes) = meshes.as_mut()
        {
            passes.cull(
                transfer,
                encoder,
                resources.scene.group(slot as usize),
                &data,
            );
        }
        let lane = target
            .lane
            .as_ref()
            .map_or_else(|| resources.lane_dummy.clone(), crate::lane::Lanes::write);
        let lane_read = target.lane.as_ref().map_or_else(
            || resources.lane_dummy_read.clone(),
            crate::lane::Lanes::read,
        );
        draw::encode(
            draw::Stage {
                device,
                transfer,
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
                volume_pass: volume,
                surface: surface_pass,
                oit_resolve,
                meshes: meshes.as_ref(),
                splats: splats.as_ref(),
                sections,
                data: &data,
                lane: &lane,
                lane_read: &lane_read,
                features: draw::Features {
                    region: view.region,
                    slice: shot.slice,
                    translucent: shot.translucent,
                    volume: shot.volume,
                    surfaces: shot.surfaces,
                    depth: true,
                    march: true,
                },
                sample: phase,
                slot: slot as usize,
                dummy_ao,
                dummy_oit,
            },
            &mut Marks::of(profiler.as_mut()),
        );
        target.accumulated = target.accumulated.saturating_add(1);
        target.phase = target.phase.wrapping_add(1);
        info.drawn = true;
        info.accumulated = target.accumulated;
        info.samples = info.samples.saturating_add(1);
        info.composed = true;
        info.presented = Some(frame.time);
        residence.mark_shown(frame.time);
    }

    fn accumulate(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        frame: &Frame<'_, '_>,
        prepared: &Prepared,
        slot: u32,
    ) {
        if prepared.started.resets_accumulation() || prepared.restyled {
            self.invalidate_residual();
        }
        let current = self.current;
        let Self {
            layouts,
            temporal,
            resources,
            infos,
            transfer,
            ..
        } = self;
        let info = infos.entry(current).or_default();
        let Some(resources) = resources.as_ref() else {
            info.fading = false;
            return;
        };
        if target.temporal.is_none() {
            info.history = false;
            info.fading = false;
            return;
        }
        let valid = !prepared.started.resets_accumulation();
        let stream = target.phase % 2 == 1;
        resolve::accumulate(resolve::Accumulate {
            device,
            transfer,
            encoder,
            layouts,
            temporal,
            scene: resources.scene.group(slot as usize),
            target,
            slot: slot as usize,
            depth: frame.delivery.depth(),
            valid,
            stream,
        });
        info.history = true;
        info.accumulated = target.accumulated;
    }

    fn invalidate_wavefront(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        slot: u32,
    ) {
        if target.wavefront.is_none() {
            return;
        }
        let Self {
            layouts,
            resources,
            volume,
            ..
        } = self;
        let Some(resources) = resources.as_ref() else {
            return;
        };
        let stats = target.stats(device, layouts);
        let settle = target.settle(device, layouts);
        let wavefront = target
            .wavefront
            .as_ref()
            .expect("a wavefront frame holds its wavefront");
        volume.invalidate(
            encoder,
            resources.scene.group(slot as usize),
            &stats,
            &settle,
            wavefront,
        );
    }

    fn scan_wavefront(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        target: &mut FrameTarget,
        slot: u32,
    ) {
        if target.wavefront.is_none() {
            return;
        }
        let Self {
            layouts,
            resources,
            volume,
            ..
        } = self;
        let Some(resources) = resources.as_ref() else {
            return;
        };
        let stats = target.stats(device, layouts);
        let settle = target.settle(device, layouts);
        let wavefront = target
            .wavefront
            .as_ref()
            .expect("a wavefront frame holds its wavefront");
        volume.scan(
            encoder,
            resources.scene.group(slot as usize),
            &stats,
            &settle,
            wavefront,
        );
    }

    fn judge(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        target: &FrameTarget,
        frame: &Frame<'_, '_>,
        stamp: u64,
    ) -> bool {
        if !self.info().drawn {
            return false;
        }
        let Some(history) = target.temporal.as_ref() else {
            return false;
        };
        let index = self.info().accumulated;
        let judged = self.residual().due(index) && self.residual().outstanding().is_none();
        if !judged {
            return false;
        }
        let transparent = self.transparency(frame);
        let current = self.current;
        let Self {
            residuals,
            transfer,
            ..
        } = self;
        let residual = residuals
            .get_mut(&current)
            .expect("the current slot residual is ensured when a frame draws");
        residual.stride(index);
        residual.stage(
            device,
            transfer,
            encoder,
            crate::residual::Stage {
                history,
                region: frame.viewport,
                exposure: frame.exposure,
                transparent,
                stamp,
                index,
            },
        );
        true
    }

    fn conclude(
        &mut self,
        device: &Device,
        budget: u32,
        stamp: u64,
    ) -> Result<Option<crate::Refinement>, String> {
        if self.residual().outstanding().is_some() {
            self.residual().poll(device, grana_gpu::Poll::Now)?;
            self.cadence.conclude += 1;
        }
        if self.residual().stamp() != Some(stamp) {
            return Ok(None);
        }
        let refinement = self.residual().refinement(budget);
        Ok(refinement.terminal().then_some(refinement))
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
        let current = self.current;
        let Self {
            present,
            fades,
            infos,
            overlay,
            transparent,
            transfer,
            ..
        } = self;
        let fade = fades.entry(current).or_insert(None);
        let info = infos.entry(current).or_default();
        let view = View::new(frame.viewport, frame.size);
        let blend = timing::fade(fade);
        resolve::present(resolve::Present {
            device,
            transfer,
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
