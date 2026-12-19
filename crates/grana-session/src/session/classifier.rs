use grana_i18n::notice::Notice;
use grana_i18n::what::What;
use grana_object::ObjectId;
use grana_scene::{Item, ObjectSetId, Selection};

use super::*;
use crate::classifier_preset::ClassifierPreset;

const UNCERTAIN_SAMPLE: usize = 8;

impl Session {
    pub(super) fn correct_classifier_objects(
        &mut self,
        set: ObjectSetId,
        objects: Vec<ObjectId>,
        class: Option<u32>,
    ) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        if self.loading.is_some() {
            return;
        }
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => scene.correct_classifier(set, &objects, class),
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

    pub(super) fn refine_classifier(&mut self, set: ObjectSetId) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        if self.loading.is_some() || self.document.scene.is_none() {
            return;
        }
        let outcome = self
            .document
            .scene
            .as_mut()
            .expect("the classifier names a scene")
            .refine_classifier(set);
        self.report_classifier(set, outcome);
    }

    pub(super) fn sample_uncertain_objects(&mut self, set: ObjectSetId) {
        if self.loading.is_some() {
            return;
        }
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => {
                let time = scene.time();
                scene
                    .uncertain_objects(set, time, UNCERTAIN_SAMPLE)
                    .map(|objects| (scene, objects))
            }
            None => return,
        };
        let (scene, objects) = match outcome {
            Ok(sampled) => sampled,
            Err(fault) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.object_name(set),
                    Notice::fault(fault),
                )));
                return;
            }
        };
        if objects.is_empty() {
            self.notices
                .say(Message::info(Notice::ClassifierNoUncertain));
            return;
        }
        scene.select(None);
        for object in &objects {
            scene.toggle_select(Selection {
                set,
                item: Item::Object(*object),
            });
        }
        let count = objects.len();
        self.notices
            .say(Message::info(Notice::ClassifierUncertainSelected(count)));
    }

    pub(super) fn export_classifier_preset(&mut self, set: ObjectSetId) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let prepared = (|| -> Result<(ClassifierPreset, String), Fault> {
            let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
            let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
            let classifier = object
                .classifier()
                .ok_or_else(|| Fault::ClassifierMissing {
                    name: object.name().to_string(),
                })?;
            let preset = ClassifierPreset::of(classifier);
            Ok((
                preset,
                format!("{}-classifier.toml", crate::slug(object.name())),
            ))
        })();
        let (preset, suggested) = match prepared {
            Ok(prepared) => prepared,
            Err(fault) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.object_name(set),
                    Notice::fault(fault),
                )));
                return;
            }
        };
        self.ask(
            Inquiry::save(
                grana_i18n::dialog::save_classifier_preset(self.language),
                suggested,
            )
            .filter(
                grana_i18n::dialog::filter_classifier_preset(self.language),
                &["toml"],
            ),
            move |session, path| {
                let Some(path) = path else {
                    return;
                };
                match preset.write(&path) {
                    Ok(()) => session
                        .notices
                        .say(Message::info(Notice::ClassifierExported(
                            path.display().to_string(),
                        ))),
                    Err(fault) => session.notices.say(Message::error(Notice::fault(fault))),
                }
            },
        );
    }

    pub(super) fn import_classifier_preset(&mut self, set: ObjectSetId) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        self.ask(
            Inquiry::choose(grana_i18n::dialog::open_classifier_preset(self.language)).filter(
                grana_i18n::dialog::filter_classifier_preset(self.language),
                &["toml"],
            ),
            move |session, path| {
                let Some(path) = path else {
                    return;
                };
                let subject = session.object_name(set);
                let outcome = (|| -> Result<bool, Fault> {
                    let preset = ClassifierPreset::read(&path)?;
                    let held =
                        {
                            let scene = session
                                .document
                                .scene
                                .as_ref()
                                .ok_or(Fault::DatasetNotOpen)?;
                            let columns = scene.classifier_columns(set)?;
                            let mut state = preset.state()?;
                            if state.features.iter().any(|feature| {
                                !columns.iter().any(|column| column.key() == feature)
                            }) {
                                return Err(Fault::ClassifierFeatureSet);
                            }
                            let held = scene.objects.get(set).ok_or(Fault::SetLeft)?;
                            state.corrections.retain(|(object, _)| {
                                (0..held.frame_count()).any(|time| {
                                    held.frame_handle(time)
                                        .is_some_and(|frame| frame.index_of(*object).is_some())
                                })
                            });
                            grana_measure::Classifier::restore(state)?
                        };
                    let recording =
                        session.begin_change(Edit::targeted(Action::Classifier, set.raw()));
                    let changed = session
                        .document
                        .scene
                        .as_mut()
                        .ok_or(Fault::DatasetNotOpen)?
                        .install_classifier(set, held);
                    if let Some(recording) = recording {
                        session.commit_edit(recording);
                    }
                    if changed {
                        session.touch();
                    }
                    Ok(changed)
                })();
                match outcome {
                    Ok(_) => session
                        .notices
                        .say(Message::info(Notice::ClassifierImported(
                            path.display().to_string(),
                        ))),
                    Err(fault) => session.notices.say(Message::error(Notice::context(
                        What::Applying,
                        subject,
                        Notice::fault(fault),
                    ))),
                }
            },
        );
    }
}
