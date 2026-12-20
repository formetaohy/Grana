use super::*;
use grana_i18n::what::What;

use grana_pipeline::replay::{Applied, Env as ReplayEnv, ReplayError, Work};

use grana_i18n::notice::Notice;

enum EventFate {
    Current,
    Skip,
    Discard,
}

impl Session {
    pub(super) fn job_context(&self, job: Job) -> (What, String) {
        match job {
            Job::Detect(set) | Job::Recut(set) => (What::Detecting, self.object_name(set)),
            Job::Import(set) => (What::Importing, self.object_name(set)),
            Job::Track(set) => (What::Tracing, self.object_name(set)),
            Job::ObjectColoc(set) | Job::DistanceProfile(set) => {
                (What::Measuring, self.object_name(set))
            }
            Job::Localizations(set) | Job::Clusters(set) => {
                (What::Detecting, self.object_name(set))
            }
            Job::Relation { source, .. } => (What::Analysis, self.object_name(source)),
            Job::Coloc => (What::Analysis, self.dataset_name()),
            Job::Drift | Job::Register => (What::Registering, self.dataset_name()),
            Job::Calibrate => (What::Calibrating, self.dataset_name()),
            Job::Edit(set) | Job::Label(set) => (What::Replaying, self.object_name(set)),
        }
    }

    pub(super) fn say_plan_error(&mut self, job: Job, error: ReplayError) {
        let notice = match error {
            ReplayError::Notice(notice) => notice,
            ReplayError::Fault(fault) => {
                let (what, subject) = self.job_context(job);
                Notice::context(what, subject, Notice::fault(fault))
            }
        };
        self.notices.say(Message::error(notice));
    }

    pub(super) fn fail_work(
        &mut self,
        job: Job,
        fault: grana_i18n::Fault,
        fallback: Option<grana_scene::SetState>,
    ) {
        grana_log::error!(target: "grana::analysis", job = ?job, %fault, "an analysis job failed");
        self.progress.retain(|progress| progress.job != job);
        match job {
            Job::Detect(set) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.end_replace(set);
                }
            }
            Job::Import(set) => self.remove_object(set),
            _ => {}
        }
        if matches!(job, Job::Detect(_) | Job::Recut(_))
            && let Some(state) = fallback
        {
            self.rollback(state);
            self.notices
                .say(Message::error(Notice::AnalysisStoppedKept(fault)));
            return;
        }
        let (what, subject) = self.job_context(job);
        self.notices.say(Message::error(Notice::context(
            what,
            subject,
            Notice::fault(fault),
        )));
    }

    pub(super) fn note_applied(
        &mut self,
        job: Job,
        input: Option<&Input>,
        applied: Applied,
    ) -> bool {
        match applied {
            Applied::None => false,
            Applied::Progress { time, done, total } => {
                self.record_progress(job, time, done, total);
                true
            }
            Applied::Stale => {
                self.notices
                    .say(Message::info(Notice::SuperResolutionImageFinishedAfter));
                true
            }
            Applied::Report {
                set,
                revision,
                report,
            } => {
                self.localization.install(set, revision, *report);
                true
            }
            Applied::Clusters {
                localizations,
                molecules,
                ..
            } => {
                self.notices
                    .say(Message::info(Notice::ClusteredLocalizations(
                        localizations,
                        molecules,
                    )));
                true
            }
            Applied::Label {
                path,
                name,
                frames,
                labels,
                ..
            } => {
                if !self.label_images.contains(&name) {
                    self.label_images.push(name);
                    self.label_images.sort();
                }
                self.notices
                    .say(Message::info(Notice::WroteLabels(labels, frames, path)));
                self.touch();
                true
            }
            Applied::Drift { drift, summary } => {
                if let Some((segments, fallback)) = summary {
                    self.notices
                        .say(Message::info(Notice::DriftAligned(segments, fallback)));
                }
                let current = matches!(input, Some(Input::Drift(held)) if self.drift_current(held));
                if current {
                    self.install_drift(drift);
                } else {
                    self.notices.say(Message::info(
                        Notice::DriftCorrectionFinishedAfterLocalizations,
                    ));
                }
                true
            }
            Applied::Registration {
                registration,
                summary,
            } => {
                if let Some((channels, pairs, residual)) = summary {
                    self.notices.say(Message::info(Notice::RegisteredChannels(
                        channels,
                        pairs,
                        residual * 1000.0,
                    )));
                }
                let current =
                    matches!(input, Some(Input::Register(held)) if self.register_current(held));
                if current {
                    self.install_registration(registration);
                } else {
                    self.notices.say(Message::info(
                        Notice::ChannelRegistrationFinishedAfterLocalizations,
                    ));
                }
                true
            }
            Applied::Calibration {
                source,
                psf,
                beads,
                iterations,
            } => {
                if job == Job::Calibrate
                    && self.add_restore_channel(source, Psf::Measured(*psf), iterations)
                {
                    self.notices
                        .say(Message::info(Notice::CalibratedBeads(beads)));
                }
                true
            }
        }
    }

    fn work_event_fate(
        &mut self,
        job: Job,
        input: &Option<Input>,
        event: &Event,
        retracked: &mut Vec<ObjectSetId>,
    ) -> EventFate {
        match (job, event) {
            (Job::Detect(set), Event::Frame { .. }) => {
                if self.detect_input(set).as_ref() != input.as_ref() {
                    EventFate::Skip
                } else {
                    EventFate::Current
                }
            }
            (
                Job::Import(set),
                Event::Frame { .. } | Event::Localization { .. } | Event::Tracks(_),
            ) => {
                if self.import_input(set).as_ref() != input.as_ref() {
                    EventFate::Skip
                } else {
                    EventFate::Current
                }
            }
            (
                Job::Relation {
                    source,
                    target,
                    shift,
                },
                Event::Relation { .. },
            ) => {
                if self.relation_input(source, target, shift).as_ref() != input.as_ref() {
                    EventFate::Skip
                } else {
                    EventFate::Current
                }
            }
            (Job::Track(set), Event::Tracks(_)) => {
                if self.track_input(set).as_ref() != input.as_ref() {
                    retracked.push(set);
                    EventFate::Discard
                } else {
                    EventFate::Current
                }
            }
            (Job::Coloc, Event::Coloc { .. }) => {
                if self.coloc_input().as_ref() != input.as_ref() {
                    self.notices.say(Message::info(
                        Notice::ColocalizationFinishedAfterChannelsDrift,
                    ));
                    EventFate::Discard
                } else {
                    EventFate::Current
                }
            }
            (Job::ObjectColoc(set), Event::ObjectColoc { .. }) => {
                if self.object_coloc_input(set).as_ref() != input.as_ref() {
                    self.notices.say(Message::info(
                        Notice::ObjectColocalizationFinishedAfterObjects,
                    ));
                    EventFate::Discard
                } else {
                    EventFate::Current
                }
            }
            (Job::DistanceProfile(set), Event::DistanceProfile { .. }) => {
                if self.distance_profile_input(set).as_ref() != input.as_ref() {
                    self.notices
                        .say(Message::info(Notice::DistanceProfileFinishedAfterObjects));
                    EventFate::Discard
                } else {
                    EventFate::Current
                }
            }
            _ => EventFate::Current,
        }
    }

    fn frame_tables(frame: &ObjectFrame) -> Option<(Vec<u32>, grana_object::ObjectIds)> {
        match frame {
            ObjectFrame::Surfaces(surfaces) => {
                Some((surfaces.sources().to_vec(), surfaces.ids().clone()))
            }
            ObjectFrame::Spots(spots) => Some((spots.sources().to_vec(), spots.ids().clone())),
            ObjectFrame::Filaments(filaments) => {
                Some((filaments.sources().to_vec(), filaments.ids().clone()))
            }
            ObjectFrame::Spines(spines) => Some((spines.sources().to_vec(), spines.ids().clone())),
            ObjectFrame::Cells(_) => None,
        }
    }
    pub(super) fn sample_profile(&mut self, id: AnnotationId) {
        let prepared = self.document.scene.as_ref().and_then(|scene| {
            let annotation = scene.annotations.get(id)?;
            let end = annotation.kind().end()?;
            let line = grana_profile::Line::new(annotation.kind().anchor(), end);
            let names = scene
                .dataset
                .channels()
                .iter()
                .map(|channel| channel.name().to_string())
                .collect::<Vec<_>>();
            let spacing = scene.dataset.voxel_size().min_element().max(1.0e-4);
            let time = annotation.frame().unwrap_or(scene.time());
            let warps = scene.drift_warps(time);
            let context = scene.sampling_context(time);
            Some((
                line,
                names,
                spacing,
                time,
                warps,
                context,
                annotation.name().to_string(),
            ))
        });
        let Some((line, names, spacing, time, warps, context, annotation_name)) = prepared else {
            self.notices.say(Message::error(
                Notice::ChooseDistanceAnnotationSampleProfile,
            ));
            return;
        };
        let Some(channels) = self.analysis_channels() else {
            self.notices
                .say(Message::error(Notice::OpenDatasetSamplingProfile));
            return;
        };
        let cancel = grana_sync::Cancel::new();
        let source = grana_pipeline::ProfileSource::new(&channels, time, warps, &cancel);
        match source.profile(line, spacing, &names, context) {
            Ok(profile) => {
                let samples = profile.samples().len();
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.annotations.set_profile(id, Some(profile));
                    self.notices.say(Message::info(Notice::SampledProfile(
                        samples,
                        names.len(),
                        line.length(),
                        grana_measure::Unit::length(scene.space())
                            .suffix()
                            .to_string(),
                    )));
                }
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Sampling,
                annotation_name,
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn sample_kymograph(&mut self, id: AnnotationId) {
        let prepared = self.document.scene.as_ref().and_then(|scene| {
            let annotation = scene.annotations.get(id)?;
            let end = annotation.kind().end()?;
            let line = grana_profile::Line::new(annotation.kind().anchor(), end);
            let names = scene
                .dataset
                .channels()
                .iter()
                .map(|channel| channel.name().to_string())
                .collect::<Vec<_>>();
            let spacing = scene.dataset.voxel_size().min_element().max(1.0e-4);
            let sources = (0..scene.frame_count())
                .map(|time| (time, scene.drift_warps(time), scene.sampling_context(time)))
                .collect::<Vec<_>>();
            Some((line, names, spacing, sources, annotation.name().to_string()))
        });
        let Some((line, names, spacing, sources, annotation_name)) = prepared else {
            self.notices.say(Message::error(
                Notice::ChooseDistanceAnnotationSampleKymograph,
            ));
            return;
        };
        let Some(channels) = self.analysis_channels() else {
            self.notices
                .say(Message::error(Notice::OpenDatasetSamplingKymograph));
            return;
        };
        let cancel = grana_sync::Cancel::new();
        let mut profiles = Vec::with_capacity(sources.len());
        for (time, warps, context) in sources {
            let source = grana_pipeline::ProfileSource::new(&channels, time, warps, &cancel);
            match source.profile(line, spacing, &names, context) {
                Ok(profile) => profiles.push(profile),
                Err(detail) => {
                    self.notices.say(Message::error(Notice::context(
                        What::Sampling,
                        annotation_name,
                        Notice::fault(detail),
                    )));
                    return;
                }
            }
        }
        let kymograph = grana_profile::Kymograph::from_profiles(profiles);
        let frames = kymograph.frame_count();
        let samples = kymograph.sample_count();
        let channels = kymograph.names().len();
        if let Some(scene) = self.document.scene.as_mut() {
            scene.annotations.set_kymograph(id, Some(kymograph));
            self.notices.say(Message::info(Notice::SampledKymograph {
                frames,
                samples,
                channels,
            }));
        }
    }

    pub(super) fn point_sample_stale(&self, id: AnnotationId) -> bool {
        let Some(scene) = self.document.scene.as_ref() else {
            return false;
        };
        let Some(annotation) = scene.annotations.get(id) else {
            return false;
        };
        if annotation.kind().tag() != grana_scene::AnnotationTag::Point {
            return false;
        }
        let time = annotation.sample_frame(scene.time());
        match annotation.sample(time) {
            Some(sample) => sample.context() != scene.sampling_context(time),
            None => true,
        }
    }

    pub(super) fn sample_point(&mut self, id: AnnotationId) {
        let prepared = self.document.scene.as_ref().and_then(|scene| {
            let annotation = scene.annotations.get(id)?;
            let at = annotation.kind().as_point()?;
            let time = annotation.sample_frame(scene.time());
            let names = scene
                .dataset
                .channels()
                .iter()
                .map(|channel| channel.name().to_string())
                .collect::<Vec<_>>();
            Some((
                at,
                time,
                scene.point_reach(),
                scene.sampling_context(time),
                names,
                scene.drift_warps(time),
                annotation.name().to_string(),
            ))
        });
        let Some((at, time, reach, context, names, warps, point_name)) = prepared else {
            self.notices.say(Message::error(
                Notice::ChooseMeasurementPointSampleIntensities,
            ));
            return;
        };
        let Some(channels) = self.analysis_channels() else {
            self.notices
                .say(Message::error(Notice::OpenDatasetSamplingMeasurementPoint));
            return;
        };
        let sampler = grana_pipeline::points::Sampler::new(channels, grana_sync::Cancel::new());
        let table = match grana_scene::PointSampler::sample(&sampler, time, &[at], reach, &warps) {
            Ok(table) => table,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Sampling,
                    point_name,
                    Notice::fault(detail),
                )));
                return;
            }
        };
        if table.channels() != names.len() {
            self.notices
                .say(Message::error(Notice::PointSamplerMeasuredAnotherChannel));
            return;
        }
        let values = (0..names.len())
            .map(|channel| table.object(0, channel))
            .collect::<Vec<_>>();
        let means = names
            .iter()
            .zip(&values)
            .filter_map(|(name, statistics)| {
                statistics.map(|statistics| format!("{name} {:.2}", statistics.mean()))
            })
            .collect::<Vec<_>>();
        let sample = grana_scene::PointSample::new(context, values);
        let stored = self
            .document
            .scene
            .as_mut()
            .is_some_and(|scene| scene.annotations.set_sample(id, time, sample));
        self.notices.say(match (stored, means.is_empty()) {
            (false, _) => Message::error(Notice::MeasurementPointLeftSceneSampled),
            (true, true) => Message::error(Notice::PointSamplesVoxelDatasetAt),
            (true, false) => Message::info(Notice::MeasuredPoint(time + 1, means.join(" · "))),
        });
    }

    pub(super) fn analysable(&mut self) -> bool {
        if self.document.scene.is_none() {
            self.notices
                .say(Message::error(Notice::OpenDatasetAnalysing));
            return false;
        }
        true
    }

    pub(super) fn poll_analysis(&mut self) -> bool {
        let mut updates: Vec<(usize, Job, Event)> = Vec::new();
        let deadline = Instant::now() + DRAIN;
        for (index, analysis) in self.analysis.iter().enumerate() {
            let job = analysis.job();
            while Instant::now() < deadline {
                match analysis.poll() {
                    Poll::Event(event) => {
                        let terminal = matches!(event, Event::Done | Event::Failed(_));
                        updates.push((index, job, event));
                        if terminal {
                            break;
                        }
                    }
                    Poll::Empty => break,
                    Poll::Closed => {
                        updates.push((
                            index,
                            job,
                            Event::Failed(grana_i18n::Fault::InternalFault {
                                subject: "the analysis".to_string(),
                                detail: "the worker stopped".to_string(),
                            }),
                        ));
                        break;
                    }
                }
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        let inputs: Vec<Option<Input>> = self
            .analysis
            .iter()
            .map(|analysis| analysis.input().cloned())
            .collect();
        let works: Vec<Arc<Work>> = self.analysis.iter().map(Analysis::work).collect();
        let mut repaint = false;
        let mut removed = Vec::new();
        let mut finished = vec![false; self.analysis.len()];
        let mut discard = vec![false; self.analysis.len()];
        let mut detected = Vec::new();
        let mut imported = Vec::new();
        let mut recutted = Vec::new();
        let mut restarted = Vec::new();
        let mut restarted_imports = Vec::new();
        let mut restarted_relations = Vec::new();
        let mut retracked = Vec::new();
        let mut labels_finished = false;
        let mut failures: Vec<(Job, grana_i18n::Fault, Option<grana_scene::SetState>)> = Vec::new();

        for (index, job, event) in updates {
            if index >= self.analysis.len() || finished[index] {
                continue;
            }
            repaint = true;
            let work = Arc::clone(&works[index]);
            match event {
                Event::Progress { time, done, total } => {
                    self.record_progress(job, time, done, total);
                }
                Event::Done => {
                    self.progress.retain(|progress| progress.job != job);
                    finished[index] = true;
                    removed.push(index);
                    if discard[index] {
                        continue;
                    }
                    if let Job::Recut(set) = job {
                        if !self.recut_current(index, set) {
                            let restart = self
                                .document
                                .scene
                                .as_ref()
                                .and_then(|scene| scene.objects.get(set))
                                .filter(|object| object.detected() > 0)
                                .and_then(|object| match object.params() {
                                    ObjectParams::Surfaces(params) => Some(params.cut()),
                                    ObjectParams::Spots(_)
                                    | ObjectParams::Filaments(_)
                                    | ObjectParams::Cells(_)
                                    | ObjectParams::Spines(_) => None,
                                });
                            match restart {
                                Some(cut) => {
                                    self.recut = Some((set, cut));
                                    self.notices
                                        .say(Message::info(Notice::CutFinishedAfterGeometryOr));
                                }
                                None => {
                                    self.notices.say(Message::info(
                                        Notice::CutFinishedAfterGeometryMeasured,
                                    ));
                                }
                            }
                        } else {
                            recutted.push(set);
                        }
                        continue;
                    }
                    if let Job::Label(_) = job {
                        let settled = match self.document.scene.as_mut() {
                            Some(scene) => work.settle(scene),
                            None => Err(grana_i18n::Fault::DatasetNotOpen),
                        };
                        match settled {
                            Ok(applied) => {
                                repaint |= self.note_applied(job, inputs[index].as_ref(), applied);
                            }
                            Err(fault) => self.labels_failed.push(fault),
                        }
                        labels_finished = true;
                        continue;
                    }
                    if let Job::Import(set) = job
                        && self.analysis[index].input() != inputs[index].as_ref()
                    {
                        let fallback = self.analysis[index].take_fallback();
                        restarted_imports.push((set, fallback));
                        continue;
                    }
                    let settled = match self.document.scene.as_mut() {
                        Some(scene) => work.settle(scene),
                        None => Err(grana_i18n::Fault::DatasetNotOpen),
                    };
                    match settled {
                        Ok(applied) => {
                            repaint |= self.note_applied(job, inputs[index].as_ref(), applied);
                            match job {
                                Job::Detect(set) => {
                                    if self.detect_input(set).as_ref() != inputs[index].as_ref() {
                                        restarted.push(set);
                                    } else {
                                        detected.push(set);
                                    }
                                }
                                Job::Import(set) => imported.push(set),
                                Job::Relation {
                                    source,
                                    target,
                                    shift,
                                } if self.relation_input(source, target, shift).as_ref()
                                    != inputs[index].as_ref()
                                    && self.relation_present(source, target, shift) =>
                                {
                                    restarted_relations.push((source, target, shift));
                                }
                                _ => {}
                            }
                        }
                        Err(fault) => {
                            let fallback = self.analysis[index].take_fallback();
                            failures.push((job, fault, fallback));
                        }
                    }
                }
                Event::Failed(fault) => {
                    finished[index] = true;
                    removed.push(index);
                    if let Job::Label(_) = job {
                        self.labels_failed.push(fault);
                        labels_finished = true;
                        continue;
                    }
                    let fallback = self.analysis[index].take_fallback();
                    failures.push((job, fault, fallback));
                }
                event => {
                    if discard[index] {
                        continue;
                    }
                    if let Job::Recut(set) = job
                        && matches!(&event, Event::Frame { .. })
                    {
                        let stale = !self.recut_current(index, set);
                        if !stale {
                            let outcome = match self.document.scene.as_mut() {
                                Some(scene) => work.apply(scene, event),
                                None => Err(grana_i18n::Fault::DatasetNotOpen),
                            };
                            match outcome {
                                Ok(applied) => {
                                    repaint |=
                                        self.note_applied(job, inputs[index].as_ref(), applied);
                                }
                                Err(detail) => {
                                    self.notices.say(Message::error(Notice::fault(detail)));
                                }
                            }
                        }
                        let input = if stale { None } else { self.recut_input(set) };
                        if let Some(analysis) = self.analysis.get_mut(index) {
                            analysis.update_input(input);
                        }
                        continue;
                    }
                    match self.work_event_fate(job, &inputs[index], &event, &mut retracked) {
                        EventFate::Current => {}
                        EventFate::Skip => continue,
                        EventFate::Discard => {
                            discard[index] = true;
                            continue;
                        }
                    }
                    let held = match (&job, &event) {
                        (Job::Import(_), Event::Frame { frame, .. }) => {
                            Some(Self::frame_tables(frame))
                        }
                        _ => None,
                    };
                    let outcome = match self.document.scene.as_mut() {
                        Some(scene) => work.apply(scene, event),
                        None => Err(grana_i18n::Fault::DatasetNotOpen),
                    };
                    match outcome {
                        Ok(applied) => {
                            if matches!(applied, Applied::Stale) {
                                discard[index] = true;
                            }
                            if let (Some(Some((sources, ids))), Job::Import(set)) = (held, job) {
                                self.attach_feature_tables(set, &sources, &ids);
                            }
                            repaint |= self.note_applied(job, inputs[index].as_ref(), applied);
                        }
                        Err(fault) => {
                            finished[index] = true;
                            removed.push(index);
                            let fallback = self
                                .analysis
                                .get_mut(index)
                                .and_then(Analysis::take_fallback);
                            failures.push((job, fault, fallback));
                        }
                    }
                }
            }
        }
        removed.sort_unstable();
        removed.dedup();
        for index in removed.into_iter().rev() {
            self.analysis.remove(index);
        }
        for (job, fault, fallback) in failures {
            self.fail_work(job, fault, fallback);
        }
        if labels_finished {
            self.start_next_label();
        }
        for (set, fallback) in restarted_imports {
            if let Some(state) = fallback {
                self.rollback(state);
            }
            self.start_import(set);
            if self
                .analysis
                .iter()
                .any(|analysis| analysis.job() == Job::Import(set))
            {
                self.notices
                    .say(Message::info(Notice::ImportFinishedAfterDriftOr));
            } else {
                self.notices
                    .say(Message::error(Notice::ImportFinishedAfterDriftOr2));
            }
        }
        for (source, target, shift) in restarted_relations {
            if !self.resume.contains(&(source, target, shift)) {
                self.resume.push((source, target, shift));
            }
            self.resume_relations(source);
            self.notices
                .say(Message::info(Notice::RelationFinishedAfterObjectsRelated));
        }
        let startable = self.recut.is_some_and(|(set, _)| {
            !self
                .analysis
                .iter()
                .any(|analysis| analysis.job() == Job::Recut(set))
        });
        if startable && let Some((set, cut)) = self.recut.take() {
            self.start_recut(set, cut);
        }
        for (set, recut) in detected
            .into_iter()
            .map(|set| (set, false))
            .chain(imported.into_iter().map(|set| (set, false)))
            .chain(recutted.into_iter().map(|set| (set, true)))
        {
            if self.recut.is_some_and(|(pending, _)| pending == set)
                || self
                    .analysis
                    .iter()
                    .any(|analysis| analysis.job() == Job::Recut(set))
            {
                continue;
            }
            if recut {
                self.defer_relations(set);
            }
            if let Some(scene) = self.document.scene.as_mut() {
                let applied = if recut {
                    scene.reapply_hidden(set)
                } else {
                    scene.apply_curation(set)
                };
                if let Err(detail) = applied {
                    self.notices.say(Message::error(Notice::context(
                        What::Analysis,
                        self.object_name(set),
                        Notice::fault(detail),
                    )));
                    continue;
                }
            }
            let carried_tracks = self
                .document
                .scene
                .as_ref()
                .and_then(|scene| scene.objects.get(set))
                .is_some_and(|object| object.tracks().is_some());
            if !carried_tracks {
                self.start_tracks(set);
            }
            self.resume_relations(set);
            if self.replay.is_none() {
                self.refresh_dependents(set);
            }
        }
        for set in restarted {
            self.start_detect(set);
        }
        for set in retracked {
            self.start_tracks(set);
        }
        repaint
    }
    pub(super) fn train_classifier(&mut self, set: ObjectSetId, features: Vec<String>) {
        if self.loading.is_some() || self.document.scene.is_none() {
            return;
        }
        if self.document.measure.set() != Some(set) {
            self.notices
                .say(Message::error(Notice::SelectObjectSetStatisticsPanel));
            return;
        }
        if self.document.measure.group() != Group::Object {
            self.notices
                .say(Message::error(Notice::SwitchStatisticsTableObjectsTraining));
            return;
        }
        let Some(rows) = self
            .document
            .measure
            .current_rows()
            .map(|rows| rows.rows().to_vec())
        else {
            self.notices
                .say(Message::error(Notice::ObjectSetHoldsMeasurementTable));
            return;
        };
        if rows.is_empty() {
            self.notices
                .say(Message::error(Notice::GateObjectsStatisticsFiltersTraining));
            return;
        }
        if features.is_empty() {
            self.notices
                .say(Message::error(Notice::ChooseAtLeastOneMeasurement));
            return;
        }
        let outcome = self
            .document
            .scene
            .as_mut()
            .expect("the classifier names a scene")
            .train_classifier(set, &features, &rows);
        self.report_classifier(set, outcome);
    }

    pub(super) fn train_labelled_classifier(&mut self, set: ObjectSetId, features: Vec<String>) {
        if self.loading.is_some() || self.document.scene.is_none() {
            return;
        }
        if features.is_empty() {
            self.notices
                .say(Message::error(Notice::ChooseAtLeastOneMeasurement));
            return;
        }
        let outcome = self
            .document
            .scene
            .as_mut()
            .expect("the classifier names a scene")
            .train_labelled_classifier(set, &features);
        self.report_classifier(set, outcome);
    }

    pub(super) fn report_classifier(&mut self, set: ObjectSetId, outcome: Result<(), Fault>) {
        match outcome {
            Ok(()) => {
                let summary = self
                    .document
                    .scene
                    .as_ref()
                    .and_then(|scene| scene.objects.get(set))
                    .and_then(|set| set.classifier())
                    .map(|classifier| grana_i18n::notice::Notice::ClassifierTrained {
                        measurements: classifier.features().len(),
                        classes: classifier.classes().len(),
                        accuracy: classifier.accuracy(),
                    });
                self.notices.offer(summary.map(Message::info));
            }
            Err(detail) => self.notices.say(Message::error(Notice::context(
                What::Analysis,
                self.object_name(set),
                Notice::fault(detail),
            ))),
        }
    }

    pub(super) fn record_progress(&mut self, job: Job, time: u32, done: usize, total: usize) {
        let progress = Progress {
            job,
            time,
            done,
            total,
        };
        if let Some(existing) = self
            .progress
            .iter_mut()
            .find(|progress| progress.job == job)
        {
            *existing = progress;
        } else {
            self.progress.push(progress);
        }
    }

    pub(super) fn cancel(&mut self, job: Job) -> bool {
        let fallback = self.halt(job);
        fallback.is_some_and(|state| self.rollback(state))
    }

    pub(super) fn discard_analysis(&mut self) {
        let jobs = self.analysis.iter().map(Analysis::job).collect::<Vec<_>>();
        for job in jobs {
            self.cancel(job);
        }
        self.progress.clear();
        self.resume.clear();
        self.recut = None;
        self.abort_recipe();
    }

    pub(super) fn halt(&mut self, job: Job) -> Option<grana_scene::SetState> {
        let recipe_match = self
            .replay
            .as_ref()
            .is_some_and(|replay| replay.job() == Some(job));
        let active_match = self
            .replay_task
            .as_ref()
            .is_some_and(|active| active.work.job() == job);
        let mut replay_fallback = None;
        if recipe_match || active_match {
            if let Some(active) = self.replay_task.take() {
                self.progress.retain(|progress| progress.job != active.job);
                if active_match {
                    replay_fallback = active.fallback;
                }
            }
            self.replay = None;
            if let Job::Detect(set) = job
                && let Some(scene) = self.document.scene.as_mut()
            {
                scene.end_replace(set);
            }
        }
        let fallback = self
            .analysis
            .iter_mut()
            .find(|analysis| analysis.job() == job)
            .and_then(Analysis::take_fallback);
        self.analysis.retain(|analysis| analysis.job() != job);
        self.progress.retain(|progress| progress.job != job);
        if let Job::Detect(set) = job
            && let Some(scene) = self.document.scene.as_mut()
        {
            scene.end_replace(set);
        }
        replay_fallback.or(fallback)
    }

    fn recut_current(&self, index: usize, set: ObjectSetId) -> bool {
        match (
            self.analysis
                .get(index)
                .and_then(crate::job::Analysis::input),
            self.recut_input(set),
        ) {
            (Some(held), Some(current)) => *held == current,
            _ => false,
        }
    }

    pub(super) fn rollback(&mut self, state: grana_scene::SetState) -> bool {
        let Some(set) = ObjectSetId::from_raw(state.id()) else {
            return false;
        };
        match self.document.scene.as_mut() {
            Some(scene) => match scene.restore_object(state) {
                Ok(true) => {
                    self.resume_relations(set);
                    true
                }
                Ok(false) => false,
                Err(fault) => {
                    self.notices.say(Message::error(Notice::fault(fault)));
                    false
                }
            },
            None => false,
        }
    }

    pub(super) fn defer_relations(&mut self, set: ObjectSetId) {
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let mut pairs = Vec::new();
        for object in scene.objects.iter() {
            for relation in object.relations() {
                let pair = (object.id(), relation.target(), relation.shift());
                if (pair.0 == set || pair.1 == set) && !self.resume.contains(&pair) {
                    pairs.push(pair);
                }
            }
        }
        self.resume.extend(pairs);
    }

    pub(super) fn remeasure_relations(&mut self) -> usize {
        let Some(scene) = self.document.scene.as_ref() else {
            return 0;
        };
        let sets = scene.objects.iter().map(|set| set.id()).collect::<Vec<_>>();
        for set in &sets {
            self.defer_relations(*set);
        }
        let queued = self.resume.len();
        for set in sets {
            self.resume_relations(set);
        }
        queued
    }

    pub(super) fn resume_relations(&mut self, set: ObjectSetId) {
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let busy = |pair: &(ObjectSetId, ObjectSetId, i32)| {
            self.analysis.iter().any(|analysis| {
                matches!(
                    analysis.job(),
                    Job::Detect(id) | Job::Recut(id) if id == pair.0 || id == pair.1
                )
            })
        };
        let ready = self
            .resume
            .iter()
            .copied()
            .filter(|pair| (pair.0 == set || pair.1 == set) && !busy(pair))
            .filter(|pair| {
                scene
                    .objects
                    .get(pair.0)
                    .is_some_and(|object| object.detected() > 0)
                    && scene
                        .objects
                        .get(pair.1)
                        .is_some_and(|object| object.detected() > 0)
            })
            .collect::<Vec<_>>();
        let existing = ready
            .iter()
            .map(|(source, target, shift)| {
                scene
                    .objects
                    .get(*source)
                    .is_some_and(|object| object.relation(*target, *shift).is_some())
            })
            .collect::<Vec<_>>();
        self.resume.retain(|candidate| !ready.contains(candidate));
        for ((source, target, shift), existing) in ready.into_iter().zip(existing) {
            let started = if existing {
                self.start_relation(source, target, shift)
            } else {
                self.add_relation(source, target, shift)
            };
            if !started {
                self.resume.push((source, target, shift));
            }
        }
    }

    pub(super) fn clear_relations(&mut self, set: ObjectSetId) {
        self.analysis.retain(|analysis| {
                !matches!(analysis.job(), Job::Relation { .. } if analysis.job().involves(set))
            });
        self.progress.retain(
            |progress| !matches!(progress.job, Job::Relation { .. } if progress.job.involves(set)),
        );
        if let Some(scene) = self.document.scene.as_mut() {
            scene.clear_relations(set);
        }
    }

    pub(super) fn add_relation(
        &mut self,
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
    ) -> bool {
        let busy = self.analysis.iter().any(|analysis| {
            matches!(
                analysis.job(),
                Job::Detect(id) | Job::Recut(id) if id == source || id == target
            )
        });
        if busy {
            self.notices
                .say(Message::error(Notice::ObjectSetsBeingDetectedThey));
            return false;
        }
        let Some(scene) = self.document.scene.as_mut() else {
            return false;
        };
        if scene
            .objects
            .get(source)
            .is_some_and(|set| set.detected() == 0)
        {
            self.notices
                .say(Message::error(Notice::ObjectSetHoldsObjectsRelate));
            return false;
        }
        if scene
            .objects
            .get(target)
            .is_some_and(|set| set.detected() == 0)
        {
            self.notices
                .say(Message::error(Notice::TargetObjectSetHoldsObjects));
            return false;
        }
        if !scene.add_relation(source, target, shift) {
            return false;
        }
        self.start_relation(source, target, shift)
    }

    pub(super) fn move_relation(
        &mut self,
        source: ObjectSetId,
        target: ObjectSetId,
        from: i32,
        to: i32,
    ) {
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        if !scene.move_relation(source, target, from, to) {
            return;
        }
        self.resume.retain(|pair| *pair != (source, target, from));
        self.cancel(Job::Relation {
            source,
            target,
            shift: from,
        });
        self.start_relation(source, target, to);
    }

    pub(super) fn remove_relation(&mut self, source: ObjectSetId, target: ObjectSetId, shift: i32) {
        self.cancel(Job::Relation {
            source,
            target,
            shift,
        });
        self.resume.retain(|pair| *pair != (source, target, shift));
        if let Some(scene) = self.document.scene.as_mut() {
            scene.remove_relation(source, target, shift);
        }
    }

    pub(super) fn start_relation(
        &mut self,
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
    ) -> bool {
        let job = Job::Relation {
            source,
            target,
            shift,
        };
        if self.analysis.iter().any(|analysis| analysis.job() == job) {
            return true;
        }
        if self.loading.is_some() {
            return false;
        }
        let Some(channels) = self.analysis_channels() else {
            self.notices.say(Message::error(Notice::DatasetOpening));
            return false;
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
                return false;
            };
            (
                grana_pipeline::replay::plan::relation(scene, &env, source, target, shift),
                scene.frame_count() as usize,
            )
        };
        let work = match planned.0 {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(job, error);
                return false;
            }
        };
        let Some(input) = self.relation_input(source, target, shift) else {
            return false;
        };
        self.record_progress(job, 0, 0, planned.1);
        self.analysis
            .push(Analysis::from_work(Arc::new(work)).keyed(input));
        true
    }
    fn relation_present(&self, source: ObjectSetId, target: ObjectSetId, shift: i32) -> bool {
        self.document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(source))
            .is_some_and(|set| set.relation(target, shift).is_some())
    }

    pub(super) fn begin_calibration(&mut self, source: usize, threshold: f32, separation: f32) {
        if !self.analysable() {
            return;
        }
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayCalibratesPointSpread));
            return;
        }
        if self.loading.is_some() {
            return;
        }
        let Some(channels) = self.analysis_channels() else {
            self.notices
                .say(Message::error(Notice::OpenDatasetCalibrating));
            return;
        };
        if self
            .analysis
            .iter()
            .any(|analysis| analysis.job() == Job::Calibrate)
        {
            self.notices.say(Message::error(
                Notice::PointSpreadFunctionCalibrationAlready,
            ));
            return;
        }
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
            grana_pipeline::replay::plan::calibrate(scene, &env, source, threshold, separation)
        };
        let work = match planned {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(Job::Calibrate, error);
                return;
            }
        };
        self.record_progress(Job::Calibrate, 0, 0, 1);
        self.analysis.push(Analysis::from_work(Arc::new(work)));
    }

    pub(super) fn detection_root(&self, set: ObjectSetId) -> Option<ObjectSetId> {
        self.document.scene.as_ref()?.detection_root(set)
    }

    pub(super) fn add_components(&mut self, channel: usize) {
        let outcome = match self.document.scene.as_mut() {
            Some(scene) => scene.add_components(channel),
            None => return,
        };
        match outcome {
            Ok(set) => self.detect_root(set),
            Err(fault) => self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.channel_name(channel),
                Notice::fault(fault),
            ))),
        }
    }

    pub(super) fn detect_root(&mut self, set: ObjectSetId) {
        let Some(root) = self.detection_root(set) else {
            return;
        };
        let provenance = self
            .document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(root))
            .map(|object| object.provenance().clone());
        if let Some(provenance) = provenance {
            if provenance.is_merged() {
                self.notices
                    .say(Message::error(Notice::MergedObjectSetCarriesDetection));
                return;
            }
            if provenance.is_boolean() {
                self.notices
                    .say(Message::error(Notice::BooleanObjectSetCarriesDetection));
                return;
            }
        }
        self.start_detect(root);
    }

    pub(super) fn start_detect(&mut self, set: ObjectSetId) {
        if !self.analysable() {
            return;
        }
        if self.loading.is_some() {
            return;
        }
        if self
            .document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .is_some_and(|object| object.provenance().is_imported())
        {
            self.notices
                .say(Message::error(Notice::ImportedObjectSetMeasuredLabel));
            return;
        }
        if self
            .analysis
            .iter()
            .any(|analysis| analysis.job() == Job::Detect(set))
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
            grana_pipeline::replay::plan::detect(scene, &env, set)
        };
        let work = match planned {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(Job::Detect(set), error);
                return;
            }
        };
        if let Some(state) = self.halt(Job::Recut(set))
            && let Some(scene) = self.document.scene.as_mut()
            && let Err(fault) = scene.restore_object(state)
        {
            self.notices.say(Message::error(Notice::fault(fault)));
        }
        if self.recut.is_some_and(|(pending, _)| pending == set) {
            self.recut = None;
        }
        let fallback = self
            .document
            .scene
            .as_ref()
            .and_then(|scene| scene.object_state(set));
        let _ = self.halt(Job::Track(set));
        if self.replay.is_none() {
            self.defer_relations(set);
            self.clear_relations(set);
        }
        self.record_progress(Job::Detect(set), 0, 0, 0);
        if let Some(scene) = self.document.scene.as_mut()
            && let Err(detail) = grana_pipeline::replay::plan::begin_detect(scene, set)
        {
            self.progress
                .retain(|progress| progress.job != Job::Detect(set));
            self.notices.say(Message::error(Notice::fault(detail)));
            return;
        }
        let Some(input) = self.detect_input(set) else {
            return;
        };
        self.analysis.push(
            Analysis::from_work(Arc::new(work))
                .keyed(input)
                .with_fallback(fallback),
        );
    }
    pub(super) fn recut(&mut self, set: ObjectSetId, previous: ObjectParams, params: ObjectParams) {
        if previous == params {
            return;
        }
        if matches!(params, ObjectParams::Cells(_)) {
            if self.document.scene.is_some() {
                self.start_detect(set);
            }
            return;
        }
        let restore = previous;
        let (ObjectParams::Surfaces(previous), ObjectParams::Surfaces(params)) = (previous, params)
        else {
            self.notices
                .say(Message::info(Notice::DetectObjectSetApplyNew));
            return;
        };
        if previous == params {
            return;
        }
        if previous.threshold() != params.threshold()
            || previous.grain() != params.grain()
            || previous.opening() != params.opening()
            || previous.closing() != params.closing()
        {
            self.notices
                .say(Message::info(Notice::DetectObjectSetApplyNew3));
            return;
        }
        let cut = params.cut();
        if !self.cuttable(set) {
            let merged = self
                .document
                .scene
                .as_ref()
                .and_then(|scene| scene.objects.get(set))
                .is_some_and(|object| object.provenance().is_merged());
            if merged {
                if let Some(target) = self.object_mut(set) {
                    target.set_params(restore);
                }
                self.notices
                    .say(Message::error(Notice::MergedObjectSetOnlyChanges));
                return;
            }
            let detected = self
                .document
                .scene
                .as_ref()
                .and_then(|scene| scene.objects.get(set))
                .is_some_and(|object| object.detected() > 0);
            let detecting = self
                .analysis
                .iter()
                .any(|analysis| matches!(analysis.job(), Job::Detect(id) if id == set));
            if detected && !detecting {
                self.start_detect(set);
            }
            return;
        }
        if self
            .analysis
            .iter()
            .any(|analysis| matches!(analysis.job(), Job::Detect(id) if id == set))
        {
            return;
        }
        if self
            .analysis
            .iter()
            .any(|analysis| analysis.job() == Job::Recut(set))
        {
            self.recut = Some((set, cut));
            return;
        }
        self.start_recut(set, cut);
    }

    pub(super) fn cuttable(&self, set: ObjectSetId) -> bool {
        let Some(scene) = self.document.scene.as_ref() else {
            return false;
        };
        let Some(object) = scene.objects.get(set) else {
            return false;
        };
        object.detected() > 0
            && (0..scene.frame_count()).all(|time| {
                object
                    .frame_handle(time)
                    .as_ref()
                    .and_then(|frame| frame.resident_frame())
                    .is_none_or(|frame| match frame {
                        ObjectFrame::Surfaces(surface) => surface.cuttable(),
                        _ => false,
                    })
            })
    }

    pub(super) fn start_recut(&mut self, set: ObjectSetId, cut: SurfaceCut) {
        let store = self.store();
        let (planned, fallback, total, input) = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            let Some(object) = scene.objects.get(set) else {
                return;
            };
            (
                grana_pipeline::replay::plan::recut(scene, set, cut, 0, &store),
                scene.object_state(set),
                object.source().frames() as usize,
                self.recut_input(set),
            )
        };
        let work = match planned {
            Ok(Some(work)) => work,
            Ok(None) => return,
            Err(error) => {
                self.say_plan_error(Job::Recut(set), error);
                return;
            }
        };
        self.record_progress(Job::Recut(set), 0, 0, total);
        let analysis = Analysis::from_work(Arc::new(work)).with_fallback(fallback);
        self.analysis.push(match input {
            Some(input) => analysis.keyed(input),
            None => analysis,
        });
    }

    pub(super) fn store(&self) -> Arc<SpillStore> {
        Arc::clone(&self.store)
    }

    pub(super) fn start_tracks(&mut self, set: ObjectSetId) {
        if !self.analysable() {
            return;
        }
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
        let planned = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            grana_pipeline::replay::plan::track(scene, set)
        };
        let work = match planned {
            Ok(Some(work)) => work,
            Ok(None) => return,
            Err(error) => {
                self.say_plan_error(Job::Track(set), error);
                return;
            }
        };
        let Some(input) = self.track_input(set) else {
            return;
        };
        let total = self
            .document
            .scene
            .as_ref()
            .map_or(0, |scene| scene.frame_count() as usize);
        self.record_progress(Job::Track(set), 0, 0, total);
        self.analysis
            .push(Analysis::from_work(Arc::new(work)).keyed(input));
    }
    pub(super) fn start_coloc(&mut self) {
        if !self.analysable() {
            return;
        }
        if self.loading.is_some()
            || self
                .analysis
                .iter()
                .any(|analysis| analysis.job() == Job::Coloc)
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
            let thresholds = scene.coloc.thresholds();
            grana_pipeline::replay::plan::coloc(scene, &env, thresholds)
        };
        let work = match planned {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(Job::Coloc, error);
                return;
            }
        };
        let Some(input) = self.coloc_input() else {
            return;
        };
        self.record_progress(Job::Coloc, 0, 0, 0);
        self.analysis
            .push(Analysis::from_work(Arc::new(work)).keyed(input));
    }
    pub(super) fn start_object_coloc(&mut self, set: ObjectSetId) {
        if !self.analysable() {
            return;
        }
        if self
            .analysis
            .iter()
            .any(|analysis| analysis.job() == Job::ObjectColoc(set))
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
            grana_pipeline::replay::plan::object_coloc(scene, &env, set)
        };
        let work = match planned {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(Job::ObjectColoc(set), error);
                return;
            }
        };
        let Some(input) = self.object_coloc_input(set) else {
            return;
        };
        self.record_progress(Job::ObjectColoc(set), 0, 0, 0);
        self.analysis
            .push(Analysis::from_work(Arc::new(work)).keyed(input));
    }
    pub(super) fn start_distance_profile(&mut self, set: ObjectSetId) {
        if !self.analysable() {
            return;
        }
        if self.loading.is_some()
            || self
                .analysis
                .iter()
                .any(|analysis| analysis.job() == Job::DistanceProfile(set))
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
            grana_pipeline::replay::plan::distance_profile(scene, &env, set)
        };
        let work = match planned {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(Job::DistanceProfile(set), error);
                return;
            }
        };
        let Some(input) = self.distance_profile_input(set) else {
            return;
        };
        self.record_progress(Job::DistanceProfile(set), 0, 0, 0);
        self.analysis
            .push(Analysis::from_work(Arc::new(work)).keyed(input));
    }

    pub(super) fn start_drift(&mut self) {
        if !self.analysable() {
            return;
        }
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let channel = scene.selected;
        let reference = scene
            .drift(channel)
            .map_or(0, grana_scene::Drift::reference);
        self.align_drift(channel, reference);
    }

    pub(super) fn start_localization_drift(&mut self, set: ObjectSetId) {
        if !self.analysable() {
            return;
        }
        if self.loading.is_some()
            || self
                .analysis
                .iter()
                .any(|analysis| analysis.job() == Job::Drift)
        {
            return;
        }
        let planned = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            grana_pipeline::replay::plan::localization_drift(scene, set)
        };
        let work = match planned {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(Job::Drift, error);
                return;
            }
        };
        let Some(input) = self.localization_drift_input(set) else {
            return;
        };
        self.record_progress(Job::Drift, 0, 0, 0);
        self.analysis
            .push(Analysis::from_work(Arc::new(work)).keyed(input));
    }

    pub(super) fn align_drift(&mut self, channel: usize, reference: u32) {
        if self.loading.is_some()
            || self
                .analysis
                .iter()
                .any(|analysis| analysis.job() == Job::Drift)
        {
            return;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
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
        let (planned, total) = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            (
                grana_pipeline::replay::plan::drift(scene, &env, channel, reference),
                scene.frame_count() as usize,
            )
        };
        let work = match planned {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(Job::Drift, error);
                return;
            }
        };
        self.record_progress(Job::Drift, 0, 0, total);
        let input = self.drift_input(channel, reference);
        self.analysis
            .push(Analysis::from_work(Arc::new(work)).keyed(input));
    }

    pub(super) fn set_drift_reference(&mut self, reference: u32) {
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        let Some(drift) = scene.drift(scene.selected).cloned() else {
            return;
        };
        if drift.is_empty() || reference >= drift.frames() || reference == drift.reference() {
            return;
        }
        match scene.set_drift(drift.referenced_at(reference)) {
            Ok(true) => self.realign(),
            Ok(false) => {}
            Err(detail) => {
                self.notices.say(Message::error(Notice::fault(detail)));
            }
        }
    }

    pub(super) fn set_drift_offset(&mut self, time: u32, offset: [f32; 3]) {
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        let Some(drift) = scene.drift(scene.selected).cloned() else {
            return;
        };
        if drift.is_empty() || time >= drift.frames() || time == drift.reference() {
            return;
        }
        if !offset.iter().all(|value| value.is_finite()) {
            return;
        }
        let offset =
            offset.map(|value| value.clamp(-grana_scene::Drift::LIMIT, grana_scene::Drift::LIMIT));
        match scene.set_drift(drift.placed(time, offset)) {
            Ok(true) => self.realign(),
            Ok(false) => {}
            Err(detail) => {
                self.notices.say(Message::error(Notice::fault(detail)));
            }
        }
    }

    pub(super) fn clear_drift(&mut self) {
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        match scene.clear_drift(scene.selected) {
            Ok(true) => self.realign(),
            Ok(false) => {}
            Err(detail) => {
                self.notices.say(Message::error(Notice::fault(detail)));
            }
        }
    }

    pub(super) fn start_fiducial_registration(&mut self, reference: usize) {
        if self.loading.is_some()
            || self
                .analysis
                .iter()
                .any(|analysis| analysis.job() == Job::Register)
        {
            return;
        }
        if !self.analysable() {
            return;
        }
        let planned = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            grana_pipeline::replay::plan::fiducial(scene, reference)
        };
        let plan = match planned {
            Ok(plan) => plan,
            Err(error) => {
                self.say_plan_error(Job::Register, error);
                return;
            }
        };
        let Some(input) = self.fiducial_input(reference, &plan.sets) else {
            return;
        };
        self.record_progress(Job::Register, 0, 0, plan.total);
        self.analysis
            .push(Analysis::from_work(Arc::new(plan.work)).keyed(input));
    }

    pub(super) fn start_registration(&mut self, reference: usize) {
        if self.loading.is_some()
            || self
                .analysis
                .iter()
                .any(|analysis| analysis.job() == Job::Register)
        {
            return;
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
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
        let (planned, total) = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            (
                grana_pipeline::replay::plan::register(scene, &env, reference),
                scene.base_channels(),
            )
        };
        let work = match planned {
            Ok(work) => work,
            Err(error) => {
                self.say_plan_error(Job::Register, error);
                return;
            }
        };
        self.record_progress(Job::Register, 0, 0, total);
        let input = self.register_input(reference);
        self.analysis
            .push(Analysis::from_work(Arc::new(work)).keyed(input));
    }

    pub(super) fn clear_registration(&mut self) {
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        match scene.set_registration(grana_scene::Registration::default()) {
            Ok(true) => self.realign(),
            Ok(false) => {}
            Err(detail) => {
                self.notices.say(Message::error(Notice::fault(detail)));
            }
        }
    }

    fn install_drift(&mut self, drift: grana_scene::Drift) {
        let Some(recording) = self.begin_change(Edit::new(Action::Drift)) else {
            self.notices
                .say(Message::info(Notice::DriftCorrectionFinishedWhileDocument));
            return;
        };
        if let Some(scene) = self.document.scene.as_mut()
            && let Err(detail) = scene.set_drift(drift)
        {
            self.notices.say(Message::error(Notice::fault(detail)));
        }
        self.realign();
        self.commit_edit(recording);
    }

    fn install_registration(&mut self, registration: grana_scene::Registration) {
        let Some(recording) = self.begin_change(Edit::new(Action::Registration)) else {
            self.notices.say(Message::info(
                Notice::ChannelRegistrationFinishedWhileDocument,
            ));
            return;
        };
        if let Some(scene) = self.document.scene.as_mut()
            && let Err(detail) = scene.set_registration(registration)
        {
            self.notices.say(Message::error(Notice::fault(detail)));
        }
        self.realign();
        self.commit_edit(recording);
    }

    pub(super) fn realign(&mut self) {
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let drifts = scene.drifts().clone();
        let Some(source) = self.source.as_ref() else {
            return;
        };
        if let Err(fault) = source.set_drifts(drifts) {
            grana_log::alert!("{fault}");
        }
        self.sync_channels();
        self.reload_streamed();
    }
}
