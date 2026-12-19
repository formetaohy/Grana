use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use grana_editor::{Frame, Panes, Workspace};
use grana_engine::Engine;
use grana_gpu::Gpu;
use grana_i18n::Language;
use grana_scene::Revision;
use grana_session::{Access, Command, Session};
use grana_ui::Ui;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

mod chrome;
mod command;
mod dialog;
mod editor;
mod export;
mod fail;
mod fallback;
mod figure;
mod frame;
mod gate;
mod input;
mod placement;
mod release;
mod settings;
mod snapshot;
mod storage;
mod surface;
mod sync;
mod time;
mod update;
mod viewport;

use self::dialog::{Awaiting, Service};
use self::export::Export;
use self::fallback::Trace;
use self::placement::{Fit, Placement};
use self::release::{Deferred, Release};
pub use self::snapshot::Snapshot;
use self::storage::Storage;
use self::surface::Surface;
use self::update::Update;
use self::viewport::AnnotationKey;
use crate::clipboard::SystemClipboard;
use crate::preference::Preference;
use crate::window;

const STREAM_POLL: Duration = Duration::from_millis(16);
const EXPORT_POLL: Duration = Duration::from_millis(200);
const PLAYBACK_INTERVAL: Duration = Duration::from_millis(90);
const ANIMATION_INTERVAL: Duration = Duration::from_millis(16);
const INTERACTION_HOLD: Duration = Duration::from_millis(220);
const MAX_REPAINT_DELAY: Duration = Duration::from_secs(3600);
const CAPTURE_BUDGET: Duration = Duration::from_secs(240);
const CAPTURE_SETTLE: Duration = Duration::from_secs(2);
const TOOL_CLICK_SLOP: f32 = 3.0;
const AUTOSAVE_IDLE: Duration = Duration::from_secs(8);
const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(120);
const EDITOR_SIZE: LogicalSize<f64> = LogicalSize::new(1440.0, 900.0);
const EDITOR_MINIMUM: LogicalSize<f64> = LogicalSize::new(1080.0, 700.0);

#[derive(Clone)]
enum Resume {
    Exit,
    Command(Command),
    Update,
}

impl Resume {
    fn replaces_document(&self) -> bool {
        match self {
            Self::Exit | Self::Update => true,
            Self::Command(command) => command.replaces_document(),
        }
    }

    fn replaces_dataset(&self) -> bool {
        match self {
            Self::Exit | Self::Update => true,
            Self::Command(command) => command.replaces_dataset(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    Redraw,
}

pub(super) enum Source<'a> {
    Live,
    Picture(&'a wgpu::TextureView),
}

pub(crate) struct App {
    surface: Option<Surface>,
    session: Session,
    wake: EventLoopProxy<Wake>,
    dialog: Option<Service>,
    awaiting: VecDeque<Awaiting>,
    engine: Option<Engine>,
    pending_engine: Option<Receiver<Result<Engine, grana_i18n::Fault>>>,
    start: Instant,
    capture: Option<Snapshot>,
    fallback: Option<Snapshot>,
    trace: Trace,
    capture_started: bool,
    startup: Option<String>,
    requested_dataset: bool,
    exiting: bool,
    panes: Panes,
    workspace: Workspace,
    replaced: Revision,
    content: Revision,
    last_advance: Option<Instant>,
    last_animation: Option<Instant>,
    repaint_at: Option<Instant>,
    pump_at: Option<Instant>,
    title: Option<String>,
    modifiers: ModifiersState,
    output: Option<String>,
    fatal: Option<String>,
    ime: bool,
    ime_area: Option<(i32, i32, u32, u32)>,
    pick_toggle: Option<(usize, bool)>,
    mask_path: Vec<[f32; 3]>,
    crosshair_drag: Option<(usize, u8)>,
    plate: Option<(String, usize)>,
    export: Export,
    plate_export: Option<figure::Plate>,
    resume: Option<Resume>,
    release: Option<Release>,
    deferred: Option<Deferred>,
    dirty_released: bool,
    autosave_at: Option<Instant>,
    changed_at: Option<Instant>,
    revision: Revision,
    camera_touched: bool,
    activity: Option<Instant>,
    animating: bool,
    chrome: window::Chrome,
    cursor: Option<winit::window::CursorIcon>,
    closing: bool,
    placement: Placement,
    annotation_placement: Option<(AnnotationKey, Vec<grana_figure::PlacedAnnotation>)>,
    annotation_press: Option<(
        grana_scene::AnnotationId,
        grana_figure::AnnotationPart,
        Instant,
    )>,
    annotation_click: Option<(usize, glam::Vec2, Instant)>,
    filament_click: Option<(usize, glam::Vec2, Instant)>,
    preference: Preference,
    applied_budget: Option<Option<u64>>,
    update: Update,
    storage: Storage,
}

impl App {
    pub(crate) fn new(
        capture: Option<Snapshot>,
        startup: Option<String>,
        access: Access,
        wake: EventLoopProxy<Wake>,
    ) -> Self {
        let mut session = match access {
            Access::Author => Session::new(),
            Access::Viewer => Session::viewer(),
        };
        session.attach_recent_store();
        if access.author() {
            session.attach_recovery_store();
        }
        session.set_capture_factory(Arc::new(|| Arc::new(crate::capture::OfflineCapture::new())));
        let preference = Preference::load();
        let language = Language::from_environment().unwrap_or(preference.language);
        session.set_language(language);
        grana_net::s3::install(preference.s3.clone());
        let mut workspace = Workspace::default();
        workspace.language = language;
        workspace.settings.autosave = preference.autosave;
        workspace.settings.set_budget(preference.budget);
        workspace.settings.remote = grana_editor::RemoteSettings {
            endpoint: preference.s3.endpoint.clone(),
            region: preference.s3.region.clone(),
            access_key: preference.s3.access_key.clone(),
            secret_key: preference.s3.secret_key.clone(),
            session_token: preference.s3.session_token.clone().unwrap_or_default(),
        };
        let storage = Storage::new(wake.clone());
        workspace.storage.data = storage.data().map(|path| path.display().to_string());
        workspace.storage.cache = storage.cache();
        workspace.storage.freed = storage.freed();
        workspace.storage.clearing = storage.clearing();
        workspace.storage.measuring = storage.measuring();
        let update = Update::new(&preference, wake.clone());
        let fit = if startup.is_some() {
            Fit::Editor
        } else {
            Fit::Startup
        };
        let mut panes = Panes::default();
        if capture.as_ref().is_some_and(|snapshot| snapshot.gallery()) {
            panes.set_gallery(true);
        }
        Self {
            surface: None,
            session,
            wake,
            dialog: None,
            awaiting: VecDeque::new(),
            engine: None,
            pending_engine: None,
            start: Instant::now(),
            capture,
            fallback: None,
            trace: Trace::new(),
            capture_started: false,
            requested_dataset: startup.is_some(),
            startup,
            exiting: false,
            panes,
            workspace,
            replaced: Revision::ZERO,
            content: Revision::ZERO,
            last_advance: None,
            last_animation: None,
            repaint_at: None,
            pump_at: None,
            title: None,
            modifiers: ModifiersState::default(),
            output: None,
            fatal: None,
            ime: false,
            ime_area: None,
            pick_toggle: None,
            mask_path: Vec::new(),
            crosshair_drag: None,
            plate: None,
            export: Export::new(),
            plate_export: None,
            resume: None,
            release: None,
            deferred: None,
            dirty_released: false,
            autosave_at: None,
            changed_at: None,
            revision: Revision::ZERO,
            camera_touched: false,
            activity: None,
            animating: false,
            chrome: window::Chrome::new(),
            cursor: None,
            closing: false,
            placement: Placement::new(fit),
            annotation_placement: None,
            annotation_press: None,
            annotation_click: None,
            filament_click: None,
            preference,
            applied_budget: None,
            update,
            storage,
        }
    }

    pub(super) fn resume(&mut self, event_loop: &ActiveEventLoop) {
        self.resume_window(event_loop);
    }

    fn resume_window(&mut self, event_loop: &ActiveEventLoop) {
        let icon = winit::window::Icon::from_rgba(grana_brand::icon(256), 256, 256)
            .expect("the brand mark rasterizes to a window icon");
        let initial = if self.startup.is_some() {
            EDITOR_SIZE
        } else {
            LogicalSize::new(
                grana_editor::STARTUP_SIZE.x as f64,
                grana_editor::STARTUP_SIZE.y as f64,
            )
        };
        let window = Arc::new(
            event_loop
                .create_window(window::attributes(
                    Window::default_attributes()
                        .with_title("Grana")
                        .with_window_icon(Some(icon))
                        .with_visible(false)
                        .with_inner_size(initial),
                ))
                .expect("failed to create the window"),
        );
        let size = window.inner_size();
        window.set_ime_allowed(false);
        window.set_theme(Some(winit::window::Theme::Dark));
        if let Some(target) = self.startup.take() {
            let transfer = if grana_session::is_remote(&target) {
                self.session.begin_remote(target)
            } else {
                self.session.open_path(PathBuf::from(target))
            };
            if !matches!(transfer, grana_session::Transfer::Started) {
                grana_log::error!(target: "grana::app", "the startup target could not be opened");
            }
        }
        let gpu = match Gpu::new(window.clone(), [size.width, size.height]) {
            Ok(gpu) => gpu,
            Err(detail) => {
                self.fail(detail);
                return;
            }
        };
        let wake = self.wake.clone();
        gpu.lost_handle().wake_with(move || {
            let _ = wake.send_event(Wake::Redraw);
        });
        let repaint = self.wake.clone();
        self.dialog = Some(Service::spawn(window.clone(), move || {
            let _ = repaint.send_event(Wake::Redraw);
        }));
        self.pending_engine = Some(spawn_engine(
            gpu.device.clone(),
            gpu.queue.clone(),
            gpu.format(),
            gpu.pipelines().clone(),
        ));
        let mut ui: Ui<grana_editor::Message> =
            Ui::new(&gpu.device, &gpu.queue, gpu.format(), gpu.pipelines());
        if let Some(clipboard) = SystemClipboard::new() {
            ui.set_clipboard(Box::new(clipboard));
        }
        self.replaced = self.session.replaced();
        self.content = self.session.content();
        self.surface = Some(Surface::new(window, gpu, ui));
        self.cursor = None;
    }

    fn sync_engine(&mut self) {
        if self.engine.is_some() {
            return;
        }
        if !self.panes.laid_out() {
            return;
        }
        let Some(pending) = self.pending_engine.take() else {
            return;
        };
        let engine = match pending.try_recv() {
            Ok(Ok(engine)) => engine,
            Ok(Err(fault)) => {
                self.fail(fault.to_string());
                return;
            }
            Err(TryRecvError::Empty) => {
                self.pending_engine = Some(pending);
                return;
            }
            Err(TryRecvError::Disconnected) => {
                self.fail("the renderer failed to initialize".to_string());
                return;
            }
        };
        self.engine = Some(engine);
        self.trace_engine();
        if self.capture.is_some()
            && let Some(engine) = self.engine.as_mut()
        {
            engine.set_profiling(true);
        }
        grana_log::info!(target: "grana::engine", "the render engine is ready");
        if let Err(detail) = self.sync_dataset(false) {
            self.fail(detail);
        }
    }

    pub(super) fn pump(&mut self) -> bool {
        if !self.guard() {
            return false;
        }
        self.session.poll();
        self.poll_inquiry();
        self.sync_engine();
        if self.follow_resume() {
            return false;
        }
        if let Err(detail) = self.exchange_bricks() {
            self.fail(detail);
            return false;
        }
        self.poll_pick();
        self.session.sync_measure();
        true
    }

    pub(super) fn redraw(&mut self) {
        self.redraw_frame();
    }

    fn redraw_frame(&mut self) {
        if self.fatal.is_some() {
            return;
        }
        self.session.set_language(self.workspace.language);
        let Some(size) = self.surface.as_mut().map(Surface::synchronize) else {
            return;
        };
        self.panes.set_surface(size);
        let pumping = Instant::now();
        if !self.pump() {
            return;
        }
        self.trace_pump(pumping.elapsed());
        self.poll_update();
        self.poll_storage();
        self.begin_update_check();
        self.sync_update();
        self.track_changes();
        self.poll_export();
        self.sync_plate_panel();
        if let Some(set) = self.workspace.seed
            && self
                .session
                .scene()
                .is_none_or(|scene| scene.objects.get(set).is_none())
        {
            self.workspace.seed = None;
        }
        let (frame, wait) = {
            let laying = Instant::now();
            let laid = self.run_ui(size);
            self.trace_ui(laying.elapsed());
            laid
        };
        self.consume_settings();
        if let Some(choice) = frame.prompt {
            self.resolve_prompt(choice);
            if self.exiting {
                return;
            }
        }
        if self.consume_update() {
            return;
        }
        let animating = wait.is_some_and(|wait| wait.is_zero());
        self.place_window(&frame);
        self.animating = animating;
        self.sync_preference();
        self.sync_budget();
        self.sync_ime();
        self.interact_viewport();
        self.sync_window_cursor();
        if self.apply(frame.commands) {
            return;
        }
        self.sync_filament_selection();
        self.perform_window(frame.window);
        self.session.apply_measure();
        if let Err(detail) = self.exchange_bricks() {
            self.fail(detail);
            return;
        }
        self.sync_title();
        self.autosave();
        self.advance_playback();
        self.advance_animation();
        self.advance_flight();
        let delivery = self.delivery();
        self.fit_view();
        if let Some(surface) = self.surface.as_ref()
            && !self.placement.settled(surface)
        {
            self.arm_pump();
            self.repaint_at = Some(Instant::now());
            return;
        }
        self.begin_capture();
        let mut delay = self.render(delivery).unwrap_or(Duration::MAX);
        self.reveal();
        if let Some(surface) = self.surface.as_ref()
            && let Some(wait) = self.placement.wait(surface)
        {
            delay = delay.min(wait);
        }
        if let Some(wait) = wait {
            delay = delay.min(wait);
        }
        if self.workspace.playback.playing && self.settling() {
            delay = Duration::ZERO;
        } else if self.workspace.playback.playing {
            delay = delay.min(self.playback_delay());
        } else if self.workspace.playback.previewing {
            delay = delay.min(ANIMATION_INTERVAL);
        } else if self.session.scene().is_some() && self.settling() {
            delay = Duration::ZERO;
        }
        if self.flying() {
            delay = delay.min(ANIMATION_INTERVAL);
        }
        if let Some(active) = self.activity_wait() {
            delay = delay.min(active);
        }
        if !self.workspace.playback.playing && self.streaming() {
            delay = delay.min(self.stream_poll());
        }
        if self.export.running() || self.plate_export.is_some() {
            delay = delay.min(EXPORT_POLL);
        }
        if self.capture.is_some() {
            delay = Duration::ZERO;
        }
        self.schedule(delay);
    }

    pub(super) fn schedule(&mut self, delay: Duration) {
        if let Some(snapshot) = self.capture.clone() {
            if let Some(detail) = self.capture_failure() {
                self.capture = None;
                self.abandon_capture(snapshot.path(), detail);
            } else if self.capture_gate().blocker() == crate::app::gate::Blocker::Truncated {
                self.capture = None;
                self.fall_back(&snapshot);
            } else if self.capture_ready() {
                self.capture = None;
                self.write_capture(&snapshot);
                self.exiting = true;
            } else if self.start.elapsed() > CAPTURE_BUDGET {
                self.capture = None;
                let detail = format!(
                    "it never settled within {:.0} s with {}",
                    CAPTURE_BUDGET.as_secs_f64(),
                    self.capture_state()
                );
                self.abandon_capture(snapshot.path(), detail);
            }
        }
        self.poll_fallback();
        if delay.is_zero() {
            self.repaint_at = Some(Instant::now());
        } else if delay < MAX_REPAINT_DELAY {
            self.repaint_at = Some(Instant::now() + delay);
        } else {
            self.repaint_at = None;
        }
        self.arm_pump();
    }

    fn capture_failure(&self) -> Option<String> {
        if !self.requested_dataset
            || self.start.elapsed() < CAPTURE_SETTLE
            || self.session.scene().is_some()
            || self.session.engaged()
            || self.session.retrying()
            || self.session.inquiry_pending()
        {
            return None;
        }
        Some(match self.session.message() {
            Some(message) => format!(
                "the dataset never opened: {}",
                message.text(self.workspace.language)
            ),
            None => "the dataset never opened".to_string(),
        })
    }

    pub(super) fn begin_capture(&mut self) {
        if self.capture.is_none() || self.capture_started || !self.frame_info().stable() {
            return;
        }
        self.seed_capture_projection();
        if let Some(engine) = self.engine.as_mut() {
            engine.restart_capture();
        }
        self.capture_started = true;
        grana_log::info!(
            target: "grana::capture",
            "the residency holds the frame the capture takes, so the capture accumulates its own samples"
        );
    }

    fn seed_capture_projection(&mut self) {
        let Some(projection) = self.capture.as_ref().and_then(Snapshot::projection) else {
            return;
        };
        let channels = self.session.scene().map_or(0, |scene| scene.channels.len());
        self.apply(
            (0..channels)
                .map(|channel| Command::SetChannelProjection {
                    channel,
                    projection,
                })
                .collect(),
        );
    }

    fn capture_gate(&self) -> gate::Gate {
        gate::Gate {
            placed: self
                .surface
                .as_ref()
                .is_some_and(|surface| self.placement.settled(surface)),
            animating: self.animating,
            stream: self.stream(),
            requested: self.requested_dataset,
            loaded: self.session.scene().is_some(),
            traced: self.session.surfaces_settled(),
            info: self.frame_info(),
        }
    }

    fn capture_ready(&self) -> bool {
        (self.capture_started || self.session.scene().is_none()) && self.capture_gate().allows()
    }

    fn abandon_capture(&mut self, path: &Path, detail: String) {
        let detail = format!("the capture at {} was abandoned: {detail}", path.display());
        grana_log::error!(target: "grana::app", "{detail}");
        grana_log::alert!("{detail}");
        self.fatal = Some(detail);
        self.exiting = true;
    }

    fn capture_state(&self) -> String {
        let blocked = self.capture_gate().blocker().describe();
        match self.session.scene() {
            None => match self.requested_dataset {
                true => "the dataset still loading".to_string(),
                false => "the startup screen streaming".to_string(),
            },
            Some(_) => {
                let info = self.frame_info();
                let surfaces = info.surfaces;
                format!(
                    "{} of {} samples, level {}, {} of {} bricks resident, {} of {} surface layers drawn with {} dropped, settled {}, awaiting {}, and {}",
                    info.accumulated,
                    info.limit,
                    info.view.level,
                    info.view.resident,
                    info.view.demand,
                    surfaces.drawn(),
                    surfaces.requested(),
                    surfaces.dropped(),
                    info.settled,
                    info.awaiting,
                    blocked
                )
            }
        }
    }

    pub(super) fn arm_pump(&mut self) {
        self.pump_at = (self.workspace.playback.playing && self.streaming())
            .then(|| Instant::now() + STREAM_POLL);
    }

    fn activity_wait(&self) -> Option<Duration> {
        self.activity
            .and_then(|at| INTERACTION_HOLD.checked_sub(at.elapsed()))
    }

    fn idle_delay(&self) -> Option<Duration> {
        if self.workspace.playback.playing {
            Some(self.playback_delay())
        } else if self.streaming() {
            Some(STREAM_POLL)
        } else if self.export.running() {
            Some(EXPORT_POLL)
        } else if let Some(wait) = self.update_wait() {
            Some(wait)
        } else if self.workspace.settings.autosave
            && self.capture.is_none()
            && self.deferred.is_none()
            && self.workspace.prompt.is_none()
            && self.session.access().author()
            && self.session.dirty()
        {
            Some(self.autosave_wait())
        } else {
            self.notice_wait()
        }
    }

    fn notice_wait(&self) -> Option<Duration> {
        let now = Instant::now();
        self.session
            .notice_deadline()
            .map(|deadline| deadline.saturating_duration_since(now))
    }
    pub(super) fn write_capture(&mut self, snapshot: &Snapshot) {
        self.write_frame(snapshot, Source::Live);
    }

    pub(super) fn write_frame(&mut self, snapshot: &Snapshot, source: Source<'_>) {
        let path = snapshot.path();
        let state = self.capture_state();
        let Some(surface) = self.surface.as_mut() else {
            self.abandon_capture(path, "the window surface is not available".to_string());
            return;
        };
        let captured = match source {
            Source::Live => {
                let active = self.panes.active();
                let mut scenes = [None; 4];
                if let Some(engine) = self.engine.as_ref() {
                    for (index, scene) in scenes.iter_mut().enumerate().take(active) {
                        *scene = engine
                            .view(grana_render::SlotId::new(index as u32))
                            .map(frame::scene_view);
                    }
                }
                surface.ui.capture(&scenes[..active.max(1)])
            }
            Source::Picture(view) => {
                let scene = [Some(grana_ui::SceneView {
                    texture: view,
                    image: u64::MAX,
                    revision: 0,
                })];
                surface.ui.capture(&scene)
            }
        };
        let (pixels, size, format) = match captured {
            Ok(captured) => captured,
            Err(detail) => {
                self.fail(detail);
                return;
            }
        };
        if grana_render::blank_pixels(&pixels, size, size[0] as usize * 4, 4) {
            self.abandon_capture(
                path,
                grana_i18n::Fault::BlackFrame.text(self.workspace.language),
            );
            return;
        }
        let pixels = if format == wgpu::TextureFormat::Bgra8Unorm {
            let mut swapped = pixels;
            for pixel in swapped.chunks_mut(4) {
                pixel.swap(0, 2);
            }
            swapped
        } else {
            pixels
        };
        let raster = grana_raster::Raster::new(size[0], size[1], pixels);
        match grana_raster::write(path, &raster) {
            Ok(()) => {
                grana_log::info!(
                    target: "grana::app",
                    path = %path.display(),
                    %state,
                    "writing a settled capture"
                );
                self.report_capture(path, &state);
                grana_log::alert!("grana: saved {}", path.display());
            }
            Err(error) => self.abandon_capture(path, error.to_string()),
        }
    }

    fn place_window(&mut self, frame: &Frame) {
        let Self {
            surface,
            placement,
            session,
            ..
        } = self;
        let Some(surface) = surface.as_ref() else {
            return;
        };
        let fit =
            if session.scene().is_some() || (session.engaged() && placement.fit() == Fit::Editor) {
                Fit::Editor
            } else {
                Fit::Startup
            };
        placement.place(fit, frame.startup, &surface.window);
    }

    fn reveal(&mut self) {
        let Self {
            surface,
            placement,
            capture,
            fallback,
            ..
        } = self;
        if let Some(surface) = surface.as_ref() {
            placement.reveal(surface, capture.is_some() || fallback.is_some());
        }
    }

    pub(super) fn request_redraw(&self) {
        if let Some(surface) = &self.surface {
            surface.window.request_redraw();
        }
    }

    pub(super) fn push_cursor(&mut self, cursor: winit::window::CursorIcon) {
        if self.cursor == Some(cursor) {
            return;
        }
        self.cursor = Some(cursor);
        if let Some(surface) = &self.surface {
            surface.window.set_cursor(cursor);
        }
    }

    pub(super) fn pump_capture(&mut self, event_loop: &ActiveEventLoop) {
        if self.surface.is_none() {
            return;
        }
        if self
            .repaint_at
            .is_none_or(|deadline| Instant::now() >= deadline)
        {
            self.repaint_at = None;
            self.redraw();
        }
        if self.exiting {
            event_loop.exit();
            return;
        }
        match self.repaint_at {
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Poll),
        }
    }
}

impl ApplicationHandler<Wake> for App {
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: Wake) {
        match event {
            Wake::Redraw => self.request_redraw(),
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.surface.is_none() {
            self.resume(event_loop);
        }
        if self.surface.is_some() {
            self.redraw();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if self.surface.is_none() {
            return;
        }
        self.track_window(&event);
        if let Some(press) = self.claim_window(&event) {
            self.apply_window_press(press);
            return;
        }
        self.push_event(&event);
        match event {
            WindowEvent::CloseRequested => self.request_close(event_loop),
            WindowEvent::Resized(_) => {
                if let Some(surface) = self.surface.as_ref() {
                    self.chrome.refresh(&surface.window);
                    if !self.camera_touched {
                        self.panes.reset_fit();
                    }
                    surface.window.request_redraw();
                }
                self.repaint_at = Some(Instant::now());
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(surface) = &self.surface {
                    self.chrome.refresh(&surface.window);
                    surface.window.request_redraw();
                }
                self.repaint_at = Some(Instant::now());
            }
            WindowEvent::Moved(_) => {}
            WindowEvent::DroppedFile(path) => {
                self.apply(vec![Command::OpenPath(path)]);
                self.request_redraw();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                self.on_key(&event);
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.exiting {
            event_loop.exit();
            return;
        }
        if self.closing {
            self.closing = false;
            self.request_close(event_loop);
            if self.exiting {
                event_loop.exit();
                return;
            }
        }
        if self.capture.is_some() || self.fallback.is_some() {
            self.pump_capture(event_loop);
            return;
        }
        let now = Instant::now();
        if self.pump_at.is_some_and(|at| now >= at) {
            self.pump_at = None;
            self.pump();
            if self.exiting {
                event_loop.exit();
                return;
            }
            self.arm_pump();
        }
        if self.repaint_at.is_some_and(|at| now >= at) {
            self.repaint_at = None;
            if self.placement.shown() {
                self.request_redraw();
            } else {
                self.redraw();
                if self.exiting {
                    event_loop.exit();
                    return;
                }
            }
        }
        if self.repaint_at.is_none() {
            let now = Instant::now();
            self.repaint_at = self.idle_delay().map(|delay| now + delay);
        }
        let deadline = match (self.repaint_at, self.pump_at) {
            (Some(repaint), Some(pump)) => Some(repaint.min(pump)),
            (repaint, pump) => repaint.or(pump),
        };
        match deadline {
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(pending) = self.pending_engine.take() {
            let _ = pending.recv_timeout(Duration::from_secs(5));
        }
    }
}

fn spawn_engine(
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    pipelines: grana_gpu::Pipelines,
) -> Receiver<Result<Engine, grana_i18n::Fault>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let outcome = match grana_exec::contain(|| Engine::new(&device, &queue, format, &pipelines))
        {
            Ok(Ok(engine)) => Ok(engine),
            Ok(Err(detail)) => Err(grana_i18n::Fault::external(detail)),
            Err(fault) => Err(fault.describe("the renderer")),
        };
        let _ = sender.send(outcome);
    });
    receiver
}
