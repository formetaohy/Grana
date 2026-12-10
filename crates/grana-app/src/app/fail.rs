use super::App;

impl App {
    pub fn failed(&self) -> Option<&str> {
        self.fatal.as_deref()
    }

    pub(super) fn guard(&mut self) -> bool {
        if self.fatal.is_some() {
            return false;
        }
        match self.surface.as_ref().and_then(|surface| surface.lost()) {
            Some(detail) => {
                self.rebuild(detail);
                self.fatal.is_none()
            }
            None => true,
        }
    }

    pub(super) fn fail(&mut self, detail: String) {
        if self.fatal.is_some() {
            return;
        }
        grana_log::error!(target: "grana::app", "{detail}");
        self.cancel_work();
        let kept = if self.session.access().author() {
            self.session.autosave_now(self.view_state())
        } else {
            Ok(())
        };
        let language = self.workspace.language;
        let note = match kept {
            Ok(()) => grana_i18n::app::device_lost_detail(language).to_string(),
            Err(error) => format!("{} {error}", grana_i18n::app::device_lost_detail(language)),
        };
        rfd::MessageDialog::new()
            .set_title(grana_i18n::app::device_lost(language))
            .set_description(format!("{detail}\n\n{note}"))
            .set_level(rfd::MessageLevel::Error)
            .set_buttons(rfd::MessageButtons::Ok)
            .show();
        grana_log::alert!("{detail}");
        self.fatal = Some(detail);
        self.exiting = true;
    }

    pub(super) fn rebuild(&mut self, detail: String) {
        grana_log::error!(target: "grana::app", "{detail}");
        self.cancel_work();
        if self.session.access().author() {
            let _ = self.session.autosave_now(self.view_state());
        }
        let Some(old) = self.surface.take() else {
            self.fatal = Some(detail);
            self.exiting = true;
            return;
        };
        let window = old.window.clone();
        let size = old.size().physical();
        drop(old);
        self.engine = None;
        self.pending_engine = None;
        let gpu = grana_gpu::Gpu::new(window.clone(), size);
        let wake = self.wake.clone();
        gpu.lost_handle().wake_with(move || {
            let _ = wake.send_event(super::Wake::Redraw);
        });
        let budget = grana_render::texture_budget(gpu.memory());
        self.pending_engine = Some(super::spawn_engine(
            gpu.device.clone(),
            gpu.queue.clone(),
            gpu.format(),
            gpu.ledger().clone(),
            budget,
            gpu.pipelines().clone(),
        ));
        let mut ui: grana_ui::Ui<grana_editor::Message> =
            grana_ui::Ui::new(&gpu.device, &gpu.queue, gpu.format(), gpu.pipelines());
        ui.set_clipboard(Box::new(super::SystemClipboard::new()));
        self.surface = Some(super::Surface::new(window, gpu, ui));
        self.replaced = self.session.replaced();
        self.content = self.session.content();
        self.needs_fit = false;
    }

    fn cancel_work(&mut self) {
        self.workspace.playback.playing = false;
        self.workspace.playback.previewing = false;
        self.capture = None;
        self.pending_engine = None;
        self.export.cancel();
    }
}
