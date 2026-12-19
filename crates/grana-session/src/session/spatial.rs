use std::path::PathBuf;

use grana_i18n::Fault;
use grana_i18n::notice::Notice;
use grana_i18n::task::Label;
use grana_i18n::what::What;
use grana_pipeline::{SpatialExport, SpatialSummary};

use crate::Inquiry;
use crate::loader::Loader;
use crate::task::{Poll, Progress};

pub(super) struct SpatialDataExport {
    task: Progress<Result<SpatialSummary, Fault>>,
    subject: String,
}

impl SpatialDataExport {
    fn start(prepared: SpatialExport, path: PathBuf) -> Self {
        let subject = path.display().to_string();
        let task = Progress::spawn(grana_exec::Role::Write, move |cancel, progress| {
            prepared.write(&path, cancel, progress)
        });
        Self { task, subject }
    }

    pub(super) fn subject(&self) -> String {
        self.subject.clone()
    }

    pub(super) fn label(&self) -> Label {
        Label::SpatialData
    }

    pub(super) fn progress(&self) -> (usize, usize) {
        self.task.progress()
    }

    pub(super) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }

    pub(super) fn poll(&mut self) -> Poll<Result<SpatialSummary, Fault>> {
        let outcome = crate::task::folded(self.task.poll(), "the SpatialData export");
        match &outcome {
            Poll::Event(Ok(summary)) => {
                grana_log::info!(
                    target: "grana::session",
                    path = %summary.path().display(),
                    channels = summary.channels(),
                    labels = summary.labels(),
                    geometries = summary.geometries(),
                    tables = summary.tables(),
                    "the SpatialData export finished"
                );
            }
            Poll::Event(Err(fault)) => {
                grana_log::error!(target: "grana::session", detail = %fault, "the SpatialData export failed");
            }
            Poll::Empty | Poll::Closed => {}
        }
        outcome
    }
}

impl super::Session {
    pub(super) fn export_spatialdata(&mut self) {
        if self.writing() {
            self.notices
                .say(crate::Message::error(Notice::ExportRunning));
            return;
        }
        if self.loading.is_some() {
            self.notices
                .say(crate::Message::error(Notice::DatasetStillOpeningCanExport));
            return;
        }
        if !self.analysis.is_empty() {
            self.notices.say(crate::Message::error(
                Notice::WaitRunningAnalysisExportingDataset,
            ));
            return;
        }
        if let Some(scene) = self.document.scene.as_mut() {
            scene.sync_masks();
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices.say(crate::Message::error(Notice::NoDataset));
            return;
        };
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let selected = scene
            .objects
            .iter()
            .filter(|set| set.spatialdata())
            .map(|set| set.id())
            .collect::<Vec<_>>();
        let prepared = match grana_pipeline::SpatialExport::prepare(scene, channels, &selected) {
            Ok(prepared) => prepared,
            Err(fault) => {
                self.notices.say(crate::Message::error(Notice::context(
                    What::Exporting,
                    scene.dataset.name(),
                    Notice::fault(fault),
                )));
                return;
            }
        };
        let suggested = format!("{}.spatialdata.zarr", crate::slug(scene.dataset.name()));
        self.ask(
            Inquiry::save(
                grana_i18n::dialog::export_spatialdata(self.language),
                suggested,
            )
            .filter(
                grana_i18n::dialog::filter_spatialdata(self.language),
                &["zarr", "ozx"],
            ),
            move |session, path| {
                let Some(path) = path else {
                    return;
                };
                session.write_spatialdata(prepared, path);
            },
        );
    }

    fn write_spatialdata(&mut self, prepared: SpatialExport, path: PathBuf) {
        if self.writing() {
            self.notices
                .say(crate::Message::error(Notice::ExportRunning));
            return;
        }
        self.tasks.spatialdata = Some(SpatialDataExport::start(prepared, path));
    }

    pub(super) fn finish_spatialdata(
        &mut self,
        subject: String,
        outcome: Result<SpatialSummary, Fault>,
    ) {
        self.notices.say(match outcome {
            Ok(summary) => crate::Message::info(Notice::WroteSpatialData(
                summary.channels(),
                summary.labels(),
                summary.geometries(),
                summary.tables(),
                summary.path().display().to_string(),
            )),
            Err(fault) => crate::Message::error(Notice::context(
                What::Exporting,
                subject,
                Notice::fault(fault),
            )),
        });
    }
}
