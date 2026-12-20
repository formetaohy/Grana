use super::*;
use grana_i18n::what::What;

use std::time::Instant;

use grana_i18n::notice::Notice;
impl Session {
    pub fn set_capture_factory(&mut self, factory: CaptureFactory) {
        self.capturer = Some(factory);
    }

    pub fn begin_load(&mut self, path: PathBuf) -> Transfer {
        self.begin_load_series(path, 0)
    }

    pub fn begin_load_series(&mut self, path: PathBuf, series: usize) -> Transfer {
        self.begin_source(grana_image::Source::file_series(path, series))
    }

    pub fn begin_remote(&mut self, url: String) -> Transfer {
        self.begin_remote_series(url, 0)
    }

    pub fn begin_remote_series(&mut self, url: String, series: usize) -> Transfer {
        self.begin_source(grana_image::Source::remote_series(url, series))
    }

    pub fn begin_source(&mut self, source: grana_image::Source) -> Transfer {
        if let Some(url) = source.url()
            && !grana_image::is_remote(url)
        {
            grana_log::error!(target: "grana::session", %url, "the remote source is not an http, https or s3 url");
            self.notices
                .say(Message::error(Notice::NotHttpUrl(url.to_string())));
            return Transfer::Refused;
        }
        if source.is_remote() {
            if self.reject_transfer() {
                return Transfer::Refused;
            }
        } else {
            self.batch_review_pending = None;
            self.stitch = None;
            if self.reject_transfer() {
                return Transfer::Refused;
            }
        }
        if let Some(held) = self.admit() {
            return held;
        }
        match source.url() {
            Some(url) => {
                grana_log::info!(target: "grana::session", url = %endpoint(url), series = source.series(), "opening a remote dataset")
            }
            None => {
                grana_log::info!(target: "grana::session", path = %source.label(), series = source.series(), "opening an image")
            }
        }
        self.read_only = false;
        self.loading = Some(match source.url() {
            Some(url) => url.to_string(),
            None => source.label(),
        });
        self.source = Some(Loader::from_source(source));
        self.pending = None;
        self.document.project = None;
        self.document.baseline = None;
        self.plate = None;
        self.field = 0;
        self.fields.clear();
        self.clear_plate();
        self.reset();
        Transfer::Started
    }

    pub(crate) fn open_recent(&mut self, index: usize) -> Transfer {
        let Some(entry) = self.recent.entry(index).cloned() else {
            return Transfer::Refused;
        };
        match entry.kind() {
            crate::recent::Kind::Image => self.begin_load_series(
                entry.path().expect("an image recent entry names a path"),
                entry.series(),
            ),
            crate::recent::Kind::Project => {
                self.begin_project(entry.path().expect("a project recent entry names a path"))
            }
            crate::recent::Kind::Remote => self.begin_remote_series(
                entry
                    .url()
                    .expect("a remote recent entry names a url")
                    .to_string(),
                entry.series(),
            ),
        }
    }

    pub fn open_path(&mut self, path: PathBuf) -> Transfer {
        grana_log::info!(target: "grana::session", path = %path.display(), "opening a path");
        if let Err(error) = grana_file::recover(&path) {
            grana_log::error!(target: "grana::session", path = %path.display(), %error, "failed to recover the path");
            self.notices.say(Message::error(Notice::RecoverFailed(
                path.display().to_string(),
                error.to_string(),
            )));
            return Transfer::Refused;
        }
        if let Some(project) = grana_project::package_project(&path) {
            return self.begin_project(project);
        }
        if grana_project::is_project(&path) {
            return self.begin_project(path);
        }
        if grana_image::is_image(&path) {
            return self.begin_load(path);
        }
        if path.is_dir() && self.begin_stitch(path.clone()) {
            return Transfer::Started;
        }
        grana_log::error!(target: "grana::session", path = %path.display(), "the path is neither a supported image nor a project");
        self.notices.say(Message::error(Notice::NotImageOrProject(
            path.display().to_string(),
        )));
        Transfer::Refused
    }

    pub fn begin_package(&mut self, path: PathBuf) -> Transfer {
        let Some(project) = grana_project::package_project(&path) else {
            self.notices.say(Message::error(Notice::NoRecordedAnalysis(
                path.display().to_string(),
            )));
            return Transfer::Refused;
        };
        self.begin_project(project)
    }

    pub(crate) fn select_series(&mut self, index: usize) -> Transfer {
        if index == self.series_index {
            return Transfer::Refused;
        }
        if index >= self.series.len() {
            self.notices.say(Message::error(Notice::SeriesBeyondCount(
                self.series.len(),
                index,
            )));
            return Transfer::Refused;
        }
        let Some(source) = self.source.as_ref().map(Loader::source) else {
            return Transfer::Refused;
        };
        let next = match &source {
            Source::File { path, .. } => Loader::from_source(
                Source::file_series(path.clone(), index).with_selection(source.selection().clone()),
            ),
            Source::Remote { url, .. } => Loader::from_source(
                Source::remote_series(url.clone(), index)
                    .with_selection(source.selection().clone()),
            ),
        };
        if self.reject_transfer() {
            return Transfer::Refused;
        }
        if self.switching_wells() {
            return Transfer::Refused;
        }
        if self.fingerprint.is_none() && (self.fingerprint_pending || self.fingerprint_failed) {
            self.notices
                .say(Message::error(Notice::DatasetFingerprintPending));
            return Transfer::Refused;
        }
        if let Err(held) = self.capture_field() {
            return Transfer::Held(vec![held]);
        }
        self.read_only = false;
        self.loading = Some(source.label());
        self.source = Some(next);
        self.pending = None;
        self.document.project = None;
        self.document.baseline = None;
        self.clear_plate();
        self.reset();
        Transfer::Started
    }

    pub(crate) fn select_field(&mut self, index: usize) -> Transfer {
        let Some(plate) = self.plate.as_ref() else {
            return Transfer::Refused;
        };
        if index >= plate.len() {
            self.notices
                .say(Message::error(Notice::FieldBeyondCount(plate.len(), index)));
            return Transfer::Refused;
        }
        if index == self.field {
            return Transfer::Refused;
        }
        let Some(source) = self.source.as_ref().map(Loader::source) else {
            return Transfer::Refused;
        };
        let next = match &source {
            Source::File { path, .. } => Loader::from_source(
                Source::file_series(path.clone(), index).with_selection(source.selection().clone()),
            ),
            Source::Remote { url, .. } => Loader::from_source(
                Source::remote_series(url.clone(), index)
                    .with_selection(source.selection().clone()),
            ),
        };
        if self.reject_transfer() {
            return Transfer::Refused;
        }
        if self.switching_wells() {
            return Transfer::Refused;
        }
        if self.fingerprint.is_none() && (self.fingerprint_pending || self.fingerprint_failed) {
            self.notices
                .say(Message::error(Notice::DatasetFingerprintPending));
            return Transfer::Refused;
        }
        if let Err(held) = self.capture_field() {
            return Transfer::Held(vec![held]);
        }
        self.read_only = false;
        self.loading = Some(source.label());
        self.source = Some(next);
        self.pending = None;
        self.document.project = None;
        self.document.baseline = None;
        self.reset();
        Transfer::Started
    }

    pub fn begin_project(&mut self, path: PathBuf) -> Transfer {
        if self.reject_transfer() {
            return Transfer::Refused;
        }
        if let Some(held) = self.admit() {
            return held;
        }
        grana_log::info!(target: "grana::session", path = %path.display(), "opening a project");
        self.plate = None;
        self.field = 0;
        self.fields.clear();
        self.clear_plate();
        self.tasks.document = Some(ProjectTransfer::open(path, Arc::clone(&self.store)));
        Transfer::Started
    }

    pub fn save_project(&mut self, path: PathBuf, view: ViewState) {
        if self.access().viewer() {
            self.notices
                .say(Message::info(Notice::ViewerShowsRecordedAnalysisSave));
            return;
        }
        if self.reject_transfer() {
            return;
        }
        self.apply_measure();
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(source) = self.source_ref() else {
            self.notices
                .say(Message::error(Notice::DatasetFileOrRemoteSource));
            return;
        };
        let Some(fingerprint) = self.fingerprint else {
            self.notices.say(Message::error(
                if self.fingerprint_pending || self.fingerprint_failed {
                    Notice::DatasetFingerprintPending
                } else {
                    Notice::LoadedDatasetCarriesFingerprintProject
                },
            ));
            return;
        };
        let animations = self.document.animations.clone();
        let project = Project::capture(
            scene,
            &self.document.measure,
            source,
            view,
            self.document.views.clone(),
            self.document.panes.clone(),
            fingerprint,
        )
        .with_animations(animations)
        .with_figure(self.document.figure.clone())
        .with_localizations(self.localization.records());
        let hash = self.document_hash();
        self.tasks.document = Some(ProjectTransfer::save(project, path, hash));
    }

    pub fn project(&self) -> Option<&Path> {
        self.document.project.as_deref()
    }

    pub fn suggested_project(&self) -> String {
        let name = self
            .document
            .scene
            .as_ref()
            .map_or("project", |scene| scene.dataset.name());
        format!("{}.{}", crate::slug(name), grana_project::EXTENSION)
    }

    pub fn transferring(&self) -> bool {
        self.loading.is_some() || self.tasks.transferring()
    }

    pub(super) fn reject_transfer(&mut self) -> bool {
        if self.loading.is_some() {
            return true;
        }
        if self.tasks.transferring() {
            self.notices
                .say(Message::error(Notice::ProjectTransferAlreadyRunning));
            return true;
        }
        false
    }

    pub(super) fn open_project(&mut self, path: &Path, project: Project) {
        if let Some(restore) = self.restore.as_ref()
            && !restore.matches(&project)
        {
            self.restore = None;
            self.recovery.discard();
            grana_log::error!(target: "grana::session", path = %path.display(), "the recovery snapshot holds another dataset, so it was discarded");
            self.notices
                .say(Message::error(Notice::RecoverySnapshotHoldsAnotherDataset));
            return;
        }
        match &project.source {
            ProjectSource::Synthetic { .. } => {
                self.notices
                    .say(Message::error(Notice::ProjectRefersMemoryDatasetWhich));
            }
            ProjectSource::File {
                path: data,
                series,
                group,
                selection,
                ..
            } => {
                let data = beside_project(path, data);
                let series = *series;
                if !data.is_dir() && !data.is_file() {
                    self.notices.say(Message::error(Notice::NotReadableImage(
                        data.display().to_string(),
                    )));
                    return;
                }
                let selection = match grana_image::Selection::from_paths(selection.iter().cloned())
                {
                    Ok(selection) => selection,
                    Err(error) => {
                        self.notices.say(Message::error(Notice::fault(
                            grana_i18n::Fault::external(error.to_string()),
                        )));
                        return;
                    }
                };
                self.source = Some(Loader::from_source(
                    Source::file_series(data.clone(), series)
                        .with_group(group.clone())
                        .with_selection(selection),
                ));
                self.loading = Some(file_name(&data));
                self.pending = Some(Pending {
                    path: path.to_path_buf(),
                    project,
                });
                self.document.project = None;
                self.document.baseline = None;
                self.reset();
            }
            ProjectSource::Remote {
                url,
                series,
                group,
                selection,
                ..
            } => {
                let url = url.clone();
                if !grana_image::is_remote(&url) {
                    grana_log::error!(target: "grana::session", %url, "the project remote source is not an http, https or s3 url");
                    self.notices
                        .say(Message::error(Notice::NotHttpUrl(url.clone())));
                    return;
                }
                let selection = match grana_image::Selection::from_paths(selection.iter().cloned())
                {
                    Ok(selection) => selection,
                    Err(error) => {
                        self.notices.say(Message::error(Notice::fault(
                            grana_i18n::Fault::external(error.to_string()),
                        )));
                        return;
                    }
                };
                let series = *series;
                self.source = Some(Loader::from_source(
                    Source::remote_series(url.clone(), series)
                        .with_group(group.clone())
                        .with_selection(selection),
                ));
                self.loading = Some(url);
                self.pending = Some(Pending {
                    path: path.to_path_buf(),
                    project,
                });
                self.document.project = None;
                self.document.baseline = None;
                self.reset();
            }
        }
    }

    pub(super) fn finish_document(
        &mut self,
        path: PathBuf,
        hash: Option<u64>,
        target: document::Target,
        outcome: document::Outcome,
    ) {
        match outcome {
            document::Outcome::Saved => {
                grana_log::info!(target: "grana::session", project = %path.display(), "project saved");
                self.record_recent(RecentEntry::project(&path));
                match target {
                    document::Target::Document => {
                        self.document.project = Some(path);
                        self.document.baseline = hash;
                        self.clear_recovery();
                    }
                    document::Target::Field(series) => {
                        let Some(field) = self.fields.find_mut(series) else {
                            self.notices.say(Message::error(Notice::SeriesLeftWellCache(
                                series,
                                path.display().to_string(),
                            )));
                            return;
                        };
                        field.document.project = Some(path.clone());
                        field.document.baseline = hash;
                        field.unsaved = false;
                        let name = field.name.clone();
                        self.fields.prune();
                        self.notices.say(Message::info(Notice::SavedAnalysis(
                            name,
                            path.display().to_string(),
                        )));
                    }
                }
            }
            document::Outcome::Opened(project) => {
                grana_log::info!(target: "grana::session", project = %path.display(), "project opened");
                self.read_only = grana_project::in_package(&path);
                self.open_project(&path, *project);
                self.record_recent(RecentEntry::project(&path));
            }
            document::Outcome::Failed(detail) => {
                grana_log::error!(target: "grana::session", project = %path.display(), %detail, "project transfer failed");
                if matches!(target, document::Target::Document) {
                    self.restore = None;
                }
                self.notices.say(Message::error(Notice::context(
                    What::Opening,
                    path.display().to_string(),
                    Notice::fault(detail),
                )));
            }
            document::Outcome::Cancelled => {
                grana_log::warn!(target: "grana::session", project = %path.display(), "project transfer cancelled");
                if matches!(target, document::Target::Document) {
                    self.restore = None;
                }
            }
        }
    }

    pub(super) fn source_ref(&self) -> Option<ProjectSource> {
        let scene = self.document.scene.as_ref()?;
        self.source_of(&scene.dataset, self.series_index)
    }

    pub(super) fn source_of(&self, dataset: &Dataset, series: usize) -> Option<ProjectSource> {
        let name = dataset.name().to_string();
        match dataset.origin() {
            Origin::Synthetic => None,
            Origin::Zarr
            | Origin::Tiff
            | Origin::Bdv
            | Origin::Czi
            | Origin::Dicom
            | Origin::Nd2
            | Origin::Lif
            | Origin::Mrc
            | Origin::Ims
            | Origin::Readout => match self.source.as_ref()?.source() {
                Source::File {
                    path,
                    group,
                    selection,
                    ..
                } => Some(ProjectSource::File {
                    name,
                    path,
                    series,
                    group,
                    selection: selection.paths(),
                }),
                Source::Remote { .. } => None,
            },
            Origin::Remote => match self.source.as_ref()?.source() {
                Source::Remote {
                    url,
                    group,
                    selection,
                    ..
                } => Some(ProjectSource::Remote {
                    name,
                    url,
                    series,
                    group,
                    selection: selection.paths(),
                }),
                Source::File { .. } => None,
            },
        }
    }

    pub fn document_hash(&self) -> Option<u64> {
        self.document.hash()
    }

    pub(crate) fn edit_hash(&self) -> Option<u64> {
        let document = self.document_hash()?;
        let view = match &self.document.view {
            Some(view) => view.document(),
            None => self
                .document
                .current_view
                .as_ref()
                .map_or(0, ViewState::document),
        };
        Some(document ^ view)
    }

    pub(super) fn reset(&mut self) {
        self.document.measure.reset();
        self.tasks.clear();
        self.edits.clear();
        self.labels_queue.clear();
        self.labels_failed.clear();
        self.abort_recipe();
        self.analysis.clear();
        self.progress.clear();
        self.resume.clear();
        self.deferred = false;
        self.recut = None;
        self.stitch_spec = None;
        self.inquiry = None;
        self.answer = None;
        self.discard_streamed();
        self.document.animations = Animations::new(Timeline::new(30, 1.0));
        self.document.view = None;
        self.document.current_view = None;
        self.document.views.clear();
        self.document.panes.clear();
        self.document.figure = grana_board::Figure::default();
        self.document.history.clear();
        self.label_images.clear();
        self.tables = grana_image::Tables::empty();
        self.elements = grana_image::Elements::empty();
        self.fingerprint = None;
        self.fingerprint_pending = false;
        self.fingerprint_failed = false;
        self.deferred_open = None;
        self.document.mask_stamps.clear();
        self.mask_extents.clear();
        self.channels = None;
        self.document.export = Export::NATIVE;
        self.transfer.reset();
    }

    pub(super) fn open_dataset(
        &mut self,
        dataset: Dataset,
        fingerprint: Option<Fingerprint>,
    ) -> bool {
        let mut scene = Scene::new(dataset);
        self.loading = None;
        self.abort_recipe();
        self.analysis.clear();
        self.progress.clear();
        self.document.measure.reset();
        self.discard_streamed();
        self.document.animations = Animations::new(Timeline::new(30, frame_duration(&scene)));
        self.document.history.clear();
        let mut imports = true;
        let mut restored = Restored::Fresh;
        let mut localization_records = Vec::new();
        if let Some(pending) = self.pending.take() {
            let matched = match fingerprint {
                Some(full) => pending.project.matches(&scene.dataset, full),
                None => Err(Mismatch::Dataset),
            };
            match matched {
                Ok(()) => {
                    let shape = pending.project.shape;
                    scene.dataset = scene
                        .dataset
                        .with_calibration(
                            Spacing::new(shape.spacing[0], shape.spacing[1], shape.spacing[2]),
                            shape.calibration,
                        )
                        .with_frame_interval(shape.frame_interval);
                    match scene
                        .restore(pending.project.scene)
                        .map_err(|fault| Fault::external(fault.detail().to_string()))
                        .and_then(|()| resolve_project_paths(&mut scene, &pending.path))
                    {
                        Ok(()) => {
                            scene.set_calibration_origin(CalibrationOrigin::Project);
                            grana_log::info!(
                                target: "grana::calibration",
                                spacing = ?scene.dataset.spacing(),
                                origin = ?CalibrationOrigin::Project,
                                "the project set the voxel size"
                            );
                            self.document
                                .measure
                                .restore(pending.project.measure, &scene);
                            let mut view = pending.project.view;
                            let frames = scene.frame_count();
                            self.document.animations = pending.project.animations.clamped(frames);
                            view.timeline = self.document.animations.current().clone();
                            self.document.views = pending.project.views;
                            self.document.panes = pending.project.panes;
                            self.document.figure = pending.project.figure;
                            localization_records = pending.project.localizations;
                            self.document.export = view.export;
                            self.document.view = Some(view);
                            self.document.project = Some(pending.path);
                            imports = false;
                        }
                        Err(fault) => {
                            restored = Restored::Mismatch;
                            grana_log::error!(
                                target: "grana::project",
                                detail = %fault,
                                "the project analysis does not fit the dataset"
                            );
                            self.notices
                                .say(Message::error(Notice::ProjectAnalysisDoesFitDataset));
                        }
                    }
                }
                Err(mismatch) => {
                    restored = Restored::Mismatch;
                    self.notices.say(Message::error(match mismatch {
                        Mismatch::Dataset => Notice::ProjectFromAnotherDataset,
                        Mismatch::Shape => Notice::ProjectFromAnotherShape,
                    }));
                }
            }
        }
        self.document.scene = Some(scene);
        if let Some(full) = fingerprint {
            match self.fields.take(self.series_index, full) {
                Recovered::Field(field) => {
                    localization_records = field.localizations.clone();
                    self.recover_field(*field);
                    imports = false;
                    if restored == Restored::Fresh {
                        restored = Restored::Field;
                    }
                }
                Recovered::Changed { kept } => {
                    self.notices.say(Message::info(match kept {
                        true => Notice::WellChangedKeptAnalysis,
                        false => Notice::WellChangedResetAnalysis,
                    }));
                }
                Recovered::Absent => {}
            }
        }
        self.fingerprint = fingerprint;
        self.localization.clear();
        if let Some(scene) = self.document.scene.as_ref() {
            self.localization.restore(scene, localization_records);
        }
        self.replace();
        self.document.mask_stamps.clear();
        self.mask_extents.clear();
        self.transfer.reset();
        if let Some(source) = &self.source {
            if let Some(scene) = self.document.scene.as_ref() {
                source.set_time(scene.time());
                if let Err(fault) = source.set_drifts(scene.drifts().clone()) {
                    self.notices.say(Message::error(Notice::fault(fault)));
                }
            } else {
                source.set_time(0);
            }
        }
        self.install_channels();
        if let Some(scene) = self.document.scene.as_ref() {
            self.document.mask_stamps = scene.mask_stamps();
            match scene.mask_extents(scene.time()) {
                Ok(extents) => self.mask_extents = extents,
                Err(fault) => self.notices.say(Message::error(Notice::fault(fault))),
            }
        }
        self.accept_open(restored);
        imports
    }

    fn identity_blocks_open(&self, selected: usize) -> bool {
        self.pending.is_some()
            || self.restore.is_some()
            || self.batch_review_pending.is_some()
            || self.fields.find(selected).is_some()
    }

    fn install_opened(
        &mut self,
        opened: Box<crate::loader::Opened>,
        fingerprint: Option<Fingerprint>,
    ) {
        let opened = *opened;
        let name = opened.name.clone();
        let selected = opened.selected;
        let remote = opened.remote;
        let format = opened.format;
        let current = self.source.as_ref().map(Loader::source);
        let file = current
            .as_ref()
            .map(Source::label)
            .unwrap_or_else(|| name.clone());
        self.series = opened.series;
        self.series_index = opened.selected;
        self.plate = opened.plate;
        self.field = opened.field;
        self.label_images = opened.labels;
        self.network.watch(opened.transfer);
        let dataset = match (opened.remote, opened.format) {
            (true, _) => Dataset::remote(opened.name, opened.pyramid),
            (false, Some(Format::Zarr)) => Dataset::zarr(opened.name, opened.pyramid),
            (false, Some(Format::Tiff)) => Dataset::tiff(opened.name, opened.pyramid),
            (false, Some(Format::Bdv)) => Dataset::bdv(opened.name, opened.pyramid),
            (false, Some(Format::Czi)) => Dataset::czi(opened.name, opened.pyramid),
            (false, Some(Format::Dicom)) => Dataset::dicom(opened.name, opened.pyramid),
            (false, Some(Format::Nd2)) => Dataset::nd2(opened.name, opened.pyramid),
            (false, Some(Format::Lif)) => Dataset::lif(opened.name, opened.pyramid),
            (false, Some(Format::Mrc)) => Dataset::mrc(opened.name, opened.pyramid),
            (false, Some(Format::Ims)) => Dataset::ims(opened.name, opened.pyramid),
            (false, Some(Format::Readout)) => Dataset::readout(opened.name, opened.pyramid),
            (false, None) => Dataset::synthetic(opened.name, opened.pyramid),
        };
        let imports = self.open_dataset(dataset, fingerprint);
        grana_log::info!(
            target: "grana::session",
            dataset = %name,
            series = selected,
            remote,
            format = ?format,
            "dataset opened"
        );
        let imported = imports && !opened.imports.is_empty();
        let table_imported = imports && !opened.tables.is_empty();
        let element_imported = imports && !opened.elements.is_empty();
        if imports {
            self.import_scene(opened.imports, &file);
        }
        self.tables = opened.tables;
        if table_imported {
            self.import_tables(&file);
        }
        self.elements = opened.elements;
        if element_imported {
            self.import_elements(&file);
        }
        self.remember_open(current.as_ref(), &name, selected);
        match fingerprint {
            Some(full) => {
                if let Some((index, path, scene)) = self.batch_review_pending.clone() {
                    if scene >= self.series.len() {
                        self.batch_review_pending = None;
                        self.notices
                            .say(Message::error(Notice::DatasetDoesHoldSceneRun));
                    } else if self.series_index != scene {
                        if !matches!(self.select_series(scene), Transfer::Started) {
                            self.batch_review_pending = None;
                            self.notices
                                .say(Message::error(Notice::ReviewedSceneBeOpened));
                        }
                    } else {
                        self.batch_review_pending = None;
                        self.batch_review = Some((index, path, scene, full));
                        self.apply_protocol();
                    }
                }
            }
            None => {
                self.batch_review_pending = None;
            }
        }
        self.start_previews();
        if let Some(detail) = opened.labels_error {
            self.notices.say(Message::error(Notice::context(
                What::Reading,
                self.dataset_name(),
                Notice::fault(detail),
            )));
        }
        if let Some(detail) = opened.imports_error {
            self.notices.say(Message::error(Notice::context(
                What::Reading,
                self.dataset_name(),
                Notice::fault(detail),
            )));
        }
        if let Some(detail) = opened.tables_error {
            self.notices.say(Message::error(Notice::context(
                What::Reading,
                self.dataset_name(),
                Notice::fault(detail),
            )));
        }
        if let Some(detail) = opened.elements_error {
            self.notices.say(Message::error(Notice::context(
                What::Reading,
                self.dataset_name(),
                Notice::fault(detail),
            )));
        }
        if imported || table_imported || element_imported {
            self.document.baseline = self.document_hash();
        }
        if self.batch_review.is_some() {
            self.document.baseline = None;
            self.deferred = true;
        }
    }

    pub(super) fn poll_source(&mut self) -> bool {
        let mut repaint = false;
        let deadline = Instant::now() + DRAIN;
        while Instant::now() < deadline {
            let Some(event) = self.source.as_ref().and_then(Loader::poll) else {
                break;
            };
            repaint = true;
            match event {
                LoaderEvent::Opened(opened) => match opened.fingerprint {
                    Some(full) => self.install_opened(opened, Some(full)),
                    None if self.identity_blocks_open(opened.selected) => {
                        self.deferred_open = Some(opened);
                    }
                    None => {
                        self.fingerprint_pending = true;
                        self.install_opened(opened, None);
                    }
                },
                LoaderEvent::FingerprintReady(full) => {
                    self.fingerprint_pending = false;
                    match self.deferred_open.take() {
                        Some(opened) => self.install_opened(opened, Some(full)),
                        None => {
                            self.fingerprint = Some(full);
                        }
                    }
                }
                LoaderEvent::FingerprintFailed(detail) => {
                    self.fingerprint_pending = false;
                    self.fingerprint_failed = true;
                    grana_log::error!(target: "grana::session", %detail, "the dataset fingerprint failed");
                    match self.deferred_open.take() {
                        Some(opened) => {
                            self.pending = None;
                            self.notices.say(Message::error(Notice::context(
                                What::Reading,
                                self.dataset_name(),
                                Notice::fault(detail.clone()),
                            )));
                            self.install_opened(opened, None);
                        }
                        None => {
                            self.notices.say(Message::error(Notice::context(
                                What::Reading,
                                self.dataset_name(),
                                Notice::fault(detail),
                            )));
                        }
                    }
                }
                LoaderEvent::Brick {
                    generation,
                    request,
                    bytes,
                    data,
                } => {
                    if !self.stale(generation) {
                        let class = self.feed.delivered(&request);
                        self.reads_delivered += 1;
                        self.transfer.record(bytes, Instant::now());
                        let current = self
                            .document
                            .scene
                            .as_ref()
                            .is_some_and(|scene| scene.time() == request.time);
                        if class == Some(Class::Prefetch) && !current {
                            self.shelf.hold_prefetched(request, data.clone());
                        }
                        self.queued.insert(request);
                        self.bricks.push((request, data));
                    }
                }
                LoaderEvent::ReadFailed {
                    generation,
                    request,
                    detail,
                    retryable,
                } => {
                    if !self.stale(generation) {
                        match self.feed.failed(&request, retryable, Instant::now()) {
                            Failure::Untracked => {}
                            Failure::Waiting { prefetched, first }
                            | Failure::Halted { prefetched, first } => {
                                if !prefetched {
                                    self.abandoned.push(request);
                                }
                                if !retryable {
                                    grana_log::warn!(target: "grana::session", %detail, "a volume region cannot be read");
                                }
                                if first && !prefetched {
                                    self.notices
                                        .say(Message::error(Notice::VolumeRegionUnread(detail)));
                                }
                            }
                        }
                    }
                }
                LoaderEvent::Failed(detail) => {
                    grana_log::error!(target: "grana::session", %detail, "dataset opening failed");
                    self.loading = None;
                    self.batch_review_pending = None;
                    self.restore = None;
                    self.notices.say(Message::error(Notice::context(
                        What::Reading,
                        self.dataset_name(),
                        Notice::fault(detail),
                    )));
                    self.analysis.clear();
                    self.progress.clear();
                    self.document.scene = None;
                    self.source = None;
                    self.channels = None;
                    self.feed.clear();
                    self.abandoned.clear();
                    self.document.project = None;
                    self.document.baseline = None;
                    self.fingerprint = None;
                    self.fingerprint_pending = false;
                    self.fingerprint_failed = false;
                    self.deferred_open = None;
                    self.transfer.reset();
                }
            }
        }
        repaint
    }

    fn stale(&self, generation: u64) -> bool {
        self.source
            .as_ref()
            .is_none_or(|source| source.generation() != generation)
    }

    fn remember_open(&mut self, source: Option<&Source>, name: &str, series: usize) {
        let entry = match source {
            Some(Source::File { path, .. }) => RecentEntry::image(path, name, series),
            Some(Source::Remote { url, .. }) => RecentEntry::remote(url, name, series),
            None => return,
        };
        self.record_recent(entry);
    }
}

fn frame_duration(scene: &Scene) -> f32 {
    (scene.dataset.frame_count() as f32 * scene.dataset.frame_interval())
        .clamp(1.0, Timeline::MAX_DURATION)
}

fn endpoint(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

fn resolve_project_paths(scene: &mut Scene, project: &Path) -> Result<(), Fault> {
    let base = project.parent().unwrap_or_else(|| Path::new(""));
    let exports = scene
        .objects
        .iter()
        .filter_map(|set| set.label_export().map(|export| (set.id(), export.clone())))
        .collect::<Vec<_>>();
    for (id, export) in exports {
        let path = Path::new(export.path());
        if path.is_absolute() {
            continue;
        }
        let resolved = resolve_project_file(base, export.path(), "label store")?;
        scene.set_label_export(
            id,
            Some(grana_scene::LabelExport::new(
                resolved,
                export.frames(),
                export.labels(),
            )),
        );
    }
    let provenances = scene
        .objects
        .iter()
        .filter_map(|set| match set.provenance() {
            grana_scene::Provenance::Interop { file, related }
                if !Path::new(file).is_absolute() =>
            {
                Some((set.id(), file.clone(), related.clone()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    for (id, file, related) in provenances {
        let resolved = resolve_project_file(base, &file, "imported object file")?;
        scene.set_object_provenance(
            id,
            grana_scene::Provenance::Interop {
                file: resolved,
                related,
            },
        );
    }
    Ok(())
}

fn resolve_project_file(base: &Path, text: &str, what: &str) -> Result<String, Fault> {
    let path = Path::new(text);
    if path
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(Fault::external(format!(
            "the {what} {text} leaves the project folder"
        )));
    }
    Ok(base.join(path).to_string_lossy().into_owned())
}

fn beside_project(project: &Path, data: &Path) -> PathBuf {
    let packaged = grana_project::in_package(project);
    let contained = |folder: Option<&Path>, candidate: &Path| {
        if !packaged {
            return true;
        }
        let Some(folder) = folder else {
            return false;
        };
        let (Ok(root), Ok(resolved)) = (folder.canonicalize(), candidate.canonicalize()) else {
            return false;
        };
        resolved.starts_with(&root)
    };
    let folder = project.parent();
    if data.is_absolute() && data.exists() && contained(folder, data) {
        return data.to_path_buf();
    }
    let Some(folder) = folder else {
        return data.to_path_buf();
    };
    let relative = folder.join(data);
    if relative.exists() && contained(Some(folder), &relative) {
        return relative;
    }
    let Some(name) = data.file_name() else {
        return data.to_path_buf();
    };
    let beside = folder.join(name);
    if packaged || beside.exists() {
        beside
    } else {
        data.to_path_buf()
    }
}
