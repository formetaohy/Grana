use grana_i18n::what::What;
use std::path::PathBuf;

use super::*;

use grana_i18n::notice::Notice;
impl Session {
    pub(super) fn start_previews(&mut self) {
        if self.tasks.previews().is_some() {
            return;
        }
        let (Some(plate), Some(source)) = (
            self.plate.as_ref(),
            self.source.as_ref().map(Loader::source),
        ) else {
            return;
        };
        self.tasks
            .start_previews(preview::Previews::start(plate, &source));
    }

    pub(super) fn clear_plate(&mut self) {
        self.tasks.clear_previews();
        self.tasks.montage = None;
    }

    pub(super) fn finish_montage(&mut self, outcome: Result<PathBuf, Fault>) {
        let subject = self
            .plate
            .as_ref()
            .map_or_else(|| self.dataset_name(), |plate| plate.name().to_string());
        self.notices.say(match outcome {
            Ok(path) => Message::info(Notice::WroteMontage(path.display().to_string())),
            Err(detail) => Message::error(Notice::context(
                What::Writing,
                subject,
                Notice::fault(detail),
            )),
        });
    }

    pub(super) fn export_plate(&mut self) {
        let Some(plate) = self.plate.as_ref() else {
            self.notices.say(Message::error(Notice::NoPlate));
            return;
        };
        let name = format!("{}-plate.png", crate::slug(plate.name()));
        self.ask(
            Inquiry::save(grana_i18n::dialog::export_plate(self.language), name)
                .filter(grana_i18n::dialog::filter_png(self.language), &["png"]),
            |session, path| {
                if let Some(path) = path {
                    session.export_plate_montage(path);
                }
            },
        );
    }

    pub(crate) fn export_plate_montage(&mut self, path: PathBuf) -> bool {
        let Some(plate) = self.plate.as_ref() else {
            self.notices.say(Message::error(Notice::NoPlate));
            return false;
        };
        if self.tasks.montage.is_some() {
            self.notices
                .say(Message::error(Notice::PlateMontageAlreadyRunning));
            return false;
        }
        let Some(source) = self.source.as_ref().map(Loader::source) else {
            self.notices.say(Message::error(Notice::PlateSourceRead));
            return false;
        };
        self.tasks.montage = Some(montage::Montage::start(plate, &source, path));
        true
    }
}
