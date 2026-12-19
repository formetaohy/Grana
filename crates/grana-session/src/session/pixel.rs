use std::sync::Arc;

use crate::task::Task;
use grana_i18n::Fault;
use grana_i18n::notice::Notice;
use grana_i18n::what::What;
use grana_scene::{
    DerivedSpec, Drifts, Operation, PixelClassifierSpec, PixelModel, PixelStroke, PixelStrokeClass,
};

use super::derived::{PendingChannel, calibrate};
use super::*;
use crate::pixel_preset::PixelPreset;

impl Session {
    pub(super) fn add_pixel_classifier(&mut self, source: usize) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let installed = {
            let Some(scene) = self.document.scene.as_mut() else {
                return;
            };
            let channels = scene.dataset.channels();
            let scalar = |channel: usize| {
                channels
                    .get(channel)
                    .is_some_and(|info| !info.indexed() && info.intensity().span() > 0.0)
            };
            let mut features = (0..scene.channels.len())
                .filter(|channel| {
                    scene.channels[*channel].enabled
                        && *channel < channels.len()
                        && scalar(*channel)
                })
                .collect::<Vec<_>>();
            if source < channels.len() && scalar(source) && !features.contains(&source) {
                features.push(source);
                features.sort_unstable();
            }
            if features.is_empty() {
                None
            } else {
                let primary = if features.contains(&source) {
                    source
                } else {
                    features[0]
                };
                let base = channels[primary].name().to_string();
                let tint = channels[primary].tint();
                let name = scene.unique_channel_name(&format!("{base} classifier"));
                let spec = PixelClassifierSpec::new(
                    features,
                    None,
                    vec!["Foreground".to_string(), "Background".to_string()],
                    0,
                    Vec::new(),
                    None,
                )
                .expect("a pixel classifier reads at least one scalar channel");
                match scene.add_derived(DerivedSpec::pixel_classified(spec, name.clone(), tint)) {
                    Ok(channel) => {
                        scene.select_channel(channel);
                        Some(name)
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::context(
                            What::Applying,
                            name,
                            Notice::fault(detail),
                        )));
                        None
                    }
                }
            }
        };
        match installed {
            Some(name) => {
                self.relayout_channels();
                self.notices
                    .say(Message::info(Notice::PixelClassifierAdded { name }));
            }
            None => self
                .notices
                .say(Message::error(Notice::PixelClassifierNeedsChannel)),
        }
    }

    pub(super) fn paint_pixel_stroke(
        &mut self,
        channel: usize,
        frame: u32,
        class: PixelStrokeClass,
        radius: f32,
        points: Vec<[f32; 3]>,
    ) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = (|| -> Result<(), Fault> {
            let scene = self.document.scene.as_mut().ok_or(Fault::DatasetNotOpen)?;
            if frame >= scene.frame_count() {
                return Err(Fault::PixelStrokeFrame { frame });
            }
            let spec = pixel_spec(scene, channel)?;
            let stroke = if spec.model().is_some() {
                PixelStroke::corrected(frame, class, radius, points)?
            } else {
                PixelStroke::new(frame, class, radius, points)?
            };
            let mut strokes = spec.strokes().to_vec();
            strokes.push(stroke);
            let next = spec.with_strokes(strokes)?;
            scene.set_pixel_classifier(channel, next)?;
            Ok(())
        })();
        if let Err(detail) = outcome {
            self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(detail),
            )));
        }
    }

    pub(super) fn add_pixel_class(&mut self, channel: usize, name: String) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = (|| -> Result<bool, Fault> {
            let scene = self.document.scene.as_mut().ok_or(Fault::DatasetNotOpen)?;
            let spec = pixel_spec(scene, channel)?;
            let name = name.trim();
            if name.is_empty() || spec.classes().iter().any(|held| held == name) {
                return Err(Fault::PixelClasses);
            }
            let mut classes = spec.classes().to_vec();
            classes.push(name.to_string());
            let next = spec.with_classes(classes, spec.target())?;
            scene.set_pixel_classifier(channel, next)
        })();
        match outcome {
            Ok(true) => self.relayout_channels(),
            Ok(false) => {}
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn set_pixel_target(&mut self, channel: usize, target: usize) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = (|| -> Result<bool, Fault> {
            let scene = self.document.scene.as_mut().ok_or(Fault::DatasetNotOpen)?;
            let spec = pixel_spec(scene, channel)?;
            let next = spec.with_target(target)?;
            scene.set_pixel_classifier(channel, next)
        })();
        match outcome {
            Ok(true) => self.relayout_channels(),
            Ok(false) => {}
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn clear_pixel_strokes(&mut self, channel: usize) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = (|| -> Result<(), Fault> {
            let scene = self.document.scene.as_mut().ok_or(Fault::DatasetNotOpen)?;
            let spec = pixel_spec(scene, channel)?;
            let next = spec.with_strokes(Vec::new())?;
            scene.set_pixel_classifier(channel, next)?;
            Ok(())
        })();
        if let Err(detail) = outcome {
            self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(detail),
            )));
        }
    }

    pub(super) fn set_pixel_classifier_channels(&mut self, channel: usize, channels: Vec<usize>) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = (|| -> Result<bool, Fault> {
            let scene = self.document.scene.as_mut().ok_or(Fault::DatasetNotOpen)?;
            if channels.iter().any(|feature| *feature >= channel) {
                return Err(Fault::DerivedReadsForward {
                    name: scene
                        .dataset
                        .channels()
                        .get(channel)
                        .map_or_else(String::new, |info| info.name().to_string()),
                });
            }
            let spec = pixel_spec(scene, channel)?;
            let next = spec.with_channels(channels)?;
            scene.set_pixel_classifier(channel, next)
        })();
        match outcome {
            Ok(true) => self.relayout_channels(),
            Ok(false) => {}
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn set_pixel_classifier_sigma(&mut self, channel: usize, sigma: Option<f32>) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = (|| -> Result<bool, Fault> {
            let scene = self.document.scene.as_mut().ok_or(Fault::DatasetNotOpen)?;
            let spec = pixel_spec(scene, channel)?;
            let next = spec.with_sigma(sigma)?;
            scene.set_pixel_classifier(channel, next)
        })();
        match outcome {
            Ok(true) => self.relayout_channels(),
            Ok(false) => {}
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn set_pixel_output(&mut self, channel: usize, output: grana_scene::PixelOutput) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let outcome = (|| -> Result<bool, Fault> {
            let scene = self.document.scene.as_mut().ok_or(Fault::DatasetNotOpen)?;
            let spec = pixel_spec(scene, channel)?;
            let next = spec.with_output(output)?;
            scene.set_pixel_classifier(channel, next)
        })();
        match outcome {
            Ok(true) => self.relayout_channels(),
            Ok(false) => {}
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn train_pixel_classifier(&mut self, channel: usize, fresh: bool) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let Some(channels) = self.analysis_channels() else {
            self.notices.say(Message::error(Notice::DatasetOpening));
            return;
        };
        let prepared = (|| -> Result<(String, PixelClassifierSpec, Drifts), Fault> {
            let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
            let spec = pixel_spec(scene, channel)?;
            let name = scene
                .dataset
                .channels()
                .get(channel)
                .map_or_else(String::new, |info| info.name().to_string());
            Ok((name, spec, scene.drifts().clone()))
        })();
        let (name, spec, drifts) = match prepared {
            Ok(prepared) => prepared,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.channel_name(channel),
                    Notice::fault(detail),
                )));
                return;
            }
        };
        let training = spec.clone();
        let task: Task<Result<PixelModel, Fault>> =
            calibrate(Arc::clone(&channels), move |channels, cancel| {
                channels.train_pixel_classifier(&drifts, &training, cancel, fresh)
            });
        self.tasks
            .start_channel(PendingChannel::TrainPixelClassifier {
                channels,
                channel,
                name,
                spec,
                task,
            });
    }

    pub(super) fn export_pixel_classifier(&mut self, channel: usize) {
        let prepared = (|| -> Result<(PixelPreset, String), Fault> {
            let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
            let spec = pixel_spec(scene, channel)?;
            let names = scene
                .dataset
                .channels()
                .iter()
                .map(|info| info.name().to_string())
                .collect::<Vec<_>>();
            let preset = PixelPreset::of(&spec, &names)?;
            let name = names
                .get(channel)
                .map_or_else(|| "classifier".to_string(), |name| crate::slug(name));
            Ok((preset, format!("{name}-classifier.toml")))
        })();
        let (preset, suggested) = match prepared {
            Ok(prepared) => prepared,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.channel_name(channel),
                    Notice::fault(detail),
                )));
                return;
            }
        };
        self.ask(
            Inquiry::save(
                grana_i18n::dialog::save_pixel_preset(self.language),
                suggested,
            )
            .filter(
                grana_i18n::dialog::filter_pixel_preset(self.language),
                &["toml"],
            ),
            move |session, path| {
                let Some(path) = path else {
                    return;
                };
                match preset.write(&path) {
                    Ok(()) => session
                        .notices
                        .say(Message::info(Notice::PixelClassifierExported(
                            path.display().to_string(),
                        ))),
                    Err(fault) => session.notices.say(Message::error(Notice::fault(fault))),
                }
            },
        );
    }

    pub(super) fn import_pixel_classifier(&mut self, channel: usize) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        self.ask(
            Inquiry::choose(grana_i18n::dialog::open_pixel_preset(self.language)).filter(
                grana_i18n::dialog::filter_pixel_preset(self.language),
                &["toml"],
            ),
            move |session, path| {
                let Some(path) = path else {
                    return;
                };
                let subject = session.channel_name(channel);
                let outcome = (|| -> Result<bool, Fault> {
                    let preset = PixelPreset::read(&path)?;
                    let spec = {
                        let scene = session
                            .document
                            .scene
                            .as_ref()
                            .ok_or(Fault::DatasetNotOpen)?;
                        let names = scene
                            .dataset
                            .channels()
                            .iter()
                            .map(|info| info.name().to_string())
                            .collect::<Vec<_>>();
                        let spec = preset.spec(&names, channel, scene.frame_count())?;
                        for feature in spec.channels() {
                            let info = scene
                                .dataset
                                .channels()
                                .get(*feature)
                                .ok_or(Fault::DerivedReadsDataset)?;
                            if info.indexed() || info.intensity().span() <= 0.0 {
                                return Err(Fault::PixelPreset {
                                    detail: format!(
                                        "the channel {} is not a scalar feature channel",
                                        info.name()
                                    ),
                                });
                            }
                        }
                        spec
                    };
                    let recording =
                        session.begin_change(Edit::targeted(Action::Derived, channel as u64));
                    let changed = session
                        .document
                        .scene
                        .as_mut()
                        .ok_or(Fault::DatasetNotOpen)?
                        .set_pixel_classifier(channel, spec)?;
                    if let Some(recording) = recording {
                        session.commit_edit(recording);
                    }
                    if changed {
                        session.touch();
                    }
                    Ok(changed)
                })();
                match outcome {
                    Ok(changed) => {
                        if changed {
                            session.relayout_channels();
                        }
                        session
                            .notices
                            .say(Message::info(Notice::PixelClassifierImported(
                                path.display().to_string(),
                            )));
                    }
                    Err(fault) => session.notices.say(Message::error(Notice::context(
                        What::Applying,
                        subject,
                        Notice::fault(fault),
                    ))),
                }
            },
        );
    }

    pub(super) fn install_pixel_model(
        &mut self,
        channel: usize,
        name: String,
        expected: &PixelClassifierSpec,
        model: PixelModel,
    ) -> bool {
        let Some(scene) = self.document.scene.as_mut() else {
            return false;
        };
        let current = match pixel_spec(scene, channel) {
            Ok(spec) => spec,
            Err(_) => return false,
        };
        if current.channels() != expected.channels()
            || current.sigma() != expected.sigma()
            || current.classes() != expected.classes()
            || current.target() != expected.target()
            || current.strokes() != expected.strokes()
        {
            self.notices
                .say(Message::info(Notice::DerivedChannelFinishedAfterChannels));
            return false;
        }
        let next = match current.with_model(Some(model.clone())) {
            Ok(next) => next,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    name,
                    Notice::fault(detail),
                )));
                return false;
            }
        };
        match scene.set_pixel_classifier(channel, next) {
            Ok(true) => {
                scene.select_channel(channel);
                self.relayout_channels();
                self.notices
                    .say(Message::info(Notice::PixelClassifierTrained {
                        features: model.mean().len(),
                        classes: model.weights().len(),
                        samples: model.samples(),
                        accuracy: model.accuracy(),
                    }));
                true
            }
            Ok(false) => false,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    name,
                    Notice::fault(detail),
                )));
                false
            }
        }
    }
}

fn pixel_spec(scene: &Scene, channel: usize) -> Result<PixelClassifierSpec, Fault> {
    let name = scene
        .dataset
        .channels()
        .get(channel)
        .map_or_else(String::new, |info| info.name().to_string());
    scene
        .derived()
        .get(
            channel
                .checked_sub(scene.base_channels())
                .ok_or(Fault::OperatorDerivedOnly)?,
        )
        .and_then(|entry| match entry.spec().operation() {
            Operation::PixelClassifier(spec) => Some(spec.clone()),
            _ => None,
        })
        .ok_or(Fault::OperatorKind { name })
}
