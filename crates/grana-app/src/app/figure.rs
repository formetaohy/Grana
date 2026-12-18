use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use grana_board::{Content, Figure, Format, LegendItem};
use grana_display::{Camera, OutputSize};
use grana_offline::{Outcome, Plan, Pose};
use grana_scene::Scene;
use grana_volume::{Region, Space};

use super::App;
use super::editor::session_view;
use super::export::Report;

struct Job {
    panel: usize,
    scene: Scene,
    pose: Pose,
    path: PathBuf,
}

pub(super) struct Plate {
    figure: Figure,
    path: PathBuf,
    format: Format,
    temp: PathBuf,
    language: grana_i18n::Language,
    size: [u32; 2],
    region: Region,
    image: Arc<grana_image::Image>,
    surfaces: Arc<dyn grana_offline::Surfaces>,
    charts: Vec<Option<grana_editor::ChartPage>>,
    legs: Vec<LegendItem>,
    scales: HashMap<usize, (f32, Space)>,
    jobs: VecDeque<Job>,
    active: Option<usize>,
    completed: HashMap<usize, PathBuf>,
    done: u32,
    total: u32,
}

impl Drop for Plate {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.temp);
    }
}

impl Plate {
    pub(super) fn progress(&self) -> Option<(u32, u32)> {
        (self.total > 0).then_some((self.done, self.total))
    }
}

impl App {
    pub(super) fn start_plate(&mut self, path: PathBuf, format: Format) {
        if !self.export_ready() {
            return;
        }
        let language = self.workspace.language;
        let figure = self.session.figure().clone();
        if figure.panels.is_empty() {
            self.set_output_message(grana_i18n::board::empty(language));
            return;
        }
        let Some(scene) = self.session.scene() else {
            return;
        };
        let Some(image) = self.session.image() else {
            return;
        };
        let Some(cache) = self.session.surface_cache() else {
            return;
        };
        let view = session_view(&self.session, None, None, None);
        let mut charts = Vec::with_capacity(figure.panels.len());
        for panel in &figure.panels {
            charts.push(match &panel.kind {
                grana_board::PanelKind::Plot | grana_board::PanelKind::Comparison { .. } => {
                    grana_editor::figure_chart(&view, &self.workspace, &panel.kind)
                }
                grana_board::PanelKind::View { .. } | grana_board::PanelKind::Note { .. } => None,
            });
        }
        drop(view);
        let size = grana_board::panel_size(&figure);
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let format = Format::of_path(&path).unwrap_or(format);
        let temp =
            std::env::temp_dir().join(format!("grana-figure-{}-{unique}", std::process::id()));
        let mut jobs = VecDeque::new();
        let mut legends = Vec::new();
        let mut scales = HashMap::new();
        for (index, panel) in figure.panels.iter().enumerate() {
            let grana_board::PanelKind::View { view: name } = &panel.kind else {
                continue;
            };
            let Some(named) = self
                .session
                .views()
                .iter()
                .find(|named| &named.name == name)
                .cloned()
            else {
                continue;
            };
            let mut variant = scene.snapshot().into_scene();
            if let Err(fault) = variant.apply_presentation(&named.presentation) {
                self.set_output_message(fault.detail());
                return;
            }
            let time = named.time.min(variant.frame_count().saturating_sub(1));
            variant.set_time(time);
            let space = variant.space();
            match grana_board::legends(&variant, language) {
                Ok(held) => grana_board::merge_legends(&mut legends, held),
                Err(fault) => {
                    self.output = Some(grana_i18n::app::export_failed(
                        language,
                        &fault.text(language),
                    ));
                    return;
                }
            }
            let mut camera = Camera::new(35.0);
            camera.restore(named.view.camera);
            let world_per_point = camera.world_per_point(size[1] as f32, camera.distance());
            scales.insert(index, (world_per_point, space));
            jobs.push_back(Job {
                panel: index,
                scene: variant,
                pose: Pose {
                    time,
                    camera: named.view.camera,
                    look: None,
                },
                path: temp.join(format!("panel-{index}.png")),
            });
        }
        let total = jobs.len() as u32;
        if let Err(error) = std::fs::create_dir_all(&temp) {
            self.set_output_message(&error.to_string());
            return;
        }
        self.plate_export = Some(Plate {
            figure,
            path,
            format,
            temp,
            language,
            size,
            region: scene.region,
            image,
            surfaces: Arc::new(crate::surfaces::Traced::new(cache)),
            charts,
            legs: legends,
            scales,
            jobs,
            active: None,
            completed: HashMap::new(),
            done: 0,
            total,
        });
        self.next_plate_job();
    }

    fn next_plate_job(&mut self) {
        let Some(plate) = self.plate_export.as_mut() else {
            return;
        };
        let Some(job) = plate.jobs.pop_front() else {
            self.finish_plate();
            return;
        };
        plate.active = Some(job.panel);
        let plan = Plan::panel(
            job.path.clone(),
            OutputSize::of(plate.size[0], plate.size[1]),
            job.pose,
            plate.region,
        );
        let image = Arc::clone(&plate.image);
        let surfaces = Arc::clone(&plate.surfaces);
        let language = plate.language;
        if let Err(detail) = self
            .export
            .start(plan, image, &job.scene, surfaces, language)
        {
            self.fail_plate(grana_i18n::Fault::external(detail));
        }
    }

    fn finish_plate(&mut self) {
        let Some(plate) = self.plate_export.take() else {
            return;
        };
        let language = plate.language;
        let mut images = Vec::with_capacity(plate.figure.panels.len());
        let mut messages = Vec::with_capacity(plate.figure.panels.len());
        for (index, panel) in plate.figure.panels.iter().enumerate() {
            match &panel.kind {
                grana_board::PanelKind::View { .. } => {
                    let raster = plate
                        .completed
                        .get(&index)
                        .and_then(|path| grana_raster::read(path).ok());
                    if raster.is_none() {
                        messages
                            .push((index, grana_i18n::board::missing_view(language).to_string()));
                    }
                    images.push(raster);
                }
                grana_board::PanelKind::Plot | grana_board::PanelKind::Comparison { .. } => {
                    if plate.charts[index].is_none() {
                        messages.push((
                            index,
                            grana_i18n::board::unavailable_chart(language).to_string(),
                        ));
                    }
                    images.push(None);
                }
                grana_board::PanelKind::Note { .. } => images.push(None),
            }
        }
        let missing = messages
            .iter()
            .map(|(index, text)| (*index, text.as_str()))
            .collect::<HashMap<_, _>>();
        let contents = plate
            .figure
            .panels
            .iter()
            .enumerate()
            .map(|(index, panel)| match &panel.kind {
                grana_board::PanelKind::View { .. } => match &images[index] {
                    Some(raster) => {
                        let (world_per_point, space) = plate
                            .scales
                            .get(&index)
                            .copied()
                            .unwrap_or((1.0, Space::Voxel));
                        Content::View {
                            image: raster,
                            world_per_point,
                            space,
                        }
                    }
                    None => Content::Unavailable(
                        missing
                            .get(&index)
                            .copied()
                            .unwrap_or(grana_i18n::board::missing_view(language)),
                    ),
                },
                grana_board::PanelKind::Plot | grana_board::PanelKind::Comparison { .. } => {
                    match &plate.charts[index] {
                        Some(page) => Content::Chart(page),
                        None => Content::Unavailable(
                            missing
                                .get(&index)
                                .copied()
                                .unwrap_or(grana_i18n::board::unavailable_chart(language)),
                        ),
                    }
                }
                grana_board::PanelKind::Note { .. } => Content::Note,
            })
            .collect::<Vec<_>>();
        let page = match grana_board::page(&plate.figure, &contents, &plate.legs, language) {
            Ok(page) => page,
            Err(fault) => {
                self.output = Some(grana_i18n::app::export_failed(
                    language,
                    &fault.text(language),
                ));
                self.repaint_at = Some(std::time::Instant::now());
                return;
            }
        };
        match grana_board::write(&plate.path, plate.format, &[page]) {
            Ok(path) => {
                self.output = Some(grana_i18n::app::saved(
                    language,
                    &grana_offline::name(&path),
                ));
            }
            Err(fault) => {
                self.output = Some(grana_i18n::app::export_failed(
                    language,
                    &fault.text(language),
                ));
            }
        }
        self.repaint_at = Some(std::time::Instant::now());
    }

    fn fail_plate(&mut self, fault: grana_i18n::Fault) {
        let Some(plate) = self.plate_export.take() else {
            return;
        };
        let language = plate.language;
        self.output = Some(grana_i18n::app::export_failed(
            language,
            &fault.text(language),
        ));
        self.repaint_at = Some(std::time::Instant::now());
    }

    fn cancel_plate(&mut self) {
        let Some(plate) = self.plate_export.take() else {
            return;
        };
        let language = plate.language;
        self.output = Some(grana_i18n::app::export_cancelled(language).to_string());
        self.repaint_at = Some(std::time::Instant::now());
    }

    pub(super) fn handle_plate(&mut self, report: Report) {
        match report {
            Report::Finished(Outcome::Complete { path }) => {
                let Some(plate) = self.plate_export.as_mut() else {
                    return;
                };
                if let Some(panel) = plate.active.take() {
                    plate.completed.insert(panel, path);
                    plate.done = plate.done.saturating_add(1);
                }
                self.next_plate_job();
            }
            Report::Finished(Outcome::Picture { .. }) => {}
            Report::Finished(Outcome::Failed { detail }) => self.fail_plate(detail),
            Report::Finished(Outcome::Cancelled) => self.cancel_plate(),
            Report::Closed => {
                let Some(plate) = self.plate_export.take() else {
                    return;
                };
                let language = plate.language;
                self.output = Some(grana_i18n::app::export_worker_stopped(language).to_string());
                self.repaint_at = Some(std::time::Instant::now());
            }
        }
    }
}
