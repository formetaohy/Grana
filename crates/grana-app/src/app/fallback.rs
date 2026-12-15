use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use grana_display::OutputSize;
use grana_offline::{Destination, Plan};
use grana_render::Profile;

use super::App;
use super::Source;
use super::export::Finish;
use super::snapshot::Snapshot;

#[derive(Default)]
struct Span {
    total: Duration,
    count: u32,
}

impl Span {
    fn add(&mut self, held: Duration) {
        self.total += held;
        self.count = self.count.saturating_add(1);
    }

    fn average(&self) -> f64 {
        match self.count {
            0 => 0.0,
            count => self.total.as_secs_f64() * 1.0e3 / f64::from(count),
        }
    }
}

pub(super) struct Trace {
    opened: Option<Instant>,
    engine: Option<Instant>,
    drawn: Option<Instant>,
    profile: Option<(Profile, u32)>,
    pump: Span,
    ui: Span,
    draw: Span,
    present: Span,
}

impl Trace {
    pub(super) fn new() -> Self {
        Self {
            opened: None,
            engine: None,
            drawn: None,
            profile: None,
            pump: Span::default(),
            ui: Span::default(),
            draw: Span::default(),
            present: Span::default(),
        }
    }

    fn record(&mut self, profile: Profile) {
        match self.profile.as_mut() {
            Some((total, samples)) => {
                total.add(profile);
                *samples = samples.saturating_add(1);
            }
            None => self.profile = Some((profile, 1)),
        }
    }

    fn measured(&self) -> Option<(Profile, u32)> {
        self.profile
    }
}

impl App {
    pub(super) fn fall_back(&mut self, snapshot: &Snapshot) {
        let viewport = self.viewport();
        let [_, _, width, height] = viewport.region;
        let (time, region) = {
            let scene = self
                .session
                .scene()
                .expect("a truncated frame names the scene it drew");
            (scene.time(), scene.region)
        };
        let pose = self.pose();
        let drawn = viewport_path();
        let plan = Plan {
            destination: Destination::Image {
                path: drawn.clone(),
            },
            size: OutputSize::of(width, height),
            transparent: false,
            poses: vec![pose],
            fps: 0,
            region,
            samples: snapshot.samples().unwrap_or(grana_offline::SAMPLES),
        };
        let language = self.workspace.language;
        if self.engine.take().is_some() {
            grana_log::info!(
                target: "grana::capture",
                "the live renderer released its device allowance so the exporter can claim the whole of it"
            );
        }
        match self.submit_export(plan) {
            Ok(()) => {
                grana_log::warn!(
                    target: "grana::capture",
                    path = %snapshot.path().display(),
                    width,
                    height,
                    time,
                    "the residency cannot hold the frame, so the capture paints the viewport through the offline exporter"
                );
                grana_log::alert!(
                    "{}",
                    grana_i18n::console::capture_fell_back(
                        language,
                        &snapshot.path().display().to_string(),
                        width,
                        height
                    )
                );
                self.fallback = Some(snapshot.clone());
            }
            Err(detail) => self.abandon_capture(snapshot.path(), detail),
        }
    }

    pub(super) fn poll_fallback(&mut self) {
        let Some(snapshot) = self.fallback.clone() else {
            return;
        };
        if self.export.running() {
            return;
        }
        let Some(finish) = self.export.take_finish() else {
            return;
        };
        self.fallback = None;
        match finish {
            Finish::Complete(written) => self.compose_fallback(&snapshot, &written),
            Finish::Failed(fault) => {
                discard(&viewport_path());
                self.abandon_capture(snapshot.path(), fault.text(self.workspace.language));
            }
            Finish::Cancelled => {
                discard(&viewport_path());
                self.abandon_capture(
                    snapshot.path(),
                    grana_i18n::app::export_cancelled(self.workspace.language).to_string(),
                );
            }
            Finish::Stopped => {
                discard(&viewport_path());
                self.abandon_capture(
                    snapshot.path(),
                    grana_i18n::app::export_worker_stopped(self.workspace.language).to_string(),
                );
            }
        }
    }

    fn compose_fallback(&mut self, snapshot: &Snapshot, drawn: &Path) {
        let picture = match grana_raster::read(drawn) {
            Ok(picture) => picture,
            Err(error) => {
                self.abandon_capture(snapshot.path(), error.to_string());
                return;
            }
        };
        discard(drawn);
        let Some(surface) = self.surface.as_ref() else {
            return;
        };
        let size = picture.size();
        let texture = surface.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("grana.fallback.picture"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let stride =
            (size[0] as usize * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
        let mut padded = vec![0u8; stride * size[1] as usize];
        let source = picture.pixels();
        for row in 0..size[1] as usize {
            let from = row * size[0] as usize * 4;
            let to = row * stride;
            padded[to..to + size[0] as usize * 4]
                .copy_from_slice(&source[from..from + size[0] as usize * 4]);
        }
        surface.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &padded,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride as u32),
                rows_per_image: Some(size[1]),
            },
            wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        grana_log::info!(
            target: "grana::capture",
            path = %snapshot.path().display(),
            width = size[0],
            height = size[1],
            "the offline exporter painted the viewport, and the window composes it into the capture"
        );
        self.write_frame(snapshot, Source::Picture(&view));
        self.exiting = true;
    }
}

fn viewport_path() -> PathBuf {
    std::env::temp_dir().join(format!("grana-viewport-{}.png", std::process::id()))
}

fn discard(path: &Path) {
    let _ = std::fs::remove_file(path);
}

impl App {
    pub(super) fn trace_open(&mut self) {
        if self.trace.opened.is_none() && self.capture.is_some() && self.session.scene().is_some() {
            self.trace.opened = Some(Instant::now());
        }
    }

    pub(super) fn trace_engine(&mut self) {
        if self.trace.engine.is_none() && self.capture.is_some() {
            self.trace.engine = Some(Instant::now());
        }
    }

    pub(super) fn trace_drawn(&mut self) {
        if self.trace.drawn.is_none() && self.capture.is_some() && self.frame_info().drawn {
            self.trace.drawn = Some(Instant::now());
        }
    }

    pub(super) fn trace_pump(&mut self, held: Duration) {
        if self.capture.is_some() {
            self.trace.pump.add(held);
        }
    }

    pub(super) fn trace_ui(&mut self, held: Duration) {
        if self.capture.is_some() {
            self.trace.ui.add(held);
        }
    }

    pub(super) fn trace_draw(&mut self, held: Duration) {
        if self.capture.is_some() {
            self.trace.draw.add(held);
        }
    }

    pub(super) fn trace_present(&mut self, held: Duration) {
        if self.capture.is_some() {
            self.trace.present.add(held);
        }
    }

    pub(super) fn trace_profile(&mut self) {
        let Self { engine, trace, .. } = self;
        let Some(engine) = engine.as_mut() else {
            return;
        };
        if let Some(profile) = engine.profile() {
            trace.record(profile);
        }
    }

    pub(super) fn report_capture(&self, path: &Path, state: &str) {
        let done = Instant::now();
        let trace = &self.trace;
        let opened = trace.opened.expect("a written capture opened its dataset");
        let engine = trace.engine.expect("a written capture built its engine");
        let drawn = trace.drawn.expect("a written capture drew its frame");
        let millis = |from: Instant, to: Instant| to.duration_since(from).as_secs_f64() * 1.0e3;
        let info = self.frame_info();
        let samples = info.accumulated.max(1);
        grana_log::info!(
            target: "grana::capture",
            path = %path.display(),
            %state,
            total = millis(self.start, done),
            open = millis(self.start, opened),
            engine = millis(opened, engine),
            first = millis(engine, drawn),
            refine = millis(drawn, done),
            samples = info.accumulated,
            per_sample = millis(drawn, done) / f64::from(samples),
            pump = trace.pump.average(),
            ui = trace.ui.average(),
            draw = trace.draw.average(),
            present = trace.present.average(),
            "the capture reported its milestones"
        );
        if let Some((profile, counted)) = self.trace.measured() {
            let worst_march = profile.worst_march();
            let average = profile.scaled(1.0 / counted as f32);
            let detail = average
                .sections()
                .map(|(phase, millis)| format!("{phase} {millis:.2}"))
                .collect::<Vec<_>>()
                .join(" ");
            grana_log::info!(
                target: "grana::capture",
                samples = counted,
                worst_march,
                average = average.total(),
                %detail,
                "the capture attributed its samples"
            );
        }
    }
}
