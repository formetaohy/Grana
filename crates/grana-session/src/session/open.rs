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

    pub(crate) fn begin_load_series(&mut self, path: PathBuf, series: usize) -> Transfer {
        grana_log::info!(target: "grana::session", path = %path.display(), series, "opening an image");
        self.batch_review_pending = None;
        self.stitch = None;
        if self.reject_transfer() {
            return Transfer::Refused;
        }
        if let Some(held) = self.admit() {
            return held;
        }
        self.read_only = false;
        self.loading = Some(file_name(&path));
        self.source = Some(Loader::file_series(path, series));
        self.pending = None;
        self.project = None;
        self.baseline = None;
        self.plate = None;
        self.field = 0;
        self.fields.clear();
        self.clear_plate();
        self.reset();
        Transfer::Started
    }

    pub fn begin_remote(&mut self, url: String) -> Transfer {
        self.begin_remote_series(url, 0)
    }

    pub(crate) fn begin_remote_series(&mut self, url: String, series: usize) -> Transfer {
        if self.reject_transfer() {
            return Transfer::Refused;
        }
        if !grana_image::is_remote(&url) {
            grana_log::error!(target: "grana::session", %url, "the remote source is not an http or https url");
            self.notices
                .say(Message::error(Notice::NotHttpUrl(url.clone())));
            return Transfer::Refused;
        }
        if let Some(held) = self.admit() {
            return held;
        }
        grana_log::info!(target: "grana::session", url = %endpoint(&url), series, "opening a remote dataset");
        self.read_only = false;
        self.loading = Some(url.clone());
        self.source = Some(Loader::remote_series(url, series));
        self.pending = None;
        self.project = None;
        self.baseline = None;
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
            Source::File { path, .. } => Loader::file_series(path.clone(), index),
            Source::Remote { url, .. } => Loader::remote_series(url.clone(), index),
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
        self.project = None;
        self.baseline = None;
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
            Source::File { path, .. } => Loader::file_series(path.clone(), index),
            Source::Remote { url, .. } => Loader::remote_series(url.clone(), index),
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
        self.project = None;
        self.baseline = None;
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
        self.tasks.document = Some(Document::open(path, Arc::clone(&self.store)));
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
        let Some(scene) = self.scene.as_ref() else {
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
        let project = Project::capture(
            scene,
            &self.measure,
            source,
            view,
            self.views.clone(),
            self.panes.clone(),
            fingerprint,
        );
        let hash = self.document_hash();
        self.tasks.document = Some(Document::save(project, path, hash));
    }

    pub fn project(&self) -> Option<&Path> {
        self.project.as_deref()
    }

    pub fn suggested_project(&self) -> String {
        let name = self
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
                path: data, series, ..
            } => {
                let data = beside_project(path, data);
                let series = *series;
                if !data.is_dir() && !data.is_file() {
                    self.notices.say(Message::error(Notice::NotReadableImage(
                        data.display().to_string(),
                    )));
                    return;
                }
                self.source = Some(Loader::file_series(data.clone(), series));
                self.loading = Some(file_name(&data));
                self.pending = Some(Pending {
                    path: path.to_path_buf(),
                    project,
                });
                self.project = None;
                self.baseline = None;
                self.reset();
            }
            ProjectSource::Remote { url, series, .. } => {
                let url = url.clone();
                if !grana_image::is_remote(&url) {
                    grana_log::error!(target: "grana::session", %url, "the project remote source is not an http or https url");
                    self.notices
                        .say(Message::error(Notice::NotHttpUrl(url.clone())));
                    return;
                }
                let series = *series;
                self.source = Some(Loader::remote_series(url.clone(), series));
                self.loading = Some(url);
                self.pending = Some(Pending {
                    path: path.to_path_buf(),
                    project,
                });
                self.project = None;
                self.baseline = None;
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
                        self.project = Some(path);
                        self.baseline = hash;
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
                        field.project = Some(path.clone());
                        field.baseline = hash;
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
        let scene = self.scene.as_ref()?;
        self.source_of(&scene.dataset, self.series_index)
    }

    pub(super) fn source_of(&self, dataset: &Dataset, series: usize) -> Option<ProjectSource> {
        let name = dataset.name().to_string();
        match dataset.origin() {
            Origin::Synthetic => None,
            Origin::Zarr
            | Origin::Tiff
            | Origin::Czi
            | Origin::Nd2
            | Origin::Lif
            | Origin::Mrc
            | Origin::Ims
            | Origin::Readout => match self.source.as_ref()?.source() {
                Source::File { path, .. } => Some(ProjectSource::File { name, path, series }),
                Source::Remote { .. } => None,
            },
            Origin::Remote => match self.source.as_ref()?.source() {
                Source::Remote { url, .. } => Some(ProjectSource::Remote { name, url, series }),
                Source::File { .. } => None,
            },
        }
    }

    pub fn document_hash(&self) -> Option<u64> {
        let scene = self.scene.as_ref()?;
        let views = self
            .views
            .iter()
            .fold(0u64, |hash, view| hash.rotate_left(7) ^ view.document());
        let panes = self
            .panes
            .iter()
            .fold(0u64, |hash, pane| hash.rotate_left(7) ^ pane.document());
        Some(
            scene.document_hash()
                ^ self.measure.state_hash()
                ^ self.timeline.document()
                ^ views
                ^ panes
                ^ self.export.document(),
        )
    }

    pub(crate) fn edit_hash(&self) -> Option<u64> {
        let document = self.document_hash()?;
        let view = match &self.view {
            Some(view) => view.document(),
            None => self.current_view.as_ref().map_or(0, ViewState::document),
        };
        Some(document ^ view)
    }

    pub(super) fn reset(&mut self) {
        self.measure.reset();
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
        self.inquiry = None;
        self.answer = None;
        self.discard_streamed();
        self.timeline = Timeline::new(30, 1.0);
        self.view = None;
        self.current_view = None;
        self.views.clear();
        self.panes.clear();
        self.history.clear();
        self.label_images.clear();
        self.fingerprint = None;
        self.fingerprint_pending = false;
        self.fingerprint_failed = false;
        self.deferred_open = None;
        self.mask_stamps.clear();
        self.mask_extents.clear();
        self.channels = None;
        self.coloc_thresholds = None;
        self.export = Export::NATIVE;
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
        self.measure.reset();
        self.discard_streamed();
        self.timeline = Timeline::new(30, frame_duration(&scene));
        self.history.clear();
        let mut imports = true;
        let mut restored = Restored::Fresh;
        if let Some(pending) = self.pending.take() {
            let matched = match fingerprint {
                Some(full) => pending.project.matches(&scene.dataset, full),
                None => Err(Mismatch::Dataset),
            };
            match matched {
                Ok(()) => {
                    let shape = pending.project.shape;
                    scene.dataset = scene.dataset.with_calibration(
                        Spacing::new(shape.spacing[0], shape.spacing[1], shape.spacing[2]),
                        shape.calibration,
                    );
                    match scene.restore(pending.project.scene) {
                        Ok(()) => {
                            scene.set_calibration_origin(CalibrationOrigin::Project);
                            grana_log::info!(
                                target: "grana::calibration",
                                spacing = ?scene.dataset.spacing(),
                                origin = ?CalibrationOrigin::Project,
                                "the project set the voxel size"
                            );
                            self.measure.restore(pending.project.measure, &scene);
                            let view = pending.project.view;
                            self.views = pending.project.views;
                            self.panes = pending.project.panes;
                            self.timeline = view.timeline.clone();
                            self.export = view.export;
                            self.view = Some(view);
                            self.project = Some(pending.path);
                            imports = false;
                        }
                        Err(fault) => {
                            restored = Restored::Mismatch;
                            grana_log::error!(
                                target: "grana::project",
                                detail = fault.detail(),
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
        self.scene = Some(scene);
        if let Some(full) = fingerprint {
            match self.fields.take(self.series_index, full) {
                Recovered::Field(field) => {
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
        self.replace();
        self.mask_stamps.clear();
        self.mask_extents.clear();
        self.transfer.reset();
        if let Some(source) = &self.source {
            if let Some(scene) = self.scene.as_ref() {
                source.set_time(scene.time());
                if let Err(fault) = source.set_drifts(scene.drifts().clone()) {
                    self.notices.say(Message::error(Notice::fault(fault)));
                }
            } else {
                source.set_time(0);
            }
        }
        self.install_channels();
        if let Some(scene) = self.scene.as_ref() {
            self.mask_stamps = scene.mask_stamps();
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
            (false, Some(Format::Czi)) => Dataset::czi(opened.name, opened.pyramid),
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
        if imports {
            self.import_scene(opened.imports, &file);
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
        if imported {
            self.baseline = self.document_hash();
        }
        if self.batch_review.is_some() {
            self.baseline = None;
            self.deferred = true;
        }
    }

    pub(super) fn poll_source(&mut self) -> bool {
        let mut repaint = self.drain_shed();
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
                        self.in_flight.remove(&request);
                        self.failed.remove(&request);
                        self.reads_delivered += 1;
                        self.transfer.record(bytes, Instant::now());
                        let prefetched = self.prefetch.remove(&request);
                        let current = self
                            .scene
                            .as_ref()
                            .is_some_and(|scene| scene.time() == request.time);
                        if prefetched && !current {
                            self.shelf.hold_prefetched(request, data.clone());
                        }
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
                        self.in_flight.remove(&request);
                        let prefetched = self.prefetch.remove(&request);
                        let now = Instant::now();
                        let previous = self.failed.get(&request).copied();
                        self.failed
                            .insert(request, Backoff::failed(previous, now, retryable));
                        if !prefetched {
                            self.abandoned.push(request);
                        }
                        if !retryable {
                            grana_log::warn!(target: "grana::session", %detail, "a volume region cannot be read");
                        }
                        if previous.is_none() && !prefetched {
                            self.notices
                                .say(Message::error(Notice::VolumeRegionUnread(detail)));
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
                    self.scene = None;
                    self.source = None;
                    self.channels = None;
                    self.in_flight.clear();
                    self.prefetch.clear();
                    self.abandoned.clear();
                    self.failed.clear();
                    self.project = None;
                    self.baseline = None;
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

    pub(super) fn drain_shed(&mut self) -> bool {
        let Some(source) = self.source.as_ref() else {
            return false;
        };
        let shed = match source.take_shed() {
            Ok(shed) => shed,
            Err(fault) => {
                grana_log::alert!("{fault}");
                return false;
            }
        };
        if shed.is_empty() {
            return false;
        }
        for request in shed {
            if self.in_flight.remove(&request) {
                self.prefetch.remove(&request);
                self.reads_dropped += 1;
            }
        }
        true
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
