use super::*;
use grana_i18n::notice::Notice;
use grana_i18n::what::What;
use grana_optics::Psf;
use grana_scene::RestoreSpec;

impl Session {
    pub(super) fn export_psf(&mut self, channel: usize) {
        let prepared = (|| -> Result<(Psf, String), Fault> {
            let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
            let entry = channel
                .checked_sub(scene.base_channels())
                .and_then(|index| scene.derived().get(index))
                .ok_or(Fault::OperatorDerivedOnly)?;
            let restore = entry.spec().restore().ok_or_else(|| Fault::OperatorKind {
                name: entry.spec().name().to_string(),
            })?;
            let name = crate::slug(entry.spec().name());
            Ok((restore.psf().clone(), format!("{name}-psf.toml")))
        })();
        let (psf, suggested) = match prepared {
            Ok(prepared) => prepared,
            Err(fault) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.channel_name(channel),
                    Notice::fault(fault),
                )));
                return;
            }
        };
        self.ask(
            Inquiry::save(grana_i18n::dialog::save_psf(self.language), suggested)
                .filter(grana_i18n::dialog::filter_psf(self.language), &["toml"]),
            move |session, path| {
                let Some(path) = path else {
                    return;
                };
                match write_psf(&path, &psf) {
                    Ok(()) => session.notices.say(Message::info(Notice::PsfExported(
                        path.display().to_string(),
                    ))),
                    Err(fault) => session.notices.say(Message::error(Notice::fault(fault))),
                }
            },
        );
    }

    pub(super) fn import_restore_psf(&mut self, channel: usize) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        self.ask(
            Inquiry::choose(grana_i18n::dialog::open_psf(self.language))
                .filter(grana_i18n::dialog::filter_psf(self.language), &["toml"]),
            move |session, path| {
                let Some(path) = path else {
                    return;
                };
                let subject = session.channel_name(channel);
                let outcome = (|| -> Result<bool, Fault> {
                    let psf = read_psf(&path)?;
                    let iterations = {
                        let scene = session
                            .document
                            .scene
                            .as_ref()
                            .ok_or(Fault::DatasetNotOpen)?;
                        let entry = channel
                            .checked_sub(scene.base_channels())
                            .and_then(|index| scene.derived().get(index))
                            .ok_or(Fault::OperatorDerivedOnly)?;
                        entry
                            .spec()
                            .restore()
                            .ok_or_else(|| Fault::OperatorKind {
                                name: entry.spec().name().to_string(),
                            })?
                            .iterations()
                    };
                    let recording =
                        session.begin_change(Edit::targeted(Action::Derived, channel as u64));
                    let changed = session
                        .document
                        .scene
                        .as_mut()
                        .ok_or(Fault::DatasetNotOpen)?
                        .set_restore(channel, psf, iterations)?;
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
                        session.notices.say(Message::info(Notice::PsfImported(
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

    pub(super) fn add_restore_from_psf(&mut self, source: usize) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        self.ask(
            Inquiry::choose(grana_i18n::dialog::open_psf(self.language))
                .filter(grana_i18n::dialog::filter_psf(self.language), &["toml"]),
            move |session, path| {
                let Some(path) = path else {
                    return;
                };
                let outcome = (|| -> Result<bool, Fault> {
                    let psf = read_psf(&path)?;
                    Ok(session.add_restore_channel(source, psf, RestoreSpec::DEFAULT_ITERATIONS))
                })();
                match outcome {
                    Ok(started) => {
                        if started {
                            session.notices.say(Message::info(Notice::PsfImported(
                                path.display().to_string(),
                            )));
                        }
                    }
                    Err(fault) => session.notices.say(Message::error(Notice::context(
                        What::Applying,
                        session.channel_name(source),
                        Notice::fault(fault),
                    ))),
                }
            },
        );
    }
}

fn read_psf(path: &Path) -> Result<Psf, Fault> {
    let text = std::fs::read_to_string(path).map_err(|error| Fault::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    Psf::from_toml(&text).map_err(Fault::external)
}

fn write_psf(path: &Path, psf: &Psf) -> Result<(), Fault> {
    let text = psf.to_toml().map_err(Fault::external)?;
    std::fs::write(path, text).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })
}
