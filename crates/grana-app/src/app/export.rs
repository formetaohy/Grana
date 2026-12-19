use std::sync::Arc;

use grana_exec::Poll;
use grana_image::Image;
use grana_offline::{Event, Handle, Outcome, Plan, Task, Worker};
use grana_pipeline::Channels;
use grana_scene::Scene;

use std::time::Instant;

use grana_display::OutputSize;
use grana_offline::Pose;
use grana_session::{Inquiry, SessionView};

use super::App;
use super::editor::session_view;
use crate::bricks::ImageBricks;

pub(crate) enum Report {
    Finished(Outcome),
    Closed,
}

#[derive(Clone, Debug)]
pub(super) enum Finish {
    Complete,
    Picture { pixels: Vec<u8>, size: [u32; 2] },
    Failed(grana_i18n::Fault),
    Cancelled,
    Stopped,
}

pub(super) struct Export {
    worker: Worker,
    active: Option<Handle>,
    progress: Option<(u32, u32)>,
    finish: Option<Finish>,
}

impl Default for Export {
    fn default() -> Self {
        Self::new()
    }
}

impl Export {
    pub(crate) fn new() -> Self {
        Self {
            worker: Worker::spawn(),
            active: None,
            progress: None,
            finish: None,
        }
    }

    pub(crate) fn running(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn take_finish(&mut self) -> Option<Finish> {
        self.finish.take()
    }

    pub(crate) fn progress(&self) -> Option<(u32, u32)> {
        self.progress
    }

    pub(crate) fn start(
        &mut self,
        plan: Plan,
        image: Arc<Image>,
        scene: &Scene,
        surfaces: Arc<dyn grana_offline::Surfaces>,
        language: grana_i18n::Language,
    ) -> Result<(), String> {
        if self.active.is_some() {
            return Err(grana_i18n::app::export_running_error(language).to_string());
        }
        let scene = scene.snapshot().into_scene();
        let channels = Arc::new(Channels::render(image, &scene));
        let task = Task {
            plan,
            scene,
            bricks: Arc::new(ImageBricks::new(channels)),
            surfaces,
            language,
        };
        self.active = Some(self.worker.submit(task));
        self.progress = None;
        Ok(())
    }

    pub(crate) fn cancel(&mut self) {
        if let Some(handle) = self.active.as_ref() {
            handle.cancel();
        }
    }

    pub(crate) fn poll(&mut self) -> Vec<Report> {
        let Some(handle) = self.active.as_ref() else {
            return Vec::new();
        };
        let mut reports = Vec::new();
        let mut ended = false;
        loop {
            match handle.poll() {
                Poll::Event(Event::Progress { frame, total }) => {
                    self.progress = Some((frame, total));
                }
                Poll::Event(Event::Finished { outcome }) => {
                    self.finish = Some(match &outcome {
                        Outcome::Complete { .. } => Finish::Complete,
                        Outcome::Picture { pixels, size } => Finish::Picture {
                            pixels: pixels.clone(),
                            size: *size,
                        },
                        Outcome::Failed { detail } => Finish::Failed(detail.clone()),
                        Outcome::Cancelled => Finish::Cancelled,
                    });
                    reports.push(Report::Finished(outcome));
                    ended = true;
                    break;
                }
                Poll::Empty => break,
                Poll::Closed => {
                    self.finish = Some(Finish::Stopped);
                    reports.push(Report::Closed);
                    ended = true;
                    break;
                }
            }
        }
        if ended {
            self.active = None;
            self.progress = None;
        }
        reports
    }
}

impl App {
    pub(super) fn poll_export(&mut self) {
        let language = self.workspace.language;
        for report in self.export.poll() {
            if self.plate_export.is_some() {
                self.handle_plate(report);
                continue;
            }
            let message = match report {
                Report::Finished(Outcome::Complete { path }) => {
                    grana_i18n::app::saved(language, &grana_offline::name(&path))
                }
                Report::Finished(Outcome::Picture { .. }) => continue,
                Report::Finished(Outcome::Failed { detail }) => {
                    grana_i18n::app::export_failed(language, &detail.text(language))
                }
                Report::Finished(Outcome::Cancelled) => {
                    grana_i18n::app::export_cancelled(language).to_string()
                }
                Report::Closed => grana_i18n::app::export_worker_stopped(language).to_string(),
            };
            self.output = Some(message);
        }
    }

    pub(super) fn output_size(&self, width: u32, even: bool) -> grana_display::OutputSize {
        let viewport = self.viewport();
        let height = (f64::from(width) * f64::from(viewport.region[3])
            / f64::from(viewport.region[2]).max(1.0))
        .round()
        .max(1.0) as u32;
        let size = grana_display::OutputSize::of(width, height);
        if even { size.even() } else { size }
    }

    pub(super) fn native_width(&self) -> u32 {
        self.viewport().region[2].max(1)
    }

    pub(super) fn pose(&self) -> Pose {
        Pose {
            time: self.session.scene().map_or(0, |scene| scene.time()),
            camera: self.panes.pane(0).camera().state(),
            look: None,
        }
    }

    pub(super) fn export_ready(&mut self) -> bool {
        let language = self.workspace.language;
        if self.export.running() || self.plate_export.is_some() {
            self.set_output_message(grana_i18n::app::wait_export(language));
            return false;
        }
        if self.session.engaged() {
            self.set_output_message(grana_i18n::app::dataset_opening(language));
            return false;
        }
        if self.session.analysing() {
            self.set_output_message(grana_i18n::app::wait_analysis(language));
            return false;
        }
        true
    }

    pub(super) fn start_export(&mut self, plan: Plan) {
        let language = self.workspace.language;
        match self.submit_export(plan) {
            Ok(()) => {
                self.output = None;
                self.repaint_at = Some(Instant::now());
            }
            Err(detail) => self.output = Some(grana_i18n::app::export_unstarted(language, &detail)),
        }
    }

    pub(super) fn submit_export(&mut self, plan: Plan) -> Result<(), String> {
        let language = self.workspace.language;
        let scene = self
            .session
            .scene()
            .ok_or_else(|| grana_i18n::app::open_dataset_first(language).to_string())?;
        let image = self
            .session
            .image()
            .ok_or_else(|| grana_i18n::app::dataset_opening(language).to_string())?;
        let cache = self
            .session
            .surface_cache()
            .ok_or_else(|| grana_i18n::app::dataset_opening(language).to_string())?;
        let surfaces = Arc::new(crate::surfaces::Traced::new(cache));
        self.export.start(plan, image, scene, surfaces, language)
    }

    pub(super) fn begin_snapshot(&mut self) {
        if !self.export_ready() {
            return;
        }
        let Some(scene) = self.session.scene() else {
            return;
        };
        let export = self.session.export();
        let slug = grana_session::slug(scene.dataset.name());
        let width = if export.image == 0 {
            self.native_width()
        } else {
            export.image
        };
        let language = self.workspace.language;
        self.ask(
            Inquiry::save(
                grana_i18n::app::save_image(language),
                format!("{slug}-image.png"),
            )
            .filter(grana_i18n::app::png_8(language), &["png"])
            .filter(grana_i18n::app::ome_tiff_16(language), &["tif", "tiff"]),
            move |app, path| {
                let Some(path) = path else {
                    return;
                };
                app.export_image(path, width);
            },
        );
    }

    fn export_image(&mut self, path: std::path::PathBuf, width: u32) {
        if !self.export_ready() {
            return;
        }
        let Some(scene) = self.session.scene() else {
            return;
        };
        let size = self.output_size(width, false);
        let pose = self.pose();
        self.start_export(crate::capture_plan::image(
            path,
            size,
            self.session.export().transparent,
            pose.time,
            pose.camera,
            scene.region,
        ));
    }

    pub(super) fn begin_figure(&mut self) {
        if !self.export_ready() {
            return;
        }
        let Some(scene) = self.session.scene() else {
            return;
        };
        let slug = grana_session::slug(scene.dataset.name());
        let width = self.page_width();
        let language = self.workspace.language;
        self.ask(
            Inquiry::save(
                grana_i18n::app::save_figure(language),
                format!("{slug}-figure.svg"),
            )
            .filter(grana_i18n::app::svg_vector(language), &["svg"])
            .filter(grana_i18n::app::pdf_vector(language), &["pdf"]),
            move |app, path| {
                let Some(path) = path else {
                    return;
                };
                app.export_figure(path, width);
            },
        );
    }

    fn export_figure(&mut self, path: std::path::PathBuf, width: u32) {
        if !self.export_ready() {
            return;
        }
        let Some(scene) = self.session.scene() else {
            return;
        };
        let size = self.output_size(width, false);
        let pose = self.pose();
        self.start_export(crate::capture_plan::figure(
            path,
            size,
            self.session.export().transparent,
            pose.time,
            pose.camera,
            scene.region,
        ));
    }

    fn page_width(&self) -> u32 {
        let export = self.session.export();
        if export.image == 0 {
            self.native_width()
        } else {
            export.image
        }
    }

    pub(super) fn begin_chart(&mut self) {
        let stem = self.session.measure().view().name().to_string();
        let language = self.workspace.language;
        self.begin_page(
            grana_i18n::app::save_statistics_chart(language),
            &stem,
            grana_i18n::app::choose_plot(language),
            |view, workspace| {
                grana_editor::chart_page(view, workspace.distribution_style, workspace.language)
            },
        );
    }

    pub(super) fn begin_distance_profile(&mut self, set: grana_scene::ObjectSetId) {
        let language = self.workspace.language;
        let stem = self
            .session
            .scene()
            .and_then(|scene| scene.objects.get(set))
            .map(|object| {
                format!(
                    "{}-distance-profile",
                    grana_session::slug(object.key().as_str())
                )
            })
            .unwrap_or_else(|| "distance-profile".to_string());
        self.begin_page(
            grana_i18n::dialog::export_distance_profile_svg(language),
            &stem,
            grana_i18n::distance::empty(language),
            move |view, _workspace| grana_editor::distance_profile_page(view, set, language),
        );
    }

    pub(super) fn begin_morph_profile(&mut self, id: grana_scene::MorphProfileId) {
        let language = self.workspace.language;
        let stem = self
            .session
            .scene()
            .map(|scene| {
                format!(
                    "{}-morph-{}",
                    grana_session::slug(scene.dataset.name()),
                    id.raw()
                )
            })
            .unwrap_or_else(|| format!("morph-{}", id.raw()));
        self.begin_page(
            grana_i18n::dialog::export_morph_profile_svg(language),
            &stem,
            grana_i18n::morph::no_contour(language),
            move |view, _workspace| grana_editor::morph_profile_page(view, id, language),
        );
    }

    pub(super) fn begin_comparison(&mut self) {
        let language = self.workspace.language;
        self.begin_page(
            grana_i18n::app::save_comparison_chart(language),
            "comparison",
            grana_i18n::app::choose_condition(language),
            grana_editor::comparison_page,
        );
    }

    fn begin_page(
        &mut self,
        title: &str,
        stem: &str,
        missing: &str,
        build: impl FnOnce(
            &SessionView<'_>,
            &grana_editor::Workspace,
        ) -> Option<grana_editor::ChartPage>
        + Send
        + 'static,
    ) {
        if !self.export_ready() {
            return;
        }
        let Some(scene) = self.session.scene() else {
            self.set_output_message(grana_i18n::app::open_dataset_chart(self.workspace.language));
            return;
        };
        let slug = grana_session::slug(scene.dataset.name());
        let language = self.workspace.language;
        let missing = missing.to_string();
        self.ask(
            Inquiry::save(title, format!("{slug}-{stem}.svg"))
                .filter(grana_i18n::app::svg_vector(language), &["svg"])
                .filter(grana_i18n::app::pdf_vector(language), &["pdf"]),
            move |app, path| {
                let Some(path) = path else {
                    return;
                };
                if !app.export_page(path, build) {
                    app.set_output_message(&missing);
                }
            },
        );
    }

    fn export_page(
        &mut self,
        path: std::path::PathBuf,
        build: impl FnOnce(
            &SessionView<'_>,
            &grana_editor::Workspace,
        ) -> Option<grana_editor::ChartPage>,
    ) -> bool {
        if !self.export_ready() {
            return true;
        }
        let App {
            session,
            workspace,
            export,
            output,
            ..
        } = self;
        let view = session_view(session, export.progress(), output.as_deref(), None);
        let Some(page) = build(&view, workspace) else {
            return false;
        };
        let Some(region) = session.scene().map(|scene| scene.region) else {
            return false;
        };
        drop(view);
        let pose = self.pose();
        self.start_export(Plan::chart(path, page, pose, region));
        true
    }

    pub(super) fn begin_lineage(&mut self) {
        if !self.export_ready() {
            return;
        }
        let prepared = {
            let Some(scene) = self.session.scene() else {
                return;
            };
            self.workspace
                .track_set
                .or_else(|| scene.selection().map(|selection| selection.set))
                .and_then(|set| scene.objects.get(set))
                .filter(|set| set.tracks().is_some())
                .or_else(|| scene.objects.iter().find(|set| set.tracks().is_some()))
                .map(|set| {
                    (
                        set.id(),
                        set.tracks().map_or(0, |tracks| tracks.set().len()),
                        grana_session::slug(scene.dataset.name()),
                    )
                })
        };
        let Some((set, tracks, slug)) = prepared else {
            self.set_output_message(grana_i18n::app::open_tracked_set(self.workspace.language));
            return;
        };
        let language = self.workspace.language;
        self.ask(
            Inquiry::save(
                grana_i18n::app::save_lineage(language),
                format!("{slug}-lineage.svg"),
            )
            .filter(grana_i18n::app::svg_vector(language), &["svg"])
            .filter(grana_i18n::app::pdf_vector(language), &["pdf"]),
            move |app, path| {
                let Some(path) = path else {
                    return;
                };
                app.export_lineage(path, set, tracks);
            },
        );
    }

    fn export_lineage(
        &mut self,
        path: std::path::PathBuf,
        set: grana_scene::ObjectSetId,
        tracks: usize,
    ) {
        if !self.export_ready() {
            return;
        }
        let Some(region) = self.session.scene().map(|scene| scene.region) else {
            return;
        };
        let size =
            match grana_figure::lineage::page_size(tracks, grana_figure::lineage::DEFAULT_WIDTH) {
                Ok(size) => size,
                Err(detail) => {
                    self.set_output_message(&detail);
                    return;
                }
            };
        let pose = self.pose();
        self.start_export(Plan::lineage(
            path,
            set,
            OutputSize::of(size[0], size[1]),
            pose,
            region,
        ));
    }

    pub(super) fn begin_movie(&mut self, transparent: bool) {
        if !self.export_ready() {
            return;
        }
        let Some(scene) = self.session.scene() else {
            return;
        };
        let width = self.page_width();
        let slug = grana_session::slug(scene.dataset.name());
        let (suggested, title, filter, extensions) = if transparent {
            (
                format!("{slug}-movie.mov"),
                grana_i18n::app::save_transparent_movie(self.workspace.language),
                "MOV",
                &["mov"][..],
            )
        } else {
            (
                format!("{slug}-movie.mp4"),
                grana_i18n::app::save_movie(self.workspace.language),
                "MP4",
                &["mp4"][..],
            )
        };
        self.ask(
            Inquiry::save(title, suggested).filter(filter, extensions),
            move |app, path| {
                let Some(path) = path else {
                    return;
                };
                app.export_movie(path, transparent, width);
            },
        );
    }

    fn export_movie(&mut self, path: std::path::PathBuf, transparent: bool, width: u32) {
        if !self.export_ready() {
            return;
        }
        let Some(scene) = self.session.scene() else {
            return;
        };
        let frames = scene.frame_count();
        if frames == 0 {
            self.set_output_message(grana_i18n::app::no_time_point(self.workspace.language));
            return;
        }
        let region = scene.region;
        let camera = self.panes.pane(0).camera().state();
        let size = self.output_size(width, true);
        let Some(plan) = crate::capture_plan::movie(
            path,
            size,
            transparent,
            self.session.timeline(),
            frames,
            camera,
            region,
        ) else {
            self.set_output_message(grana_i18n::app::no_time_point(self.workspace.language));
            return;
        };
        self.start_export(plan);
    }

    pub(super) fn begin_sequence(&mut self) {
        if !self.export_ready() {
            return;
        }
        let Some(scene) = self.session.scene() else {
            return;
        };
        let frames = scene.frame_count();
        if frames == 0 {
            self.set_output_message(grana_i18n::app::no_time_point(self.workspace.language));
            return;
        }
        let stem = grana_session::slug(scene.dataset.name());
        let width = self.page_width();
        self.ask(
            Inquiry::folder(grana_i18n::app::choose_sequence_folder(
                self.workspace.language,
            )),
            move |app, path| {
                let Some(parent) = path else {
                    return;
                };
                app.export_sequence(parent, stem, width, frames);
            },
        );
    }

    fn export_sequence(
        &mut self,
        parent: std::path::PathBuf,
        stem: String,
        width: u32,
        frames: u32,
    ) {
        if !self.export_ready() {
            return;
        }
        let Some(region) = self.session.scene().map(|scene| scene.region) else {
            return;
        };
        let directory = parent.join(format!("{stem}-sequence"));
        let camera = self.panes.pane(0).camera().state();
        let size = self.output_size(width, false);
        let transparent = self.session.export().transparent;
        let Some(plan) = crate::capture_plan::sequence(
            directory,
            stem,
            size,
            transparent,
            frames,
            camera,
            region,
        ) else {
            self.set_output_message(grana_i18n::app::no_time_point(self.workspace.language));
            return;
        };
        self.start_export(plan);
    }

    pub(super) fn begin_figure_plate(&mut self, format: grana_board::Format) {
        if !self.export_ready() {
            return;
        }
        let Some(scene) = self.session.scene() else {
            return;
        };
        let language = self.workspace.language;
        if self.session.figure().panels.is_empty() {
            self.set_output_message(grana_i18n::board::empty(language));
            return;
        }
        let slug = grana_session::slug(scene.dataset.name());
        let filter = match format {
            grana_board::Format::Png => grana_i18n::board::export_png(language),
            grana_board::Format::Svg => grana_i18n::board::export_svg(language),
            grana_board::Format::Pdf => grana_i18n::board::export_pdf(language),
        };
        let extension = format.extension();
        self.ask(
            Inquiry::save(
                grana_i18n::board::export_title(language),
                format!("{slug}-plate.{extension}"),
            )
            .filter(filter, &[extension]),
            move |app, path| {
                let Some(path) = path else {
                    return;
                };
                app.start_plate(path, format);
            },
        );
    }

    pub(super) fn cancel_export(&mut self) {
        self.export.cancel();
        self.repaint_at = Some(Instant::now());
    }

    pub(super) fn set_output_message(&mut self, message: &str) {
        self.output = Some(message.to_string());
    }
}
