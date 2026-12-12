use grana_gpu::{LostKind, LostReport};
use grana_session::RecoveryWrite;

use super::App;

impl App {
    pub(crate) fn failed(&self) -> Option<&str> {
        self.fatal.as_deref()
    }

    pub(super) fn guard(&mut self) -> bool {
        if self.fatal.is_some() {
            return false;
        }
        match self.surface.as_ref().and_then(|surface| surface.lost()) {
            Some(report) => {
                self.fail_device(report);
                false
            }
            None => true,
        }
    }

    pub(super) fn fail(&mut self, detail: String) {
        let language = self.workspace.language;
        self.stop_with_title(detail, grana_i18n::app::stopped(language));
    }

    pub(super) fn fail_device(&mut self, report: LostReport) {
        let language = self.workspace.language;
        let kind = match report.kind {
            LostKind::Lost => grana_i18n::app::lost_unknown(language),
            LostKind::Destroyed => grana_i18n::app::lost_destroyed(language),
            LostKind::OutOfMemory => grana_i18n::app::lost_out_of_memory(language),
            LostKind::Internal => grana_i18n::app::lost_internal(language),
            LostKind::Validation => grana_i18n::app::lost_validation(language),
        };
        let detail = format!("{kind}\n{}", report.detail);
        self.stop_with_title(detail, grana_i18n::app::device_lost(language));
    }

    fn stop_with_title(&mut self, detail: String, title: &str) {
        if self.fatal.is_some() {
            return;
        }
        grana_log::error!(target: "grana::app", "{detail}");
        let interactive = self.capture.is_none();
        self.cancel_work();
        let note = self.recovery_note();
        if interactive {
            rfd::MessageDialog::new()
                .set_title(title.to_string())
                .set_description(format!("{detail}\n\n{note}"))
                .set_level(rfd::MessageLevel::Error)
                .set_buttons(rfd::MessageButtons::Ok)
                .show();
        }
        grana_log::alert!("{detail}");
        self.fatal = Some(detail);
        self.exiting = true;
    }

    fn recovery_note(&mut self) -> String {
        let language = self.workspace.language;
        if !self.session.access().author() {
            return grana_i18n::app::recovery_nothing(language).to_string();
        }
        match self.session.autosave_now(self.view_state()) {
            Ok(RecoveryWrite::Saved) => grana_i18n::app::recovery_saved(language).to_string(),
            Ok(RecoveryWrite::Nothing) => grana_i18n::app::recovery_nothing(language).to_string(),
            Err(error) => {
                grana_log::alert!(
                    "{}",
                    grana_i18n::app::recovery_failed(language, &error.to_string())
                );
                grana_i18n::app::recovery_failed(language, &error.to_string())
            }
        }
    }

    fn cancel_work(&mut self) {
        self.workspace.playback.playing = false;
        self.workspace.playback.previewing = false;
        self.capture = None;
        self.pending_engine = None;
        self.export.cancel();
    }
}
