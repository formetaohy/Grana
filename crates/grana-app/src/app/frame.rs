use std::time::{Duration, Instant};

use grana_engine::Viewport;
use grana_render::{Delivery, FrameInfo};

use super::{App, STREAM_POLL};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stream {
    Engine,
    Playback,
    Session,
    Inquiry,
    Retry,
    Requests,
    Pick,
    Prefetch,
    Awaiting,
    Idle,
}

impl Stream {
    pub(super) fn flows(self) -> bool {
        self != Self::Idle
    }

    pub(super) fn describe(self) -> &'static str {
        match self {
            Self::Engine => "the render engine is being built",
            Self::Playback => "playback is running",
            Self::Session => "the session is working",
            Self::Inquiry => "the session waits for an inquiry",
            Self::Retry => "a read is being retried",
            Self::Requests => "brick requests are pending",
            Self::Pick => "a pick is pending",
            Self::Prefetch => "a prefetch is pending",
            Self::Awaiting => "the frame awaits its bricks",
            Self::Idle => "the stream is idle",
        }
    }
}

impl App {
    pub(super) fn exchange_bricks(&mut self) -> Result<(), String> {
        let replaced = self.session.replaced() != self.replaced;
        let reloaded = self.session.content() != self.content;
        if (replaced || reloaded) && self.stage.laid_out() {
            self.replaced = self.session.replaced();
            self.content = self.session.content();
            self.sync_dataset(replaced)?;
            if replaced {
                self.needs_fit = true;
                self.camera_touched = false;
                self.workspace.reset_document();
                self.workspace.calibration = self.session.scene().and_then(|scene| {
                    grana_editor::CalibrationSheet::after_import(
                        scene,
                        self.session.access().author() && self.capture.is_none(),
                    )
                });
                self.mask_path.clear();
                self.pick_toggle = None;
                self.plate = None;
                self.autosave_at = None;
                self.changed_at = None;
                self.last_advance = None;
                self.last_animation = None;
            }
        }
        self.trace_open();
        let App {
            engine, session, ..
        } = self;
        let Some(engine) = engine.as_mut() else {
            return Ok(());
        };
        let damages = session.take_damage();
        if !damages.is_empty() {
            engine.damage(&damages);
        }
        let bricks = session.take_bricks();
        if !bricks.is_empty() {
            engine.upload(&bricks);
        }
        let abandoned = session.take_abandoned();
        if !abandoned.is_empty() {
            engine.abandon(&abandoned);
        }
        let retries = session.take_retries();
        if !retries.is_empty() {
            engine.retry(&retries);
        }
        let time = session.scene().map_or(0, |scene| scene.time());
        if let Some(requests) =
            engine.poll_requests(session.pending_requests(), session.held_requests())
        {
            let current = session
                .scene()
                .is_some_and(|scene| scene.time() == requests.time);
            session.request(grana_session::Stream {
                time,
                wanted: &requests.wanted,
                volume: match current {
                    true => requests.volume.as_slice(),
                    false => &[],
                },
                prefetch: &requests.prefetch,
            });
        }
        let view = session.take_view();
        if let Some(view) = view {
            self.apply_view(&view);
        }
        Ok(())
    }

    pub(super) fn sync_dataset(&mut self, replaced: bool) -> Result<(), String> {
        let viewport = self.viewport();
        let size = [viewport.region[2], viewport.region[3]];
        let App {
            surface,
            engine,
            session,
            ..
        } = self;
        let (Some(surface), Some(engine)) = (surface.as_ref(), engine.as_mut()) else {
            return Ok(());
        };
        let pyramid = session.scene().map(|scene| scene.dataset.pyramid().clone());
        let Some(pyramid) = pyramid else {
            return Ok(());
        };
        if replaced || !engine.holds(&pyramid) {
            let demand = session
                .scene()
                .map_or_else(grana_render::Demand::full, grana_engine::demand);
            let budget = surface.budget_capped(self.preference.budget);
            engine.set_dataset(surface.device(), &pyramid, budget, size, demand)?;
        } else {
            engine.invalidate(&pyramid);
        }
        Ok(())
    }

    pub(super) fn fit_view(&mut self) {
        let viewport = self.viewport();
        let sized = viewport.region[2] > 64 && viewport.region[3] > 64;
        if self.needs_fit
            && sized
            && let Some(world) = self.session.scene().map(|scene| scene.dataset.world_size())
        {
            self.camera.fit(world, viewport.aspect());
            self.needs_fit = false;
        }
    }

    pub(super) fn viewport(&self) -> Viewport {
        Viewport::screen(self.stage.surface(), self.stage.region())
    }

    pub(super) fn render(&mut self, delivery: Delivery) -> Option<Duration> {
        if self.fallback.is_some() {
            return None;
        }
        let started = Instant::now();
        let viewport = self.viewport();
        let scene = self.session.scene();
        let overlays = scene.map_or_else(Vec::new, grana_engine::overlays);
        let drawing = Instant::now();
        let outcome = {
            let App {
                surface,
                engine,
                camera,
                ..
            } = self;
            match (surface.as_ref(), engine.as_mut(), scene) {
                (Some(surface), Some(engine), Some(scene)) => engine.draw(
                    surface.device(),
                    surface.queue(),
                    grana_engine::View {
                        scene,
                        camera,
                        size: [viewport.region[2], viewport.region[3]],
                        delivery,
                        overlays: &overlays,
                    },
                ),
                _ => Ok(()),
            }
        };
        self.trace_draw(drawing.elapsed());
        let presenting = Instant::now();
        self.present_ui();
        self.trace_present(presenting.elapsed());
        self.tune_playback_samples(started.elapsed());
        self.trace_drawn();
        self.trace_profile();
        match outcome {
            Ok(()) => Some(Duration::MAX),
            Err(detail) => {
                match self.surface.as_ref().and_then(|surface| surface.lost()) {
                    Some(report) => self.fail_device(report),
                    None => self
                        .set_output_message(&format!("the viewport could not be drawn: {detail}")),
                }
                Some(Duration::MAX)
            }
        }
    }

    pub(super) fn present_ui(&mut self) {
        let App {
            surface,
            engine,
            capture,
            ..
        } = self;
        let Some(surface) = surface.as_mut() else {
            return;
        };
        surface.pace(capture.is_none());
        let Some(frame) = surface.acquire() else {
            return;
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder =
            surface
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("grana.ui.present"),
                });
        if let Some(engine) = engine.as_ref() {
            surface.ui.set_scene_revision(engine.image_revision());
        }
        surface.ui.render(
            &mut encoder,
            &view,
            engine.as_ref().and_then(grana_engine::Engine::view),
        );
        surface.queue().submit([encoder.finish()]);
        surface.present(frame);
    }

    pub(super) fn frame_info(&self) -> FrameInfo {
        self.engine
            .as_ref()
            .map_or_else(FrameInfo::default, grana_engine::Engine::info)
    }

    pub(super) fn settling(&self) -> bool {
        let info = self.frame_info();
        (info.drawn && !info.refined()) || info.fading
    }

    pub(super) fn stream(&self) -> Stream {
        let engine = self.engine.as_ref();
        let info = self.frame_info();
        if self.pending_engine.is_some() {
            return Stream::Engine;
        }
        if self.workspace.playback.playing {
            return Stream::Playback;
        }
        if self.session.working() {
            return Stream::Session;
        }
        if self.session.inquiry_pending() {
            return Stream::Inquiry;
        }
        if self.session.retrying() {
            return Stream::Retry;
        }
        if engine.is_some_and(|engine| engine.requests_pending()) {
            return Stream::Requests;
        }
        if engine.is_some_and(|engine| engine.pick_pending()) {
            return Stream::Pick;
        }
        if engine.is_some_and(|engine| engine.prefetch_pending()) {
            return Stream::Prefetch;
        }
        if self.session.scene().is_some() && (!info.drawn || info.awaiting) {
            return Stream::Awaiting;
        }
        Stream::Idle
    }

    pub(super) fn streaming(&self) -> bool {
        self.stream().flows()
    }

    pub(super) fn stream_poll(&self) -> Duration {
        if self.session.pending() > 0 {
            return STREAM_POLL;
        }
        self.session
            .retry_wait()
            .map_or(STREAM_POLL, |wait| wait.max(STREAM_POLL))
    }
}
