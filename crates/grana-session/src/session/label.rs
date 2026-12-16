use std::path::PathBuf;
use std::sync::Arc;

use grana_i18n::Fault;
use grana_i18n::notice::Notice;
use grana_i18n::what::What;
use grana_pipeline::replay::Env as ReplayEnv;
use grana_scene::{Job, ObjectSetId};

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
            .map(|loader| loader.source())
            .and_then(|source| source.group().map(str::to_string))
            .unwrap_or_else(|| "/".to_string());
        let Some(channels) = self.analysis_channels() else {
            return Err(Fault::DatasetNotOpen);
        };
        let store = self.store();
        let env = ReplayEnv {
            channels: &channels,
            store: &store,
            workers: 0,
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
