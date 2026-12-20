use super::*;

use grana_pipeline::replay::Env as ReplayEnv;

use grana_i18n::notice::Notice;
impl Session {
    pub(super) fn import_labels(&mut self, label: &str) {
        if self.loading.is_some() {
            return;
        }
        if !self.analysable() {
            return;
        }
        if !self.label_images.iter().any(|name| name == label) {
            self.notices
                .say(Message::error(Notice::NoLabelImage(label.to_string())));
            return;
        }
        let set = match self.document.scene.as_mut() {
            Some(scene) => scene.import_object(label),
            None => return,
        };
        self.start_import(set);
    }

    pub(super) fn start_import(&mut self, set: ObjectSetId) {
        if self.loading.is_some() {
            return;
        }
        if self
            .analysis
            .iter()
            .any(|analysis| analysis.job().installs(set))
        {
            return;
        }
        let Some(channels) = self.analysis_channels() else {
            self.notices.say(Message::error(Notice::DatasetOpening));
            return;
        };
        let store = self.store();
        let env = ReplayEnv {
            channels: &channels,
            store: &store,
            workers: 0,
            memory: None,
            path: None,
            group: None,
        };
        let planned = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            (
                grana_pipeline::replay::plan::import(scene, &env, set),
                scene.object_state(set),
            )
        };
        let work = match planned.0 {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(Job::Import(set), error);
                return;
            }
        };
        let Some(input) = self.import_input(set) else {
            self.notices
                .say(Message::error(Notice::OnlyImportedObjectSetReads));
            return;
        };
        self.record_progress(Job::Import(set), 0, 0, 0);
        self.analysis.push(
            Analysis::from_work(Arc::new(work))
                .keyed(input)
                .with_fallback(planned.1),
        );
    }
}
