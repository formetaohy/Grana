use super::*;
use grana_i18n::what::What;

use crate::recovery::{Entry as RecoveryEntry, Recovery, Target as RecoveryTarget};
use crate::view::RecoveryView;

use grana_i18n::notice::Notice;
const RECOVERY_LIMIT: u64 = 1 << 30;

#[derive(Default)]
pub(super) struct Restore {
    pub(super) entry: Option<RecoveryEntry>,
}

impl Restore {
    pub(super) fn matches(&self, project: &Project) -> bool {
        let Some(entry) = self.entry.as_ref() else {
            return false;
        };
        let name = match &project.source {
            ProjectSource::Synthetic { name } => name,
            ProjectSource::File { name, .. } => name,
            ProjectSource::Remote { name, .. } => name,
        };
        let target = match &project.source {
            ProjectSource::Synthetic { name } => RecoveryTarget::Text(name.clone()),
            ProjectSource::File { path, .. } => RecoveryTarget::File(path.clone()),
            ProjectSource::Remote { url, .. } => RecoveryTarget::Text(url.clone()),
        };
        project.fingerprint.hex() == entry.fingerprint()
            && name == entry.name()
            && entry.target().matches(&target)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryWrite {
    Saved,
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Restored {
    Fresh,
    Field,
    Mismatch,
}

impl Session {
    pub fn attach_recovery_store(&mut self) {
        self.recovery = Recovery::persistent();
    }

    pub fn recovery(&self) -> Option<RecoveryView<'_>> {
        let entry = self.recovery.entry()?;
        self.recovery.snapshot()?;
        let target = match entry.project() {
            Some(path) => path.to_path_buf(),
            None => entry.target().path(),
        };
        Some(RecoveryView {
            name: entry.name(),
            detail: file_name(&target),
            age: entry.age(),
        })
    }

    pub fn autosave(&mut self, view: ViewState) -> bool {
        if self.access().viewer() {
            return false;
        }
        if self.tasks.autosaving()
            || self.loading.is_some()
            || self.tasks.transferring()
            || !self.dirty()
        {
            return false;
        }
        let stats = self.store.stats();
        if stats.resident().saturating_add(stats.spilled()) > RECOVERY_LIMIT {
            if !self.recovery.refused() {
                self.recovery.refuse();
                grana_log::warn!(target: "grana::session", "the analysis is too large for an automatic recovery snapshot");
                self.notices
                    .say(Message::info(Notice::AnalysisTooLargeAutomaticSnapshot));
            }
            return false;
        }
        let Some((project, entry)) = self.recovery_document(view) else {
            return false;
        };
        let Some(task) = self.recovery.start(project, entry) else {
            return false;
        };
        self.tasks.start_autosave(task);
        true
    }

    pub fn autosave_now(&mut self, view: ViewState) -> Result<RecoveryWrite, Fault> {
        if self.access().viewer() || !self.dirty() {
            return Ok(RecoveryWrite::Nothing);
        }
        let Some((project, entry)) = self.recovery_document(view) else {
            return Err(Fault::RecoveryDocument);
        };
        self.tasks.cancel_autosave();
        match self.recovery.write(project, entry) {
            Ok(()) => Ok(RecoveryWrite::Saved),
            Err(detail) => {
                grana_log::error!(target: "grana::session", %detail, "the recovery snapshot could not be written");
                Err(detail)
            }
        }
    }

    fn recovery_document(&self, view: ViewState) -> Option<(Project, RecoveryEntry)> {
        if !self.dirty() {
            return None;
        }
        let fingerprint = self.fingerprint?;
        let source = self.source_ref()?;
        let target = match &source {
            ProjectSource::File { path, .. } => RecoveryTarget::File(path.clone()),
            ProjectSource::Remote { url, .. } => RecoveryTarget::Text(url.clone()),
            ProjectSource::Synthetic { name } => RecoveryTarget::Text(name.clone()),
        };
        let scene = self.document.scene.as_ref()?;
        let name = scene.dataset.name().to_string();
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
        let entry = RecoveryEntry::new(
            &name,
            target,
            self.document.project.as_deref(),
            &fingerprint.hex(),
        );
        Some((project, entry))
    }

    pub fn recover(&mut self) {
        if self.transferring() {
            grana_log::warn!(target: "grana::session", "a recovery was requested while a transfer is running");
            self.notices
                .say(Message::error(Notice::WaitRunningTransferRecovering));
            return;
        }
        let Some(snapshot) = self.recovery.snapshot() else {
            grana_log::error!(target: "grana::session", "the recovery snapshot is gone");
            self.notices
                .say(Message::error(Notice::RecoverySnapshotGone));
            return;
        };
        let Some(entry) = self.recovery.entry().cloned() else {
            grana_log::error!(target: "grana::session", "the recovery record is gone");
            self.notices.say(Message::error(Notice::RecoveryRecordGone));
            return;
        };
        grana_log::info!(target: "grana::session", dataset = entry.name(), "recovering an automatic snapshot");
        self.restore = Some(Restore { entry: Some(entry) });
        match self.begin_project(snapshot) {
            Transfer::Started => {}
            Transfer::Held(held) => {
                self.restore = None;
                self.notices
                    .say(Message::error(Notice::SaveBeforeRecovering(
                        held[0].name.clone(),
                    )));
            }
            Transfer::Refused => {
                self.restore = None;
            }
        }
    }

    pub(crate) fn discard_recovery(&mut self) {
        self.restore = None;
        self.tasks.cancel_autosave();
        self.recovery.discard();
    }

    pub(super) fn finish_autosave(&mut self, outcome: Result<RecoveryEntry, Fault>) {
        match outcome {
            Ok(entry) if self.dirty() => self.recovery.accept(entry),
            Ok(_) => {
                grana_log::info!(target: "grana::session", "an autosave finished after the analysis was saved, so it was dropped");
                self.recovery.discard();
            }
            Err(detail) => {
                grana_log::error!(target: "grana::session", %detail, "the recovery snapshot failed");
                self.notices.say(Message::error(Notice::context(
                    What::Writing,
                    self.dataset_name(),
                    Notice::fault(detail),
                )));
            }
        }
    }

    pub(super) fn accept_open(&mut self, restored: Restored) {
        if restored == Restored::Mismatch {
            self.restore = None;
            self.document.baseline = self.document_hash();
            return;
        }
        let recovered = self.restore.take().is_some();
        if recovered {
            self.document.project = None;
            self.document.baseline = None;
            self.deferred = false;
            self.notices.say(Message::info(
                Notice::RecoveredAnalysisUnsavedCarriesProject,
            ));
        } else if restored == Restored::Fresh {
            self.document.baseline = self.document_hash();
        }
        if recovered || self.recovery_holds_open_document() {
            self.recovery.discard();
            self.tasks.cancel_autosave();
        }
    }

    fn recovery_holds_open_document(&self) -> bool {
        let Some(entry) = self.recovery.entry() else {
            return false;
        };
        let Some(fingerprint) = self.fingerprint else {
            return false;
        };
        let Some(source) = self.source_ref() else {
            return false;
        };
        let target = match &source {
            ProjectSource::File { path, .. } => RecoveryTarget::File(path.clone()),
            ProjectSource::Remote { url, .. } => RecoveryTarget::Text(url.clone()),
            ProjectSource::Synthetic { name } => RecoveryTarget::Text(name.clone()),
        };
        entry.fingerprint() == fingerprint.hex() && entry.target().matches(&target)
    }

    pub(super) fn clear_recovery(&mut self) {
        self.recovery.discard();
        self.tasks.cancel_autosave();
    }
}
