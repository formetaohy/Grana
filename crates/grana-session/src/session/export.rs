use grana_i18n::task::Label;
use grana_i18n::what::What;
use grana_sync::Cancel;
use std::path::PathBuf;

use grana_measure::{Aggregate, Group, Table};
use grana_mesh::Format as MeshFormat;
use grana_scene::{MeasureKey, ObjectKind, TableRequest, TableRequestOutcome, Trace};

use super::*;

use crate::command::MeshScope;

use crate::task::Progress;

use grana_i18n::notice::Notice;
fn write(
    path: &Path,
    table: &Table,
    rows: &[u32],
    columns: &[usize],
    progress: &mut dyn FnMut(usize, usize),
) -> Result<PathBuf, Fault> {
    let fault = |error: std::io::Error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    };
    stream(path, |writer| {
        table.write_csv_rows(writer, rows, columns, progress)
    })
    .map_err(fault)?;
    table.release();
    Ok(path.to_path_buf())
}

pub(super) fn write_whole(path: &Path, table: &Table) -> Result<(), Fault> {
    let fault = |error: std::io::Error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    };
    let columns = (0..table.columns().len()).collect::<Vec<_>>();
    stream(path, |writer| {
        table.write_csv(writer, &columns, &mut |_, _| {})
    })
    .map_err(fault)?;
    table.release();
    Ok(())
}

fn stream(
    path: &Path,
    fill: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let file = grana_file::Atomic::file(path)?;
    {
        let mut writer = std::io::BufWriter::new(std::fs::File::create(file.staging())?);
        fill(&mut writer)?;
        std::io::Write::flush(&mut writer)?;
    }
    file.commit()
}

pub(super) struct Writer {
    task: Progress<Result<PathBuf, Fault>>,
    label: Label,
}

impl Writer {
    pub(super) fn start(
        label: Label,
        path: PathBuf,
        work: impl FnOnce(&Cancel, &mut dyn FnMut(usize, usize), &Path) -> Result<(), Fault>
        + Send
        + 'static,
    ) -> Self {
        let returned = path.clone();
        let task = Progress::spawn(grana_exec::Role::Write, move |cancel, progress| {
            work(cancel, progress, &path)?;
            Ok(returned)
        });
        Self { task, label }
    }

    pub(super) fn label(&self) -> Label {
        self.label.clone()
    }

    pub(super) fn progress(&self) -> (usize, usize) {
        self.task.progress()
    }

    pub(super) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }

    pub(super) fn poll(&mut self) -> Poll<Result<PathBuf, Fault>> {
        let outcome = crate::task::folded(self.task.poll(), "the export");
        match &outcome {
            Poll::Event(Ok(path)) => {
                grana_log::info!(target: "grana::session", export = %self.label, path = %path.display(), "the export finished");
            }
            Poll::Event(Err(detail)) => {
                grana_log::error!(target: "grana::session", export = %self.label, %detail, "the export failed");
            }
            Poll::Empty | Poll::Closed => {}
        }
        outcome
    }
}

fn write_file(
    path: &Path,
    text: impl AsRef<[u8]>,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), Fault> {
    progress(0, 1);
    grana_file::write(path, text.as_ref()).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    progress(1, 1);
    Ok(())
}

impl Session {
    pub(super) fn export_provenance(&mut self) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        if self.document.scene.is_none() {
            self.notices
                .say(Message::info(Notice::OpenDatasetExportingProvenance));
            return;
        }
        self.ask(
            Inquiry::folder(grana_i18n::dialog::export_provenance(self.language)),
            |session, path| {
                if let Some(root) = path {
                    session.write_provenance(root);
                }
            },
        );
    }

    fn write_provenance(&mut self, root: PathBuf) {
        if self.fingerprint_pending || self.fingerprint_failed {
            self.notices
                .say(Message::error(Notice::DatasetFingerprintPending));
            return;
        }
        let Some(protocol) = self.captured_protocol() else {
            self.notices
                .say(Message::error(Notice::AnalysisCarriesProtocol));
            return;
        };
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let mut sets = Vec::new();
        for set in scene.objects.iter() {
            if set.provenance().is_attached() {
                continue;
            }
            let table = match TableRequest::of(scene, set.id(), Group::Object, Aggregate::MEAN) {
                Ok(TableRequestOutcome::Ready(table)) => *table,
                Ok(TableRequestOutcome::Missing | TableRequestOutcome::Ungrouped) => continue,
                Err(fault) => {
                    self.notices.say(Message::error(Notice::fault(fault)));
                    return;
                }
            };
            sets.push(provenance::Set {
                key: crate::slug(set.key().as_str()),
                label: set.name().to_string(),
                trace: Trace::of(set, self.fingerprint),
                table,
            });
        }
        let name = scene.dataset.name().to_string();
        let source = self.source.as_ref().and_then(|loader| {
            let source = loader.source();
            source.path().map(Path::to_path_buf)
        });
        self.tasks.provenance = Some(provenance::Export::start(provenance::Request {
            root,
            name,
            fingerprint: self.fingerprint,
            source,
            protocol,
            sets,
        }));
    }

    pub(super) fn finish_provenance(&mut self, outcome: Result<PathBuf, Fault>) {
        let subject = self.dataset_name();
        self.notices.say(match outcome {
            Ok(path) => Message::info(Notice::ProvenanceCrate(path.display().to_string())),
            Err(fault) => Message::error(Notice::context(
                What::Exporting,
                subject,
                Notice::fault(fault),
            )),
        });
    }

    pub(super) fn export_coloc(&mut self) {
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(result) = scene.coloc.result() else {
            return;
        };
        let pair = result.pair();
        let file_name = format!(
            "{}-{}-{}-colocalization.csv",
            crate::slug(scene.dataset.name()),
            crate::slug(scene.dataset.channels()[pair.a()].name()),
            crate::slug(scene.dataset.channels()[pair.b()].name())
        );
        self.ask(
            Inquiry::save(grana_i18n::dialog::export_coloc(self.language), file_name)
                .filter(grana_i18n::dialog::filter_csv(self.language), &["csv"]),
            |session, path| {
                if let Some(path) = path {
                    session.write_coloc(path);
                }
            },
        );
    }

    fn write_coloc(&mut self, path: PathBuf) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(result) = scene.coloc.result() else {
            return;
        };
        let csv = result.series().csv(result.thresholds());
        self.start_file_export(Label::Colocalization, path, csv);
    }

    fn start_file_export(&mut self, label: Label, path: PathBuf, text: String) {
        let subject = path.display().to_string();
        self.tasks.file = Some((
            Writer::start(label, path, move |_, progress, path| {
                write_file(path, text.as_bytes(), progress)
            }),
            subject,
        ));
    }

    pub(super) fn export_measure(&mut self) {
        if self.document.measure.view().spatial() {
            self.export_spatial();
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(set) = self.document.measure.set() else {
            self.notices
                .say(Message::info(Notice::ChooseObjectSetExportingStatistics));
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        let channel = scene.dataset.channels()[object.channel()].name();
        let name = object.name();
        let group = match self.document.measure.group() {
            Group::Object => "objects",
            Group::Track => "tracks",
            Group::Timepoint => "timepoints",
            Group::Molecule => "molecules",
        };
        let file_name = format!(
            "{}-{}-{}-{group}.csv",
            crate::slug(scene.dataset.name()),
            crate::slug(channel),
            crate::slug(name)
        );
        if self.tasks.pending_csv() {
            self.notices
                .say(Message::info(Notice::StatisticsBeingMeasuredTheyExported));
            return;
        }
        let title = grana_i18n::dialog::export_measure(self.language, name);
        self.ask(
            Inquiry::save(title, file_name)
                .filter(grana_i18n::dialog::filter_csv(self.language), &["csv"]),
            |session, path| session.write_measure(path),
        );
    }

    fn write_measure(&mut self, path: Option<PathBuf>) {
        let Some(path) = path else {
            return;
        };
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(set) = self.document.measure.set() else {
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        let name = object.name().to_string();
        if self.tasks.pending_csv() {
            self.notices
                .say(Message::info(Notice::StatisticsBeingMeasuredTheyExported));
            return;
        }
        if self.document.measure.export(scene).is_some() {
            self.start_csv_export(path, name);
            return;
        }
        let request = match TableRequest::of(
            scene,
            set,
            self.document.measure.group(),
            self.document.measure.aggregate(),
        ) {
            Ok(TableRequestOutcome::Ready(request)) => *request,
            Ok(TableRequestOutcome::Missing | TableRequestOutcome::Ungrouped) => {
                self.notices
                    .say(Message::error(Notice::StatisticsChosenObjectSetHold));
                return;
            }
            Err(fault) => {
                self.notices.say(Message::error(Notice::fault(fault)));
                return;
            }
        };
        self.tasks.defer_csv(path, request.key(), name);
    }

    pub(super) fn export_points(&mut self) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            self.notices.say(Message::error(
                Notice::OpenDatasetExportingMeasurementPoints,
            ));
            return;
        };
        let points = point_count(scene);
        if points == 0 {
            self.notices
                .say(Message::info(Notice::PlaceMeasurementPointExportingThem));
            return;
        }
        let file_name = format!("{}-points.csv", crate::slug(scene.dataset.name()));
        self.ask(
            Inquiry::save(grana_i18n::dialog::export_points(self.language), file_name)
                .filter(grana_i18n::dialog::filter_csv(self.language), &["csv"]),
            |session, path| {
                if let Some(path) = path {
                    session.write_points(path);
                }
            },
        );
    }

    fn write_points(&mut self, path: PathBuf) {
        let Some(scene) = self.document.scene.as_ref() else {
            self.notices.say(Message::error(
                Notice::OpenDatasetExportingMeasurementPoints,
            ));
            return;
        };
        let Some(channels) = self.analysis_channels() else {
            self.notices.say(Message::error(
                Notice::DatasetDecodesExportsMeasurementPoints,
            ));
            return;
        };
        let source = Arc::new(grana_scene::PointsSource::new(
            scene,
            Arc::new(grana_pipeline::points::Sampler::new(
                channels,
                grana_sync::Cancel::new(),
            )),
            scene.point_reach(),
        ));
        let interval = scene.dataset.frame_interval();
        let label = Label::MeasurementPoints(point_count(scene));
        self.tasks.csv = Some((
            Writer::start(label, path, move |_, progress, path| {
                let table = grana_pipeline::points::build(source, interval)?;
                let rows = (0..table.rows() as u32).collect::<Vec<_>>();
                let columns = (0..table.columns().len()).collect::<Vec<_>>();
                write(path, &table, &rows, &columns, progress).map(|_| ())
            }),
            "measurement point".to_string(),
        ));
    }

    pub(super) fn export_sholl(&mut self, set: ObjectSetId) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            self.notices
                .say(Message::error(Notice::OpenDatasetExportingShollAnalysis));
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        if object.kind() != ObjectKind::Filaments {
            self.notices
                .say(Message::error(Notice::OnlyFilamentSetCarriesSholl));
            return;
        }
        let file_name = format!(
            "{}-{}-sholl.csv",
            crate::slug(scene.dataset.name()),
            crate::slug(object.key().as_str())
        );
        self.ask(
            Inquiry::save(grana_i18n::dialog::export_sholl(self.language), file_name)
                .filter(grana_i18n::dialog::filter_csv(self.language), &["csv"]),
            move |session, path| {
                if let Some(path) = path {
                    session.write_sholl(set, path);
                }
            },
        );
    }

    fn write_sholl(&mut self, set: ObjectSetId, path: PathBuf) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        let name = object.name().to_string();
        let sweep = match grana_pipeline::sholl::sweep(scene, set) {
            Ok(Some(sweep)) => sweep,
            Ok(None) => {
                self.notices
                    .say(Message::error(Notice::NoFilamentForSholl(name)));
                return;
            }
            Err(fault) => {
                self.notices.say(Message::error(Notice::fault(fault)));
                return;
            }
        };
        let text = sweep.text();
        let label = Label::Sholl(name);
        self.start_file_export(label, path, text);
    }

    pub(super) fn export_distance_profile_csv(&mut self, set: ObjectSetId) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            self.notices
                .say(Message::error(Notice::OpenDatasetAnalysing));
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        if scene.distance_profile(set).is_none() {
            let name = object.name().to_string();
            self.notices
                .say(Message::error(Notice::NoDistanceProfile(name)));
            return;
        }
        let file_name = format!(
            "{}-{}-distance-profile.csv",
            crate::slug(scene.dataset.name()),
            crate::slug(object.key().as_str())
        );
        let title = grana_i18n::dialog::export_distance_profile_csv(self.language);
        self.ask(
            Inquiry::save(title, file_name)
                .filter(grana_i18n::dialog::filter_csv(self.language), &["csv"]),
            move |session, path| {
                if let Some(path) = path {
                    session.write_distance_profile_csv(set, path);
                }
            },
        );
    }

    fn write_distance_profile_csv(&mut self, set: ObjectSetId, path: PathBuf) {
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        let name = object.name().to_string();
        let Some(profile) = scene.distance_profile(set) else {
            self.notices
                .say(Message::error(Notice::NoDistanceProfile(name)));
            return;
        };
        let text = grana_pipeline::distance_profile::csv_text(profile);
        self.start_file_export(Label::DistanceProfile(name), path, text);
    }

    pub(super) fn export_morph_profile_csv(&mut self, id: MorphProfileId) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            self.notices
                .say(Message::error(Notice::OpenDatasetAnalysing));
            return;
        };
        if scene.profiles.get(id).is_none() {
            return;
        }
        let file_name = format!(
            "{}-morph-{}.csv",
            crate::slug(scene.dataset.name()),
            id.raw()
        );
        let title = grana_i18n::dialog::export_morph_profile_csv(self.language);
        self.ask(
            Inquiry::save(title, file_name)
                .filter(grana_i18n::dialog::filter_csv(self.language), &["csv"]),
            move |session, path| {
                if let Some(path) = path {
                    session.write_morph_profile_csv(id, path);
                }
            },
        );
    }

    fn write_morph_profile_csv(&mut self, id: MorphProfileId, path: PathBuf) {
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(profile) = scene.profiles.get(id) else {
            return;
        };
        let name = scene
            .objects
            .get(profile.set())
            .map_or_else(|| "morphology".to_string(), |set| set.name().to_string());
        let text = grana_pipeline::morph::csv_text(profile, scene.space());
        self.start_file_export(Label::MorphProfile(name), path, text);
    }

    fn export_spatial(&mut self) {
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(set) = self.document.measure.set() else {
            self.notices
                .say(Message::info(Notice::ChooseObjectSetExportingSpatial));
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        if self.document.measure.plot().is_none() {
            self.notices
                .say(Message::info(Notice::SpatialStatisticsStillBeingComputed));
            return;
        }
        let stem = match self.document.measure.view() {
            grana_measure::MeasureView::Ripley => "ripley",
            grana_measure::MeasureView::NearestNeighbour => "nearest",
            grana_measure::MeasureView::Enrichment => "cozi",
            _ => return,
        };
        let file_name = format!(
            "{}-{}-{stem}.csv",
            crate::slug(scene.dataset.name()),
            crate::slug(object.key().as_str())
        );
        self.ask(
            Inquiry::save(grana_i18n::dialog::export_spatial(self.language), file_name)
                .filter(grana_i18n::dialog::filter_csv(self.language), &["csv"]),
            |session, path| {
                if let Some(path) = path {
                    session.write_spatial(path);
                }
            },
        );
    }

    fn write_spatial(&mut self, path: PathBuf) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let text = match self.document.measure.plot() {
            Some(grana_measure::Plot::Ripley(ripley)) => ripley.table(),
            Some(grana_measure::Plot::NearestNeighbour(nearest)) => nearest.table(),
            Some(grana_measure::Plot::Enrichment(enrichment)) => enrichment.table(),
            _ => return,
        };
        self.start_file_export(Label::SpatialStatistics, path, text);
    }

    pub(super) fn finish_plot(
        &mut self,
        key: grana_scene::PlotKey,
        plot: Option<grana_measure::Plot>,
    ) {
        self.document.measure.install_plot(key, plot);
    }

    pub(super) fn finish_measure(&mut self, key: MeasureKey, table: Option<Table>) {
        let installed = self
            .document
            .measure
            .install(key, table.map(std::sync::Arc::new));
        let Some((path, name)) = self.tasks.take_csv_for(key) else {
            return;
        };
        if installed != grana_scene::Installed::Table {
            self.notices.say(Message::error(Notice::StatisticsChanged(
                name,
                path.display().to_string(),
            )));
            return;
        }
        self.start_csv_export(path, name);
    }

    pub(super) fn finish_rows(&mut self, rows: grana_scene::Rows) {
        self.document.measure.install_rows(rows);
    }

    pub(super) fn finish_csv(&mut self, name: String, outcome: Result<PathBuf, Fault>) {
        self.notices.say(match outcome {
            Ok(path) => Message::info(Notice::WroteStatistics(name, path.display().to_string())),
            Err(fault) => {
                Message::error(Notice::context(What::Exporting, name, Notice::fault(fault)))
            }
        });
    }

    pub(super) fn finish_file(&mut self, subject: String, outcome: Result<PathBuf, Fault>) {
        self.notices.say(match outcome {
            Ok(path) => Message::info(Notice::WroteFile(path.display().to_string())),
            Err(fault) => Message::error(Notice::context(
                What::Exporting,
                subject,
                Notice::fault(fault),
            )),
        });
    }

    fn start_csv_export(&mut self, path: PathBuf, name: String) {
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some((table, rows, columns)) = self.document.measure.export(scene) else {
            self.notices
                .say(Message::error(Notice::StatisticsUnmeasured(
                    name,
                    path.display().to_string(),
                )));
            return;
        };
        let label = Label::Statistics(name.clone());
        self.tasks.csv = Some((
            Writer::start(label, path, move |_, progress, path| {
                write(path, &table, &rows, &columns, progress).map(|_| ())
            }),
            name,
        ));
    }

    pub(super) fn export_relation(&mut self, source: ObjectSetId, target: ObjectSetId, shift: i32) {
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(set) = scene.objects.get(source) else {
            return;
        };
        let Some(related) = scene.objects.get(target) else {
            return;
        };
        let Some(relation) = set.relation(target, shift) else {
            return;
        };
        if relation.computed() == 0 {
            self.notices
                .say(Message::info(Notice::MeasureRelationExportingPairs));
            return;
        }
        let file_name =
            grana_measure::PairExport::file_name(set.key().as_str(), related.key().as_str(), shift);
        let title = grana_i18n::dialog::export_relation(self.language, set.name());
        self.ask(
            Inquiry::save(title, file_name)
                .filter(grana_i18n::dialog::filter_csv(self.language), &["csv"]),
            move |session, path| {
                if let Some(path) = path {
                    session.write_relation(source, target, shift, path);
                }
            },
        );
    }

    fn write_relation(
        &mut self,
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
        path: PathBuf,
    ) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(set) = scene.objects.get(source) else {
            return;
        };
        let Some(related) = scene.objects.get(target) else {
            return;
        };
        let Some(relation) = set.relation(target, shift) else {
            return;
        };
        if relation.computed() == 0 {
            self.notices
                .say(Message::info(Notice::MeasureRelationExportingPairs));
            return;
        }
        let mut export = grana_measure::PairExport::new(
            scene.dataset.frame_interval(),
            set.key().as_str(),
            related.key().as_str(),
        );
        for (time, frame) in relation.frames() {
            export.push(time, frame);
        }
        let text = export.text();
        self.start_file_export(Label::Relations, path, text);
    }

    pub(super) fn export_meshes(&mut self, scope: MeshScope, format: MeshFormat) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let sets = match scope {
            MeshScope::Selected(set) => vec![set],
            MeshScope::Every => scene
                .objects
                .iter()
                .filter(|set| set.detected() > 0)
                .map(grana_scene::ObjectSet::id)
                .collect::<Vec<_>>(),
        };
        if sets.is_empty() {
            self.notices
                .say(Message::error(Notice::SceneHoldsSurfaceExport));
            return;
        }
        let every = sets.len() > 1;
        let target = scene.objects.get(sets[0]).map(grana_scene::ObjectSet::name);
        let folder = every || format == MeshFormat::Stl;
        if folder {
            let folders = format == MeshFormat::Stl;
            let title = match (every, target) {
                (true, _) if folders => {
                    grana_i18n::dialog::export_every_mesh_folders(self.language).to_string()
                }
                (true, _) => {
                    grana_i18n::dialog::export_every_mesh_folder(self.language).to_string()
                }
                (false, Some(name)) if folders => {
                    grana_i18n::dialog::export_mesh_folders(self.language, name)
                }
                (false, Some(name)) => grana_i18n::dialog::export_mesh_folder(self.language, name),
                (false, None) => {
                    grana_i18n::dialog::export_every_mesh_folder(self.language).to_string()
                }
            };
            self.ask(Inquiry::folder(title), move |session, path| {
                if let Some(folder) = path {
                    session.write_meshes(sets, format, folder, true);
                }
            });
            return;
        }
        let Some(name) = mesh_name(scene, sets[0], format) else {
            return;
        };
        let title = match target {
            Some(target) => grana_i18n::dialog::export_mesh(self.language, target),
            None => grana_i18n::dialog::export_every_mesh(self.language).to_string(),
        };
        self.ask(
            Inquiry::save(title, name).filter(format.label(), &[format.extension()]),
            move |session, path| {
                if let Some(path) = path {
                    session.write_meshes(sets, format, path, false);
                }
            },
        );
    }

    fn write_meshes(
        &mut self,
        sets: Vec<ObjectSetId>,
        format: MeshFormat,
        base: PathBuf,
        folder: bool,
    ) {
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let time = scene.time();
        let mut jobs = Vec::with_capacity(sets.len());
        for set in sets {
            let target = match folder {
                true => match mesh_name(scene, set, format) {
                    Some(name) => base.join(name),
                    None => return,
                },
                false => base.clone(),
            };
            match grana_pipeline::mesh::Job::new(scene, set, time, format, target) {
                Ok(job) => jobs.push(job),
                Err(fault) => {
                    self.notices.say(Message::error(Notice::context(
                        What::Writing,
                        self.object_name(set),
                        Notice::fault(fault),
                    )));
                    return;
                }
            }
        }
        self.tasks.meshes = Some(Meshes::start(format, jobs));
    }

    pub(super) fn finish_meshes(
        &mut self,
        format: MeshFormat,
        outcomes: Vec<(ObjectSetId, MeshOutcome)>,
    ) {
        if outcomes.is_empty() {
            self.notices
                .say(Message::error(Notice::MeshExportStoppedFilesWritten));
            return;
        }
        let mut written = Vec::new();
        let mut empty = 0usize;
        let mut failed = Vec::new();
        for (set, outcome) in outcomes {
            match outcome {
                MeshOutcome::Written(path) => {
                    grana_log::info!(
                        target: "grana::session",
                        set = set.raw(),
                        path = %path.display(),
                        "the mesh export wrote an object set"
                    );
                    written.push(path);
                }
                MeshOutcome::Empty => empty += 1,
                MeshOutcome::Failed(detail) => failed.push(detail),
            }
        }
        if !failed.is_empty() {
            let detail = failed
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ");
            for failure in &failed {
                grana_log::error!(target: "grana::session", %failure, "a mesh export failed");
            }
            self.notices.say(Message::error(Notice::context(
                What::Writing,
                self.dataset_name(),
                Notice::fault(Fault::MeshExports { detail }),
            )));
            return;
        }
        self.notices.say(match written.first() {
            Some(path) if written.len() == 1 => Message::info(Notice::WroteMesh(
                format.label().to_string(),
                path.display().to_string(),
            )),
            Some(path) => Message::info(Notice::WroteMeshes(
                written.len(),
                format.label().to_string(),
                path.parent().unwrap_or(path).display().to_string(),
            )),
            None => Message::error(Notice::context(
                What::Writing,
                self.dataset_name(),
                Notice::fault(match empty {
                    1 => Fault::ObjectHoldsNoMesh,
                    empty => Fault::ObjectsHoldNoMesh { count: empty },
                }),
            )),
        });
        self.touch();
    }
}

fn point_count(scene: &Scene) -> usize {
    scene
        .annotations
        .iter()
        .filter(|annotation| annotation.kind().tag() == grana_scene::AnnotationTag::Point)
        .count()
}

fn mesh_name(scene: &Scene, set: ObjectSetId, format: MeshFormat) -> Option<String> {
    let object = scene.objects.get(set)?;
    let stem = format!(
        "{}-{}-t{:04}",
        crate::slug(scene.dataset.name()),
        crate::slug(object.key().as_str()),
        scene.time()
    );
    Some(match format {
        MeshFormat::Stl => stem,
        format => format!("{stem}.{}", format.extension()),
    })
}
