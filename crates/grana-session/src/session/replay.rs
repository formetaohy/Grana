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
        | Job::Localizations(set)
        | Job::Clusters(set) => Some(set),
        Job::Relation { source, .. } => Some(source),
        Job::Coloc | Job::Drift | Job::Register | Job::Calibrate => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{
        collection as write_collection_fixture, zarr as write_fixture,
        zarr_frames as write_fixture_frames,
    };
    use grana_pipeline::{Batch, BatchEvent, Outcome, Plan, discover};
    use std::sync::Arc;

    fn until(session: &mut Session, done: impl Fn(&Session) -> bool, what: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while !done(session) {
            assert!(
                std::time::Instant::now() < deadline,
                "the session never reached {what}"
            );
            session.poll();
            session.sync_measure();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        session.poll();
        session.sync_measure();
    }

    fn open(path: &Path) -> Session {
        let mut session = Session::new();
        session.execute(Command::OpenPath(path.to_path_buf()));
        until(
            &mut session,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the fixture dataset",
        );
        session
    }

    fn captured_protocol(image: &Path) -> (Protocol, String) {
        let mut builder = open(image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its spots",
        );
        builder.execute(Command::AddRelation {
            source: spots,
            target: spots,
            shift: 1,
        });
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(spots)
                            .and_then(|object| object.relation(spots, 1))
                            .is_some_and(|relation| relation.computed() > 0)
                    })
            },
            "the builder relates its spots",
        );
        let existing = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .map(|object| object.id())
            .collect::<Vec<_>>();
        builder.execute(Command::DuplicateObject(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .is_some_and(|scene| scene.objects.iter().count() > existing.len())
            },
            "the builder copies its spots",
        );
        let copied = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .map(|object| object.id())
            .find(|id| !existing.contains(id))
            .expect("the copied set exists");
        let existing = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .map(|object| object.id())
            .collect::<Vec<_>>();
        builder.execute(Command::DuplicateObject(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .is_some_and(|scene| scene.objects.iter().count() > existing.len())
            },
            "the builder copies a second time",
        );
        let second = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .map(|object| object.id())
            .find(|id| !existing.contains(id))
            .expect("the second copy exists");
        builder.execute(Command::MergeObjects {
            source: second,
            target: copied,
        });
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .is_some_and(|scene| scene.objects.get(second).is_none())
            },
            "the builder merges its copies",
        );
        let mut registry = grana_plugin_host::Registry::default();
        registry.register(
            grana_plugin_reference::reference_manifest(),
            grana_plugin_reference::reference_wasm().to_vec(),
        );
        let _ = grana_plugin_api::install(Arc::new(registry));
        let pinned = grana_plugin_api::Pinned::new(
            "reference",
            grana_plugin_api::Digest::of(grana_plugin_reference::reference_wasm()),
        );
        let existing = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .map(|object| object.id())
            .collect::<Vec<_>>();
        builder.execute(Command::ApplyPluginTransform {
            set: spots,
            pinned,
            params: vec![1.0, 0.0, 0.0, 1.5, 2.0],
        });
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .is_some_and(|scene| scene.objects.iter().count() > existing.len())
            },
            "the builder transforms its spots",
        );
        builder.execute(Command::SetColocPair(grana_measure::ColocPair::new(0, 1)));
        builder.execute(Command::ComputeColoc);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .is_some_and(|scene| !scene.coloc.results().is_empty())
            },
            "the builder colocalizes its channels",
        );
        builder.execute(Command::ComputeObjectColoc(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(spots)
                            .is_some_and(|object| object.object_coloc().is_some())
                    })
            },
            "the builder colocalizes its objects",
        );
        builder.execute(Command::SetMeasureSet(Some(spots)));
        builder.execute(Command::SetMeasureGroup(grana_measure::Group::Object));
        until(
            &mut builder,
            |session| session.measure().table().is_some(),
            "the builder measures its spots",
        );
        let names = builder
            .scene()
            .expect("the builder holds a scene")
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>();
        let keys = grana_measure::channel_keys(&names);
        let key = grana_measure::Measurement::Contrast.key(&keys);
        let column = builder
            .measure()
            .table()
            .expect("the builder holds a measure table")
            .column(&key)
            .expect("the contrast column exists");
        builder.execute(Command::AddFilter);
        builder.execute(Command::SetFilter {
            index: 0,
            filter: grana_measure::Filter::new(column, i32::MIN as f64, i32::MAX as f64),
        });
        let before = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .count();
        builder.execute(Command::ExtractFiltered);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .is_some_and(|scene| scene.objects.iter().count() > before)
            },
            "the builder filters its spots",
        );
        builder.execute(Command::SetMeasureSet(None));
        builder.export_labels(spots);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(spots)
                            .is_some_and(|object| object.label_export().is_some())
                    })
            },
            "the builder exports its labels",
        );
        builder.execute(Command::CaptureProtocol);
        let captured = builder
            .protocol()
            .expect("the builder captures its protocol")
            .clone();
        let text = captured
            .to_toml()
            .expect("the captured protocol serializes");
        let mut value: toml::Value = toml::from_str(&text).expect("the captured protocol parses");
        value
            .as_table_mut()
            .expect("a protocol is a toml table")
            .remove("snapshot");
        let protocol = Protocol::from_toml(
            &toml::to_string(&value).expect("the snapshot-free protocol serializes"),
        )
        .expect("the snapshot-free protocol validates");
        let key = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .get(spots)
            .expect("the builder spot set stays")
            .key()
            .as_str()
            .to_string();
        (protocol, key)
    }

    fn session_table_csv(scene: &Scene, spec: &grana_protocol::SetSpec) -> String {
        let set = scene
            .objects
            .iter()
            .find(|object| object.key().as_str() == spec.key())
            .unwrap_or_else(|| panic!("the replayed scene holds the set {}", spec.key()));
        let table = scene
            .table(set.id(), spec.group(), spec.aggregate())
            .expect("the replayed set measures");
        let columns = match spec.measure() {
            Some(measure) => {
                let resolved = measure
                    .resolve(&table)
                    .expect("the replayed measure resolves");
                (0..table.columns().len())
                    .filter(|column| resolved.shown.contains(column))
                    .collect::<Vec<_>>()
            }
            None => (0..table.columns().len()).collect(),
        };
        let mut writer = Vec::new();
        table
            .write_csv(&mut writer, &columns, &mut |_, _| {})
            .expect("the table writes its csv");
        String::from_utf8(writer).expect("the csv is utf8")
    }

    #[test]
    fn batch_and_interactive_replay_agree() {
        let image = write_fixture("agreement");
        let (protocol, spots_key) = captured_protocol(&image);
        let text = protocol
            .to_toml()
            .expect("the captured protocol serializes");
        let protocol = Protocol::from_toml(&text).expect("the captured protocol round-trips");
        let output = image
            .parent()
            .expect("the fixture has a parent")
            .join("batch-output");
        let _ = std::fs::remove_dir_all(&output);
        let datasets = discover(&image, protocol.stitch()).expect("the dataset is discovered");
        assert_eq!(datasets.len(), 1, "the fixture holds one dataset");
        let folder = output.join(datasets[0].folder());
        let batch = Batch::start(Plan {
            protocol: protocol.clone(),
            datasets,
            output: output.clone(),
            jobs: 1,
            project: false,
            channels: false,
            capture: None,
            clock: grana_pipeline::Clock::fixed("2026-01-02T03:04:05Z"),
        });
        let mut outcome = None;
        while let Some(event) = batch.wait() {
            match event {
                BatchEvent::Failed(fault) => panic!("the batch failed: {fault}"),
                BatchEvent::Dataset { outcome: held, .. } => outcome = Some(held),
                BatchEvent::Done { .. } => break,
                _ => {}
            }
        }
        match outcome {
            Some(Outcome::Complete {
                objects, detail, ..
            }) => {
                assert!(objects > 0, "the batch measures objects: {detail}");
            }
            Some(Outcome::Failed { detail }) => panic!("the batch dataset failed: {detail}"),
            None => panic!("the batch reported no dataset"),
        }
        let metadata: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output.join("ro-crate-metadata.json"))
                .expect("the batch crate metadata reads"),
        )
        .expect("the batch crate metadata parses");
        let root = metadata["@graph"]
            .as_array()
            .expect("the batch crate holds a graph")
            .iter()
            .find(|entry| entry["@id"] == "./")
            .expect("the batch crate names its root dataset");
        assert_eq!(
            root["datePublished"], "2026-01-02T03:04:05Z",
            "the batch crate records the injected clock"
        );

        let mut session = open(&image);
        session.set_protocol(protocol.clone());
        session.execute(Command::ApplyProtocol);
        until(
            &mut session,
            |session| !session.replaying() && !session.running(),
            "the interactive replay",
        );
        let scene = session.scene().expect("the replayed session holds a scene");
        for spec in protocol.sets() {
            let batch_csv = std::fs::read_to_string(folder.join(format!(
                "{}-{}.csv",
                spec.key(),
                spec.group().key()
            )))
            .unwrap_or_else(|error| panic!("the batch table of {} reads: {error}", spec.key()));
            let session_csv = session_table_csv(scene, spec);
            assert_eq!(
                session_csv,
                batch_csv,
                "the interactive replay measures {} like the batch",
                spec.name()
            );
        }
        let source = scene
            .objects
            .iter()
            .find(|object| object.key().as_str() == spots_key)
            .unwrap_or_else(|| panic!("the source set {spots_key} exists"));
        let held = source
            .relation(source.id(), 1)
            .expect("the replayed relation is computed");
        assert!(
            held.computed() > 0,
            "the replayed relation computed its frames"
        );
        let mut export = grana_measure::PairExport::new(
            scene.dataset.frame_interval(),
            source.key().as_str(),
            source.key().as_str(),
        );
        for (time, frame) in held.frames() {
            export.push(time, frame);
        }
        let file =
            grana_measure::PairExport::file_name(source.key().as_str(), source.key().as_str(), 1);
        let batch_csv = std::fs::read_to_string(folder.join(&file))
            .unwrap_or_else(|error| panic!("the batch relation {file} reads: {error}"));
        assert_eq!(
            export.text(),
            batch_csv,
            "the interactive replay relates {spots_key} to itself like the batch"
        );
        let result: toml::Value = toml::from_str(
            &std::fs::read_to_string(folder.join("result.toml"))
                .expect("the batch result record reads"),
        )
        .expect("the batch result record parses");
        let labels = result
            .get("labels")
            .and_then(toml::Value::as_array)
            .expect("the batch record lists its labels");
        let spots = scene
            .objects
            .iter()
            .find(|object| object.key().as_str() == spots_key)
            .expect("the replayed spot set exists");
        let exported = spots.label_export().expect("the replay exports labels");
        assert!(
            labels.iter().any(|entry| {
                entry.get("path").and_then(toml::Value::as_str) == Some(exported.path())
            }),
            "the batch writes the label image the interactive replay exports"
        );
        if let Some(spec) = protocol.coloc() {
            for pair in spec.pairs() {
                let pair = grana_measure::ColocPair::new(
                    scene
                        .dataset
                        .channels()
                        .iter()
                        .position(|channel| channel.name() == pair.a())
                        .expect("the first channel exists"),
                    scene
                        .dataset
                        .channels()
                        .iter()
                        .position(|channel| channel.name() == pair.b())
                        .expect("the second channel exists"),
                );
                let result = scene
                    .coloc
                    .results()
                    .iter()
                    .find(|result| result.pair() == pair)
                    .expect("the replayed colocalization is present");
                let file = format!(
                    "coloc-{}-{}.csv",
                    grana_scene::slug(scene.dataset.channels()[pair.a()].name()),
                    grana_scene::slug(scene.dataset.channels()[pair.b()].name())
                );
                let batch_csv =
                    std::fs::read_to_string(folder.join(&file)).unwrap_or_else(|error| {
                        panic!("the batch colocalization {file} reads: {error}")
                    });
                assert_eq!(
                    result.series().csv(result.thresholds()),
                    batch_csv,
                    "the interactive replay colocalizes like the batch"
                );
            }
        }
        let _ = std::fs::remove_dir_all(image.parent().expect("the fixture has a parent"));
    }

    #[test]
    fn statistics_columns_export_like_batch_and_persist() {
        let image = write_fixture("column-export");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its spots",
        );
        let key = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .get(spots)
            .expect("the spot set stays")
            .key()
            .as_str()
            .to_string();
        builder.execute(Command::SetMeasureSet(Some(spots)));
        until(
            &mut builder,
            |session| session.measure().table().is_some(),
            "the spots table",
        );
        let total = builder
            .measure()
            .table()
            .expect("the builder measures its spots")
            .columns()
            .len();
        let mut selected = vec![0, total / 2, total - 1];
        selected.sort_unstable();
        selected.dedup();
        assert!(total >= 4 && selected.len() >= 3);
        builder.execute(Command::ShowAllColumns);
        for index in 0..total {
            builder.execute(Command::SetColumnVisible {
                index,
                visible: selected.contains(&index),
            });
        }
        let header = {
            let table = builder
                .measure()
                .table()
                .expect("the builder measures its spots");
            let mut writer = Vec::new();
            table
                .write_csv_rows(&mut writer, &[], &selected, &mut |_, _| {})
                .expect("the selected headers write");
            String::from_utf8(writer).expect("the headers are utf8")
        };
        let world = builder
            .scene()
            .expect("the builder holds a scene")
            .dataset
            .world_size();
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(world, 1.0);
        let view = grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(24, 2.0),
            export: grana_project::Export::new(64, 64, false),
        };
        builder.observe_view(view.clone());
        until(
            &mut builder,
            |session| session.fingerprint.is_some(),
            "the builder fingerprint",
        );
        let project_path = root.join("columns.grana");
        builder.save_project(project_path.clone(), view);
        until(
            &mut builder,
            |session| session.project() == Some(project_path.as_path()),
            "the column project save",
        );
        let cancel = grana_sync::Cancel::new();
        let store = grana_store::SpillStore::temporary(64 << 20).expect("the spill store opens");
        let saved = grana_project::Project::read(&project_path, store, &cancel, &mut |_, _| {})
            .expect("the column project reads");
        let persisted = saved
            .measure
            .columns
            .iter()
            .enumerate()
            .filter_map(|(index, (_, visible))| (*visible).then_some(index))
            .collect::<Vec<_>>();
        assert_eq!(
            persisted, selected,
            "the project keeps the selected statistics columns"
        );
        builder.execute(Command::SetMeasureScope(grana_measure::Scope::Current));
        builder.execute(Command::SetTime(1));
        builder.execute(Command::CaptureProtocol);
        let protocol = builder
            .protocol()
            .unwrap_or_else(|| {
                panic!(
                    "the builder captures its protocol: {:?}",
                    builder
                        .batch_message
                        .as_ref()
                        .map(|notice| notice.text(grana_i18n::Language::English))
                )
            })
            .clone();
        let protocol = snapshot_free(&protocol);
        let spec = protocol
            .sets()
            .iter()
            .find(|spec| spec.key() == key)
            .expect("the captured protocol holds the measured set");
        assert!(
            spec.measure().is_some(),
            "the captured protocol keeps the statistics selection"
        );
        let output = root.join("batch-columns");
        let folder = run_batch_protocol(&protocol, &image, &output, None);
        let batch_csv = std::fs::read(folder.join(format!("{key}-objects.csv")))
            .expect("the batch statistics read");
        let batch_text = String::from_utf8(batch_csv.clone()).expect("the batch csv is utf8");
        assert!(
            batch_text.starts_with(&header),
            "the batch exports only the selected headers {header:?}: {batch_text}"
        );
        assert!(
            batch_text.lines().count() > 1,
            "the batch statistics hold measured rows"
        );
        let mut session = open(&image);
        session.set_protocol(protocol);
        session.execute(Command::ApplyProtocol);
        until(
            &mut session,
            |session| !session.replaying() && !session.running(),
            "the column replay",
        );
        let restored = session
            .measure()
            .visible()
            .iter()
            .enumerate()
            .filter_map(|(index, visible)| (*visible).then_some(index))
            .collect::<Vec<_>>();
        assert_eq!(
            restored, selected,
            "the replay restores the selected statistics columns"
        );
        session.execute(Command::ExportMeasure);
        let inquiry = session
            .take_inquiry()
            .expect("the statistics export asks where to save");
        assert!(matches!(inquiry.mode(), crate::InquiryKind::Save { .. }));
        let interactive_csv = root.join("interactive-columns.csv");
        session.answer_inquiry(Some(interactive_csv.clone()));
        until(
            &mut session,
            |session| !session.writing() && interactive_csv.is_file(),
            "the interactive statistics export",
        );
        let interactive = std::fs::read(&interactive_csv).expect("the interactive statistics read");
        assert_eq!(
            interactive, batch_csv,
            "the interactive and batch exports match byte for byte on the selected columns"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn label_archive_matches_dataset_labels_and_moves_portably() {
        let image = write_fixture("label-archive");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its spots",
        );
        builder.export_labels(spots);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(spots)
                            .is_some_and(|object| object.label_export().is_some())
                    })
            },
            "the builder writes its dataset labels",
        );
        builder.execute(Command::ExportLabelArchive(spots));
        let inquiry = builder
            .take_inquiry()
            .expect("the label archive export asks where to save");
        assert!(matches!(inquiry.mode(), crate::InquiryKind::Save { .. }));
        let archive = root.join("spots.granalabels");
        builder.answer_inquiry(Some(archive.clone()));
        until(
            &mut builder,
            |session| !session.writing() && archive.join("zarr.json").is_file(),
            "the label archive export",
        );
        let scene = builder.scene().expect("the builder holds a scene");
        let frames = scene.frame_count();
        let levels = scene.dataset.stored_levels();
        let exported =
            grana_format::zarr::read_label_archive(&archive).expect("the label archive reads");
        assert_eq!(exported.images().len(), 1);
        let archived = &exported.images()[0];
        assert_eq!(archived.frames(), frames);
        assert_eq!(archived.level_count(), levels);
        let dataset = grana_format::zarr::Image::open(&image).expect("the source image opens");
        let labels = dataset.labels().expect("the source label images read");
        let written = labels
            .images()
            .iter()
            .find(|label| label.name() == archived.name())
            .expect("the source dataset holds the exported label image");
        assert_eq!(archived.frames(), written.frames());
        assert_eq!(archived.level_count(), written.level_count());
        for level in 0..levels {
            let geometry = archived
                .level(level)
                .expect("the archive describes every level");
            assert_eq!(
                geometry.extent(),
                written
                    .level(level)
                    .expect("the source describes every level")
                    .extent()
            );
            for time in 0..frames {
                let extent = geometry.extent();
                let ranges = [0..extent.x(), 0..extent.y(), 0..extent.z()];
                let values = archived
                    .read(time, level, &ranges, [0; 3])
                    .expect("the archived label voxels read");
                let expected = written
                    .read(time, level, &ranges, [0; 3])
                    .expect("the source label voxels read");
                assert_eq!(
                    values, expected,
                    "the archived label voxels match the dataset label image at frame {time} level {level}"
                );
            }
        }
        let first = {
            let geometry = archived
                .level(0)
                .expect("the archive describes its first level");
            let extent = geometry.extent();
            let ranges = [0..extent.x(), 0..extent.y(), 0..extent.z()];
            archived
                .read(0, 0, &ranges, [0; 3])
                .expect("the original label voxels read")
        };
        let moved = root.join("moved.granalabels");
        std::fs::rename(&archive, &moved).expect("the label archive moves");
        let relocated =
            grana_format::zarr::read_label_archive(&moved).expect("the moved label archive reads");
        assert_eq!(relocated.images().len(), 1);
        assert_eq!(relocated.images()[0].frames(), frames);
        assert_eq!(relocated.images()[0].name(), archived.name());
        let geometry = relocated.images()[0]
            .level(0)
            .expect("the moved archive describes its first level");
        let extent = geometry.extent();
        let ranges = [0..extent.x(), 0..extent.y(), 0..extent.z()];
        assert_eq!(
            relocated.images()[0]
                .read(0, 0, &ranges, [0; 3])
                .expect("the moved label voxels read"),
            first,
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn batch_and_interactive_localization_replay_agree() {
        let image = write_fixture("localization");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let locs = root.join("locs.h5");
        let metadata = grana_format::readout::localization::Metadata::new(
            2,
            64,
            64,
            1000.0,
            true,
            [-16.0, -16.0, -4.0],
        );
        let mut table = grana_format::readout::localization::Table::new(&locs, metadata)
            .expect("the localization table opens");
        for frame in 0..2u32 {
            for (group, position) in [(-4.0f32, -4.0f32), (4.0, 4.0)].into_iter().enumerate() {
                table
                    .push(
                        frame,
                        [position.0 + frame as f32 * 0.2, position.1, 0.0],
                        [0.15, 0.15, 0.2],
                        0.9,
                        Some(group as u32),
                    )
                    .expect("the localization row fits");
            }
        }
        table.write().expect("the localization table writes");
        let mut builder = open(&image);
        assert!(builder.import_localizations(&locs), "the table imports");
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .iter()
                            .any(|object| object.localization().is_some() && object.detected() > 0)
                    })
            },
            "the builder imports its localizations",
        );
        let set = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .find(|object| object.localization().is_some())
            .expect("the localized set exists")
            .id();
        builder.execute(Command::SetLocalizationClusters {
            set,
            clusters: grana_object::ClusterSpec::new(0.3, 1, 2),
        });
        builder.execute(Command::ClusterLocalizations(set));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(set)
                            .and_then(|object| object.localization())
                            .is_some_and(|source| source.clustered())
                    })
            },
            "the builder clusters its localizations",
        );
        builder.execute(Command::AnalyzeLocalizations(set));
        until(
            &mut builder,
            |session| !session.running() && session.localizations().report(set).is_some(),
            "the builder renders its localization report",
        );
        let locs2 = root.join("locs2.h5");
        let mut table = grana_format::readout::localization::Table::new(
            &locs2,
            grana_format::readout::localization::Metadata::new(
                2,
                64,
                64,
                1000.0,
                true,
                [-16.0, -16.0, -4.0],
            ),
        )
        .expect("the second localization table opens");
        for frame in 0..2u32 {
            for (group, position) in [(-2.0f32, 2.0f32), (2.0, -2.0)].into_iter().enumerate() {
                table
                    .push(
                        frame,
                        [position.0 + frame as f32 * 0.1, position.1, 0.0],
                        [0.15, 0.15, 0.2],
                        0.8,
                        Some(group as u32),
                    )
                    .expect("the second localization row fits");
            }
        }
        table.write().expect("the second localization table writes");
        assert!(
            builder.import_localizations(&locs2),
            "the second table imports"
        );
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .iter()
                            .filter(|object| {
                                object.localization().is_some() && object.detected() > 0
                            })
                            .count()
                            == 2
                    })
            },
            "the builder imports its second localization set",
        );
        let second = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .find(|object| object.localization().is_some() && object.id() != set)
            .expect("the second localized set exists")
            .id();
        builder.execute(Command::AnalyzeLocalizations(second));
        until(
            &mut builder,
            |session| !session.running() && session.localizations().report(second).is_some(),
            "the builder renders its second localization report",
        );
        builder.execute(Command::CaptureProtocol);
        let captured = builder
            .protocol()
            .expect("the builder captures its protocol")
            .clone();
        let text = captured
            .to_toml()
            .expect("the captured protocol serializes");
        let mut value: toml::Value = toml::from_str(&text).expect("the captured protocol parses");
        let table = value.as_table_mut().expect("a protocol is a toml table");
        table.remove("snapshot");
        let localized = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .filter(|object| object.localization().is_some())
            .map(|object| object.key().as_str().to_string())
            .collect::<Vec<_>>();
        assert_eq!(localized.len(), 2, "two localized sets compose");
        let mut composition = toml::Table::new();
        composition.insert(
            "sets".to_string(),
            toml::Value::Array(localized.iter().cloned().map(toml::Value::String).collect()),
        );
        table.insert("composition".to_string(), toml::Value::Table(composition));
        let protocol = Protocol::from_toml(
            &toml::to_string(&value).expect("the snapshot-free protocol serializes"),
        )
        .expect("the snapshot-free protocol validates");
        let key = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .get(set)
            .expect("the localized set stays")
            .key()
            .as_str()
            .to_string();

        let output = root.join("batch-output");
        let _ = std::fs::remove_dir_all(&output);
        let datasets = discover(&image, protocol.stitch()).expect("the dataset is discovered");
        let folder = output.join(datasets[0].folder());
        let batch = Batch::start(Plan {
            protocol: protocol.clone(),
            datasets,
            output,
            jobs: 1,
            project: false,
            channels: false,
            capture: None,
            clock: grana_pipeline::Clock::fixed("2026-01-02T03:04:05Z"),
        });
        let mut outcome = None;
        while let Some(event) = batch.wait() {
            match event {
                BatchEvent::Failed(fault) => panic!("the batch failed: {fault}"),
                BatchEvent::Dataset { outcome: held, .. } => outcome = Some(held),
                BatchEvent::Done { .. } => break,
                _ => {}
            }
        }
        match outcome {
            Some(Outcome::Complete {
                objects, detail, ..
            }) => {
                assert!(objects > 0, "the batch measures localizations: {detail}");
            }
            Some(Outcome::Failed { detail }) => panic!("the batch dataset failed: {detail}"),
            None => panic!("the batch reported no dataset"),
        }
        assert!(
            folder.join(format!("{key}-superres.ome.tif")).is_file(),
            "the batch renders its super-resolution image"
        );

        let mut session = open(&image);
        session.set_protocol(protocol.clone());
        session.execute(Command::ApplyProtocol);
        until(
            &mut session,
            |session| !session.replaying() && !session.running(),
            "the interactive localization replay",
        );
        let scene = session.scene().expect("the replayed session holds a scene");
        let replayed = scene
            .objects
            .iter()
            .find(|object| object.key().as_str() == key)
            .expect("the replayed localized set exists");
        assert!(
            session.localizations().report(replayed.id()).is_some(),
            "the interactive replay renders its localization report"
        );
        let replayed_ids = scene
            .objects
            .iter()
            .filter(|object| object.localization().is_some())
            .map(|object| (object.key().as_str().to_string(), object.id()))
            .collect::<Vec<_>>();
        assert_eq!(
            replayed_ids.len(),
            2,
            "the replay renders both localized sets"
        );
        for (_, replayed) in &replayed_ids {
            assert!(
                session.localizations().report(*replayed).is_some(),
                "the interactive replay renders every localization report"
            );
        }
        let spec = protocol
            .sets()
            .iter()
            .find(|spec| spec.key() == key)
            .expect("the localized set spec exists");
        let batch_csv = std::fs::read_to_string(folder.join(format!(
            "{}-{}.csv",
            spec.key(),
            spec.group().key()
        )))
        .expect("the batch localization table reads");
        assert_eq!(
            session_table_csv(scene, spec),
            batch_csv,
            "the interactive replay measures the localizations like the batch"
        );
        for (index, (key, replayed)) in replayed_ids.iter().enumerate() {
            let path = root.join(format!("interactive-superres-{index}.ome.tif"));
            session
                .export_localization_image_to(*replayed, &path)
                .expect("the interactive super-resolution export starts");
            until(
                &mut session,
                |session| !session.writing() && path.is_file(),
                "the interactive super-resolution export",
            );
            let expected = std::fs::read(folder.join(format!("{key}-superres.ome.tif")))
                .expect("the batch super-resolution image reads");
            let actual =
                std::fs::read(&path).expect("the interactive super-resolution image reads");
            assert_eq!(
                actual, expected,
                "the interactive super-resolution image matches the batch byte for byte"
            );
        }
        let composite = root.join("interactive-composite.ome.tif");
        session
            .export_localization_composite_to(&composite)
            .expect("the interactive super-resolution composition starts");
        until(
            &mut session,
            |session| !session.writing() && composite.is_file(),
            "the interactive super-resolution composition",
        );
        assert_eq!(
            std::fs::read(&composite).expect("the interactive composition image reads"),
            std::fs::read(folder.join("composite-superres.ome.tif"))
                .expect("the batch composition image reads"),
            "the interactive super-resolution composition matches the batch byte for byte"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn run_batch_protocol(
        protocol: &Protocol,
        image: &Path,
        output: &Path,
        capture: Option<Arc<dyn grana_pipeline::Capture>>,
    ) -> PathBuf {
        run_batch_with(protocol, image, output, false, capture)
    }

    fn run_batch_with(
        protocol: &Protocol,
        image: &Path,
        output: &Path,
        project: bool,
        capture: Option<Arc<dyn grana_pipeline::Capture>>,
    ) -> PathBuf {
        let _ = std::fs::remove_dir_all(output);
        let datasets = discover(image, protocol.stitch()).expect("the dataset is discovered");
        assert_eq!(datasets.len(), 1, "the fixture holds one dataset");
        let folder = output.join(datasets[0].folder());
        let batch = Batch::start(Plan {
            protocol: protocol.clone(),
            datasets,
            output: output.to_path_buf(),
            jobs: 1,
            project,
            channels: false,
            capture,
            clock: grana_pipeline::Clock::fixed("2026-01-02T03:04:05Z"),
        });
        let mut outcome = None;
        let mut failure = None;
        while let Some(event) = batch.wait() {
            match event {
                BatchEvent::Failed(fault) => failure = Some(fault.to_string()),
                BatchEvent::Dataset { outcome: held, .. } => outcome = Some(held),
                BatchEvent::Done { .. } => break,
                _ => {}
            }
        }
        assert!(failure.is_none(), "the batch failed: {failure:?}");
        match outcome {
            Some(Outcome::Complete { objects, .. }) => {
                assert!(objects > 0, "the batch measured no object");
                folder
            }
            Some(Outcome::Failed { detail }) => panic!("the batch dataset failed: {detail}"),
            None => panic!("the batch reported no dataset"),
        }
    }

    fn replay_session(image: &Path, protocol: &Protocol) -> Session {
        let mut session = open(image);
        session.set_protocol(protocol.clone());
        session.execute(Command::ApplyProtocol);
        until(
            &mut session,
            |session| !session.replaying() && !session.running(),
            "the interactive replay",
        );
        session
    }

    fn snapshot_free(protocol: &Protocol) -> Protocol {
        let text = protocol
            .to_toml()
            .expect("the captured protocol serializes");
        let mut value: toml::Value = toml::from_str(&text).expect("the captured protocol parses");
        value
            .as_table_mut()
            .expect("a protocol is a toml table")
            .remove("snapshot");
        Protocol::from_toml(
            &toml::to_string(&value).expect("the snapshot-free protocol serializes"),
        )
        .expect("the snapshot-free protocol validates")
    }

    fn write_geff(path: &Path) {
        let lineage = grana_interop::Lineage::new(
            vec![
                grana_interop::Detection::new(0, 0, [2.0, 2.0, 2.0], [1.0; 3], 0.0),
                grana_interop::Detection::new(1, 0, [8.0, 8.0, 8.0], [1.0; 3], 0.0),
                grana_interop::Detection::new(2, 1, [3.0, 2.0, 2.0], [1.0; 3], 0.0),
            ],
            vec![grana_interop::Edge::new(0, 2)],
        )
        .expect("the lineage builds");
        let objects = grana_interop::Objects::new(
            grana_interop::Kind::Points,
            vec![grana_interop::Shape::Point; 3],
            Vec::new(),
            None,
            Vec::new(),
        );
        grana_interop::geff::write_objects(
            path,
            &lineage,
            &grana_interop::geff::Axes::new([1.0, 1.0, 1.0], 1.0),
            &objects,
        )
        .expect("the graph writes");
    }

    type CaptureCall = (
        [u32; 2],
        bool,
        grana_project::ViewState,
        u8,
        u32,
        grana_scene::Presentation,
    );

    struct RecordingCapture {
        calls: Arc<std::sync::Mutex<Vec<CaptureCall>>>,
    }

    impl grana_pipeline::Capture for RecordingCapture {
        fn open(&self) -> Result<(), Fault> {
            Ok(())
        }

        fn capture(
            &self,
            _channels: &grana_pipeline::Channels,
            scene: &Scene,
            request: &grana_pipeline::CaptureRequest,
            _cancel: &grana_sync::Cancel,
            path: &Path,
        ) -> Result<(), Fault> {
            let kind = match request.kind {
                grana_pipeline::CaptureKind::Still { .. } => 0,
                grana_pipeline::CaptureKind::Movie => 1,
                grana_pipeline::CaptureKind::Sequence => 2,
            };
            self.calls.lock().expect("the capture calls lock").push((
                request.size,
                request.transparent,
                request.view.clone(),
                kind,
                scene.time(),
                scene.presentation(),
            ));
            let raster =
                grana_raster::Raster::solid(request.size[0], request.size[1], [96, 160, 200, 255]);
            match kind {
                0 => grana_raster::write(path, &raster)
                    .map_err(|error| Fault::external(error.to_string())),
                1 => std::fs::write(path, b"grana-movie")
                    .map_err(|error| Fault::external(error.to_string())),
                2 => {
                    std::fs::create_dir_all(path)
                        .map_err(|error| Fault::external(error.to_string()))?;
                    grana_raster::write(&path.join("frame-0000.png"), &raster)
                        .map_err(|error| Fault::external(error.to_string()))
                }
                _ => unreachable!("a capture kind is a still, movie or sequence"),
            }
        }
    }

    #[test]
    fn multi_view_snapshot_replays_named_views() {
        let image = write_fixture("views");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its spots",
        );
        let world = builder
            .scene()
            .expect("the builder holds a scene")
            .dataset
            .world_size();
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(world, 1.0);
        builder.execute(Command::SetChannelOpacity {
            channel: 0,
            opacity: 0.25,
        });
        builder.execute(Command::SetChannelEnabled {
            channel: 1,
            enabled: false,
        });
        builder.execute(Command::SetChannelTint {
            channel: 0,
            tint: [0.2, 0.4, 0.8],
        });
        builder.execute(Command::SetExposure(1.5));
        builder.execute(Command::SetShading(grana_display::Shading {
            ambient: 0.2,
            diffuse: 0.6,
            shadows: 0.25,
            azimuth: 30.0,
            elevation: 20.0,
        }));
        builder.execute(Command::SetClip(grana_volume::Clip::new(
            glam::Vec3::Z,
            0.1,
        )));
        let first_presentation = builder
            .scene()
            .expect("the builder holds a scene")
            .presentation();
        let first = grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(24, 4.0),
            export: grana_project::Export::new(64, 64, false),
        };
        builder.observe_view(first);
        builder.execute(Command::SaveView);
        builder.execute(Command::SetTime(1));
        builder.execute(Command::SetChannelOpacity {
            channel: 0,
            opacity: 0.75,
        });
        builder.execute(Command::SetChannelEnabled {
            channel: 1,
            enabled: true,
        });
        builder.execute(Command::SetChannelTint {
            channel: 0,
            tint: [0.8, 0.4, 0.2],
        });
        builder.execute(Command::SetExposure(2.0));
        builder.execute(Command::SetShading(grana_display::Shading {
            ambient: 0.4,
            diffuse: 0.8,
            shadows: 0.1,
            azimuth: -20.0,
            elevation: 10.0,
        }));
        builder.execute(Command::SetClip(grana_volume::Clip::none()));
        let second_presentation = builder
            .scene()
            .expect("the builder holds a scene")
            .presentation();
        camera.orbit(glam::Vec2::new(0.4, -0.2));
        let second = grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(30, 2.0),
            export: grana_project::Export::new(128, 64, true),
        };
        builder.observe_view(second.clone());
        builder.execute(Command::SaveView);
        assert_eq!(builder.views().len(), 2, "the builder saved two views");
        assert_eq!(builder.views()[0].time, 0, "the first view keeps its frame");
        assert_eq!(
            builder.views()[1].time,
            1,
            "the second view keeps its frame"
        );
        assert_eq!(builder.views()[0].presentation, first_presentation);
        assert_eq!(builder.views()[1].presentation, second_presentation);
        let project_path = root.join("views.grana");
        until(
            &mut builder,
            |session| session.fingerprint.is_some(),
            "the builder fingerprint",
        );
        builder.save_project(project_path.clone(), second);
        until(
            &mut builder,
            |session| session.project() == Some(project_path.as_path()),
            "the view project save",
        );
        let cancel = grana_sync::Cancel::new();
        let store = grana_store::SpillStore::temporary(64 << 20).expect("the spill store opens");
        let saved = grana_project::Project::read(&project_path, store, &cancel, &mut |_, _| {})
            .expect("the view project reads");
        assert_eq!(
            saved.views,
            builder.views().to_vec(),
            "the project keeps every named view presentation"
        );
        builder.execute(Command::CaptureProtocol);
        let protocol = builder
            .protocol()
            .unwrap_or_else(|| {
                panic!(
                    "the builder captures its protocol: {:?}",
                    builder
                        .batch_message
                        .as_ref()
                        .map(|notice| notice.text(grana_i18n::Language::English))
                )
            })
            .clone();
        let snapshot = protocol
            .snapshot()
            .expect("the protocol carries a snapshot");
        assert_eq!(snapshot.views(), ["View 1", "View 2"]);
        assert_eq!(protocol.views()[0].view().time(), 0);
        assert_eq!(protocol.views()[1].view().time(), 1);
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let capture: Arc<dyn grana_pipeline::Capture> = Arc::new(RecordingCapture {
            calls: Arc::clone(&calls),
        });
        let output = root.join("batch-output");
        let folder = run_batch_protocol(&protocol, &image, &output, Some(capture));
        assert!(
            folder.join("snapshot-01-View-1.png").is_file(),
            "the batch captures the first named view"
        );
        assert!(
            folder.join("snapshot-02-View-2.png").is_file(),
            "the batch captures the second named view"
        );
        let calls = calls.lock().expect("the capture calls lock").clone();
        assert_eq!(calls.len(), 2, "the batch captures every named view once");
        for (call, spec) in calls.iter().zip(protocol.views()) {
            let view = spec.view();
            assert_eq!(call.0, snapshot.size_for(view.export()));
            assert_eq!(call.1, snapshot.transparent());
            assert_eq!(call.2.camera, view.camera());
            assert_eq!(call.2.export, view.export().expect("a view exports"));
            assert_eq!(
                call.2.timeline,
                view.timeline().expect("a view keeps a timeline")
            );
            assert_eq!(call.3, 0, "a named view captures a still image");
        }
        assert_eq!(calls[0].4, 0);
        assert_eq!(calls[0].5, first_presentation);
        assert_eq!(calls[1].4, 1);
        assert_eq!(calls[1].5, second_presentation);
        let pages: toml::Value = toml::from_str(
            &std::fs::read_to_string(folder.join("pages.toml")).expect("the pages record reads"),
        )
        .expect("the pages record parses");
        let pages = pages["pages"]
            .as_array()
            .expect("the pages record lists its pages");
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0]["image"].as_str(), Some("snapshot-01-View-1.png"));
        assert_eq!(pages[1]["image"].as_str(), Some("snapshot-02-View-2.png"));
        let pdf = std::fs::read(output.join("report.pdf")).expect("the batch report reads");
        assert!(
            pdf.starts_with(b"%PDF-"),
            "the batch report is a PDF document"
        );
        let metadata: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output.join("ro-crate-metadata.json"))
                .expect("the batch crate metadata reads"),
        )
        .expect("the batch crate metadata parses");
        let ids = metadata["@graph"]
            .as_array()
            .expect("the batch crate metadata holds a graph")
            .iter()
            .filter_map(|entry| entry["@id"].as_str())
            .collect::<Vec<_>>();
        let relative = folder
            .strip_prefix(&output)
            .expect("the dataset folder lies inside the run")
            .to_string_lossy()
            .replace('\\', "/");
        for part in [
            "report.pdf".to_string(),
            format!("{relative}/pages.toml"),
            format!("{relative}/snapshot-01-View-1.png"),
            format!("{relative}/snapshot-02-View-2.png"),
        ] {
            assert!(ids.contains(&part.as_str()), "the batch crate lists {part}");
        }
        let graph = metadata["@graph"]
            .as_array()
            .expect("the batch crate metadata holds a graph");
        for (part, path) in [
            ("report.pdf".to_string(), output.join("report.pdf")),
            (format!("{relative}/pages.toml"), folder.join("pages.toml")),
            (
                format!("{relative}/snapshot-01-View-1.png"),
                folder.join("snapshot-01-View-1.png"),
            ),
            (
                format!("{relative}/snapshot-02-View-2.png"),
                folder.join("snapshot-02-View-2.png"),
            ),
        ] {
            let entity = graph
                .iter()
                .find(|entry| entry["@id"].as_str() == Some(part.as_str()))
                .unwrap_or_else(|| panic!("the batch crate names {part}"));
            let digest = grana_file::digested(&path, &cancel, &|_| false)
                .expect("the batch artifact reads")
                .expect("the batch artifact finishes digesting");
            let sha = digest.content.hex();
            let size = digest.bytes.to_string();
            assert_eq!(
                entity["sha256"].as_str(),
                Some(sha.as_str()),
                "the batch crate hashes {part} like the file on disk"
            );
            assert_eq!(
                entity["contentSize"].as_str(),
                Some(size.as_str()),
                "the batch crate sizes {part} like the file on disk"
            );
        }
        let pdf_text = String::from_utf8_lossy(&pdf);
        assert!(
            pdf_text.matches("/Type /Page /Parent").count() >= 1,
            "the batch report PDF holds the recorded pages"
        );
        let mut session = replay_session(&image, &protocol);
        let views = session.views();
        assert_eq!(views.len(), protocol.views().len());
        for (named, spec) in views.iter().zip(protocol.views()) {
            assert_eq!(named.name, spec.name());
            assert_eq!(named.view.camera, spec.view().camera());
            assert_eq!(
                named.view.export,
                spec.view().export().expect("a view exports")
            );
            assert_eq!(
                named.view.timeline,
                spec.view().timeline().expect("a view keeps a timeline")
            );
            assert_eq!(named.time, spec.view().time());
        }
        assert_eq!(views[0].presentation, first_presentation);
        assert_eq!(views[1].presentation, second_presentation);
        let current = session
            .take_view()
            .expect("the replay restores the current view");
        let expected = protocol.view().expect("the protocol carries a view");
        assert_eq!(current.camera, expected.camera());
        assert_eq!(current.export, expected.export().expect("a view exports"));
        assert_eq!(
            current.timeline,
            expected.timeline().expect("a view keeps a timeline")
        );
        session.execute(Command::ApplyView(0));
        let scene = session.scene().expect("the replayed session holds a scene");
        assert_eq!(scene.time(), 0);
        assert_eq!(scene.presentation(), first_presentation);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn batch_snapshot_films_follow_protocol_toggles() {
        let image = write_fixture("batch-films");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its spots",
        );
        let world = builder
            .scene()
            .expect("the builder holds a scene")
            .dataset
            .world_size();
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(world, 1.0);
        let empty = grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(8, 0.25),
            export: grana_project::Export::new(64, 64, false),
        };
        builder.observe_view(empty);
        builder.execute(Command::SetBatchMovies(true));
        builder.execute(Command::CaptureProtocol);
        let protocol = builder
            .protocol()
            .unwrap_or_else(|| {
                panic!(
                    "a protocol films a view without keyframes: {:?}",
                    builder
                        .batch_message
                        .as_ref()
                        .map(|notice| notice.text(grana_i18n::Language::English))
                )
            })
            .clone();
        let snapshot = protocol
            .snapshot()
            .expect("the keyless protocol carries a snapshot");
        assert!(snapshot.movies());
        assert!(!snapshot.sequences());
        assert!(
            protocol
                .view()
                .and_then(|view| view.timeline())
                .is_some_and(|timeline| timeline.is_empty()),
            "the keyless snapshot keeps its empty timeline"
        );
        assert!(
            builder
                .batch()
                .is_some_and(|batch| batch.movies && !batch.sequences),
            "the batch keeps the movie toggle before a protocol exists"
        );
        let mut timeline = grana_animation::Timeline::new(8, 0.25);
        timeline.insert(grana_animation::Keyframe {
            at: 0.0,
            time: 0,
            camera: camera.state(),
            look: grana_animation::Look::empty(),
        });
        let mut orbited = grana_display::Camera::new(35.0);
        orbited.restore(camera.state());
        orbited.orbit(glam::Vec2::new(0.35, -0.15));
        timeline.insert(grana_animation::Keyframe {
            at: 0.25,
            time: 1,
            camera: orbited.state(),
            look: grana_animation::Look::empty(),
        });
        let keyed = grana_project::ViewState {
            camera: camera.state(),
            timeline: timeline.clone(),
            export: grana_project::Export::new(64, 64, false),
        };
        builder.observe_view(keyed.clone());
        builder.execute(Command::SaveView);
        builder.execute(Command::SetBatchSequences(true));
        builder.execute(Command::CaptureProtocol);
        let protocol = builder
            .protocol()
            .expect("the keyed protocol captures")
            .clone();
        let snapshot = protocol
            .snapshot()
            .expect("the protocol carries a snapshot");
        assert!(snapshot.movies());
        assert!(snapshot.sequences());
        assert_eq!(snapshot.views(), ["View 1"]);
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let capture: Arc<dyn grana_pipeline::Capture> = Arc::new(RecordingCapture {
            calls: Arc::clone(&calls),
        });
        let output = root.join("batch-films-output");
        let folder = run_batch_protocol(&protocol, &image, &output, Some(capture));
        let view = protocol.views()[0].view();
        let export = view.export().expect("a view exports");
        let stem = "-01-View-1";
        assert!(
            folder.join(format!("snapshot{stem}.png")).is_file(),
            "the batch captures the still of the named view"
        );
        assert!(
            folder.join(format!("movie{stem}.mp4")).is_file(),
            "the batch films the movie of the named view"
        );
        assert!(
            folder
                .join(format!("sequence{stem}/frame-0000.png"))
                .is_file(),
            "the batch writes the frame sequence of the named view"
        );
        let calls = calls.lock().expect("the capture calls lock").clone();
        assert_eq!(
            calls.len(),
            3,
            "the batch renders one still, movie and sequence per view"
        );
        assert_eq!(
            calls.iter().map(|call| call.3).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert_eq!(calls[0].0, snapshot.size_for(Some(export)));
        assert_eq!(calls[1].0, snapshot.film_size_for(Some(export)));
        assert_eq!(calls[2].0, snapshot.size_for(Some(export)));
        for call in &calls {
            assert_eq!(call.1, snapshot.transparent());
            assert_eq!(call.2.camera, view.camera());
            assert_eq!(call.2.export, export);
            assert_eq!(call.2.timeline, keyed.timeline);
        }
        builder.execute(Command::SetBatchMovies(false));
        let updated = builder
            .protocol()
            .expect("the protocol stays captured")
            .snapshot()
            .expect("the protocol keeps its snapshot");
        assert!(!updated.movies(), "turning movies off updates the protocol");
        assert!(
            updated.sequences(),
            "the sequence option stays in the protocol"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn share_package_collects_external_imports_and_protocol_links() {
        let image = write_fixture("share-imports");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let external = root.join("external-data");
        std::fs::create_dir_all(&external).expect("the external folder is created");
        let graph = external.join("tracks.geff");
        write_geff(&graph);
        let graph_text = graph.display().to_string();
        let locs = external.join("locs.h5");
        let metadata = grana_format::readout::localization::Metadata::new(
            2,
            64,
            64,
            1000.0,
            true,
            [-16.0, -16.0, -4.0],
        );
        let mut table = grana_format::readout::localization::Table::new(&locs, metadata)
            .expect("the localization table opens");
        for frame in 0..2u32 {
            for (group, position) in [(-4.0f32, -4.0f32), (4.0, 4.0)].into_iter().enumerate() {
                table
                    .push(
                        frame,
                        [position.0 + frame as f32 * 0.2, position.1, 0.0],
                        [0.15, 0.15, 0.2],
                        0.9,
                        Some(group as u32),
                    )
                    .expect("the localization row fits");
            }
        }
        table.write().expect("the localization table writes");
        let mut builder = open(&image);
        assert!(builder.import_tracks(&graph), "the graph imports");
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene.objects.iter().any(|object| {
                            object.provenance().file() == Some(graph_text.as_str())
                                && object.detected() > 0
                        })
                    })
            },
            "the builder imports its graph",
        );
        assert!(builder.import_localizations(&locs), "the table imports");
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .iter()
                            .filter(|object| {
                                object.localization().is_some() && object.detected() > 0
                            })
                            .count()
                            == 1
                    })
            },
            "the builder imports its localizations",
        );
        let scene = builder.scene().expect("the builder holds a scene");
        let name = scene.dataset.name().to_string();
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(scene.dataset.world_size(), 1.0);
        let view = grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(24, 4.0),
            export: grana_project::Export::new(64, 64, false),
        };
        builder.observe_view(view);
        until(
            &mut builder,
            |session| session.fingerprint.is_some(),
            "the builder fingerprint",
        );
        builder.execute(Command::CaptureProtocol);
        assert!(
            builder.protocol().is_some(),
            "the builder captures its protocol"
        );
        let parent = root.join("share");
        assert!(
            builder.package_into(parent.clone()),
            "the share package starts"
        );
        let project_root = parent.join(format!(
            "{}.{}",
            crate::slug(&name),
            grana_project::PACKAGE_EXTENSION
        ));
        until(
            &mut builder,
            |session| {
                !session.writing()
                    && project_root.join("analysis.grana").is_file()
                    && project_root.join("protocol.toml").is_file()
                    && project_root.join("report.html").is_file()
            },
            "the share package write",
        );
        let metadata: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(project_root.join("ro-crate-metadata.json"))
                .expect("the packaged crate metadata reads"),
        )
        .expect("the packaged crate metadata parses");
        let ids = metadata["@graph"]
            .as_array()
            .expect("the packaged crate holds a graph")
            .iter()
            .filter_map(|entry| entry["@id"].as_str())
            .collect::<Vec<_>>();
        assert!(
            ids.contains(&"imports"),
            "the packaged crate lists the collected imports"
        );
        let report = std::fs::read_to_string(project_root.join("report.html"))
            .expect("the share report reads");
        assert!(
            report.contains("imports"),
            "the share report lists the collected imports"
        );
        let cancel = grana_sync::Cancel::new();
        let store = grana_store::SpillStore::temporary(64 << 20).expect("the spill store opens");
        let packaged = grana_project::Project::read(
            &project_root.join("analysis.grana"),
            store,
            &cancel,
            &mut |_, _| {},
        )
        .expect("the packaged project reads");
        let mut recorded = packaged
            .scene
            .sets()
            .iter()
            .filter_map(|set| match set.provenance() {
                grana_scene::Provenance::Interop { file, .. } => Some(file.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        recorded.sort();
        assert_eq!(
            recorded,
            vec![
                "imports/locs.h5".to_string(),
                "imports/tracks.geff".to_string()
            ],
            "the share package records its external imports inside the package"
        );
        let digest = |path: &Path| {
            grana_file::digested(path, &cancel, &|_| false)
                .expect("the import digest")
                .expect("the import finishes digesting")
        };
        assert_eq!(
            digest(&project_root.join("imports/locs.h5")),
            digest(&locs),
            "the share package carries the localization table byte for byte"
        );
        assert_eq!(
            digest(&project_root.join("imports/tracks.geff")),
            digest(&graph),
            "the share package carries the track graph byte for byte"
        );
        let raw: toml::Value = toml::from_str(
            &std::fs::read_to_string(project_root.join("protocol.toml"))
                .expect("the packaged protocol reads"),
        )
        .expect("the packaged protocol parses");
        let mut links = raw["sets"]
            .as_array()
            .expect("the protocol lists its sets")
            .iter()
            .filter_map(|set| set["source"]["file"].as_str())
            .map(str::to_string)
            .collect::<Vec<_>>();
        links.sort();
        assert_eq!(
            links,
            vec![
                "imports/locs.h5".to_string(),
                "imports/tracks.geff".to_string()
            ],
            "the packaged protocol records its external links inside the package"
        );
        let mut expected = links
            .iter()
            .map(|file| project_root.join(file).to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        expected.sort();
        let protocol = Protocol::read(&project_root.join("protocol.toml"))
            .expect("the packaged protocol resolves");
        let mut resolved = protocol.external_files();
        resolved.sort();
        assert_eq!(
            resolved, expected,
            "reading the packaged protocol resolves its external links beside it"
        );
        for file in &resolved {
            assert!(Path::new(file).exists(), "{file} exists in the package");
        }
        let mut opened = Session::new();
        assert!(matches!(
            opened.begin_project(project_root.join("analysis.grana")),
            Transfer::Started
        ));
        until(
            &mut opened,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the packaged project",
        );
        let mut recovered = opened
            .scene()
            .expect("the packaged session holds a scene")
            .objects
            .iter()
            .filter_map(|set| match set.provenance() {
                grana_scene::Provenance::Interop { file, .. } => Some(file.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        recovered.sort();
        assert_eq!(
            recovered, expected,
            "opening the package resolves imported files inside the package"
        );
        drop(opened);
        let moved = root.join("moved-imports.granashare");
        std::fs::rename(&project_root, &moved).expect("the share package moves");
        let mut relocated = Session::new();
        assert!(matches!(
            relocated.begin_project(moved.join("analysis.grana")),
            Transfer::Started
        ));
        until(
            &mut relocated,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the moved packaged project",
        );
        let moved_expected = links
            .iter()
            .map(|file| moved.join(file).to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        let mut relocated_files = relocated
            .scene()
            .expect("the moved session holds a scene")
            .objects
            .iter()
            .filter_map(|set| match set.provenance() {
                grana_scene::Provenance::Interop { file, .. } => Some(file.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        relocated_files.sort();
        assert_eq!(
            relocated_files, moved_expected,
            "the moved package resolves its imports beside its project"
        );
        for file in &relocated_files {
            assert!(Path::new(file).exists(), "{file} exists after the move");
        }
        let moved_protocol =
            Protocol::read(&moved.join("protocol.toml")).expect("the moved protocol resolves");
        let mut moved_links = moved_protocol.external_files();
        moved_links.sort();
        let mut expected_moved_links = moved_expected.clone();
        expected_moved_links.sort();
        assert_eq!(
            moved_links, expected_moved_links,
            "the moved protocol resolves its links beside its file"
        );
        drop(relocated);
        let dataset = moved
            .join("data")
            .join(image.file_name().expect("the fixture names its zarr"));
        let mut replay = open(&dataset);
        replay.set_protocol(moved_protocol);
        replay.execute(Command::ApplyProtocol);
        until(
            &mut replay,
            |session| !session.replaying() && !session.running(),
            "the moved protocol replay",
        );
        assert_eq!(
            replay
                .scene()
                .expect("the replayed session holds a scene")
                .objects
                .iter()
                .filter(|object| {
                    matches!(object.provenance(), grana_scene::Provenance::Interop { .. })
                        && object.detected() > 0
                })
                .count(),
            2,
            "the moved package replays both external imports"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn surface_mask_and_external_import_replay_like_batch() {
        let image = write_fixture("surface-edits");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let graph = root.join("tracks.geff");
        write_geff(&graph);
        let graph_text = graph.display().to_string();
        let mut builder = open(&image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Surfaces));
        let surfaces = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .find(|object| object.kind() == grana_scene::ObjectKind::Surfaces)
            .expect("the builder adds a surface set")
            .id();
        builder.execute(Command::Detect(surfaces));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(surfaces))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its surfaces",
        );
        let produced = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .get(surfaces)
            .expect("the surface set stays")
            .frame_shared(0)
            .expect("the surface frame reads")
            .expect("the first surface frame exists");
        assert!(
            produced.object_count() >= 2,
            "the fixture holds two separate surfaces to merge"
        );
        let ids = produced.ids();
        let first = ids.get(0).expect("the first surface exists");
        let second = ids.get(1).expect("the second surface exists");
        let anchor = produced.anchors()[0];
        drop(produced);
        builder.execute(Command::MergeSurfaces {
            set: surfaces,
            time: 0,
            objects: vec![first, second],
        });
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene.objects.iter().any(|object| {
                            matches!(object.provenance(), grana_scene::Provenance::Edited { .. })
                                && object.detected() > 0
                        })
                    })
            },
            "the builder edits its surfaces",
        );
        builder.execute(Command::PaintMask {
            set: surfaces,
            frame: 0,
            anchor,
            tool: grana_object::MaskTool::Brush,
            mode: grana_object::MaskMode::Add,
            radius: 0.5,
            tolerance: 0.5,
            points: vec![anchor.position()],
        });
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene.objects.iter().any(|object| {
                            matches!(object.provenance(), grana_scene::Provenance::Masked { .. })
                                && object.detected() > 0
                        })
                    })
            },
            "the builder paints its mask",
        );
        assert!(builder.import_tracks(&graph), "the graph imports");
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene.objects.iter().any(|object| {
                            object.provenance().file() == Some(graph_text.as_str())
                                && object.detected() > 0
                        })
                    })
            },
            "the builder imports its graph",
        );
        let masked = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .find(|object| matches!(object.provenance(), grana_scene::Provenance::Masked { .. }))
            .expect("the masked set exists")
            .id();
        let edited = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .find(|object| matches!(object.provenance(), grana_scene::Provenance::Edited { .. }))
            .expect("the edited set exists")
            .id();
        let external = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .find(|object| object.provenance().file() == Some(graph_text.as_str()))
            .expect("the external set exists")
            .id();
        for set in [edited, masked, external] {
            builder.execute(Command::SetMeasureSet(Some(set)));
            until(
                &mut builder,
                |session| session.measure().table().is_some(),
                "the builder measures its replayed set",
            );
        }
        builder.execute(Command::SetMeasureSet(Some(masked)));
        builder.export_labels(masked);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(masked)
                            .is_some_and(|object| object.label_export().is_some())
                    })
            },
            "the builder exports its mask labels",
        );
        builder.execute(Command::CaptureProtocol);
        let protocol = snapshot_free(
            builder
                .protocol()
                .expect("the builder captures its protocol"),
        );
        let output = root.join("batch-output");
        let folder = run_batch_protocol(&protocol, &image, &output, None);
        let label_path = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .get(masked)
            .and_then(|object| object.label_export())
            .map(|export| PathBuf::from(export.path()))
            .expect("the mask label export names its file");
        let batch_labels =
            grana_file::digested(&label_path, &grana_sync::Cancel::new(), &|_| false)
                .expect("the batch labels digest")
                .expect("the batch labels finish digesting");
        let session = replay_session(&image, &protocol);
        let scene = session.scene().expect("the replayed session holds a scene");
        for spec in protocol.sets() {
            let batch_csv = std::fs::read_to_string(folder.join(format!(
                "{}-{}.csv",
                spec.key(),
                spec.group().key()
            )))
            .unwrap_or_else(|error| panic!("the batch table of {} reads: {error}", spec.key()));
            assert_eq!(
                session_table_csv(scene, spec),
                batch_csv,
                "the interactive replay measures {} like the batch",
                spec.name()
            );
        }
        let replayed = scene
            .objects
            .iter()
            .find(|object| matches!(object.provenance(), grana_scene::Provenance::Masked { .. }))
            .expect("the replayed masked set exists");
        let export = replayed
            .label_export()
            .expect("the replay exports the mask labels");
        let interactive = grana_file::digested(
            Path::new(export.path()),
            &grana_sync::Cancel::new(),
            &|_| false,
        )
        .expect("the interactive labels digest")
        .expect("the interactive labels finish digesting");
        assert_eq!(
            interactive, batch_labels,
            "the interactive label export matches the batch byte for byte"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn batch_project_and_labels_match_interactive_save() {
        let image = write_fixture("project-parity");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its spots",
        );
        builder.export_labels(spots);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(spots)
                            .is_some_and(|object| object.label_export().is_some())
                    })
            },
            "the builder exports its labels",
        );
        let label_path = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .get(spots)
            .and_then(|object| object.label_export())
            .map(|export| PathBuf::from(export.path()))
            .expect("the exported labels name their file");
        let world = builder
            .scene()
            .expect("the builder holds a scene")
            .dataset
            .world_size();
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(world, 1.0);
        builder.observe_view(grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(24, 4.0),
            export: grana_project::Export::new(64, 64, false),
        });
        builder.execute(Command::SaveView);
        camera.orbit(glam::Vec2::new(0.4, -0.2));
        builder.observe_view(grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(30, 2.0),
            export: grana_project::Export::new(128, 64, true),
        });
        builder.execute(Command::SaveView);
        builder.execute(Command::SetTime(1));
        builder.execute(Command::CaptureProtocol);
        let protocol = snapshot_free(
            builder
                .protocol()
                .expect("the builder captures its protocol"),
        );
        until(
            &mut builder,
            |session| session.fingerprint.is_some(),
            "the builder fingerprint",
        );
        let output = root.join("batch-project");
        let folder = run_batch_with(&protocol, &image, &output, true, None);
        let batch_project = std::fs::read_dir(&folder)
            .expect("the batch dataset folder reads")
            .map(|entry| entry.expect("the batch entry reads").path())
            .find(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "grana")
            })
            .expect("the batch writes its project");
        let batch_bytes = std::fs::read(&batch_project).expect("the batch project reads");
        let batch_labels =
            grana_file::digested(&label_path, &grana_sync::Cancel::new(), &|_| false)
                .expect("the batch labels digest")
                .expect("the batch labels finish digesting");
        let mut session = replay_session(&image, &protocol);
        until(
            &mut session,
            |session| session.fingerprint.is_some(),
            "the replay fingerprint",
        );
        let view = session
            .take_view()
            .expect("the replay restores the current view");
        let interactive = root.join("interactive.grana");
        session.save_project(interactive.clone(), view);
        until(
            &mut session,
            |session| session.project() == Some(interactive.as_path()),
            "the interactive project save",
        );
        let interactive_bytes = std::fs::read(&interactive).expect("the interactive project reads");
        assert_eq!(
            interactive_bytes, batch_bytes,
            "the interactive project matches the batch project byte for byte"
        );
        let interactive_labels =
            grana_file::digested(&label_path, &grana_sync::Cancel::new(), &|_| false)
                .expect("the interactive labels digest")
                .expect("the interactive labels finish digesting");
        assert_eq!(
            interactive_labels, batch_labels,
            "the interactive labels match the batch labels byte for byte"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn named_animations_round_trip_through_project_protocol_and_batch() {
        let image = write_fixture("animations");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its spots",
        );
        let scene = builder.scene().expect("the builder holds a scene");
        let world = scene.dataset.world_size();
        let channels = scene.channels.len();
        let spot_key = scene
            .objects
            .get(spots)
            .expect("the spot set exists")
            .key()
            .as_str()
            .to_string();
        let look = |opacity: f32, visible: bool, tone: f32| {
            grana_animation::Look::complete(
                (0..channels)
                    .map(|channel| {
                        grana_animation::ChannelLook::toned(
                            channel == 0,
                            opacity,
                            1.0 + tone,
                            grana_volume::Intensity::new(tone * 100.0, 100.0 + tone * 200.0),
                        )
                        .expect("a channel look")
                    })
                    .collect(),
                vec![
                    grana_animation::SetLook::checked(spot_key.clone(), visible, opacity)
                        .expect("a set look"),
                ],
                Some(1.0 + tone),
                Some(grana_volume::Clip::new([0.0, 0.0, 1.0].into(), tone)),
            )
            .expect("a look")
        };
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(world, 1.0);
        let first = camera.state();
        camera.orbit(glam::Vec2::new(0.5, 0.2));
        let second = camera.state();
        builder.execute(Command::SetTimelineFps(24));
        builder.execute(Command::SetTimelineDuration(4.0));
        builder.insert_keyframe(grana_animation::Keyframe {
            at: 0.0,
            time: 0,
            camera: first,
            look: look(0.0, false, 0.0),
        });
        builder.insert_keyframe(grana_animation::Keyframe {
            at: 1.0,
            time: 1,
            camera: second,
            look: look(1.0, true, 0.5),
        });
        builder.execute(Command::SaveAnimation {
            name: "Orbit".to_string(),
        });
        assert_eq!(builder.animations().current_name(), "Orbit");
        builder.execute(Command::SetTimelineFps(60));
        builder.execute(Command::SetTimelineDuration(2.0));
        builder.execute(Command::ClearKeyframes);
        let zoom_look = look(0.5, true, 0.25);
        assert!(
            zoom_look.exposure().is_some()
                && zoom_look.clip().is_some()
                && zoom_look.channels()[0].gamma().is_some()
                && zoom_look.channels()[0].window().is_some(),
            "the keyframe look carries exposure, clip, gamma and window"
        );
        builder.insert_keyframe(grana_animation::Keyframe {
            at: 0.5,
            time: 1,
            camera: first,
            look: zoom_look.clone(),
        });
        builder.execute(Command::SaveAnimation {
            name: "Zoom".to_string(),
        });
        assert_eq!(builder.animations().len(), 3);
        builder.execute(Command::SelectAnimation(1));
        assert_eq!(builder.animations().current_name(), "Orbit");
        builder.execute(Command::Undo);
        assert_eq!(builder.animations().current_name(), "Zoom");
        builder.execute(Command::Redo);
        assert_eq!(builder.animations().current_name(), "Orbit");
        builder.execute(Command::CaptureProtocol);
        let protocol = builder
            .protocol()
            .expect("the builder captures its protocol")
            .clone();
        assert_eq!(protocol.animations().len(), 3);
        assert_eq!(protocol.selected_animation(), Some("Orbit"));
        let orbit = protocol.animations()[1].timeline();
        assert_eq!(
            orbit,
            *builder
                .animations()
                .animation(1)
                .expect("the Orbit animation exists")
                .timeline()
        );
        let text = protocol.to_toml().expect("the protocol serializes");
        let parsed = Protocol::from_toml(&text).expect("the protocol parses");
        assert_eq!(parsed, protocol);
        let zoom_protocol = protocol
            .for_animation("Zoom")
            .expect("the protocol selects Zoom");
        assert_eq!(zoom_protocol.selected_animation(), Some("Zoom"));
        let zoom = zoom_protocol
            .selected_timeline()
            .expect("Zoom carries its timeline");
        assert_eq!(zoom.fps(), 60);
        assert_eq!(
            zoom.key(0).expect("Zoom holds its keyframe").look,
            zoom_look,
            "the animation carries its keyframe look through the protocol"
        );
        let view = grana_project::ViewState {
            camera: camera.state(),
            timeline: builder.timeline().clone(),
            export: grana_project::Export::NATIVE,
        };
        builder.observe_view(view.clone());
        let project_path = root.join("animations.grana");
        builder.save_project(project_path.clone(), view);
        until(
            &mut builder,
            |session| session.project() == Some(project_path.as_path()),
            "the animation project save",
        );
        let store = grana_store::SpillStore::temporary(64 << 20).expect("the project store opens");
        let cancel = grana_sync::Cancel::new();
        let project = grana_project::Project::read(&project_path, store, &cancel, &mut |_, _| {})
            .expect("the animation project reads");
        assert_eq!(project.animations, *builder.animations());
        let replayed = replay_session(&image, &zoom_protocol);
        let names = replayed
            .animations()
            .entries()
            .iter()
            .map(|entry| entry.name().to_string())
            .collect::<Vec<_>>();
        assert_eq!(names, ["Animation 1", "Orbit", "Zoom"]);
        assert_eq!(replayed.animations().current_name(), "Zoom");
        assert_eq!(replayed.timeline(), &zoom);
        assert_eq!(
            replayed
                .timeline()
                .key(0)
                .expect("the replayed timeline holds its key")
                .look,
            zoom_look,
            "the project and protocol keep the keyframe look"
        );
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let capture = Arc::new(RecordingCapture {
            calls: Arc::clone(&calls),
        });
        let movie_protocol = zoom_protocol
            .with_snapshot_options(true, false)
            .expect("the protocol enables movies");
        let output = root.join("batch-animations");
        run_batch_with(&movie_protocol, &image, &output, false, Some(capture));
        let recorded = calls.lock().expect("the capture calls lock");
        let still = recorded
            .iter()
            .find(|call| call.3 == 0)
            .expect("the batch captures a still");
        assert_eq!(
            still.2.timeline, zoom,
            "the batch still uses the selected animation"
        );
        let movie = recorded
            .iter()
            .find(|call| call.3 == 1)
            .expect("the batch exports a movie");
        assert_eq!(
            movie.2.timeline, zoom,
            "the batch movie uses the selected animation"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn filament_fixture() -> grana_object::FilamentSet {
        use grana_geometry::{Mesh, MeshVertex};
        let skeleton = grana_object::Skeleton::new(
            vec![
                [0.0, 0.0, 0.0, 0.5],
                [5.0, 0.0, 0.0, 0.5],
                [10.0, 0.0, 0.0, 0.5],
            ],
            vec![[0, 1], [1, 2]],
        );
        let statistics = grana_object::FilamentStatistics::new(
            10.0,
            1.0,
            2.0,
            grana_object::FilamentTopology::new(1, 2, 0, 3),
            [5.0, 0.0, 0.0],
            grana_geometry::Bounds::new([0.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
        );
        let vertices = vec![
            MeshVertex::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0),
            MeshVertex::new([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0),
            MeshVertex::new([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], 0),
        ];
        grana_object::FilamentSet::new(
            0,
            grana_object::ObjectIds::placeholder(1),
            Mesh::new(vertices, vec![0, 1, 2]),
            vec![statistics],
            vec![skeleton],
            grana_object::IntensityTable::new(1, vec![None]),
        )
    }

    #[test]
    fn filament_edit_round_trips_through_undo_protocol_and_project() {
        let image = write_fixture("filament-edit");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Filaments));
        let source = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a filament set")
            .id();
        let fixture = filament_fixture();
        let object = grana_object::ObjectAnchor::new(
            fixture.objects()[0].centroid(),
            fixture.objects()[0].bounds(),
        );
        builder
            .document
            .scene
            .as_mut()
            .expect("the builder holds a scene")
            .install(source, 0, grana_scene::ObjectFrame::Filaments(fixture))
            .expect("the filament frame installs");
        let edit = grana_object::FilamentEdit::add_branch(
            0,
            object,
            [5.0, 0.0, 0.0],
            [5.0, 4.0, 0.0],
            0.5,
        );
        builder.execute(Command::EditFilament { set: source, edit });
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene.objects.iter().any(|object| {
                            matches!(
                                object.provenance(),
                                grana_scene::Provenance::FilamentEdited { .. }
                            ) && object.detected() > 0
                        })
                    })
            },
            "the filament edit",
        );
        let edited = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .find(|object| {
                matches!(
                    object.provenance(),
                    grana_scene::Provenance::FilamentEdited { .. }
                )
            })
            .expect("the edited filament set exists")
            .id();
        let check = |session: &Session, id| {
            let scene = session.scene().expect("the scene stays");
            let frame = scene
                .objects
                .get(id)
                .expect("the edited set stays")
                .frame_shared(0)
                .expect("the frame reads")
                .expect("the frame exists");
            let grana_scene::ObjectFrame::Filaments(filaments) = frame.as_ref() else {
                panic!("the edited frame holds filaments");
            };
            assert_eq!(filaments.skeletons()[0].nodes().len(), 4);
            assert_eq!(filaments.objects()[0].branches(), 2);
        };
        check(&builder, edited);
        builder.execute(Command::Undo);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene.objects.get(edited).is_none() && scene.objects.get(source).is_some()
                    })
            },
            "the filament edit undo",
        );
        builder.execute(Command::Redo);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .is_some_and(|scene| scene.objects.get(edited).is_some())
            },
            "the filament edit redo",
        );
        check(&builder, edited);
        builder.execute(Command::CaptureProtocol);
        let protocol = builder
            .protocol()
            .expect("the builder captures its protocol")
            .clone();
        let text = protocol.to_toml().expect("the protocol serializes");
        assert!(
            text.contains("filamentedited"),
            "the protocol records the filament edit source: {text}"
        );
        let parsed = Protocol::from_toml(&text).expect("the protocol parses");
        assert_eq!(parsed, protocol);
        let mut staged = Scene::new(builder.scene().expect("scene").dataset.clone());
        let _ = protocol
            .stage(&mut staged)
            .expect("the protocol stages its filament edit");
        assert!(
            staged.objects.iter().any(|object| matches!(
                object.provenance(),
                grana_scene::Provenance::FilamentEdited { .. }
            )),
            "the staged scene derives the edited filament set"
        );
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(
            builder
                .scene()
                .expect("the builder holds a scene")
                .dataset
                .world_size(),
            1.6,
        );
        let view = grana_project::ViewState {
            camera: camera.state(),
            timeline: builder.timeline().clone(),
            export: grana_project::Export::NATIVE,
        };
        builder.observe_view(view.clone());
        let project_path = root.join("filament-edit.grana");
        builder.save_project(project_path.clone(), view);
        until(
            &mut builder,
            |session| session.project() == Some(project_path.as_path()),
            "the filament project save",
        );
        let mut reopened = Session::new();
        reopened.execute(Command::OpenPath(project_path));
        until(
            &mut reopened,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the filament project reopen",
        );
        let reopened_id = reopened
            .scene()
            .expect("the reopened scene holds")
            .objects
            .iter()
            .find(|object| {
                matches!(
                    object.provenance(),
                    grana_scene::Provenance::FilamentEdited { .. }
                )
            })
            .expect("the reopened project keeps the filament edit")
            .id();
        check(&reopened, reopened_id);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn spot_fixture(channels: usize) -> grana_object::SpotSet {
        grana_object::SpotSet::new(
            0,
            grana_object::ObjectIds::placeholder(1),
            vec![grana_object::Spot::new([10.0, 10.0, 3.0], 1.0, 0.5)],
            grana_object::IntensityTable::new(channels, vec![None; channels]),
        )
    }

    #[test]
    fn spot_edit_round_trips_through_undo_protocol_and_project() {
        let image = write_fixture("spot-edit");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let channels = builder
            .scene()
            .expect("the builder holds a scene")
            .dataset
            .channels()
            .len();
        let source = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder
            .document
            .scene
            .as_mut()
            .expect("the builder holds a scene")
            .install(
                source,
                0,
                grana_scene::ObjectFrame::Spots(Arc::new(spot_fixture(channels))),
            )
            .expect("the spot frame installs");
        builder.execute(Command::EditSpot {
            set: source,
            edit: grana_object::SpotEdit::add(0, [15.0, 15.0, 3.0], 1.5),
        });
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene.objects.iter().any(|object| {
                            matches!(
                                object.provenance(),
                                grana_scene::Provenance::SpotEdited { .. }
                            ) && object.object_count(0) == 2
                        })
                    })
            },
            "the spot addition",
        );
        let edited = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .find(|object| {
                matches!(
                    object.provenance(),
                    grana_scene::Provenance::SpotEdited { .. }
                )
            })
            .expect("the edited spot set exists")
            .id();
        let spot = |session: &Session, index: usize| {
            let frame = session
                .scene()
                .expect("the scene stays")
                .objects
                .get(edited)
                .expect("the edited set stays")
                .frame_shared(0)
                .expect("the frame reads")
                .expect("the frame exists");
            let grana_scene::ObjectFrame::Spots(spots) = frame.as_ref() else {
                panic!("the edited frame holds spots");
            };
            spots.spots()[index]
        };
        assert_eq!(spot(&builder, 1).center(), [15.0, 15.0, 3.0]);
        assert!((spot(&builder, 1).equivalent_radius() - 1.5).abs() < 1.0e-3);
        builder.execute(Command::Undo);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene.objects.get(edited).is_none() && scene.objects.get(source).is_some()
                    })
            },
            "the spot addition undo",
        );
        builder.execute(Command::Redo);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .is_some_and(|scene| scene.objects.get(edited).is_some())
            },
            "the spot addition redo",
        );
        let anchor = spot(&builder, 0).anchor();
        builder.execute(Command::EditSpot {
            set: edited,
            edit: grana_object::SpotEdit::move_to(0, anchor, [12.0, 10.0, 3.0]),
        });
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(edited))
                        .is_some_and(|object| object.object_count(0) == 2)
                    && spot(session, 0).center() == [12.0, 10.0, 3.0]
            },
            "the spot move",
        );
        let anchor = spot(&builder, 0).anchor();
        builder.execute(Command::EditSpot {
            set: edited,
            edit: grana_object::SpotEdit::resize(0, anchor, 2.0),
        });
        until(
            &mut builder,
            |session| {
                !session.running() && (spot(session, 0).equivalent_radius() - 2.0).abs() < 1.0e-3
            },
            "the spot resize",
        );
        builder.execute(Command::CaptureProtocol);
        let protocol = builder
            .protocol()
            .expect("the builder captures its protocol")
            .clone();
        let text = protocol.to_toml().expect("the protocol serializes");
        assert!(
            text.contains("spotedited"),
            "the protocol records the spot edit source: {text}"
        );
        let parsed = Protocol::from_toml(&text).expect("the protocol parses");
        assert_eq!(parsed, protocol);
        let mut staged = Scene::new(builder.scene().expect("scene").dataset.clone());
        let _ = protocol
            .stage(&mut staged)
            .expect("the protocol stages its spot edits");
        assert!(staged.objects.iter().any(|object| {
            matches!(
                object.provenance(),
                grana_scene::Provenance::SpotEdited { .. }
            )
        }));
        let replay_protocol = snapshot_free(&protocol);
        let replayed = replay_session(&image, &replay_protocol);
        assert!(replayed.scene().is_some_and(|scene| {
            scene.objects.iter().any(|object| {
                matches!(
                    object.provenance(),
                    grana_scene::Provenance::SpotEdited { .. }
                )
            })
        }));
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(
            builder
                .scene()
                .expect("the builder holds a scene")
                .dataset
                .world_size(),
            1.6,
        );
        let view = grana_project::ViewState {
            camera: camera.state(),
            timeline: builder.timeline().clone(),
            export: grana_project::Export::NATIVE,
        };
        builder.observe_view(view.clone());
        let project_path = root.join("spot-edit.grana");
        builder.save_project(project_path.clone(), view);
        until(
            &mut builder,
            |session| session.project() == Some(project_path.as_path()),
            "the spot project save",
        );
        let mut reopened = Session::new();
        reopened.execute(Command::OpenPath(project_path));
        until(
            &mut reopened,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the spot project reopen",
        );
        {
            let scene = reopened.scene().expect("the reopened scene holds");
            let set = scene
                .objects
                .iter()
                .find(|object| {
                    matches!(
                        object.provenance(),
                        grana_scene::Provenance::SpotEdited { .. }
                    )
                })
                .expect("the reopened project keeps the spot edits");
            assert_eq!(set.provenance().spot_edits().len(), 3);
            assert_eq!(set.object_count(0), 2);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn angle_annotation_round_trips_through_protocol_and_project() {
        let image = write_fixture("angle-annotation");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddAngle {
            vertex: [5.0, 5.0, 3.0],
            first: [10.0, 5.0, 3.0],
            second: [5.0, 10.0, 3.0],
        });
        let degrees = |session: &Session| {
            session
                .scene()
                .expect("the scene stays")
                .annotations
                .entries()
                .find_map(|(_, annotation)| annotation.kind().degrees())
                .expect("the angle annotation exists")
        };
        assert!((degrees(&builder) - 90.0).abs() < 1.0e-3);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the angle protocol spots",
        );
        builder.execute(Command::CaptureProtocol);
        let protocol = builder
            .protocol()
            .unwrap_or_else(|| {
                panic!(
                    "the builder captures its protocol: {:?}",
                    builder
                        .batch_message
                        .as_ref()
                        .map(|notice| notice.text(grana_i18n::Language::English))
                )
            })
            .clone();
        let text = protocol.to_toml().expect("the protocol serializes");
        assert!(
            text.contains("angle"),
            "the protocol records the angle annotation: {text}"
        );
        let parsed = Protocol::from_toml(&text).expect("the protocol parses");
        assert_eq!(parsed, protocol);
        let mut staged = Scene::new(builder.scene().expect("scene").dataset.clone());
        let _ = protocol
            .stage(&mut staged)
            .expect("the protocol stages its angle annotation");
        assert!(
            staged
                .annotations
                .entries()
                .any(|(_, annotation)| annotation.kind().degrees().is_some())
        );
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(
            builder
                .scene()
                .expect("the builder holds a scene")
                .dataset
                .world_size(),
            1.6,
        );
        let view = grana_project::ViewState {
            camera: camera.state(),
            timeline: builder.timeline().clone(),
            export: grana_project::Export::NATIVE,
        };
        builder.observe_view(view.clone());
        let project_path = root.join("angle-annotation.grana");
        builder.save_project(project_path.clone(), view);
        until(
            &mut builder,
            |session| session.project() == Some(project_path.as_path()),
            "the angle project save",
        );
        let mut reopened = Session::new();
        reopened.execute(Command::OpenPath(project_path));
        until(
            &mut reopened,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the angle project reopen",
        );
        assert!((degrees(&reopened) - 90.0).abs() < 1.0e-3);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn spine_filament_fixture() -> grana_object::FilamentSet {
        use grana_geometry::{Mesh, MeshVertex};
        let skeleton = grana_object::Skeleton::new(
            vec![
                [0.0, 0.0, 0.0, 0.4],
                [10.0, 0.0, 0.0, 0.4],
                [20.0, 0.0, 0.0, 0.4],
                [10.0, 1.5, 0.0, 0.3],
                [10.0, 3.0, 0.0, 0.9],
            ],
            vec![[0, 1], [1, 2], [1, 3], [3, 4]],
        );
        let statistics = grana_object::FilamentStatistics::new(
            23.0,
            0.8,
            1.5,
            grana_object::FilamentTopology::new(2, 3, 1, 5),
            [10.0, 1.0, 0.0],
            grana_geometry::Bounds::new([0.0, 0.0, 0.0], [20.0, 3.0, 0.0]),
        );
        let vertices = vec![
            MeshVertex::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0),
            MeshVertex::new([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0),
            MeshVertex::new([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], 0),
        ];
        grana_object::FilamentSet::new(
            0,
            grana_object::ObjectIds::placeholder(1),
            Mesh::new(vertices, vec![0, 1, 2]),
            vec![statistics],
            vec![skeleton],
            grana_object::IntensityTable::new(1, vec![None]),
        )
    }

    #[test]
    fn spine_detection_edits_measurements_protocol_and_project_round_trip() {
        let image = write_fixture("spine-edit");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Filaments));
        let source = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a filament set")
            .id();
        let fixture = spine_filament_fixture();
        builder
            .document
            .scene
            .as_mut()
            .expect("the builder holds a scene")
            .install(source, 0, grana_scene::ObjectFrame::Filaments(fixture))
            .expect("the filament frame installs");
        builder.execute(Command::DetectSpines(source));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene.objects.iter().any(|object| {
                            object.kind() == grana_scene::ObjectKind::Spines
                                && object.detected() > 0
                        })
                    })
            },
            "the spine detection",
        );
        let spines = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .find(|object| object.kind() == grana_scene::ObjectKind::Spines)
            .expect("the spine set exists")
            .id();
        let first = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .get(spines)
            .and_then(|object| object.frame_shared(0).ok().flatten())
            .and_then(|frame| match frame.as_ref() {
                grana_scene::ObjectFrame::Spines(spines) => Some((
                    spines.id(0).expect("the spine has an id"),
                    spines.object(0).expect("the spine exists"),
                )),
                _ => None,
            })
            .expect("the spine frame holds one spine");
        assert_eq!(first.1.kind(), grana_object::SpineKind::Mushroom);
        let anchor = grana_object::ObjectAnchor::new(first.1.centroid(), first.1.bounds());
        builder.execute(Command::Select(Some(grana_scene::Selection {
            set: spines,
            item: grana_scene::Item::Object(first.0),
        })));
        builder.execute(Command::EditSpine {
            set: spines,
            edit: grana_object::SpineEdit::classify(0, anchor, grana_object::SpineKind::Thin),
        });
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(spines)
                            .and_then(|object| object.frame_shared(0).ok().flatten())
                            .is_some_and(|frame| match frame.as_ref() {
                                grana_scene::ObjectFrame::Spines(spines) => {
                                    spines.object(0).is_some_and(|spine| {
                                        spine.kind() == grana_object::SpineKind::Thin
                                    })
                                }
                                _ => false,
                            })
                    })
            },
            "the spine classification",
        );
        {
            let scene = builder.scene().expect("the builder keeps its scene");
            let selection = scene.selection().expect("the spine stays selected");
            assert_eq!(selection.set, spines);
            let grana_scene::Item::Object(id) = selection.item else {
                panic!("the selection names a spine");
            };
            let frame = scene
                .objects
                .get(spines)
                .expect("the spine set stays")
                .frame_shared(0)
                .expect("the spine frame reads")
                .expect("the spine frame exists");
            assert_eq!(frame.index_of(id), Some(0));
            let table = scene
                .table(
                    spines,
                    grana_measure::Group::Object,
                    grana_measure::Aggregate::MEAN,
                )
                .expect("the spine table builds");
            let column = table
                .column("spine_type")
                .expect("the spine table carries the type column");
            let categories = table.columns()[column].categories();
            assert!(
                categories.is_some_and(|labels| labels.len() == grana_object::SpineKind::ALL.len())
            );
        }
        {
            let scene = builder
                .document
                .scene
                .as_ref()
                .expect("the builder holds a scene");
            let colors = scene
                .object_colors(scene.objects.get(spines).expect("the spine set exists"))
                .expect("the spine colors compute")
                .expect("the spine set colors categorically");
            assert_eq!(colors[0], grana_display::categorical(1));
        }
        builder.execute(Command::Undo);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(spines)
                            .and_then(|object| object.frame_shared(0).ok().flatten())
                            .is_some_and(|frame| match frame.as_ref() {
                                grana_scene::ObjectFrame::Spines(spines) => {
                                    spines.object(0).is_some_and(|spine| {
                                        spine.kind() == grana_object::SpineKind::Mushroom
                                    })
                                }
                                _ => false,
                            })
                    })
            },
            "the spine classification undo",
        );
        builder.execute(Command::Redo);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(spines)
                            .and_then(|object| object.frame_shared(0).ok().flatten())
                            .is_some_and(|frame| match frame.as_ref() {
                                grana_scene::ObjectFrame::Spines(spines) => {
                                    spines.object(0).is_some_and(|spine| {
                                        spine.kind() == grana_object::SpineKind::Thin
                                    })
                                }
                                _ => false,
                            })
                    })
            },
            "the spine classification redo",
        );
        builder.execute(Command::EditSpine {
            set: spines,
            edit: grana_object::SpineEdit::add(0, [0.0, 0.0, 0.0], [0.0, 3.0, 0.0], 0.6, 1.2),
        });
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spines))
                        .is_some_and(|object| object.object_count(0) == 2)
            },
            "the spine addition",
        );
        let second_id = {
            let scene = builder.scene().expect("the builder keeps its scene");
            let frame = scene
                .objects
                .get(spines)
                .expect("the spine set stays")
                .frame_shared(0)
                .expect("the spine frame reads")
                .expect("the spine frame exists");
            frame.id_of(1).expect("the added spine has an id")
        };
        builder.execute(Command::DeleteObject {
            set: spines,
            time: 0,
            object: second_id,
        });
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spines))
                        .is_some_and(|object| object.object_count(0) == 1)
            },
            "the spine removal",
        );
        builder.execute(Command::CaptureProtocol);
        let protocol = builder
            .protocol()
            .expect("the builder captures its protocol")
            .clone();
        let text = protocol.to_toml().expect("the protocol serializes");
        assert!(
            text.contains("spines"),
            "the protocol records the spine source: {text}"
        );
        let parsed = Protocol::from_toml(&text).expect("the protocol parses");
        assert_eq!(parsed, protocol);
        let mut staged = Scene::new(builder.scene().expect("scene").dataset.clone());
        let _ = protocol
            .stage(&mut staged)
            .expect("the protocol stages its spine edits");
        assert!(staged.objects.iter().any(|object| {
            matches!(object.provenance(), grana_scene::Provenance::Spines { .. })
        }));
        let replay_protocol = snapshot_free(&protocol);
        let replayed = replay_session(&image, &replay_protocol);
        assert!(replayed.scene().is_some_and(|scene| {
            scene
                .objects
                .iter()
                .any(|object| object.kind() == grana_scene::ObjectKind::Spines)
        }));
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(
            builder
                .scene()
                .expect("the builder holds a scene")
                .dataset
                .world_size(),
            1.6,
        );
        let view = grana_project::ViewState {
            camera: camera.state(),
            timeline: builder.timeline().clone(),
            export: grana_project::Export::NATIVE,
        };
        builder.observe_view(view.clone());
        let project_path = root.join("spine-edit.grana");
        builder.save_project(project_path.clone(), view);
        until(
            &mut builder,
            |session| session.project() == Some(project_path.as_path()),
            "the spine project save",
        );
        let mut reopened = Session::new();
        reopened.execute(Command::OpenPath(project_path));
        until(
            &mut reopened,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the spine project reopen",
        );
        {
            let scene = reopened.scene().expect("the reopened scene holds");
            let set = scene
                .objects
                .iter()
                .find(|object| object.kind() == grana_scene::ObjectKind::Spines)
                .expect("the reopened project keeps the spine set");
            assert_eq!(
                set.provenance().spines().map(|(_, edits)| edits.len()),
                Some(3)
            );
            assert_eq!(set.object_count(0), 1);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    fn project_in(folder: &Path) -> Vec<u8> {
        let path = std::fs::read_dir(folder)
            .expect("the batch dataset folder reads")
            .map(|entry| entry.expect("the batch entry reads").path())
            .find(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "grana")
            })
            .expect("the batch writes its project");
        std::fs::read(path).expect("the batch project reads")
    }

    fn open_series(image: &Path, series: usize) -> Session {
        let mut session = open(image);
        if series != 0 {
            assert!(matches!(session.select_series(series), Transfer::Started));
            until(
                &mut session,
                |session| {
                    session.loading().is_none()
                        && session.series_index == series
                        && session.scene().is_some()
                },
                "the selected series",
            );
        }
        session
    }

    #[test]
    fn batch_stitched_project_matches_interactive_project_on_the_mosaic() {
        let source = crate::fixture::tiff("stitch-project");
        let root = std::env::temp_dir().join(format!(
            "grana-session-stitch-project-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let tiles = root.join("tiles");
        std::fs::create_dir_all(&tiles).expect("the tile folder is created");
        std::fs::copy(&source, tiles.join("tile-1.tif")).expect("the first tile copies");
        std::fs::copy(&source, tiles.join("tile-2.tif")).expect("the second tile copies");
        let mut builder = open(&tiles.join("tile-1.tif"));
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its spots",
        );
        let channel = builder
            .scene()
            .expect("the builder holds a scene")
            .dataset
            .channels()[0]
            .name()
            .to_string();
        let scene = builder.scene().expect("the builder holds a scene");
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(scene.dataset.world_size(), 1.0);
        let duration = (scene.frame_count() as f32 * scene.dataset.frame_interval())
            .clamp(1.0, grana_animation::Timeline::MAX_DURATION);
        builder.observe_view(grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(30, duration),
            export: grana_project::Export::NATIVE,
        });
        builder.execute(Command::CaptureProtocol);
        let protocol = snapshot_free(
            builder
                .protocol()
                .expect("the builder captures its protocol"),
        );
        let protocol = protocol
            .with_stitch(grana_protocol::StitchSpec::new(1, 2, channel, 0))
            .expect("the stitch spec fits the protocol");
        let output = root.join("batch-output");
        let folder = run_batch_with(&protocol, &tiles, &output, true, None);
        let batch_bytes = project_in(&folder);
        let mosaic = std::fs::read_dir(output.join(".stitch"))
            .expect("the stitch folder reads")
            .flat_map(|entry| {
                let key = entry.expect("the stitch key reads").path();
                std::fs::read_dir(key)
                    .expect("the key folder reads")
                    .map(|entry| entry.expect("the mosaic reads").path())
            })
            .find(|path| path.is_dir())
            .expect("the batch writes its stitched mosaic");
        let mut session = replay_session(&mosaic, &protocol);
        until(
            &mut session,
            |session| session.fingerprint.is_some(),
            "the stitched replay fingerprint",
        );
        let view = session.take_view().unwrap_or_else(|| {
            let notice = session
                .message()
                .map(|message| message.text(grana_i18n::Language::English));
            panic!("the replay restores the current view: {notice:?}");
        });
        let interactive = root.join("interactive.grana");
        session.save_project(interactive.clone(), view);
        until(
            &mut session,
            |session| session.project() == Some(interactive.as_path()),
            "the interactive stitched project save",
        );
        let interactive_bytes =
            std::fs::read(&interactive).expect("the interactive stitched project reads");
        assert_eq!(
            interactive_bytes, batch_bytes,
            "the interactive project matches the batch project for a stitched dataset byte for byte"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn batch_multi_series_project_and_labels_match_interactive() {
        let image = write_collection_fixture("multi-project");
        let series = 1;
        let mut builder = open_series(&image, series);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its spots",
        );
        builder.export_labels(spots);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(spots)
                            .is_some_and(|object| object.label_export().is_some())
                    })
            },
            "the builder exports its labels",
        );
        let label_path = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .get(spots)
            .and_then(|object| object.label_export())
            .map(|export| PathBuf::from(export.path()))
            .expect("the exported labels name their file");
        let scene = builder.scene().expect("the builder holds a scene");
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(scene.dataset.world_size(), 1.0);
        let duration = (scene.frame_count() as f32 * scene.dataset.frame_interval())
            .clamp(1.0, grana_animation::Timeline::MAX_DURATION);
        builder.observe_view(grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(30, duration),
            export: grana_project::Export::NATIVE,
        });
        builder.execute(Command::CaptureProtocol);
        let protocol = snapshot_free(
            builder
                .protocol()
                .expect("the builder captures its protocol"),
        );
        let output = std::env::temp_dir().join(format!(
            "grana-session-multiseries-project-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output);
        let datasets = discover(&image, protocol.stitch()).expect("the series are discovered");
        assert!(datasets.len() > 1, "the fixture holds several series");
        let entry = datasets
            .into_iter()
            .find(|dataset| dataset.scene() == series)
            .expect("the selected series is discovered");
        let folder = output.join(entry.folder());
        let batch = Batch::start(Plan {
            protocol: protocol.clone(),
            datasets: vec![entry],
            output: output.clone(),
            jobs: 1,
            project: true,
            channels: false,
            capture: None,
            clock: grana_pipeline::Clock::fixed("2026-01-02T03:04:05Z"),
        });
        let mut outcome = None;
        let mut failure = None;
        while let Some(event) = batch.wait() {
            match event {
                BatchEvent::Failed(fault) => failure = Some(fault.to_string()),
                BatchEvent::Dataset { outcome: held, .. } => outcome = Some(held),
                BatchEvent::Done { .. } => break,
                _ => {}
            }
        }
        assert!(failure.is_none(), "the batch failed: {failure:?}");
        assert!(
            matches!(&outcome, Some(Outcome::Complete { objects, .. }) if *objects > 0),
            "the batch measured the selected series: {outcome:?}",
            outcome = outcome.as_ref().map(|outcome| match outcome {
                Outcome::Complete {
                    objects, detail, ..
                } => {
                    format!("{objects} objects: {detail}")
                }
                Outcome::Failed { detail } => format!("failed: {detail}"),
            })
        );
        let batch_bytes = project_in(&folder);
        let batch_labels =
            grana_file::digested(&label_path, &grana_sync::Cancel::new(), &|_| false)
                .expect("the batch labels digest")
                .expect("the batch labels finish digesting");
        let mut session = open_series(&image, series);
        session.set_protocol(protocol);
        session.execute(Command::ApplyProtocol);
        until(
            &mut session,
            |session| !session.replaying() && !session.running(),
            "the interactive multi-series replay",
        );
        until(
            &mut session,
            |session| session.fingerprint.is_some(),
            "the interactive multi-series fingerprint",
        );
        let view = session
            .take_view()
            .expect("the replay restores the current view");
        let interactive = output.join("interactive.grana");
        session.save_project(interactive.clone(), view);
        until(
            &mut session,
            |session| session.project() == Some(interactive.as_path()),
            "the interactive multi-series project save",
        );
        let interactive_bytes =
            std::fs::read(&interactive).expect("the interactive multi-series project reads");
        assert_eq!(
            interactive_bytes, batch_bytes,
            "the interactive project matches the batch project for a multi-series dataset byte for byte"
        );
        let interactive_labels =
            grana_file::digested(&label_path, &grana_sync::Cancel::new(), &|_| false)
                .expect("the interactive labels digest")
                .expect("the interactive labels finish digesting");
        assert_eq!(
            interactive_labels, batch_labels,
            "the interactive labels match the batch labels for a multi-series dataset byte for byte"
        );
        let _ = std::fs::remove_dir_all(image.parent().expect("the fixture has a parent"));
        let _ = std::fs::remove_dir_all(&output);
    }

    #[test]
    fn share_package_project_labels_and_metadata_match_interactive_save() {
        let image = write_fixture("share-parity");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.set_clock(grana_pipeline::Clock::fixed("2026-01-02T03:04:05Z"));
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its spots",
        );
        builder.export_labels(spots);
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session.scene().is_some_and(|scene| {
                        scene
                            .objects
                            .get(spots)
                            .is_some_and(|object| object.label_export().is_some())
                    })
            },
            "the builder exports its labels",
        );
        let label_path = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .get(spots)
            .and_then(|object| object.label_export())
            .map(|export| PathBuf::from(export.path()))
            .expect("the exported labels name their file");
        let scene = builder.scene().expect("the builder holds a scene");
        let name = scene.dataset.name().to_string();
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(scene.dataset.world_size(), 1.0);
        let view = grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(24, 4.0),
            export: grana_project::Export::new(64, 64, false),
        };
        builder.observe_view(view.clone());
        builder.execute(Command::SaveView);
        builder.execute(Command::SetTime(1));
        builder.execute(Command::CaptureProtocol);
        until(
            &mut builder,
            |session| session.fingerprint.is_some(),
            "the builder fingerprint",
        );
        let interactive = root.join("interactive.grana");
        builder.save_project(interactive.clone(), view);
        until(
            &mut builder,
            |session| session.project() == Some(interactive.as_path()),
            "the interactive project save",
        );
        let parent = root.join("share");
        assert!(
            builder.package_into(parent.clone()),
            "the share package starts"
        );
        let project_root = parent.join(format!(
            "{}.{}",
            crate::slug(&name),
            grana_project::PACKAGE_EXTENSION
        ));
        until(
            &mut builder,
            |session| !session.writing() && project_root.join("analysis.grana").is_file(),
            "the share package write",
        );
        let stamp = "2026-01-02T03:04:05Z";
        let report = std::fs::read_to_string(project_root.join("report.html"))
            .expect("the share report reads");
        assert!(
            report.contains(stamp),
            "the report footer carries the injected clock"
        );
        assert!(
            report.contains("measurements/"),
            "the report links the package measurements"
        );
        let metadata: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(project_root.join("ro-crate-metadata.json"))
                .expect("the crate metadata reads"),
        )
        .expect("the crate metadata parses");
        let graph = metadata["@graph"]
            .as_array()
            .expect("the crate metadata holds a graph");
        let root_entity = graph
            .iter()
            .find(|entry| entry["@id"] == "./")
            .expect("the crate names its root dataset");
        assert_eq!(
            root_entity["datePublished"], stamp,
            "the crate records the injected clock"
        );
        let ids = graph
            .iter()
            .filter_map(|entry| entry["@id"].as_str())
            .collect::<Vec<_>>();
        for part in ["analysis.grana", "protocol.toml", "report.html"] {
            assert!(ids.contains(&part), "the crate lists {part}");
        }
        assert!(
            ids.iter()
                .any(|id| id.starts_with("measurements/") && id.ends_with("-objects.csv")),
            "the crate lists the measurement table"
        );
        let cancel = grana_sync::Cancel::new();
        let read_project = |path: &Path| {
            let store =
                grana_store::SpillStore::temporary(64 << 20).expect("the spill store opens");
            grana_project::Project::read(path, store, &cancel, &mut |_, _| {})
                .expect("the project reads")
        };
        let packaged = read_project(&project_root.join("analysis.grana"));
        let interactive_project = read_project(&interactive);
        assert_eq!(packaged.shape, interactive_project.shape);
        assert_eq!(packaged.fingerprint, interactive_project.fingerprint);
        assert_eq!(packaged.measure, interactive_project.measure);
        assert_eq!(packaged.view, interactive_project.view);
        assert_eq!(packaged.views, interactive_project.views);
        assert_eq!(packaged.panes, interactive_project.panes);
        let packaged_export = packaged
            .scene
            .sets()
            .iter()
            .find_map(|set| set.label_export().as_ref())
            .expect("the packaged scene records the exported labels");
        let interactive_export = interactive_project
            .scene
            .sets()
            .iter()
            .find_map(|set| set.label_export().as_ref())
            .expect("the interactive scene records the exported labels");
        let label_relative = label_path
            .strip_prefix(&image)
            .expect("the label store lies inside the dataset");
        let expected = format!(
            "data/{}/{}",
            image
                .file_name()
                .expect("the fixture names its zarr")
                .to_string_lossy(),
            label_relative
                .components()
                .map(|component| component.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        );
        assert_eq!(
            packaged_export.path(),
            expected,
            "the share package stores its label export inside the package"
        );
        assert_eq!(
            interactive_export.path(),
            label_path.to_string_lossy(),
            "the interactive project keeps the absolute label export path"
        );
        let directory = packaged
            .scene
            .sets()
            .iter()
            .filter_map(|set| set.label_export().as_ref())
            .map(|export| PathBuf::from(export.path()))
            .collect::<Vec<_>>();
        assert_eq!(directory.len(), 1);
        assert!(
            !Path::new(packaged_export.path()).is_absolute(),
            "the share package never records an absolute label path"
        );
        match (&packaged.source, &interactive_project.source) {
            (
                grana_project::Source::File {
                    name: packaged_name,
                    path: packaged_path,
                    series: packaged_series,
                },
                grana_project::Source::File {
                    name: interactive_name,
                    path: interactive_path,
                    series: interactive_series,
                },
            ) => {
                assert_eq!(packaged_name, interactive_name);
                assert_eq!(packaged_series, interactive_series);
                assert_eq!(interactive_path, &image);
                assert_eq!(
                    packaged_path,
                    &PathBuf::from("data")
                        .join(image.file_name().expect("the fixture names its zarr"))
                );
            }
            _ => panic!("both projects record file sources"),
        }
        let package_label = project_root
            .join("data")
            .join(image.file_name().expect("the fixture names its zarr"))
            .join(label_relative);
        let digest = |path: &Path| {
            grana_file::digested(path, &grana_sync::Cancel::new(), &|_| false)
                .expect("the labels digest")
                .expect("the labels finish digesting")
        };
        assert_eq!(
            digest(&package_label),
            digest(&label_path),
            "the share package carries the exported labels byte for byte"
        );
        let mut opened = Session::new();
        assert!(
            matches!(
                opened.begin_project(project_root.join("analysis.grana")),
                Transfer::Started
            ),
            "the packaged project opens"
        );
        until(
            &mut opened,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the packaged project",
        );
        let resolved = opened
            .scene()
            .expect("the packaged session holds a scene")
            .objects
            .iter()
            .find_map(|set| set.label_export().cloned())
            .expect("the packaged scene records its label export");
        assert_eq!(
            Path::new(resolved.path()),
            package_label.as_path(),
            "opening a package resolves its label export inside the package"
        );
        assert!(
            Path::new(resolved.path()).exists(),
            "the resolved label export exists after the package moves"
        );
        drop(opened);
        let moved = root.join("moved-share.granashare");
        std::fs::rename(&project_root, &moved).expect("the share package moves");
        let mut relocated = Session::new();
        assert!(matches!(
            relocated.begin_project(moved.join("analysis.grana")),
            Transfer::Started
        ));
        until(
            &mut relocated,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the moved packaged project",
        );
        let resolved = relocated
            .scene()
            .expect("the moved session holds a scene")
            .objects
            .iter()
            .find_map(|set| set.label_export().cloned())
            .expect("the moved scene records its label export");
        assert_eq!(
            Path::new(resolved.path()),
            moved
                .join("data")
                .join(image.file_name().expect("the fixture names its zarr"))
                .join(label_relative)
                .as_path(),
            "the moved package resolves its label export beside its project"
        );
        assert!(Path::new(resolved.path()).exists());
        drop(relocated);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn serve_zarr(root: PathBuf) -> String {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").expect("the fixture server binds");
        let port = listener.local_addr().expect("the fixture port").port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let root = root.clone();
                std::thread::spawn(move || {
                    let mut received = Vec::new();
                    let mut byte = [0u8; 1];
                    while !received.ends_with(b"\r\n\r\n") && received.len() < 1 << 16 {
                        match stream.read(&mut byte) {
                            Ok(0) | Err(_) => return,
                            Ok(_) => received.push(byte[0]),
                        }
                    }
                    let head = String::from_utf8_lossy(&received).into_owned();
                    let mut parts = head.split_whitespace();
                    let method = parts.next().unwrap_or_default();
                    let target = parts.next().unwrap_or_default();
                    let key = target.split('?').next().unwrap_or_default();
                    let relative = key.trim_start_matches('/');
                    let path = root.join(
                        relative
                            .split('/')
                            .filter(|part| !part.is_empty() && *part != "..")
                            .collect::<PathBuf>(),
                    );
                    let (status, body) = match std::fs::read(&path) {
                        Ok(bytes) => ("200 OK", bytes),
                        Err(_) => ("404 Not Found", Vec::new()),
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\ncontent-length: {}\r\ncontent-type: application/octet-stream\r\netag: \"fixture\"\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    if method != "HEAD" {
                        let _ = stream.write_all(&body);
                    }
                });
            }
        });
        format!("http://127.0.0.1:{port}/image.ome.zarr")
    }

    #[test]
    fn remote_dataset_project_share_package_and_batch_sources_are_consistent() {
        let image = write_fixture("remote-source");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let url = serve_zarr(root.clone());
        let mut session = Session::new();
        session.set_clock(grana_pipeline::Clock::fixed("2026-01-02T03:04:05Z"));
        assert!(
            matches!(session.begin_remote(url.clone()), Transfer::Started),
            "the remote dataset starts opening"
        );
        until(
            &mut session,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the remote dataset",
        );
        assert!(session.remote(), "the session reports a remote dataset");
        until(
            &mut session,
            |session| session.fingerprint.is_some(),
            "the remote fingerprint",
        );
        let scene = session.scene().expect("the remote session holds a scene");
        let name = scene.dataset.name().to_string();
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(scene.dataset.world_size(), 1.0);
        let view = grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(24, 4.0),
            export: grana_project::Export::NATIVE,
        };
        session.observe_view(view.clone());
        let project_path = root.join("remote.grana");
        session.save_project(project_path.clone(), view);
        until(
            &mut session,
            |session| session.project() == Some(project_path.as_path()),
            "the remote project save",
        );
        let cancel = grana_sync::Cancel::new();
        let store = grana_store::SpillStore::temporary(64 << 20).expect("the spill store opens");
        let project = grana_project::Project::read(&project_path, store, &cancel, &mut |_, _| {})
            .expect("the remote project reads");
        match &project.source {
            grana_project::Source::Remote {
                name: recorded,
                url: recorded_url,
                series,
            } => {
                assert_eq!(recorded, &name);
                assert_eq!(recorded_url, &url);
                assert_eq!(*series, 0);
            }
            other => panic!("the project records its remote source, not {other:?}"),
        }
        let mut reopened = Session::new();
        assert!(matches!(
            reopened.begin_project(project_path.clone()),
            Transfer::Started
        ));
        until(
            &mut reopened,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the remote project reopen",
        );
        assert!(
            reopened.remote(),
            "the reopened project keeps its remote source"
        );
        let parent = root.join("share");
        assert!(
            !session.package_into(parent.clone()),
            "a remote dataset cannot become a share package"
        );
        let message = session
            .message()
            .expect("the package refusal is reported")
            .text(grana_i18n::Language::English);
        assert!(
            message.contains("local dataset"),
            "the refusal names the local-dataset requirement: {message}"
        );
        assert!(!parent.exists(), "the refused package leaves no folder");
        let error = discover(std::path::Path::new(&url), None)
            .expect_err("a remote dataset cannot become a batch input");
        match error {
            Fault::Read { detail, .. } => assert!(
                detail.contains("local dataset") && detail.contains("remote"),
                "the batch refusal names both local inputs and the remote source: {detail}"
            ),
            other => panic!("the batch refusal is a read fault, not {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pixel_classifier_replays_and_round_trips() {
        let image = write_fixture("pixel-classifier");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddPixelClassifier { source: 0 });
        let channel = builder
            .scene()
            .expect("the builder holds a scene")
            .channels
            .len()
            - 1;
        assert_eq!(channel, 2, "the classifier closes the channel list");
        builder.execute(Command::SetPixelClassifierSigma {
            channel,
            sigma: Some(1.0),
        });
        assert_eq!(
            builder
                .scene()
                .expect("the builder holds a scene")
                .derived()[channel - 2]
                .spec()
                .pixel_classifier()
                .expect("the derived channel classifies")
                .feature_count(),
            4,
            "smoothing doubles the multi-channel feature set"
        );
        let (fg, bg) = {
            let scene = builder.scene().expect("the builder holds a scene");
            let level = scene.dataset.pyramid().level(0);
            (
                level.voxel_center([11.0, 10.0, 3.0]),
                level.voxel_center([30.0, 30.0, 7.0]),
            )
        };
        builder.execute(Command::PaintPixelStroke {
            channel,
            frame: 0,
            class: grana_scene::PixelStrokeClass::Foreground,
            radius: 1.5,
            points: vec![fg],
        });
        builder.execute(Command::PaintPixelStroke {
            channel,
            frame: 0,
            class: grana_scene::PixelStrokeClass::Background,
            radius: 2.0,
            points: vec![bg],
        });
        builder.execute(Command::TrainPixelClassifier { channel });
        until(
            &mut builder,
            |session| {
                !session.deriving()
                    && session
                        .scene()
                        .and_then(|scene| scene.derived().get(channel - 2))
                        .and_then(|entry| entry.spec().pixel_classifier())
                        .and_then(|spec| spec.model())
                        .is_some()
            },
            "the pixel classifier trains",
        );
        let model = builder
            .scene()
            .expect("the builder holds a scene")
            .derived()[channel - 2]
            .spec()
            .pixel_classifier()
            .expect("the derived channel classifies")
            .model()
            .expect("the classifier is trained")
            .clone();
        assert!(
            model.accuracy() > 0.9,
            "the classifier separates the annotated voxels: {}",
            model.accuracy()
        );
        assert!(model.positives() >= 2 && model.negatives() >= 2);
        let channels = builder.analysis_channels().expect("the channels are ready");
        let ranges = [0..32, 0..32, 0..8];
        let data = channels
            .read_region(
                0,
                0,
                channel,
                &ranges,
                &grana_warp::Warps::default(),
                &grana_sync::Cancel::new(),
            )
            .expect("the classifier infers");
        let mut values = vec![0.0f32; data.voxel_count()];
        data.write_values(&mut values);
        let value = |x: usize, y: usize, z: usize| values[x + 32 * (y + 32 * z)];
        assert!(
            value(11, 10, 3) > 0.5,
            "the foreground voxel classifies as foreground: {}",
            value(11, 10, 3)
        );
        assert!(
            value(30, 30, 7) < 0.5,
            "the background voxel classifies as background: {}",
            value(30, 30, 7)
        );
        builder.execute(Command::SelectChannel(channel));
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Surfaces));
        let surfaces = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a surface set")
            .id();
        assert_eq!(
            builder
                .scene()
                .expect("the builder holds a scene")
                .objects
                .get(surfaces)
                .expect("the surface set exists")
                .channel(),
            channel,
            "the surface set detects on the classifier channel"
        );
        builder.execute(Command::Detect(surfaces));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(surfaces))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the classifier surfaces detect",
        );
        builder.execute(Command::CaptureProtocol);
        let protocol = snapshot_free(
            builder
                .protocol()
                .expect("the builder captures its protocol"),
        );
        let text = protocol
            .to_toml()
            .expect("the captured protocol serializes");
        assert!(
            text.contains("pixel_classifier"),
            "the protocol carries the classifier channel: {text}"
        );
        let protocol = Protocol::from_toml(&text).expect("the captured protocol round-trips");
        let world = builder
            .scene()
            .expect("the builder holds a scene")
            .dataset
            .world_size();
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(world, 1.0);
        let view = grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(24, 4.0),
            export: grana_project::Export::NATIVE,
        };
        builder.observe_view(view.clone());
        let project_path = root.join("classifier.grana");
        builder.save_project(project_path.clone(), view);
        until(
            &mut builder,
            |session| session.project() == Some(project_path.as_path()),
            "the classifier project save",
        );
        let cancel = grana_sync::Cancel::new();
        let store = grana_store::SpillStore::temporary(64 << 20).expect("the spill store opens");
        let saved = grana_project::Project::read(&project_path, store, &cancel, &mut |_, _| {})
            .expect("the classifier project reads");
        let saved_model = saved
            .scene
            .derived()
            .iter()
            .find_map(|spec| {
                spec.pixel_classifier()
                    .and_then(|classifier| classifier.model().cloned())
            })
            .expect("the project keeps the classifier model");
        assert_eq!(
            saved_model, model,
            "the project keeps the classifier coefficients"
        );
        let mut reopened = Session::new();
        reopened.execute(Command::OpenPath(project_path));
        until(
            &mut reopened,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the classifier project reopens",
        );
        assert_eq!(
            reopened.scene().expect("the project opens").derived()[channel - 2]
                .spec()
                .pixel_classifier()
                .and_then(|classifier| classifier.model()),
            Some(&model),
            "the reopened project binds the classifier model"
        );
        let output = root.join("classifier-batch");
        let _folder = run_batch_protocol(&protocol, &image, &output, None);
        let replay = replay_session(&image, &protocol);
        assert_eq!(
            replay.scene().expect("the replay holds a scene").derived()[channel - 2]
                .spec()
                .pixel_classifier()
                .and_then(|classifier| classifier.model()),
            Some(&model),
            "the protocol replay restores the classifier model"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn formula_columns_flow_through_table_views_protocol_project_and_batch() {
        let image = write_fixture("formula-columns");
        let root = image
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&image);
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the builder detects its spots",
        );
        let key = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .get(spots)
            .expect("the spot set stays")
            .key()
            .as_str()
            .to_string();
        builder.execute(Command::SetMeasureSet(Some(spots)));
        until(
            &mut builder,
            |session| session.measure().table().is_some(),
            "the spots table",
        );
        builder.execute(Command::AddFormulaColumn {
            set: spots,
            label: "work".to_string(),
            key: "work_time".to_string(),
            expression: "time_s + frame".to_string(),
        });
        until(
            &mut builder,
            |session| {
                session
                    .measure()
                    .table()
                    .and_then(|table| table.column("work_time"))
                    .is_some()
            },
            "the formula table",
        );
        let column = builder
            .measure()
            .table()
            .and_then(|table| table.column("work_time"))
            .expect("the formula column exists");
        {
            let table = builder
                .measure()
                .table()
                .expect("the builder holds the formula table");
            assert!(table.rows() > 0, "the formula table holds rows");
            let times = table.column("time_s").expect("the time column exists");
            let frames = table.column("frame").expect("the frame column exists");
            for row in 0..table.rows() {
                let expected = table.value(row, times).present().expect("a finite time")
                    + table.value(row, frames).present().expect("a finite frame");
                let actual = table
                    .value(row, column)
                    .present()
                    .expect("a finite formula");
                assert!(
                    (actual - expected).abs() < 1.0e-9,
                    "row {row} evaluates time_s + frame: {actual} vs {expected}"
                );
            }
        }
        builder.execute(Command::AddFilter);
        builder.execute(Command::SetFilter {
            index: 0,
            filter: grana_measure::Filter::new(column, 0.0, 100.0),
        });
        until(
            &mut builder,
            |session| {
                session
                    .measure()
                    .filters()
                    .first()
                    .is_some_and(|filter| filter.column() == column)
            },
            "the formula filter",
        );
        builder.execute(Command::SetPlotAxis {
            axis: grana_measure::PlotAxis::X,
            column,
        });
        builder.execute(Command::SetMeasureView(
            grana_measure::MeasureView::Histogram,
        ));
        until(
            &mut builder,
            |session| session.measure().plot().is_some(),
            "the formula histogram",
        );
        builder.execute(Command::SetMeasureView(grana_measure::MeasureView::Table));
        let mut coloring = grana_display::Coloring::new();
        coloring.set_metric(Some(grana_scene::ObjectColor::Formula(0)));
        builder.execute(Command::SetObjectColoring {
            set: spots,
            coloring,
        });
        {
            let scene = builder.scene().expect("the builder holds a scene");
            let set = scene.objects.get(spots).expect("the spot set stays");
            let colors = scene
                .object_colors(set)
                .expect("the formula colors evaluate")
                .expect("the formula colors exist");
            assert!(!colors.is_empty(), "the formula colors cover the frame");
            assert!(
                scene
                    .object_extent(set)
                    .expect("the formula extent evaluates")
                    .is_some(),
                "the formula colors carry an extent"
            );
        }
        builder.execute(Command::SetTime(1));
        builder.execute(Command::CaptureProtocol);
        let protocol = snapshot_free(
            builder
                .protocol()
                .expect("the builder captures its protocol"),
        );
        let text = protocol.to_toml().expect("the formula protocol serializes");
        assert!(
            text.contains("work_time") && text.contains("time_s + frame"),
            "the protocol carries the formula column: {text}"
        );
        let world = builder
            .scene()
            .expect("the builder holds a scene")
            .dataset
            .world_size();
        let mut camera = grana_display::Camera::new(35.0);
        camera.fit(world, 1.0);
        let view = grana_project::ViewState {
            camera: camera.state(),
            timeline: grana_animation::Timeline::new(24, 4.0),
            export: grana_project::Export::NATIVE,
        };
        builder.observe_view(view.clone());
        let project_path = root.join("formula.grana");
        builder.save_project(project_path.clone(), view);
        until(
            &mut builder,
            |session| session.project() == Some(project_path.as_path()),
            "the formula project save",
        );
        let cancel = grana_sync::Cancel::new();
        let store = grana_store::SpillStore::temporary(64 << 20).expect("the spill store opens");
        if let Err(error) =
            grana_project::Project::read(&project_path, store, &cancel, &mut |_, _| {})
        {
            panic!("the formula project reads: {error}");
        }
        let mut reopened = Session::new();
        reopened.execute(Command::OpenPath(project_path));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !(reopened.scene().is_some() && reopened.loading().is_none()) {
            assert!(
                std::time::Instant::now() < deadline,
                "the formula project reopens: {:?}",
                reopened
                    .message()
                    .map(|message| message.text(grana_i18n::Language::English))
            );
            reopened.poll();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        {
            let scene = reopened.scene().expect("the project opens");
            let set = scene.objects.get(spots).expect("the spot set reopens");
            assert_eq!(
                set.formula_columns()
                    .iter()
                    .map(|formula| (
                        formula.label().to_string(),
                        formula.key().to_string(),
                        formula.expression().to_string()
                    ))
                    .collect::<Vec<_>>(),
                vec![(
                    "work".to_string(),
                    "work_time".to_string(),
                    "time_s + frame".to_string()
                )],
                "the project keeps the formula column"
            );
            assert_eq!(
                set.object_coloring().metric(),
                Some(grana_scene::ObjectColor::Formula(0)),
                "the project keeps the formula coloring"
            );
        }
        reopened.execute(Command::SetMeasureSet(Some(spots)));
        until(
            &mut reopened,
            |session| {
                session
                    .measure()
                    .table()
                    .and_then(|table| table.column("work_time"))
                    .is_some()
            },
            "the reopened formula table",
        );
        let output = root.join("batch-formula");
        let folder = run_batch_protocol(&protocol, &image, &output, None);
        let csv = std::fs::read_to_string(folder.join(format!("{key}-objects.csv")))
            .expect("the batch formula statistics read");
        let header = csv.lines().next().expect("the batch csv holds a header");
        assert!(
            header.split(',').any(|field| field == "work_time"),
            "the batch exports the formula column: {header}"
        );
        assert!(csv.lines().count() > 1, "the batch measures formula rows");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pixel_classifier_transfers_presets_and_reuses_the_model_across_images() {
        let source = write_fixture("pixel-transfer-source");
        let root = source
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut builder = open(&source);
        builder.execute(Command::AddPixelClassifier { source: 0 });
        let channel = builder
            .scene()
            .expect("the builder holds a scene")
            .channels
            .len()
            - 1;
        builder.execute(Command::SetPixelClassifierChannels {
            channel,
            channels: vec![0, 1],
        });
        let (fg, bg) = {
            let scene = builder.scene().expect("the builder holds a scene");
            let level = scene.dataset.pyramid().level(0);
            (
                level.voxel_center([11.0, 10.0, 3.0]),
                level.voxel_center([30.0, 30.0, 7.0]),
            )
        };
        builder.execute(Command::PaintPixelStroke {
            channel,
            frame: 0,
            class: grana_scene::PixelStrokeClass::Foreground,
            radius: 1.5,
            points: vec![fg],
        });
        builder.execute(Command::PaintPixelStroke {
            channel,
            frame: 1,
            class: grana_scene::PixelStrokeClass::Background,
            radius: 2.0,
            points: vec![bg],
        });
        builder.execute(Command::AddObject(grana_scene::ObjectKind::Spots));
        let spots = builder
            .scene()
            .expect("the builder holds a scene")
            .objects
            .iter()
            .next()
            .expect("the builder adds a spot set")
            .id();
        builder.execute(Command::Detect(spots));
        until(
            &mut builder,
            |session| {
                !session.running()
                    && session
                        .scene()
                        .and_then(|scene| scene.objects.get(spots))
                        .is_some_and(|object| object.detected() > 0)
            },
            "the transfer source detects its spots",
        );
        builder.execute(Command::TrainPixelClassifier { channel });
        until(
            &mut builder,
            |session| {
                !session.deriving()
                    && session
                        .scene()
                        .and_then(|scene| scene.derived().get(channel - 2))
                        .and_then(|entry| entry.spec().pixel_classifier())
                        .and_then(|spec| spec.model())
                        .is_some()
            },
            "the transfer source trains",
        );
        let source_model = builder
            .scene()
            .expect("the builder holds a scene")
            .derived()[channel - 2]
            .spec()
            .pixel_classifier()
            .and_then(|classifier| classifier.model())
            .expect("the source model exists")
            .clone();
        builder.execute(Command::ExportPixelClassifier { channel });
        let inquiry = builder
            .take_inquiry()
            .expect("the preset export asks where to save");
        assert!(matches!(inquiry.mode(), crate::InquiryKind::Save { .. }));
        let preset_path = root.join("transfer.toml");
        builder.answer_inquiry(Some(preset_path.clone()));
        until(
            &mut builder,
            |session| !session.writing() && preset_path.is_file(),
            "the pixel preset export",
        );
        let text = std::fs::read_to_string(&preset_path).expect("the preset reads");
        assert!(
            text.contains("signal") && text.contains("second"),
            "the preset names its feature channels by name: {text}"
        );
        let target = write_fixture("pixel-transfer-target");
        let target_root = target
            .parent()
            .expect("the fixture has a parent")
            .to_path_buf();
        let mut receiver = open(&target);
        receiver.execute(Command::AddPixelClassifier { source: 1 });
        let target_channel = receiver
            .scene()
            .expect("the receiver holds a scene")
            .channels
            .len()
            - 1;
        receiver.execute(Command::ImportPixelClassifier {
            channel: target_channel,
        });
        let inquiry = receiver
            .take_inquiry()
            .expect("the preset import asks what to open");
        assert!(matches!(inquiry.mode(), crate::InquiryKind::File { .. }));
        receiver.answer_inquiry(Some(preset_path.clone()));
        let spec = receiver
            .scene()
            .expect("the receiver holds a scene")
            .derived()[target_channel - 2]
            .spec()
            .pixel_classifier()
            .cloned()
            .expect("the receiver holds the classifier");
        assert_eq!(spec.model(), Some(&source_model));
        assert_eq!(spec.channels(), &[0, 1]);
        assert_eq!(spec.strokes().len(), 2);
        let (extra, _) = {
            let scene = receiver.scene().expect("the receiver holds a scene");
            let level = scene.dataset.pyramid().level(0);
            (
                level.voxel_center([12.0, 11.0, 4.0]),
                level.voxel_center([29.0, 29.0, 6.0]),
            )
        };
        receiver.execute(Command::PaintPixelStroke {
            channel: target_channel,
            frame: 0,
            class: grana_scene::PixelStrokeClass::Foreground,
            radius: 1.5,
            points: vec![extra],
        });
        receiver.execute(Command::TrainPixelClassifier {
            channel: target_channel,
        });
        until(
            &mut receiver,
            |session| {
                !session.deriving()
                    && session
                        .scene()
                        .and_then(|scene| scene.derived().get(target_channel - 2))
                        .and_then(|entry| entry.spec().pixel_classifier())
                        .and_then(|classifier| classifier.model())
                        .is_some_and(|model| model != &source_model)
            },
            "the transferred classifier retrains",
        );
        let retrained = receiver
            .scene()
            .expect("the receiver holds a scene")
            .derived()[target_channel - 2]
            .spec()
            .pixel_classifier()
            .expect("the receiver classifies")
            .model()
            .expect("the retrained model exists")
            .clone();
        assert!(retrained.accuracy().is_finite());
        builder.execute(Command::CaptureProtocol);
        let protocol = snapshot_free(
            builder
                .protocol()
                .expect("the source captures its protocol"),
        );
        let one_frame = write_fixture_frames("pixel-transfer-one-frame", 1);
        let replay = replay_session(&one_frame, &protocol);
        let replayed = replay
            .scene()
            .expect("the replay holds a scene")
            .derived()
            .iter()
            .find_map(|entry| entry.spec().pixel_classifier())
            .expect("the replay stages the classifier");
        assert_eq!(replayed.model(), Some(&source_model));
        assert_eq!(
            replayed.strokes().len(),
            1,
            "the replay drops annotations from frames the target image lacks"
        );
        assert_eq!(replayed.strokes()[0].frame(), 0);
        let output = target_root.join("pixel-transfer-batch");
        let _ = run_batch_protocol(&protocol, &one_frame, &output, None);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&target_root);
        if let Some(parent) = one_frame.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}
