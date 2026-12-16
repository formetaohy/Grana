use super::*;
use grana_i18n::what::What;

use crate::task::Task;
use grana_i18n::notice::Notice;
use grana_pipeline::replay::{
    Applied, Env as ReplayEnv, Next as ReplayNext, Replay, ReplayError, Work as ReplayWork,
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
            .map(|named| NamedViewSpec::of(named.name.clone(), ViewSpec::of(&named.view, time)))
            .collect();
        let protocol = Protocol::capture(
            scene,
            &self.document.measure,
            protocol,
            views,
            self.fingerprint,
            self.protocol.as_ref(),
        )
        .map_err(|error| Fault::external(error.to_string()))?;
        match self.stitch_spec.clone() {
            Some(stitch) => protocol
                .with_stitch(stitch)
                .map_err(|error| Fault::external(error.to_string())),
            None => Ok(protocol),
        }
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
            let group = source
                .as_ref()
                .and_then(|source| source.group())
                .map(str::to_string)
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
        let running = Arc::clone(&work);
        let task = Task::spawn(grana_exec::Role::Compute, move |cancel, sink| {
            let mut finished = false;
            let mut forward = |event: grana_pipeline::Event| {
                if matches!(event, grana_pipeline::Event::Done) {
                    finished = true;
                }
                sink(event);
            };
            match running.run(cancel, &mut forward) {
                Ok(()) => {
                    if !finished && !cancel.cancelled() {
                        sink(grana_pipeline::Event::Done);
                    }
                }
                Err(fault) => sink(grana_pipeline::Event::Failed(fault)),
            }
        });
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
                        Ok(Applied::None) => {}
                        Ok(Applied::Progress { time, done, total }) => {
                            self.record_progress(active.job, time, done, total);
                        }
                        Ok(Applied::Stale) => {
                            self.notices
                                .say(Message::info(Notice::SuperResolutionImageFinishedAfter));
                        }
                        Ok(Applied::Report {
                            set,
                            revision,
                            report,
                        }) => {
                            self.localization.install(set, revision, *report);
                        }
                        Ok(Applied::Clusters {
                            localizations,
                            molecules,
                            ..
                        }) => {
                            self.notices
                                .say(Message::info(Notice::ClusteredLocalizations(
                                    localizations,
                                    molecules,
                                )));
                        }
                        Ok(Applied::Label { .. }) => {}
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
                self.document.coloc_thresholds = None;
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
                if let Applied::Label {
                    path,
                    name,
                    frames,
                    labels,
                    ..
                } = applied
                {
                    if !self.label_images.contains(&name) {
                        self.label_images.push(name);
                        self.label_images.sort();
                    }
                    self.notices
                        .say(Message::info(Notice::WroteLabels(labels, frames, path)));
                    self.touch();
                }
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
        self.document.coloc_thresholds = None;
        self.progress.retain(|progress| progress.job != job);
        let fault = match error {
            ReplayError::Notice(notice) => {
                self.notices.say(Message::error(notice));
                return;
            }
            ReplayError::Fault(fault) => fault,
        };
        if let Some(set) = job_set(job)
            && matches!(job, Job::Detect(_))
        {
            if let Some(scene) = self.document.scene.as_mut() {
                scene.end_replace(set);
            }
            if let Some(fallback) = active.fallback {
                self.rollback(fallback);
                self.notices
                    .say(Message::error(Notice::AnalysisStoppedKept(fault)));
                return;
            }
        }
        if let Some(set) = job_set(job)
            && matches!(job, Job::Import(_))
        {
            self.remove_object(set);
        }
        let (what, subject) = self.replay_job_context(job);
        self.notices.say(Message::error(Notice::context(
            what,
            subject,
            Notice::fault(fault),
        )));
    }

    fn replay_job_context(&self, job: Job) -> (What, String) {
        match job {
            Job::Detect(set) | Job::Recut(set) => (What::Detecting, self.object_name(set)),
            Job::Import(set) => (What::Importing, self.object_name(set)),
            Job::Track(set) => (What::Tracing, self.object_name(set)),
            Job::ObjectColoc(set) => (What::Measuring, self.object_name(set)),
            Job::Localizations(set) | Job::Clusters(set) => {
                (What::Detecting, self.object_name(set))
            }
            Job::Edit(set) | Job::Label(set) => (What::Replaying, self.object_name(set)),
            Job::Relation { source, .. } => (What::Analysis, self.object_name(source)),
            Job::Coloc => (What::Analysis, self.dataset_name()),
            Job::Drift | Job::Register => (What::Registering, self.dataset_name()),
            Job::Calibrate => (What::Calibrating, self.dataset_name()),
        }
    }

    pub(super) fn present_recipe(&mut self) {
        let Some(replay) = self.replay.take() else {
            return;
        };
        self.document.coloc_thresholds = None;
        let Some(protocol) = self.protocol.clone() else {
            return;
        };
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
            if let Some(timeline) = view.timeline() {
                self.restore_timeline(timeline);
            }
            if let Some(export) = view.export() {
                self.document.export = export;
            }
            self.document.view = Some(ViewState {
                camera: view.camera(),
                timeline: self.document.timeline.clone(),
                export: self.document.export,
            });
        }
        if !protocol.views().is_empty() {
            self.document.views = protocol
                .views()
                .iter()
                .map(|named| {
                    NamedView::new(
                        named.name().to_string(),
                        ViewState {
                            camera: named.view().camera(),
                            timeline: named
                                .view()
                                .timeline()
                                .unwrap_or_else(|| self.document.timeline.clone()),
                            export: named.view().export().unwrap_or(self.document.export),
                        },
                    )
                })
                .collect();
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
        self.document.coloc_thresholds = None;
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
    use grana_pipeline::{Batch, BatchEvent, Outcome, Plan, discover};
    use std::sync::Arc;
    use zarrs::array::data_type::uint8;
    use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
    use zarrs::filesystem::FilesystemStore;
    use zarrs::group::GroupBuilder;
    use zarrs::storage::ReadableWritableStorageTraits;

    type Store = Arc<dyn ReadableWritableStorageTraits>;

    fn write_group(store: &Store, path: &str, attributes: serde_json::Value) {
        let mut builder = GroupBuilder::new();
        if let serde_json::Value::Object(object) = attributes {
            builder.attributes(object);
        }
        builder
            .build(store.clone(), path)
            .expect("the fixture group builds")
            .store_metadata()
            .expect("the fixture group metadata writes");
    }

    fn write_array(store: &Store, path: &str, shape: &[u64], values: &[u8]) {
        let array = ArrayBuilder::new(
            shape.to_vec(),
            shape.to_vec(),
            uint8(),
            FillValue::from(0u8),
        )
        .build(store.clone(), path)
        .expect("the fixture array builds");
        array.store_metadata().expect("the array metadata writes");
        let ranges: Vec<_> = shape.iter().map(|extent| 0..*extent).collect();
        array
            .store_array_subset(&ArraySubset::new_with_ranges(&ranges), values)
            .expect("the fixture values write");
    }

    fn write_fixture(name: &str) -> PathBuf {
        let root = std::env::temp_dir()
            .join(format!(
                "grana-session-replay-{name}-{}",
                std::process::id()
            ))
            .join("image.ome.zarr");
        let _ = std::fs::remove_dir_all(root.parent().expect("the fixture has a parent"));
        std::fs::create_dir_all(&root).expect("the fixture directory is created");
        let store: Store = Arc::new(FilesystemStore::new(&root).expect("the fixture store opens"));
        write_group(
            &store,
            "/",
            serde_json::json!({
                "ome": {
                    "version": "0.5",
                    "multiscales": [{
                        "name": "fixture",
                        "axes": [
                            { "name": "t", "type": "time" },
                            { "name": "c", "type": "channel" },
                            { "name": "z", "type": "space", "unit": "micrometer" },
                            { "name": "y", "type": "space", "unit": "micrometer" },
                            { "name": "x", "type": "space", "unit": "micrometer" },
                        ],
                        "datasets": [{
                            "path": "0",
                            "coordinateTransformations": [
                                { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0, 1.0] }
                            ],
                        }],
                    }],
                    "omero": { "channels": [
                        { "label": "signal", "color": "FF0000", "window": { "min": 0, "max": 255 } },
                        { "label": "second", "color": "00FF00", "window": { "min": 0, "max": 255 } },
                    ] },
                },
            }),
        );
        let (frames, channels, depth, height, width) = (2usize, 2usize, 8usize, 32usize, 32usize);
        let mut values = vec![0u8; frames * channels * depth * height * width];
        let blobs = [
            ([3.0f32, 10.0, 11.0], [3.0f32, 20.0, 18.0]),
            ([4.0f32, 11.0, 12.0], [4.0f32, 21.0, 19.0]),
        ];
        let channel_offsets = [0.0f32, 0.5];
        for (frame, frame_blobs) in blobs.iter().enumerate() {
            for (channel, offset) in channel_offsets.iter().enumerate() {
                for centre in [frame_blobs.0, frame_blobs.1] {
                    let centre = [centre[0], centre[1] + offset, centre[2]];
                    for z in 0..depth {
                        for y in 0..height {
                            for x in 0..width {
                                let distance = (z as f32 - centre[0]).powi(2)
                                    + (y as f32 - centre[1]).powi(2)
                                    + (x as f32 - centre[2]).powi(2);
                                let value = (255.0 * (-distance / 2.0).exp()).round() as u8;
                                let index = (((frame * channels + channel) * depth + z) * height
                                    + y)
                                    * width
                                    + x;
                                values[index] = values[index].saturating_add(value);
                            }
                        }
                    }
                }
            }
        }
        write_array(
            &store,
            "/0",
            &[
                frames as u64,
                channels as u64,
                depth as u64,
                height as u64,
                width as u64,
            ],
            &values,
        );
        root
    }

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
        let mut writer = Vec::new();
        table
            .write_csv(&mut writer, &mut |_, _| {})
            .expect("the table writes its csv");
        String::from_utf8(writer).expect("the csv is utf8")
    }

    #[test]
    fn batch_and_interactive_replay_agree() {
        crate::test_ledger();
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
    fn batch_and_interactive_localization_replay_agree() {
        crate::test_ledger();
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
        let _ = std::fs::remove_dir_all(&root);
    }
}
