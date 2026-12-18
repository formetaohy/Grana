use grana_i18n::notice::Notice;
use grana_i18n::what::What;
use grana_object::ObjectId;
use grana_scene::ObjectSetId;

use super::*;

impl Session {
    pub(super) fn add_manual_label(&mut self, set: ObjectSetId, name: String) {
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => scene.add_manual_label(set, &name),
            None => return,
        };
        match outcome {
            Ok(_) => self
                .notices
                .say(Message::info(Notice::ManualLabel(name.trim().to_string()))),
            Err(fault) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.object_name(set),
                Notice::fault(fault),
            ))),
        }
    }

    pub(super) fn set_manual_label(
        &mut self,
        set: ObjectSetId,
        time: u32,
        objects: Vec<ObjectId>,
        label: Option<u32>,
    ) {
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => scene.set_manual_label(set, time, &objects, label),
            None => return,
        };
        if let Err(fault) = outcome {
            self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.object_name(set),
                Notice::fault(fault),
            )));
        }
    }
}
