use std::path::PathBuf;
use std::sync::Arc;

use grana_i18n::Fault;
use grana_i18n::notice::Notice;
use grana_i18n::what::What;
use grana_pipeline::replay::Env as ReplayEnv;
use grana_scene::{Job, ObjectSetId};

use super::export::Writer;
use super::*;

impl Session {
    pub(super) fn export_labels(&mut self, set: ObjectSetId) {
        match self.begin_labels(set) {
            Ok(()) => {}
            Err(fault) => self.notices.say(Message::error(Notice::context(
                What::Exporting,
                self.object_name(set),
                Notice::fault(fault),
            ))),
        }
    }

    pub(super) fn export_label_archive(&mut self, set: ObjectSetId) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            self.notices.say(Message::error(Notice::NoDataset));
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        let title = grana_i18n::dialog::export_label_archive(self.language, object.name());
        let suggested = format!(
            "{}-{}-labels.granalabels",
            crate::slug(scene.dataset.name()),
            crate::slug(object.key().as_str())
        );
        self.ask(
            Inquiry::save(title, suggested).filter(
                grana_i18n::dialog::filter_label_archive(self.language),
                &["granalabels"],
            ),
            move |session, path| {
                if let Some(path) = path {
                    session.write_label_archive(set, path);
                }
            },
        );
    }

    fn write_label_archive(&mut self, set: ObjectSetId, path: PathBuf) {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            self.notices.say(Message::error(Notice::NoDataset));
            return;
        };
        let job = match grana_pipeline::label::prepare_archive(scene, set, path.clone()) {
            Ok(job) => job,
            Err(fault) => {
                self.notices.say(Message::error(Notice::context(
                    What::Exporting,
                    self.object_name(set),
                    Notice::fault(fault),
                )));
                return;
            }
        };
        let subject = path.display().to_string();
        self.tasks.file = Some((
            Writer::start(Label::Labels, path, move |cancel, progress, _| {
                job.write(cancel, progress).map(|_| ())
            }),
            subject,
        ));
    }

    pub(super) fn export_all_labels(&mut self) {
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        if self.labels_busy() {
            self.notices
                .say(Message::error(Notice::LabelExportAlreadyRunning));
            return;
        }
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayOwnsLabelImages));
            return;
        }
        if scene.dataset.origin() != grana_scene::Origin::Zarr {
            self.notices
                .say(Message::error(Notice::LabelImagesWrittenIntoLocal));
            return;
        }
        let sets = scene
            .objects
            .iter()
            .filter(|set| set.detected() > 0)
            .map(|set| set.id())
            .collect::<Vec<_>>();
        if sets.is_empty() {
            self.notices
                .say(Message::error(Notice::SceneHoldsObjectsLabel));
            return;
        }
        self.labels_queue = sets;
        self.start_next_label();
    }

    pub(super) fn start_next_label(&mut self) {
        while !self
            .analysis
            .iter()
            .any(|analysis| matches!(analysis.job(), Job::Label(_)))
        {
            let Some(set) = self.labels_queue.first().copied() else {
                self.report_label_failures();
                return;
            };
            self.labels_queue.remove(0);
            if let Err(fault) = self.begin_labels(set) {
                self.labels_failed.push(fault);
                continue;
            }
            return;
        }
    }

    fn report_label_failures(&mut self) {
        if self.labels_failed.is_empty() {
            return;
        }
        let failed = std::mem::take(&mut self.labels_failed);
        self.notices.say(Message::error(Notice::LabelEverySetFailed(
            failed
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; "),
        )));
    }

    fn begin_labels(&mut self, set: ObjectSetId) -> Result<(), Fault> {
        if self
            .analysis
            .iter()
            .any(|analysis| matches!(analysis.job(), Job::Label(_)))
        {
            return Err(Fault::LabelExportRunning);
        }
        if self
            .analysis
            .iter()
            .any(|analysis| matches!(analysis.job(), Job::Detect(id) | Job::Recut(id) if id == set))
        {
            return Err(Fault::LabelDetection);
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return Err(Fault::DatasetNotOpen);
        };
        let path = self
            .source
            .as_ref()
            .and_then(|loader| loader.source().path().map(PathBuf::from));
        let group = self
            .source
            .as_ref()
            .and_then(Loader::group)
            .unwrap_or_else(|| "/".to_string());
        let Some(channels) = self.analysis_channels() else {
            return Err(Fault::DatasetNotOpen);
        };
        let store = self.store();
        let env = ReplayEnv {
            channels: &channels,
            store: &store,
            workers: 0,
            memory: None,
            path: path.as_deref(),
            group: Some(group.as_str()),
        };
        let work = grana_pipeline::replay::plan::label(scene, &env, set)
            .map_err(|error| error.into_fault())?;
        let job = work.job();
        self.record_progress(job, 0, 0, 0);
        self.analysis.push(Analysis::from_work(Arc::new(work)));
        Ok(())
    }

    fn labels_busy(&self) -> bool {
        self.analysis
            .iter()
            .any(|analysis| matches!(analysis.job(), Job::Label(_)))
            || !self.labels_queue.is_empty()
    }
}
