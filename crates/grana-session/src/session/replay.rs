use super::*;
use grana_i18n::what::What;

use crate::task::Task;
use grana_i18n::notice::Notice;
use grana_pipeline::replay::{
    Env as ReplayEnv, Next as ReplayNext, Replay, ReplayError, Work as ReplayWork,
};

pub(super) struct CapturedProtocol {
    pub(super) revision: Revision,
    pub(super) protocol: Protocol,
}

pub(super) struct ReplayTask {
    pub(super) work: Arc<ReplayWork>,
    pub(super) job: Job,
    pub(super) task: Task<grana_pipeline::Event>,
    pub(super) fallback: Option<grana_scene::SetState>,
}

impl Session {
    pub(crate) fn set_protocol(&mut self, protocol: Protocol) {
        let snapshot = protocol.snapshot();
        self.batch_movies = snapshot.as_ref().is_some_and(SnapshotSpec::movies);
        self.batch_sequences = snapshot.as_ref().is_some_and(SnapshotSpec::sequences);
        self.protocol_text = Some(protocol.summary());
        self.captured = Some(CapturedProtocol {
            revision: self.revision,
            protocol: protocol.clone(),
        });
        self.protocol = Some(protocol);
        self.batch_sweep.clear();
        self.reset_batch_rows();
        self.batch_message = None;
    }

    pub fn replaying(&self) -> bool {
        self.replay.is_some()
    }

    pub(super) fn edit_protocol(
        &mut self,
        edit: impl FnOnce(Protocol) -> Result<Protocol, grana_protocol::ProtocolError>,
    ) {
        if self.batch_running {
            return;
        }
        let Some(protocol) = self.protocol.clone() else {
            return;
        };
        match edit(protocol) {
            Ok(protocol) => {
                self.protocol_text = Some(protocol.summary());
                self.captured = Some(CapturedProtocol {
                    revision: self.revision,
                    protocol: protocol.clone(),
                });
                self.protocol = Some(protocol);
                self.batch_message = None;
            }
            Err(error) => {
                self.batch_message = Some(Notice::fault(Fault::external(error.to_string())));
            }
        }
    }

    pub(super) fn set_workflow_step(&mut self, step: &str, enabled: bool) {
        let step = step.to_string();
        self.edit_protocol(|protocol| protocol.with_step_enabled(&step, enabled));
    }

    pub(super) fn set_workflow_parameter(&mut self, step: &str, parameter: &str, value: f64) {
        let step = step.to_string();
        let parameter = parameter.to_string();
        self.edit_protocol(|protocol| protocol.with_parameter(&step, &parameter, value));
    }

    pub fn capture_current_protocol(&mut self) -> Result<Protocol, Fault> {
        let protocol = self.protocol_of()?;
        self.set_protocol(protocol.clone());
        Ok(protocol)
    }

    pub(super) fn capture_protocol(&mut self) {
        match self.protocol_of() {
            Ok(protocol) => self.set_protocol(protocol),
            Err(fault) => self.batch_message = Some(Notice::fault(fault)),
        }
    }

    pub(super) fn captured_protocol(&mut self) -> Option<Protocol> {
        let revision = self.revision;
        if let Some(captured) = self.captured.as_ref()
            && captured.revision == revision
        {
            return Some(captured.protocol.clone());
        }
        match self.protocol_of() {
            Ok(protocol) => {
                self.captured = Some(CapturedProtocol {
                    revision,
                    protocol: protocol.clone(),
                });
                Some(protocol)
            }
            Err(fault) => {
                self.batch_message = Some(Notice::fault(fault));
                None
            }
        }
    }

    pub(super) fn protocol_of(&self) -> Result<Protocol, Fault> {
        let Some(scene) = self.document.scene.as_ref() else {
            return Err(Fault::DatasetBeforeCapture);
        };
        let time = scene.time();
        let protocol = self
            .document
            .current_view
            .as_ref()
            .map(|view| ViewSpec::of(view, time));
        let views = self
            .document
            .views
            .iter()
            .map(|named| {
                let presentation = grana_protocol::PresentationSpec::of(&named.presentation, scene)
                    .map_err(|error| Fault::external(error.to_string()))?;
                Ok(NamedViewSpec::of(
                    named.name.clone(),
                    ViewSpec::of(&named.view, named.time),
                    presentation,
                ))
            })
            .collect::<Result<Vec<_>, Fault>>()?;
        let protocol = Protocol::capture(
            scene,
            &self.document.measure,
            protocol,
            &self.document.animations,
            views,
            self.fingerprint,
            self.protocol.as_ref(),
        )
        .map_err(|error| Fault::external(error.to_string()))?
        .with_figure(self.document.figure.clone())
        .map_err(|error| Fault::external(error.to_string()))?;
        let protocol = match self.stitch_spec.clone() {
            Some(stitch) => protocol
                .with_stitch(stitch)
                .map_err(|error| Fault::external(error.to_string()))?,
            None => protocol,
        };
        protocol
            .with_snapshot_options(self.batch_movies, self.batch_sequences)
            .map_err(|error| Fault::external(error.to_string()))
    }

    pub(super) fn apply_protocol(&mut self) {
        let Some(protocol) = self.protocol.clone() else {
            self.notices
                .say(Message::error(Notice::CaptureOrLoadProtocolFirst));
            return;
        };
        if self.loading.is_some() {
            return;
        }
        if self.source.is_none() || self.document.scene.is_none() {
            self.notices
                .say(Message::error(Notice::OpenDatasetApplyingProtocol));
            return;
        }
        self.abort_recipe();
        let (draft, replay) = match self.staged_protocol(&protocol) {
            Ok(staged) => staged,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Replaying,
                    self.protocol_name(),
                    Notice::fault(detail),
                )));
                return;
            }
        };
        self.replace_document(draft);
        self.replay = Some(replay);
        self.drive_replay();
    }

    fn replace_document(&mut self, draft: Scene) {
        self.discard_analysis();
        self.tasks.clear();
        self.edits.clear();
        self.labels_queue.clear();
        self.labels_failed.clear();
        self.localization.clear();
        self.document.measure.reset();
        self.document.history.clear();
        if let Some(scene) = self.document.scene.as_mut() {
            *scene = draft;
        }
        self.document.mask_stamps.clear();
        self.mask_extents.clear();
        self.install_channels();
    }

    fn staged_protocol(&self, protocol: &Protocol) -> Result<(Scene, Replay), Fault> {
        let Some(live) = self.document.scene.as_ref() else {
            return Err(Fault::DatasetBeforeProtocol);
        };
        let mut draft = Scene::new(live.stored_dataset());
        draft.channels = live.channels.clone();
        draft.selected = live.selected;
        draft.shading = live.shading;
        draft.exposure = live.exposure;
        draft.region = live.region;
        draft.clip = live.clip;
        let replay = Replay::stage(protocol, &mut draft)?;
        Ok((draft, replay))
    }

    pub(super) fn drive_replay(&mut self) {
        loop {
            if self.replay_task.is_some() {
                return;
            }
            let Some(channels) = self.channels.clone() else {
                self.abort_recipe();
                self.notices.say(Message::error(Notice::DatasetOpening));
                return;
            };
            let store = self.store();
            let source = self.source.as_ref().map(Loader::source);
            let path = source
                .as_ref()
                .and_then(|source| source.path())
                .map(PathBuf::from);
            let group = self
                .source
                .as_ref()
                .and_then(Loader::group)
                .unwrap_or_else(|| "/".to_string());
            let env = ReplayEnv {
                channels: &channels,
                store: &store,
                workers: 0,
                memory: None,
                path: path.as_deref(),
                group: Some(group.as_str()),
            };
            let next = {
                let Some(scene) = self.document.scene.as_mut() else {
                    self.abort_recipe();
                    return;
                };
                let Some(replay) = self.replay.as_mut() else {
                    return;
                };
                replay.next(scene, &env)
            };
            match next {
                Ok(ReplayNext::Continue) => continue,
                Ok(ReplayNext::Drift) => {
                    self.realign();
                    continue;
                }
                Ok(ReplayNext::Register) => {
                    self.install_channels();
                    self.realign();
                    continue;
                }
                Ok(ReplayNext::Done) => {
                    self.abort_recipe();
                    return;
                }
                Ok(ReplayNext::Present) => {
                    self.present_recipe();
                    return;
                }
                Ok(ReplayNext::Work(work)) => {
                    self.start_replay_work(work);
                    return;
                }
                Err(error) => {
                    let notice = self.step_error_notice(error);
                    self.abort_recipe();
                    self.notices.say(Message::error(notice));
                    return;
                }
            }
        }
    }

    fn step_error_notice(&self, error: ReplayError) -> Notice {
        match error {
            ReplayError::Notice(notice) => notice,
            ReplayError::Fault(fault) => {
                Notice::context(What::Replaying, self.protocol_name(), Notice::fault(fault))
            }
        }
    }

    fn start_replay_work(&mut self, work: Arc<ReplayWork>) {
        let job = work.job();
        let fallback = if matches!(job, Job::Detect(_)) {
            job_set(job).and_then(|set| {
                self.document
                    .scene
                    .as_ref()
                    .and_then(|scene| scene.object_state(set))
            })
        } else {
            None
        };
        self.record_progress(job, 0, 0, 0);
        let task = crate::job::work_task(Arc::clone(&work));
        self.replay_task = Some(ReplayTask {
            work,
            job,
            task,
            fallback,
        });
    }

    pub(super) fn poll_replay(&mut self) -> bool {
        let Some(active) = self.replay_task.take() else {
            return false;
        };
        let mut repaint = false;
        let mut finished = false;
        let mut failure: Option<Fault> = None;
        let deadline = Instant::now() + DRAIN;
        while Instant::now() < deadline {
            match active.task.poll() {
                Poll::Event(Ok(grana_pipeline::Event::Progress { time, done, total })) => {
                    self.record_progress(active.job, time, done, total);
                    repaint = true;
                }
                Poll::Event(Ok(grana_pipeline::Event::Done)) => {
                    finished = true;
                    break;
                }
                Poll::Event(Ok(grana_pipeline::Event::Failed(fault))) => {
                    failure = Some(fault);
                    finished = true;
                    break;
                }
                Poll::Event(Ok(event)) => {
                    let applied = {
                        let Some(scene) = self.document.scene.as_mut() else {
                            failure = Some(Fault::DatasetNotOpen);
                            finished = true;
                            break;
                        };
                        active.work.apply(scene, event)
                    };
                    match applied {
                        Ok(applied) => {
                            let _ = self.note_applied(active.job, None, applied);
                        }
                        Err(fault) => {
                            failure = Some(fault);
                            finished = true;
                            break;
                        }
                    }
                    repaint = true;
                }
                Poll::Event(Err(fault)) => {
                    failure = Some(fault.describe("the protocol replay"));
                    finished = true;
                    break;
                }
                Poll::Empty => break,
                Poll::Closed => {
                    failure = Some(Fault::InternalFault {
                        subject: "the protocol replay".to_string(),
                        detail: "the worker stopped".to_string(),
                    });
                    finished = true;
                    break;
                }
            }
        }
        if !finished && failure.is_none() {
            self.replay_task = Some(active);
            return repaint;
        }
        let outcome = match failure {
            Some(fault) => Err(fault),
            None => Ok(()),
        };
        let completed = {
            let Some(scene) = self.document.scene.as_mut() else {
                self.replay = None;
                self.progress.retain(|progress| progress.job != active.job);
                return true;
            };
            let Some(replay) = self.replay.as_mut() else {
                return true;
            };
            replay.complete(scene, &active.work, outcome)
        };
        match completed {
            Ok(applied) => {
                self.progress.retain(|progress| progress.job != active.job);
                let _ = self.note_applied(active.job, None, applied);
                self.drive_replay();
            }
            Err(error) => {
                self.fail_replay(active, error);
            }
        }
        true
    }

    fn fail_replay(&mut self, active: ReplayTask, error: ReplayError) {
        let job = active.job;
        self.replay = None;
        self.progress.retain(|progress| progress.job != job);
        match error {
            ReplayError::Notice(notice) => {
                self.notices.say(Message::error(notice));
            }
            ReplayError::Fault(fault) => self.fail_work(job, fault, active.fallback),
        }
    }

    pub(super) fn present_recipe(&mut self) {
        let Some(replay) = self.replay.take() else {
            return;
        };
        let Some(protocol) = self.protocol.clone() else {
            return;
        };
        let protocol = match protocol.effective() {
            Ok(protocol) => protocol,
            Err(error) => {
                self.notices
                    .say(Message::error(Notice::fault(Fault::external(
                        error.to_string(),
                    ))));
                return;
            }
        };
        let protocol = &protocol;
        let frames = self
            .document
            .scene
            .as_ref()
            .map_or(1, |scene| scene.frame_count());
        if let Some(library) = protocol.animation_library() {
            self.document.animations = library.clamped(frames);
        } else if let Some(timeline) = protocol.view().and_then(ViewSpec::timeline) {
            self.document.animations = Animations::new(timeline.clamped(frames));
        }
        if let Some(view) = protocol.view() {
            if let Some(scene) = self.document.scene.as_mut() {
                let time = view.time().min(scene.frame_count().saturating_sub(1));
                scene.set_time(time);
                let reel = grana_volume::Reel::new(scene.frame_count(), time);
                self.feed.retain_live(|request| reel.live(request.time));
                if let Some(source) = self.source.as_ref() {
                    source.set_time(time);
                }
            }
            if let Some(export) = view.export() {
                self.document.export = export;
            }
            self.document.view = Some(ViewState {
                camera: view.camera(),
                timeline: self.document.animations.current().clone(),
                export: self.document.export,
            });
        }
        if !protocol.views().is_empty() {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            let views = protocol
                .views()
                .iter()
                .map(|named| {
                    let presentation = named
                        .presentation()
                        .presentation(scene)
                        .map_err(|error| error.to_string())?;
                    Ok(NamedView::new(
                        named.name().to_string(),
                        ViewState {
                            camera: named.view().camera(),
                            timeline: named
                                .view()
                                .timeline()
                                .unwrap_or_else(|| self.document.animations.current().clone()),
                            export: named.view().export().unwrap_or(self.document.export),
                        },
                        named.view().time(),
                        presentation,
                    ))
                })
                .collect::<Result<Vec<_>, String>>();
            match views {
                Ok(views) => self.document.views = views,
                Err(detail) => {
                    self.notices
                        .say(Message::error(Notice::fault(Fault::external(detail))));
                    return;
                }
            }
        }
        self.document.figure = protocol.figure().cloned().unwrap_or_default();
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        if let Err(fault) =
            protocol.present_measure(replay.sets(), &mut self.document.measure, scene)
        {
            self.notices.say(Message::error(Notice::fault(fault)));
            return;
        }
        if let Some(origin) = protocol.origin() {
            let drift = origin.verify(scene, self.fingerprint);
            if !drift.is_empty() {
                self.notices
                    .say(Message::info(Notice::ReplayDrift(drift.join("; "))));
            }
        }
    }

    pub(super) fn abort_recipe(&mut self) {
        if let Some(active) = self.replay_task.take() {
            self.progress.retain(|progress| progress.job != active.job);
        }
        self.replay = None;
    }

    pub(super) fn load_protocol(&mut self) {
        self.ask(
            Inquiry::choose(grana_i18n::dialog::open_protocol(self.language)).filter(
                grana_i18n::dialog::filter_protocol(self.language),
                &[grana_protocol::Protocol::EXTENSION],
            ),
            |session, path| {
                if let Some(path) = path {
                    session.read_protocol(path);
                }
            },
        );
    }

    fn read_protocol(&mut self, path: PathBuf) {
        match Protocol::read(&path) {
            Ok(protocol) => self.set_protocol(protocol),
            Err(error) => {
                self.batch_message = Some(Notice::fault(Fault::external(error.to_string())))
            }
        }
    }

    pub(super) fn save_protocol(&mut self) {
        if self.captured_protocol().is_none() {
            return;
        }
        let suggested = format!(
            "{}-protocol.{}",
            crate::slug(
                self.document
                    .scene
                    .as_ref()
                    .map_or("grana", |scene| scene.dataset.name())
            ),
            grana_protocol::Protocol::EXTENSION
        );
        self.ask(
            Inquiry::save(grana_i18n::dialog::save_protocol(self.language), suggested).filter(
                grana_i18n::dialog::filter_protocol(self.language),
                &[grana_protocol::Protocol::EXTENSION],
            ),
            |session, path| {
                if let Some(path) = path {
                    session.write_protocol(path);
                }
            },
        );
    }

    fn write_protocol(&mut self, path: PathBuf) {
        let Some(protocol) = self.captured_protocol() else {
            return;
        };
        match protocol.write(&path) {
            Ok(()) => self.batch_message = None,
            Err(error) => {
                self.batch_message = Some(Notice::fault(Fault::external(error.to_string())))
            }
        }
    }
}

fn job_set(job: Job) -> Option<ObjectSetId> {
    match job {
        Job::Detect(set)
        | Job::Import(set)
        | Job::Recut(set)
        | Job::Track(set)
        | Job::Edit(set)
        | Job::Label(set)
        | Job::ObjectColoc(set)
        | Job::DistanceProfile(set)
        | Job::Localizations(set)
        | Job::Clusters(set) => Some(set),
        Job::Relation { source, .. } => Some(source),
        Job::Coloc | Job::Drift | Job::Register | Job::Calibrate => None,
    }
}
