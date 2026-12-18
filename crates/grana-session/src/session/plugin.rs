use std::path::Path;

use grana_i18n::notice::Notice;
use grana_i18n::what::What;
use grana_plugin_host::Registry;

use super::*;

impl Session {
    pub(super) fn choose_install_plugin(&mut self) {
        self.ask(
            Inquiry::folder(grana_i18n::dialog::install_plugin(self.language)),
            |session, path| {
                if let Some(path) = path {
                    session.install_plugin(&path);
                }
            },
        );
    }

    fn plugin_in_use(&self, name: &str) -> bool {
        self.document
            .scene
            .as_ref()
            .is_some_and(|scene| scene.uses_plugin(name))
            || self
                .document
                .measure
                .plugin()
                .is_some_and(|(pinned, _)| pinned.name() == name)
    }

    fn report_plugin(&mut self, subject: String, error: grana_plugin_host::PluginError) {
        self.notices.say(Message::error(Notice::context(
            What::Applying,
            subject,
            Notice::fault(Fault::external(error.to_string())),
        )));
    }

    pub(super) fn install_plugin(&mut self, path: &Path) {
        let subject = path.display().to_string();
        let manifest = match Registry::inspect(path) {
            Ok(manifest) => manifest,
            Err(error) => {
                self.report_plugin(subject, error);
                return;
            }
        };
        if self.plugin_in_use(&manifest.name) {
            self.notices
                .say(Message::error(Notice::fault(Fault::PluginInUse {
                    name: manifest.name.clone(),
                })));
            return;
        }
        match Registry::installed().install(path) {
            Ok(entry) => {
                self.touch();
                self.notices.say(Message::info(Notice::PluginInstalled {
                    name: entry.name().to_string(),
                    version: entry.version(),
                }));
            }
            Err(error) => self.report_plugin(subject, error),
        }
    }

    pub(super) fn remove_plugin(&mut self, name: &str) {
        if self.plugin_in_use(name) {
            self.notices
                .say(Message::error(Notice::fault(Fault::PluginInUse {
                    name: name.to_string(),
                })));
            return;
        }
        match Registry::installed().remove(name) {
            Ok(()) => {
                self.touch();
                self.notices
                    .say(Message::info(Notice::PluginRemoved(name.to_string())));
            }
            Err(error) => self.report_plugin(name.to_string(), error),
        }
    }
}
