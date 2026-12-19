use grana_i18n::task::Label;
use grana_i18n::what::What;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_interop::tracks;
use grana_scene::{ObjectFrame, ObjectKind};

use super::export::Writer;
use super::*;
use crate::command::Action;

impl Session {
    pub fn import_tracks(&mut self, path: &Path) -> bool {
        if self.loading.is_some() {
            return false;
        }
        let file = path.display().to_string();
        let kind = match tracks::kind(path) {
            Ok(kind) => match kind {
                grana_interop::Kind::Points => ObjectKind::Spots,
                grana_interop::Kind::Surfaces => ObjectKind::Surfaces,
                grana_interop::Kind::Filaments => ObjectKind::Filaments,
            },
            Err(error) => {
                self.notices.say(Message::error(Notice::context(
                    What::Importing,
                    file,
                    Notice::fault(Fault::external(error.to_string())),
                )));
                return false;
            }
        };
        let related = match tracks::related_paths(path) {
            Ok(related) => related,
            Err(error) => {
                self.notices.say(Message::error(Notice::context(
                    What::Importing,
                    file,
                    Notice::fault(Fault::external(error.to_string())),
                )));
                return false;
            }
        };
        let recording = self.begin_change(Edit::new(Action::AddObject));
        let Some(scene) = self.document.scene.as_mut() else {
            return false;
        };
        let set = scene.import_graph(&file, related, kind);
        self.start_import(set);
        if let Some(recording) = recording {
            self.commit_edit(recording);
        }
        true
    }

    pub fn import_localizations(&mut self, path: &Path) -> bool {
        if self.loading.is_some() {
            return false;
        }
        if !path.is_file() || !grana_format::readout::localization::has_extension(path) {
            self.notices
                .say(Message::error(Notice::NotLocalizationTable(
                    path.display().to_string(),
                )));
            return false;
        }
        let recording = self.begin_change(Edit::new(Action::AddObject));
        let Some(scene) = self.document.scene.as_mut() else {
            return false;
        };
        let set = scene.import_localizations(&path.display().to_string());
        self.start_import(set);
        if let Some(recording) = recording {
            self.commit_edit(recording);
        }
        true
    }

    pub fn detect_localizations(&mut self) -> bool {
        if self.loading.is_some() {
            return false;
        }
        if !self.analysable() {
            return false;
        }
        let recording = self.begin_change(Edit::new(Action::AddObject));
        let Some(scene) = self.document.scene.as_mut() else {
            return false;
        };
        let channel = scene.selected;
        let set = scene.localize_frames(channel, grana_object::LocalizationParams::default());
        self.start_import(set);
        if let Some(recording) = recording {
            self.commit_edit(recording);
        }
        true
    }

    pub(crate) fn export_geff(&mut self, set: ObjectSetId, path: &Path) -> Result<(), Fault> {
        if self.writing() {
            return Err(Fault::ExportAlreadyRunning);
        }
        let image = self
            .source
            .as_ref()
            .and_then(|loader| loader.source().path().map(PathBuf::from));
        let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
        let request =
            grana_pipeline::interop::GeffRequest::new(scene, set, path, image.as_deref())?;
        self.tasks.geff = Some(start_graph_export(request));
        Ok(())
    }

    pub(crate) fn export_trackmate(&mut self, set: ObjectSetId, path: &Path) -> Result<(), Fault> {
        if self.writing() {
            return Err(Fault::ExportAlreadyRunning);
        }
        let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
        let request = grana_pipeline::interop::TrackMateRequest::new(scene, set, path)?;
        let subject = request.name().to_string();
        self.tasks.file = Some((start_trackmate_export(request), subject));
        Ok(())
    }

    pub(crate) fn export_ctc(&mut self, set: ObjectSetId, path: &Path) -> Result<(), Fault> {
        let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
        grana_pipeline::interop::export_ctc(scene, set, path)?;
        self.notices.say(Message::info(Notice::ExportedTracks(
            path.display().to_string(),
        )));
        Ok(())
    }

    pub(crate) fn export_localizations(
        &mut self,
        set: ObjectSetId,
        path: &Path,
    ) -> Result<(), Fault> {
        if self.writing() {
            return Err(Fault::ExportAlreadyRunning);
        }
        let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
        let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
        if object.kind() != ObjectKind::Spots {
            return Err(Fault::LocalizationSpotExport);
        }
        if !grana_format::readout::localization::is_picasso(path) {
            return Err(Fault::LocalizationExtension {
                path: path.display().to_string(),
            });
        }
        let extent = scene.dataset.extent();
        let level = scene.dataset.pyramid().level(0);
        let source = object.localization();
        let metadata = grana_format::readout::localization::Metadata::new(
            scene.frame_count(),
            source.map_or(extent.x(), grana_scene::LocalizationSource::width),
            source.map_or(extent.y(), grana_scene::LocalizationSource::height),
            source.map_or(
                scene.dataset.voxel_size().x * 1000.0,
                grana_scene::LocalizationSource::pixel,
            ),
            source.map_or(extent.z() > 1, grana_scene::LocalizationSource::volume),
            level.origin(),
        );
        let request = TableRequest {
            frames: visible_frames(object, 0..scene.frame_count())?,
            metadata,
            path: path.to_path_buf(),
        };
        self.tasks.localizations = Some(start_table_export(request));
        Ok(())
    }

    pub(super) fn finish_geff(&mut self, outcome: Result<PathBuf, Fault>) {
        let subject = self.dataset_name();
        self.notices.say(match outcome {
            Ok(path) => Message::info(Notice::ExportedGraph(path.display().to_string())),
            Err(detail) => Message::error(Notice::context(
                What::Exporting,
                subject,
                Notice::fault(detail),
            )),
        });
    }

    pub(super) fn finish_localizations(&mut self, outcome: Result<PathBuf, Fault>) {
        let subject = self.dataset_name();
        self.notices.say(match outcome {
            Ok(path) => Message::info(Notice::ExportedLocalizations(path.display().to_string())),
            Err(detail) => Message::error(Notice::context(
                What::Exporting,
                subject,
                Notice::fault(detail),
            )),
        });
    }

    pub(super) fn choose_import_tracks(&mut self) {
        self.ask(
            Inquiry::folder(grana_i18n::dialog::open_geff(self.language)),
            |session, path| {
                if let Some(path) = path {
                    session.import_tracks(&path);
                }
            },
        );
    }

    pub(super) fn choose_import_trackmate(&mut self) {
        self.ask(
            Inquiry::choose(grana_i18n::dialog::open_trackmate(self.language)).filter(
                grana_i18n::dialog::filter_trackmate(self.language),
                &["xml"],
            ),
            |session, path| {
                if let Some(path) = path {
                    session.import_tracks(&path);
                }
            },
        );
    }

    pub(super) fn choose_import_localizations(&mut self) {
        self.ask(
            Inquiry::choose(grana_i18n::dialog::open_localizations(self.language)).filter(
                grana_i18n::dialog::filter_localizations(self.language),
                &["csv", "tsv", "txt", "dat", "hdf5", "h5"],
            ),
            |session, path| {
                if let Some(path) = path {
                    session.import_localizations(&path);
                }
            },
        );
    }

    pub(super) fn choose_export_geff(&mut self, set: ObjectSetId) {
        let Some(inquiry) = self.track_inquiry(
            set,
            "tracks.geff",
            grana_i18n::dialog::export_geff(self.language),
        ) else {
            return;
        };
        self.ask(inquiry, move |session, path| {
            let Some(path) = path else {
                return;
            };
            if let Err(detail) = session.export_geff(set, &path) {
                session
                    .notices
                    .say(Message::error(Notice::GraphExportFailed(
                        path.display().to_string(),
                        detail,
                    )));
            }
        });
    }

    pub(super) fn choose_export_trackmate(&mut self, set: ObjectSetId) {
        let Some(inquiry) = self.track_inquiry(
            set,
            "tracks.xml",
            grana_i18n::dialog::export_trackmate(self.language),
        ) else {
            return;
        };
        let inquiry = inquiry.filter(
            grana_i18n::dialog::filter_trackmate(self.language),
            &["xml"],
        );
        self.ask(inquiry, move |session, path| {
            let Some(path) = path else {
                return;
            };
            if let Err(detail) = session.export_trackmate(set, &path) {
                session
                    .notices
                    .say(Message::error(Notice::TrackExportFailed(
                        path.display().to_string(),
                        detail,
                    )));
            }
        });
    }

    pub(super) fn choose_export_ctc(&mut self, set: ObjectSetId) {
        let Some(inquiry) = self.track_inquiry(
            set,
            grana_interop::ctc::NAME,
            grana_i18n::dialog::export_ctc(self.language),
        ) else {
            return;
        };
        self.ask(inquiry, move |session, path| {
            let Some(path) = path else {
                return;
            };
            if let Err(detail) = session.export_ctc(set, &path) {
                session
                    .notices
                    .say(Message::error(Notice::TrackExportFailed(
                        path.display().to_string(),
                        detail,
                    )));
            }
        });
    }

    pub(super) fn choose_export_localizations(&mut self, set: ObjectSetId) {
        let Some(inquiry) = self.track_inquiry(
            set,
            "localizations.hdf5",
            grana_i18n::dialog::export_picasso(self.language),
        ) else {
            return;
        };
        let inquiry = inquiry.filter(
            grana_i18n::dialog::filter_picasso(self.language),
            &["hdf5", "h5"],
        );
        self.ask(inquiry, move |session, path| {
            let Some(path) = path else {
                return;
            };
            if let Err(detail) = session.export_localizations(set, &path) {
                session
                    .notices
                    .say(Message::error(Notice::LocalizationExportFailed(
                        path.display().to_string(),
                        detail,
                    )));
            }
        });
    }

    fn track_inquiry(&self, set: ObjectSetId, suffix: &str, title: &str) -> Option<Inquiry> {
        let scene = self.document.scene.as_ref()?;
        let object = scene.objects.get(set)?;
        let suggested = format!(
            "{}-{}-{suffix}",
            crate::slug(scene.dataset.name()),
            object.key().as_str()
        );
        Some(Inquiry::save(title, suggested))
    }
}

struct FrameRow {
    time: u32,
    frame: Arc<ObjectFrame>,
    visible: Option<Vec<bool>>,
}

impl FrameRow {
    fn visible(&self, object: usize) -> bool {
        self.visible
            .as_ref()
            .is_none_or(|mask| mask.get(object).copied().unwrap_or(false))
    }
}

fn visible_frames(
    set: &grana_scene::ObjectSet,
    range: std::ops::Range<u32>,
) -> Result<Vec<FrameRow>, Fault> {
    let masked = set.filtered() || set.hidden_count() > 0;
    let mut rows = Vec::new();
    for time in range {
        let Some(frame) = set.frame_shared(time)? else {
            continue;
        };
        let visible = if masked {
            Some(
                (0..frame.object_count())
                    .map(|index| set.visible_object(time, index))
                    .collect::<Result<Vec<_>, _>>()?,
            )
        } else {
            None
        };
        rows.push(FrameRow {
            time,
            frame,
            visible,
        });
    }
    Ok(rows)
}

struct TableRequest {
    frames: Vec<FrameRow>,
    metadata: grana_format::readout::localization::Metadata,
    path: PathBuf,
}

fn start_graph_export(request: grana_pipeline::interop::GeffRequest) -> Writer {
    let label = Label::Graph(request.name().to_string());
    let path = request.path().to_path_buf();
    Writer::start(label, path, move |cancel, progress, path| {
        request.write(cancel, progress, path)
    })
}

fn start_trackmate_export(request: grana_pipeline::interop::TrackMateRequest) -> Writer {
    let label = Label::Graph(request.name().to_string());
    let path = request.path().to_path_buf();
    Writer::start(label, path, move |cancel, progress, path| {
        request.write(cancel, progress, path)
    })
}

fn start_table_export(request: TableRequest) -> Writer {
    let label = Label::Localizations;
    let path = request.path.clone();
    Writer::start(label, path, move |cancel, progress, path| {
        let TableRequest {
            frames, metadata, ..
        } = request;
        let total = frames.len() + 1;
        let mut table = grana_format::readout::localization::Table::new(path, metadata)
            .map_err(|error| Fault::external(error.to_string()))?;
        for (done, row) in frames.iter().enumerate() {
            if cancel.cancelled() {
                return Err(Fault::Cancelled);
            }
            for (index, spot) in row.frame.spots_of().iter().enumerate() {
                if !row.visible(index) {
                    continue;
                }
                table
                    .push(
                        row.time,
                        spot.center(),
                        spot.sigma(),
                        spot.quality(),
                        spot.group(),
                    )
                    .map_err(|error| Fault::external(error.to_string()))?;
            }
            progress(done + 1, total);
        }
        table
            .write()
            .map_err(|error| Fault::external(error.to_string()))?;
        progress(total, total);
        Ok(())
    })
}
