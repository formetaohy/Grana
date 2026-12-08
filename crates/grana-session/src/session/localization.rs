use grana_i18n::notice::Notice;
use grana_i18n::task::Label;
use grana_i18n::what::What;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use grana_analysis::localization::{
    Clusters, LocalizationFilter, LocalizationReport, LocalizationSource, LocalizationSpec,
};
use grana_object::ClusterSpec;
use grana_pipeline::Event;
use grana_pipeline::run::{
    CompositionSource, LocalizationClusterRequest, LocalizationCompositionRequest,
    LocalizationImageRequest, LocalizationReportRequest, LocalizationWindow,
};
use grana_scene::{Job, ObjectSetId, Revision, Scene};
use grana_volume::Region;

use super::export::Writer;
use super::*;

type Prepared = (
    Revision,
    LocalizationSpec,
    Option<Region>,
    LocalizationWindow,
    f32,
    bool,
);

type PreparedClusters = (
    Revision,
    ClusterSpec,
    LocalizationFilter,
    LocalizationWindow,
    bool,
);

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
        still_current(scene, set, entry.revision, entry.report.as_ref())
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

    pub(super) fn set_layer(&mut self, set: ObjectSetId, layer: usize) -> Result<bool, String> {
        let Some(entry) = self.entries.get_mut(&set) else {
            return Err("the object set holds no super-resolution image".to_string());
        };
        if layer >= entry.bitmaps.len() {
            return Err(format!(
                "the super-resolution image holds {} slices and slice {} is past its deepest",
                entry.bitmaps.len(),
                layer + 1
            ));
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
        self.entries
            .retain(|set, entry| still_current(scene, *set, entry.revision, entry.report.as_ref()));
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

pub(super) fn still_current(
    scene: &Scene,
    set: ObjectSetId,
    revision: Revision,
    report: &LocalizationReport,
) -> bool {
    let Some(object) = scene.objects.get(set) else {
        return false;
    };
    let Some(source) = object.localization() else {
        return false;
    };
    object.revision() == revision
        && report.spec() == source.spec().fitted(scene.frame_count())
        && report.region() == scene.region_scope()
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
        let prepared = self.prepare_localizations(set);
        let (revision, spec, region, window, pixel, grouped) = match prepared {
            Ok(prepared) => prepared,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Detecting,
                    self.object_name(set),
                    Notice::detail(detail),
                )));
                return;
            }
        };
        self.record_progress(Job::Localizations(set), 0, 0, 0);
        self.analysis.push(crate::localization_report(
            Job::Localizations(set),
            LocalizationReportRequest::new(set, revision, window, spec, region, pixel, grouped),
        ));
    }

    fn prepare_localizations(&self, set: ObjectSetId) -> Result<Prepared, String> {
        let scene = self.scene.as_ref().ok_or("open a dataset first")?;
        let object = scene
            .objects
            .get(set)
            .ok_or("the object set left the scene")?;
        if object.kind() != grana_scene::ObjectKind::Spots {
            return Err("a super-resolution image renders a spot object set".to_string());
        }
        let source = object
            .localization()
            .ok_or("the object set carries no localization table to render")?;
        let spec = source.spec().fitted(scene.frame_count());
        let window = LocalizationWindow::of(object, spec.frames());
        let pixel = source.pixel() * 0.001;
        if !(pixel.is_finite() && pixel > 0.0) {
            return Err("the localization table carries no camera pixel".to_string());
        }
        Ok((
            object.revision(),
            spec,
            scene.region_scope(),
            window,
            pixel,
            !source.clustered(),
        ))
    }

    pub(super) fn cancel_localizations(&mut self, set: ObjectSetId) {
        self.cancel(Job::Localizations(set));
    }

    pub(super) fn start_clusters(&mut self, set: ObjectSetId) -> Result<(), String> {
        if self
            .analysis
            .iter()
            .any(|analysis| analysis.job() == Job::Clusters(set))
        {
            return Ok(());
        }
        if self.loading.is_some() {
            return Err("the dataset is still opening".to_string());
        }
        if self.scene.is_none() {
            return Err("open a dataset before analysing it".to_string());
        }
        let (revision, clusters, filter, window, grouped) = self.prepare_clusters(set)?;
        self.record_progress(Job::Clusters(set), 0, 0, window.len());
        self.analysis.push(crate::localization_cluster(
            Job::Clusters(set),
            LocalizationClusterRequest::new(set, revision, window, clusters, filter, grouped),
        ));
        Ok(())
    }

    fn prepare_clusters(&self, set: ObjectSetId) -> Result<PreparedClusters, String> {
        let scene = self.scene.as_ref().ok_or("open a dataset first")?;
        let object = scene
            .objects
            .get(set)
            .ok_or("the object set left the scene")?;
        if object.kind() != grana_scene::ObjectKind::Spots {
            return Err("molecules cluster a spot object set".to_string());
        }
        let source = object
            .localization()
            .ok_or("the object set carries no localization table to cluster")?;
        let window = LocalizationWindow::of(object, [0, scene.frame_count() - 1]);
        Ok((
            object.revision(),
            source.clusters(),
            source.spec().filter(),
            window,
            !source.clustered(),
        ))
    }

    pub(super) fn install_clusters(&mut self, set: ObjectSetId, clusters: &Clusters) {
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        match scene.install_molecules(set, clusters.groups()) {
            Ok(_) => {
                self.notices
                    .say(Message::info(Notice::ClusteredLocalizations(
                        clusters.localizations(),
                        clusters.molecules(),
                    )));
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Detecting,
                self.object_name(set),
                Notice::detail(detail),
            ))),
        }
    }

    pub(super) fn clear_localizations(&mut self, set: ObjectSetId) {
        if self.localization.remove(set) {
            self.notices
                .say(Message::info(Notice::SuperResolutionImageCleared));
        }
    }

    pub(super) fn export_localization_image(&mut self, set: ObjectSetId) {
        if self.tasks.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let name = self
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .map_or_else(
                || "localizations".to_string(),
                |object| object.name().to_string(),
            );
        let title = format!("Export the {name} super-resolution image");
        self.ask(
            Inquiry::save(title, format!("{}.ome.tif", crate::slug(&name)))
                .filter("OME-TIFF", &["tif", "tiff"])
                .filter("PNG", &["png"]),
            move |session, path| {
                let Some(path) = path else {
                    return;
                };
                if let Err(detail) = session.export_localization_image_to(set, &path) {
                    session.notices.say(Message::error(Notice::context(
                        What::Exporting,
                        path.display().to_string(),
                        Notice::detail(detail),
                    )));
                }
            },
        );
    }

    pub(super) fn export_localization_composite(&mut self) {
        if self.tasks.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        self.ask(
            Inquiry::save(
                "Export the composed super-resolution image",
                "superres.ome.tif",
            )
            .filter("OME-TIFF", &["tif", "tiff"]),
            |session, path| {
                let Some(path) = path else {
                    return;
                };
                if let Err(detail) = session.export_localization_composite_to(&path) {
                    session.notices.say(Message::error(Notice::context(
                        What::Exporting,
                        path.display().to_string(),
                        Notice::detail(detail),
                    )));
                }
            },
        );
    }

    pub fn export_localization_composite_to(&mut self, path: &Path) -> Result<(), String> {
        if self.tasks.writing() {
            return Err("an export is already running".to_string());
        }
        let scene = self.scene.as_ref().ok_or("open a dataset first")?;
        let rendered = self.localization.rendered();
        if rendered < 2 {
            return Err(
                "render at least two localization channels before composing their image"
                    .to_string(),
            );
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
                LocalizationWindow::of(object, spec.frames()),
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
                .map_err(|fault| fault.to_string())
            },
        ));
        Ok(())
    }

    pub fn export_localization_image_to(
        &mut self,
        set: ObjectSetId,
        path: &Path,
    ) -> Result<(), String> {
        if self.tasks.writing() {
            return Err("an export is already running".to_string());
        }
        let (window, spec, pixel, calibration, name, selected) = {
            let scene = self.scene.as_ref().ok_or("open a dataset first")?;
            let object = scene.objects.get(set).ok_or_else(|| {
                "the object set carries no localization table to export".to_string()
            })?;
            let source = object.localization().ok_or_else(|| {
                "the object set carries no localization table to export".to_string()
            })?;
            let spec = source.spec().fitted(scene.frame_count());
            (
                LocalizationWindow::of(object, spec.frames()),
                spec,
                source.pixel() * 0.001,
                scene.dataset.pyramid().calibration(),
                object.name().to_string(),
                self.localization.layer(set),
            )
        };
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
                .map_err(|fault| fault.to_string())
                .map(|_| ())
            },
        ));
        Ok(())
    }

    pub(super) fn estimate_clusters(&mut self, set: ObjectSetId) {
        let suggested = self
            .scene
            .as_ref()
            .and_then(|scene| self.localization.current(scene, set))
            .map(LocalizationReport::suggested_clusters);
        let Some(suggested) = suggested else {
            self.notices
                .say(Message::error(Notice::RenderSuperResolutionImageCurrent));
            return;
        };
        let Some(scene) = self.scene.as_mut() else {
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

    pub(super) fn finish_superres(&mut self, outcome: Result<PathBuf, String>) {
        let subject = self.dataset_name();
        self.notices.say(match outcome {
            Ok(path) => Message::info(Notice::ExportedSuperResolution(path.display().to_string())),
            Err(detail) => Message::error(Notice::context(
                What::Exporting,
                subject,
                Notice::detail(detail),
            )),
        });
    }
}
