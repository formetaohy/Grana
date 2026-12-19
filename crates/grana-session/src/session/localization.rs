use grana_i18n::notice::Notice;
use grana_i18n::task::Label;
use grana_i18n::what::What;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::export::Writer;
use super::*;
use grana_analysis::localization::LocalizationReport;
use grana_pipeline::Event;
use grana_pipeline::replay::ReplayError;
use grana_pipeline::replay::report_current;
use grana_pipeline::run::{
    CompositionSource, LocalizationCompositionRequest, LocalizationImageRequest, LocalizationWindow,
};

#[derive(Default)]
pub struct Localizations {
    entries: HashMap<ObjectSetId, Entry>,
}

struct Entry {
    revision: Revision,
    report: Arc<LocalizationReport>,
    bitmaps: Vec<grana_raster::Bitmap>,
    layer: usize,
}

impl Localizations {
    pub fn report(&self, set: ObjectSetId) -> Option<&LocalizationReport> {
        self.entries.get(&set).map(|entry| entry.report.as_ref())
    }

    pub fn current(&self, scene: &Scene, set: ObjectSetId) -> Option<&LocalizationReport> {
        let entry = self.entries.get(&set)?;
        report_current(scene, set, entry.revision, entry.report.as_ref())
            .then_some(entry.report.as_ref())
    }

    pub fn bitmap(&self, set: ObjectSetId) -> Option<&grana_raster::Bitmap> {
        self.entries
            .get(&set)
            .and_then(|entry| entry.bitmaps.get(entry.layer))
    }

    pub fn layer(&self, set: ObjectSetId) -> usize {
        self.entries.get(&set).map_or(0, |entry| entry.layer)
    }

    pub fn layers(&self, set: ObjectSetId) -> usize {
        self.entries
            .get(&set)
            .map_or(0, |entry| entry.bitmaps.len())
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn rendered(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn records(&self) -> Vec<grana_project::LocalizationRecord> {
        let mut entries = self.entries.iter().collect::<Vec<_>>();
        entries.sort_by_key(|(set, _)| set.raw());
        entries
            .into_iter()
            .map(|(set, entry)| {
                grana_project::LocalizationRecord::new(
                    set.raw(),
                    u32::try_from(entry.layer).expect("a localization layer fits a record"),
                    entry.report.as_ref().clone(),
                )
            })
            .collect()
    }

    pub(super) fn restore(
        &mut self,
        scene: &Scene,
        records: Vec<grana_project::LocalizationRecord>,
    ) {
        self.entries.clear();
        for record in records {
            let Some(set) = ObjectSetId::from_raw(record.set()) else {
                continue;
            };
            let Some(object) = scene.objects.get(set) else {
                continue;
            };
            let report = record.report();
            if !report_current(scene, set, object.revision(), report) {
                continue;
            }
            let bitmaps = report
                .stack()
                .layers()
                .iter()
                .map(|image| grana_raster::Bitmap::new(image.size(), image.shared()))
                .collect::<Vec<_>>();
            let layer = record.layer() as usize;
            if layer >= bitmaps.len() {
                continue;
            }
            self.entries.insert(
                set,
                Entry {
                    revision: object.revision(),
                    report: Arc::new(report.clone()),
                    bitmaps,
                    layer,
                },
            );
        }
    }

    pub(super) fn set_layer(&mut self, set: ObjectSetId, layer: usize) -> Result<bool, Fault> {
        let Some(entry) = self.entries.get_mut(&set) else {
            return Err(Fault::SuperresTableAbsent);
        };
        if layer >= entry.bitmaps.len() {
            return Err(Fault::SuperresSlice {
                slices: entry.bitmaps.len(),
                slice: layer + 1,
            });
        }
        if entry.layer == layer {
            return Ok(false);
        }
        entry.layer = layer;
        Ok(true)
    }

    pub(super) fn install(
        &mut self,
        set: ObjectSetId,
        revision: Revision,
        report: LocalizationReport,
    ) -> bool {
        let bitmaps = report
            .stack()
            .layers()
            .iter()
            .map(|image| grana_raster::Bitmap::new(image.size(), image.shared()))
            .collect::<Vec<_>>();
        let layer = bitmaps.len() / 2;
        self.entries.insert(
            set,
            Entry {
                revision,
                report: Arc::new(report),
                bitmaps,
                layer,
            },
        );
        true
    }

    pub(super) fn remove(&mut self, set: ObjectSetId) -> bool {
        self.entries.remove(&set).is_some()
    }

    pub(super) fn clear(&mut self) -> bool {
        let held = !self.entries.is_empty();
        self.entries.clear();
        held
    }

    pub(super) fn sync(&mut self, scene: &mut Scene) -> bool {
        let held = self.entries.len();
        self.entries.retain(|set, entry| {
            report_current(scene, *set, entry.revision, entry.report.as_ref())
        });
        let mut repaint = held != self.entries.len();
        repaint |= scene.overlays.retain(|set| self.entries.contains_key(&set));
        for (set, entry) in self.entries.iter() {
            let Some(object) = scene.objects.get(*set) else {
                continue;
            };
            let Some(overlay) = entry.overlay(object.color(), object.opacity()) else {
                continue;
            };
            repaint |= scene.overlays.set(*set, overlay);
        }
        repaint
    }
}

impl Entry {
    fn overlay(&self, tint: [f32; 3], opacity: f32) -> Option<grana_raster::Overlay> {
        let preview = self.report.stack().preview(self.layer)?;
        Some(grana_pipeline::run::localization_overlay(
            &preview, tint, opacity,
        ))
    }
}

impl Session {
    pub fn localizations(&self) -> &Localizations {
        &self.localization
    }

    pub(super) fn start_localizations(&mut self, set: ObjectSetId) {
        if self.loading.is_some()
            || self
                .analysis
                .iter()
                .any(|analysis| analysis.job() == Job::Localizations(set))
        {
            return;
        }
        if !self.analysable() {
            return;
        }
        let planned = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            grana_pipeline::replay::plan::localize(scene, set)
        };
        let work = match planned {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(Job::Localizations(set), error);
                return;
            }
        };
        self.record_progress(Job::Localizations(set), 0, 0, 0);
        self.analysis.push(Analysis::from_work(Arc::new(work)));
    }
    pub(super) fn cancel_localizations(&mut self, set: ObjectSetId) {
        self.cancel(Job::Localizations(set));
    }

    pub(super) fn start_clusters(&mut self, set: ObjectSetId) {
        if self
            .analysis
            .iter()
            .any(|analysis| analysis.job() == Job::Clusters(set))
        {
            return;
        }
        if self.loading.is_some() {
            self.say_plan_error(
                Job::Clusters(set),
                ReplayError::Fault(Fault::DatasetStillOpening),
            );
            return;
        }
        if self.document.scene.is_none() {
            self.say_plan_error(
                Job::Clusters(set),
                ReplayError::Fault(Fault::DatasetBeforeAnalysis),
            );
            return;
        }
        let planned = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            grana_pipeline::replay::plan::clusters(scene, set)
        };
        let work = match planned {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(Job::Clusters(set), error);
                return;
            }
        };
        self.record_progress(Job::Clusters(set), 0, 0, 0);
        self.analysis.push(Analysis::from_work(Arc::new(work)));
    }
    pub(super) fn clear_localizations(&mut self, set: ObjectSetId) {
        if self.localization.remove(set) {
            self.notices
                .say(Message::info(Notice::SuperResolutionImageCleared));
        }
    }

    pub(super) fn export_localization_image(&mut self, set: ObjectSetId) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let name = self
            .document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .map_or_else(
                || "localizations".to_string(),
                |object| object.name().to_string(),
            );
        let title = grana_i18n::dialog::export_superres(self.language, &name);
        self.ask(
            Inquiry::save(title, format!("{}.ome.tif", crate::slug(&name)))
                .filter(
                    grana_i18n::dialog::filter_ome_tiff(self.language),
                    &["tif", "tiff"],
                )
                .filter(grana_i18n::dialog::filter_png(self.language), &["png"]),
            move |session, path| {
                let Some(path) = path else {
                    return;
                };
                if let Err(detail) = session.export_localization_image_to(set, &path) {
                    session.notices.say(Message::error(Notice::context(
                        What::Exporting,
                        path.display().to_string(),
                        Notice::fault(detail),
                    )));
                }
            },
        );
    }

    pub(super) fn export_localization_composite(&mut self) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        self.ask(
            Inquiry::save(
                grana_i18n::dialog::export_composed_superres(self.language),
                "superres.ome.tif",
            )
            .filter(
                grana_i18n::dialog::filter_ome_tiff(self.language),
                &["tif", "tiff"],
            ),
            |session, path| {
                let Some(path) = path else {
                    return;
                };
                if let Err(detail) = session.export_localization_composite_to(&path) {
                    session.notices.say(Message::error(Notice::context(
                        What::Exporting,
                        path.display().to_string(),
                        Notice::fault(detail),
                    )));
                }
            },
        );
    }

    pub(crate) fn export_localization_composite_to(&mut self, path: &Path) -> Result<(), Fault> {
        if self.writing() {
            return Err(Fault::ExportAlreadyRunning);
        }
        let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
        let rendered = self.localization.rendered();
        if rendered < 2 {
            return Err(Fault::SuperresComposeTwo);
        }
        let mut sources = Vec::with_capacity(rendered);
        for object in scene.objects.iter() {
            if self.localization.report(object.id()).is_none() {
                continue;
            }
            let Some(source) = object.localization() else {
                continue;
            };
            let spec = source.spec().fitted(scene.frame_count());
            sources.push(CompositionSource::new(
                LocalizationWindow::of(object, spec.frames())?,
                spec,
                object.color(),
            ));
        }
        let name = scene.dataset.name().to_string();
        let calibration = scene.dataset.pyramid().calibration();
        let request = LocalizationCompositionRequest::new(sources, &name, calibration, path)?;
        self.tasks.superres = Some(Writer::start(
            Label::SuperResolutionCompose,
            path.to_path_buf(),
            move |cancel, progress, _| {
                grana_pipeline::run::localization_composition(request, cancel, &mut |event| {
                    if let Event::Progress { done, total, .. } = event {
                        progress(done, total);
                    }
                })
            },
        ));
        Ok(())
    }

    pub(crate) fn export_localization_image_to(
        &mut self,
        set: ObjectSetId,
        path: &Path,
    ) -> Result<(), Fault> {
        if self.writing() {
            return Err(Fault::ExportAlreadyRunning);
        }
        let (window, spec, pixel, calibration, name, selected) = {
            let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
            let object = scene
                .objects
                .get(set)
                .ok_or(Fault::LocalizationTableExport)?;
            let source = object
                .localization()
                .ok_or(Fault::LocalizationTableExport)?;
            let spec = source.spec().fitted(scene.frame_count());
            (
                LocalizationWindow::of(object, spec.frames())?,
                spec,
                source.pixel() * 0.001,
                scene.dataset.pyramid().calibration(),
                object.name().to_string(),
                self.localization.current(scene, set).map_or(0, |report| {
                    self.localization
                        .layer(set)
                        .min(report.stack().count().saturating_sub(1))
                }),
            )
        };
        if window.is_empty() {
            return Err(Fault::LocalizationNoFrames);
        }
        let request =
            LocalizationImageRequest::new(window, spec, pixel, calibration, &name, selected, path)?;
        self.tasks.superres = Some(Writer::start(
            Label::SuperResolutionRender,
            path.to_path_buf(),
            move |cancel, progress, _| {
                grana_pipeline::run::localization_image(request, cancel, &mut |event| {
                    if let Event::Progress { done, total, .. } = event {
                        progress(done, total);
                    }
                })
                .map(|_| ())
            },
        ));
        Ok(())
    }

    pub(super) fn estimate_clusters(&mut self, set: ObjectSetId) {
        let suggested = self
            .document
            .scene
            .as_ref()
            .and_then(|scene| self.localization.current(scene, set))
            .map(LocalizationReport::suggested_clusters);
        let Some(suggested) = suggested else {
            self.notices
                .say(Message::error(Notice::RenderSuperResolutionImageCurrent));
            return;
        };
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        let Some(source) = object.localization() else {
            return;
        };
        let clusters = source
            .clusters()
            .at_radius(suggested.radius())
            .at_dark(suggested.dark());
        if scene.set_localization_clusters(set, clusters) {
            self.notices.say(Message::info(Notice::ClusterRadius(
                clusters.radius() * 1000.0,
                clusters.dark(),
            )));
        }
    }

    pub(super) fn finish_superres(&mut self, outcome: Result<PathBuf, Fault>) {
        let subject = self.dataset_name();
        self.notices.say(match outcome {
            Ok(path) => Message::info(Notice::ExportedSuperResolution(path.display().to_string())),
            Err(detail) => Message::error(Notice::context(
                What::Exporting,
                subject,
                Notice::fault(detail),
            )),
        });
    }
}
