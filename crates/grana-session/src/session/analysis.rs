use super::*;
use grana_i18n::what::What;

use super::localization::still_current;
use grana_calibration::Settings;
use grana_pipeline::run::{GrowRequest, SegmentRequest};

use grana_i18n::notice::Notice;
const CALIBRATION_ITERATIONS: u32 = 10;

enum DetectPlan {
    Grow {
        channels: Arc<grana_pipeline::Channels>,
        request: GrowRequest,
    },
    Segment {
        channels: Arc<grana_pipeline::Channels>,
        request: SegmentRequest,
    },
    Detect {
        channels: Arc<grana_pipeline::Channels>,
        request: DetectRequest,
    },
}

impl DetectPlan {
    fn into_analysis(self, set: ObjectSetId) -> Analysis {
        let job = Job::Detect(set);
        match self {
            Self::Grow { channels, request } => crate::grow(job, channels, request),
            Self::Segment { channels, request } => crate::segment(job, channels, request),
            Self::Detect { channels, request } => crate::detect(job, channels, request),
        }
    }
}

impl Session {
    fn job_failure(&self, job: Job, fault: grana_i18n::Fault) -> Message {
        let (what, subject) = match job {
            Job::Detect(set) | Job::Recut(set) => (What::Detecting, self.object_name(set)),
            Job::Import(set) => (What::Importing, self.object_name(set)),
            Job::Track(set) => (What::Tracing, self.object_name(set)),
            Job::ObjectColoc(set) => (What::Measuring, self.object_name(set)),
            Job::Localizations(set) | Job::Clusters(set) => {
                (What::Detecting, self.object_name(set))
            }
            Job::Relation { source, .. } => (What::Analysis, self.object_name(source)),
            Job::Coloc => (What::Analysis, self.dataset_name()),
            Job::Drift | Job::Register => (What::Registering, self.dataset_name()),
            Job::Calibrate => (What::Calibrating, self.dataset_name()),
            Job::Edit(set) | Job::Label(set) => (What::Replaying, self.object_name(set)),
        };
        Message::error(Notice::context(what, subject, Notice::fault(fault)))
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
        let source = grana_pipeline::ProfileSource::new(&channels, time, warps);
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
        let sampler = grana_pipeline::points::Sampler::new(channels);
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
        enum Update {
            Progress(u32, usize, usize),
            Frame(u32, ObjectFrame),
            Localization {
                pixel: f32,
                width: u32,
                height: u32,
                volume: bool,
                photons: bool,
                alignment: grana_scene::Alignment,
            },
            Tracks(TrackSet),
            Relation(u32, grana_object::RelationFrame),
            Coloc(Box<grana_measure::ColocSeries>),
            ObjectColoc(Box<grana_measure::ObjectColoc>),
            LocalizationReport {
                set: ObjectSetId,
                revision: Revision,
                report: Box<grana_analysis::localization::LocalizationReport>,
            },
            LocalizationClusters {
                set: ObjectSetId,
                revision: Revision,
                clusters: Box<grana_analysis::localization::Clusters>,
            },
            Drift(grana_scene::Drift),
            DriftSummary {
                segments: usize,
                fallback: usize,
            },
            Registration(grana_scene::Registration),
            Fiducial {
                channels: usize,
                pairs: usize,
                residual: f32,
            },
            Calibration {
                source: usize,
                psf: Box<grana_optics::MeasuredPsf>,
                beads: usize,
                iterations: u32,
            },
            Done,
            Failed(grana_i18n::Fault),
        }
        let mut repaint = false;
        let mut updates: Vec<(usize, Job, Update)> = Vec::new();
        let deadline = Instant::now() + DRAIN;
        for (index, analysis) in self.analysis.iter().enumerate() {
            let job = analysis.job();
            while Instant::now() < deadline {
                match analysis.poll() {
                    Poll::Event(Event::Progress { time, done, total }) => {
                        updates.push((index, job, Update::Progress(time, done, total)));
                    }
                    Poll::Event(Event::Frame { time, frame }) => {
                        updates.push((index, job, Update::Frame(time, frame)));
                    }
                    Poll::Event(Event::Localization {
                        pixel,
                        width,
                        height,
                        volume,
                        photons,
                        alignment,
                    }) => {
                        updates.push((
                            index,
                            job,
                            Update::Localization {
                                pixel,
                                width,
                                height,
                                volume,
                                photons,
                                alignment,
                            },
                        ));
                    }
                    Poll::Event(Event::Tracks(set)) => {
                        updates.push((index, job, Update::Tracks(set)));
                    }
                    Poll::Event(Event::Relation { time, frame }) => {
                        updates.push((index, job, Update::Relation(time, frame)));
                    }
                    Poll::Event(Event::Coloc { series, .. }) => {
                        updates.push((index, job, Update::Coloc(series)));
                    }
                    Poll::Event(Event::ObjectColoc { coloc }) => {
                        updates.push((index, job, Update::ObjectColoc(coloc)));
                    }
                    Poll::Event(Event::LocalizationReport {
                        set,
                        revision,
                        report,
                    }) => {
                        updates.push((
                            index,
                            job,
                            Update::LocalizationReport {
                                set,
                                revision,
                                report,
                            },
                        ));
                    }
                    Poll::Event(Event::LocalizationClusters {
                        set,
                        revision,
                        clusters,
                    }) => {
                        updates.push((
                            index,
                            job,
                            Update::LocalizationClusters {
                                set,
                                revision,
                                clusters,
                            },
                        ));
                    }
                    Poll::Event(Event::Drift(drift)) => {
                        updates.push((index, job, Update::Drift(drift)));
                    }
                    Poll::Event(Event::DriftSummary { segments, fallback }) => {
                        updates.push((index, job, Update::DriftSummary { segments, fallback }));
                    }
                    Poll::Event(Event::Registration(registration)) => {
                        updates.push((index, job, Update::Registration(registration)));
                    }
                    Poll::Event(Event::Fiducial {
                        channels,
                        pairs,
                        residual,
                    }) => {
                        updates.push((
                            index,
                            job,
                            Update::Fiducial {
                                channels,
                                pairs,
                                residual,
                            },
                        ));
                    }
                    Poll::Event(Event::Calibration {
                        source,
                        psf,
                        beads,
                        iterations,
                    }) => {
                        updates.push((
                            index,
                            job,
                            Update::Calibration {
                                source,
                                psf,
                                beads,
                                iterations,
                            },
                        ));
                    }
                    Poll::Event(Event::Done) => {
                        updates.push((index, job, Update::Done));
                        break;
                    }
                    Poll::Event(Event::Cleared { .. }) => {}
                    Poll::Event(Event::Failed(detail)) => {
                        updates.push((index, job, Update::Failed(detail)));
                        break;
                    }
                    Poll::Empty => break,
                    Poll::Closed => {
                        updates.push((
                            index,
                            job,
                            Update::Failed(grana_i18n::Fault::InternalFault {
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
        let mut removed = Vec::new();
        let mut failed = Vec::new();
        let mut rolled_back = Vec::new();
        let mut detected = Vec::new();
        let mut imported = Vec::new();
        let mut recutted = Vec::new();
        let mut restarted = Vec::new();
        let mut restarted_imports = Vec::new();
        let mut restarted_relations = Vec::new();
        let mut retracked = Vec::new();
        let inputs = self
            .analysis
            .iter()
            .map(|analysis| analysis.input().cloned())
            .collect::<Vec<_>>();
        for (index, job, update) in updates {
            repaint = true;
            match update {
                Update::Progress(time, done, total) => {
                    self.record_progress(job, time, done, total);
                }
                Update::Frame(time, frame) => {
                    if let Job::Detect(set) | Job::Import(set) | Job::Recut(set) = job {
                        let stale = match job {
                            Job::Detect(_) => {
                                self.detect_input(set).as_ref() != inputs[index].as_ref()
                            }
                            Job::Import(_) => {
                                self.import_input(set).as_ref() != inputs[index].as_ref()
                            }
                            Job::Recut(_) => !self.recut_current(index, set),
                            _ => false,
                        };
                        let held = matches!(job, Job::Import(_)).then(|| match &frame {
                            ObjectFrame::Surfaces(surfaces) => {
                                Some((surfaces.sources().to_vec(), surfaces.ids().clone()))
                            }
                            ObjectFrame::Spots(spots) => {
                                Some((spots.sources().to_vec(), spots.ids().clone()))
                            }
                            ObjectFrame::Filaments(filaments) => {
                                Some((filaments.sources().to_vec(), filaments.ids().clone()))
                            }
                            ObjectFrame::Cells(_) => None,
                        });
                        let mut installed = false;
                        if !stale && let Some(scene) = self.document.scene.as_mut() {
                            match scene.install(set, time, frame) {
                                Ok(_) => installed = true,
                                Err(detail) => {
                                    self.notices.say(Message::error(Notice::fault(detail)));
                                }
                            }
                        }
                        if installed && let Some(Some((sources, ids))) = held {
                            self.attach_feature_tables(set, &sources, &ids);
                        }
                        if matches!(job, Job::Recut(_)) {
                            let input = if stale { None } else { self.recut_input(set) };
                            if let Some(analysis) = self.analysis.get_mut(index) {
                                analysis.update_input(input);
                            }
                        }
                    }
                }
                Update::Localization {
                    pixel,
                    width,
                    height,
                    volume,
                    photons,
                    alignment,
                } => {
                    if let Job::Import(set) = job {
                        if self.import_input(set).as_ref() != inputs[index].as_ref() {
                            continue;
                        }
                        if let Some(scene) = self.document.scene.as_mut() {
                            let spec = grana_object::LocalizationSpec::cover(scene.frame_count());
                            scene.set_localization(
                                set,
                                grana_scene::LocalizationSource::new(
                                    pixel, width, height, volume, photons, spec,
                                ),
                            );
                            scene.objects.align(set, alignment);
                        }
                    }
                }
                Update::Tracks(tracks) => {
                    let set = match job {
                        Job::Track(set) | Job::Import(set) => set,
                        _ => continue,
                    };
                    if matches!(job, Job::Track(_))
                        && self.track_input(set).as_ref() != inputs[index].as_ref()
                    {
                        retracked.push(set);
                        continue;
                    }
                    if matches!(job, Job::Import(_))
                        && self.import_input(set).as_ref() != inputs[index].as_ref()
                    {
                        continue;
                    }
                    if let Some(scene) = self.document.scene.as_mut()
                        && let Err(detail) = scene.install_tracks(set, tracks)
                    {
                        self.notices.say(Message::error(Notice::fault(detail)));
                    }
                }
                Update::Relation(time, frame) => {
                    if let Job::Relation {
                        source,
                        target,
                        shift,
                    } = job
                        && self.relation_input(source, target, shift).as_ref()
                            == inputs[index].as_ref()
                        && let Some(scene) = self.document.scene.as_mut()
                    {
                        scene.install_relation(source, target, shift, time, frame);
                    }
                }
                Update::Coloc(series) => {
                    let pair = series.pair();
                    if self.coloc_input().as_ref() != inputs[index].as_ref() {
                        self.notices.say(Message::info(
                            Notice::ColocalizationFinishedAfterChannelsDrift,
                        ));
                    } else if let Some(scene) = self.document.scene.as_mut() {
                        scene.coloc.install(*series);
                        if let Some((current, thresholds)) = self.document.coloc_thresholds
                            && current == pair
                        {
                            scene.coloc.set_thresholds(thresholds);
                        }
                    }
                }
                Update::ObjectColoc(coloc) => {
                    let Job::ObjectColoc(set) = job else {
                        continue;
                    };
                    if self.object_coloc_input(set).as_ref() != inputs[index].as_ref() {
                        self.notices.say(Message::info(
                            Notice::ObjectColocalizationFinishedAfterObjects,
                        ));
                    } else if let Some(scene) = self.document.scene.as_mut() {
                        scene.install_object_coloc(set, *coloc);
                    }
                }
                Update::LocalizationReport {
                    set,
                    revision,
                    report,
                } => {
                    let placed = match (job, self.document.scene.as_ref()) {
                        (Job::Localizations(held), Some(scene)) if held == set => {
                            still_current(scene, set, revision, &report)
                        }
                        _ => false,
                    };
                    if !placed {
                        self.notices
                            .say(Message::info(Notice::SuperResolutionImageFinishedAfter));
                    } else {
                        self.localization.install(set, revision, *report);
                    }
                }
                Update::LocalizationClusters {
                    set,
                    revision,
                    clusters,
                } => {
                    let current = self
                        .document
                        .scene
                        .as_ref()
                        .and_then(|scene| scene.objects.get(set))
                        .map(|object| object.revision());
                    if let (Job::Clusters(held), Some(current)) = (job, current)
                        && held == set
                        && revision == current
                    {
                        self.install_clusters(set, &clusters);
                    }
                }
                Update::Drift(drift) => {
                    let current = match inputs[index].as_ref() {
                        Some(Input::Drift(held)) => self.drift_current(held),
                        _ => false,
                    };
                    if current {
                        self.install_drift(drift);
                    } else {
                        self.notices.say(Message::info(
                            Notice::DriftCorrectionFinishedAfterLocalizations,
                        ));
                    }
                }
                Update::DriftSummary { segments, fallback } => {
                    self.notices
                        .say(Message::info(Notice::DriftAligned(segments, fallback)));
                }
                Update::Registration(registration) => {
                    let current = match inputs[index].as_ref() {
                        Some(Input::Register(held)) => self.register_current(held),
                        _ => false,
                    };
                    if current {
                        self.install_registration(registration);
                    } else {
                        self.notices.say(Message::info(
                            Notice::ChannelRegistrationFinishedAfterLocalizations,
                        ));
                    }
                }
                Update::Fiducial {
                    channels,
                    pairs,
                    residual,
                } => {
                    self.notices.say(Message::info(Notice::RegisteredChannels(
                        channels,
                        pairs,
                        residual * 1000.0,
                    )));
                }
                Update::Calibration {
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
                }
                Update::Done => {
                    grana_log::info!(target: "grana::analysis", job = ?job, "an analysis job finished");
                    self.progress.retain(|progress| progress.job != job);
                    removed.push(index);
                    match job {
                        Job::Detect(set) => {
                            if let Some(scene) = self.document.scene.as_mut() {
                                scene.end_replace(set);
                                scene.align(set);
                            }
                            if self.replay.is_none()
                                && self.detect_input(set).as_ref() != inputs[index].as_ref()
                            {
                                restarted.push(set);
                            } else {
                                detected.push(set);
                            }
                        }
                        Job::Import(set) => {
                            if self.import_input(set).as_ref() != inputs[index].as_ref() {
                                restarted_imports.push((set, self.analysis[index].take_fallback()));
                            } else {
                                let mut molecule = Ok(false);
                                if let Some(scene) = self.document.scene.as_mut() {
                                    scene.align(set);
                                    if scene
                                        .objects
                                        .get(set)
                                        .is_some_and(|object| object.localization().is_some())
                                    {
                                        molecule = scene.rebuild_molecule_tracks(set);
                                    }
                                }
                                if let Err(detail) = molecule {
                                    self.notices.say(Message::error(Notice::context(
                                        What::Tracing,
                                        self.object_name(set),
                                        Notice::fault(detail),
                                    )));
                                }
                                imported.push(set);
                            }
                        }
                        Job::Relation {
                            source,
                            target,
                            shift,
                        } => {
                            if self.relation_input(source, target, shift).as_ref()
                                != inputs[index].as_ref()
                                && self.relation_present(source, target, shift)
                            {
                                restarted_relations.push((source, target, shift));
                            }
                        }
                        Job::Recut(set) => {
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
                                        | ObjectParams::Cells(_) => None,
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
                        }
                        Job::Track(_)
                        | Job::Coloc
                        | Job::ObjectColoc(_)
                        | Job::Localizations(_)
                        | Job::Clusters(_)
                        | Job::Drift
                        | Job::Register
                        | Job::Calibrate
                        | Job::Edit(_)
                        | Job::Label(_) => {}
                    }
                }
                Update::Failed(detail) => {
                    grana_log::error!(target: "grana::analysis", job = ?job, %detail, "an analysis job failed");
                    self.progress.retain(|progress| progress.job != job);
                    removed.push(index);
                    if let Job::Detect(set) = job
                        && let Some(scene) = self.document.scene.as_mut()
                    {
                        scene.end_replace(set);
                    }
                    if let Job::Import(set) = job {
                        failed.push(set);
                    }
                    if matches!(job, Job::Detect(_) | Job::Recut(_))
                        && let Some(state) = self.analysis[index].take_fallback()
                    {
                        rolled_back.push(state);
                        self.notices
                            .say(Message::error(Notice::AnalysisStoppedKept(detail)));
                    } else {
                        self.notices.say(self.job_failure(job, detail));
                    }
                }
            }
        }
        removed.sort_unstable();
        removed.dedup();
        for index in removed.into_iter().rev() {
            self.analysis.remove(index);
        }
        for set in failed {
            self.remove_object(set);
        }
        for state in rolled_back {
            self.rollback(state);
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

    pub(super) fn train_classifier(
        &mut self,
        set: ObjectSetId,
        features: Vec<grana_measure::Measurement>,
    ) {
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
            self.document.coloc_thresholds = None;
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
        let same = source == target;
        let prepared = {
            let Some(scene) = self.document.scene.as_ref() else {
                return false;
            };
            let (Some(from), Some(to)) = (scene.objects.get(source), scene.objects.get(target))
            else {
                return false;
            };
            if to.detected() == 0 {
                self.notices
                    .say(Message::error(Notice::TargetObjectSetHoldsObjects));
                return false;
            }
            let gate = scene.relation_gate(source, target);
            let total = scene.frame_count() as usize;
            (from.source(), to.source(), gate, total)
        };
        let Some(input) = self.relation_input(source, target, shift) else {
            return false;
        };
        let (from, to, gate, total) = prepared;
        self.record_progress(job, 0, 0, total);
        self.analysis
            .push(crate::relation(job, from, to, shift, same, gate, 0).keyed(input));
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
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        if source >= scene.base_channels() {
            self.notices
                .say(Message::error(Notice::PointSpreadFunctionCalibratedStored));
            return;
        }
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
        let image = channels.image_shared();
        let defaults = Settings::for_image(&image, source, scene.time());
        let settings = Settings::new(
            source,
            scene.time(),
            threshold.clamp(1.0, 64.0),
            separation
                .max(
                    2.0 * scene
                        .dataset
                        .voxel_size()
                        .x
                        .min(scene.dataset.voxel_size().y),
                )
                .min(1.0e3),
            defaults.half(),
            defaults.bands(),
        );
        self.record_progress(Job::Calibrate, 0, 0, 1);
        self.analysis.push(crate::calibration(
            Job::Calibrate,
            image,
            settings,
            CALIBRATION_ITERATIONS,
        ));
    }

    pub(super) fn detection_root(&self, set: ObjectSetId) -> Option<ObjectSetId> {
        self.document.scene.as_ref()?.detection_root(set)
    }

    pub(super) fn detect_root(&mut self, set: ObjectSetId) {
        let Some(root) = self.detection_root(set) else {
            return;
        };
        let merged = self
            .document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(root))
            .is_some_and(|object| object.provenance().is_merged());
        if merged {
            self.notices
                .say(Message::error(Notice::MergedObjectSetCarriesDetection));
            return;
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
        let Some(plan) = self.detect_plan(set) else {
            return;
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
        if let Some(scene) = self.document.scene.as_mut() {
            scene.clear_tracks(set);
        }
        self.record_progress(Job::Detect(set), 0, 0, 0);
        if let Some(scene) = self.document.scene.as_mut()
            && let Err(detail) = scene.begin_replace(set)
        {
            self.notices.say(Message::error(Notice::fault(detail)));
        }
        let Some(input) = self.detect_input(set) else {
            return;
        };
        self.analysis
            .push(plan.into_analysis(set).keyed(input).with_fallback(fallback));
    }

    fn detect_plan(&mut self, set: ObjectSetId) -> Option<DetectPlan> {
        let Some(channels) = self.analysis_channels() else {
            self.notices.say(Message::error(Notice::DatasetOpening));
            return None;
        };
        let scene = self.document.scene.as_ref()?;
        let object = scene.objects.get(set)?;
        let channel = object.channel();
        let ids = object.id_source();
        if channel >= scene.base_channels() {
            let spec = scene.derived()[channel - scene.base_channels()].spec();
            if let Some(set) = spec.mask() {
                let ready = scene.objects.get(set).is_some_and(|set| set.detected() > 0);
                if !ready {
                    self.notices
                        .say(Message::error(Notice::MaskChannelNeedsObjectSet));
                    return None;
                }
            }
        }
        let params = object.params();
        let segment = object.provenance().segment().cloned();
        let region = scene.region;
        let drifts = scene.drifts().clone();
        let seed_source = scene.seed_source(set);
        let seeds = match scene.seed_frames(set) {
            Ok(seeds) => seeds,
            Err(fault) => {
                self.notices.say(Message::error(Notice::fault(fault)));
                return None;
            }
        };
        if let Some(source) = seed_source
            && !matches!(params, ObjectParams::Cells(_))
            && seeds.iter().all(|frame| frame.is_empty())
        {
            let name = scene
                .objects
                .get(source)
                .map_or("the seed source", |set| set.name());
            self.notices
                .say(Message::error(Notice::SeedDetectedNone(name.to_string())));
            return None;
        }
        let filter_target = scene
            .mask_filter
            .is_some_and(|filter| filter.target() == set);
        let roi = if filter_target {
            None
        } else {
            match scene.mask {
                None => None,
                Some(source) => {
                    if source == set {
                        self.notices
                            .say(Message::error(Notice::ObjectSetBeLimitedOwn));
                        return None;
                    }
                    let detected = scene
                        .objects
                        .get(source)
                        .is_some_and(|set| set.detected() > 0);
                    if !detected {
                        self.notices.say(Message::error(Notice::NoDetectedObjects));
                        return None;
                    }
                    match scene.mask_frames() {
                        Ok(Some(frames)) => Some(frames),
                        Ok(None) => {
                            self.notices.say(Message::error(Notice::NoDetectedObjects));
                            return None;
                        }
                        Err(detail) => {
                            self.notices.say(Message::error(Notice::context(
                                What::Detecting,
                                self.object_name(source),
                                Notice::fault(detail),
                            )));
                            return None;
                        }
                    }
                }
            }
        };
        if scene.dataset.channels()[channel].intensity().span() <= 0.0 {
            self.notices
                .say(Message::error(Notice::SelectedChannelIntensityRangeDetect));
            return None;
        }
        if region.enabled() && region.voxel_range(channels.pyramid().level(0)).is_none() {
            self.notices.say(Message::error(Notice::RegionOutside));
            return None;
        }
        Some(match (params, segment) {
            (ObjectParams::Cells(params), _) => {
                let Some(source) = seed_source else {
                    self.notices
                        .say(Message::error(Notice::CellsGrowNucleusObjectSet));
                    return None;
                };
                let nuclei = scene.objects.get(source)?;
                if nuclei.detected() == 0 {
                    self.notices
                        .say(Message::error(Notice::NucleusObjectSetHoldsDetected));
                    return None;
                }
                DetectPlan::Grow {
                    channels,
                    request: GrowRequest::new(
                        channel,
                        ids.clone(),
                        params,
                        region,
                        drifts,
                        roi,
                        nuclei.source(),
                    ),
                }
            }
            (_, Some(segment)) => {
                let request =
                    SegmentRequest::new(channel, ids.clone(), segment, region, drifts, roi);
                DetectPlan::Segment {
                    channels,
                    request: if seeds.iter().any(|frame| !frame.is_empty()) {
                        request.with_seeds(seeds)
                    } else {
                        request
                    },
                }
            }
            (params, None) => {
                let policy = match seed_source {
                    Some(_) => grana_pipeline::SeedPolicy::Sourced,
                    None if seeds.iter().any(|frame| !frame.is_empty()) => {
                        grana_pipeline::SeedPolicy::Strict
                    }
                    None => grana_pipeline::SeedPolicy::Unseeded,
                };
                DetectPlan::Detect {
                    channels,
                    request: DetectRequest::new(
                        channel,
                        params,
                        region,
                        grana_pipeline::DetectSources {
                            roi,
                            drifts,
                            budget: grana_analysis::Budget::new(0),
                            store: self.store(),
                            ids: ids.clone(),
                        },
                    )
                    .with_seeds(seeds, policy),
                }
            }
        })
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
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        let source = object.source();
        let ids = object.id_source();
        if source.counts().iter().all(Option::is_none) {
            return;
        }
        let fallback = scene.object_state(set);
        self.record_progress(Job::Recut(set), 0, 0, source.frames() as usize);
        let input = self.recut_input(set);
        let analysis = crate::recut(Job::Recut(set), source, cut, 0, self.store(), ids)
            .with_fallback(fallback);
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
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        if scene.frame_count() < 2 {
            return;
        }
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        if !object.kind().trackable() {
            return;
        }
        if object.detected() == 0 {
            return;
        }
        let mut detections = vec![Vec::new(); scene.frame_count() as usize];
        for item in object.frames() {
            let Ok((time, frame)) = item else {
                continue;
            };
            detections[time as usize] = frame.detections();
        }
        let params = object
            .track_style()
            .expect("a trackable object carries track parameters")
            .params();
        let frame_interval = scene.dataset.frame_interval();
        let spacing = scene.dataset.spacing();
        self.record_progress(Job::Track(set), 0, 0, detections.len());
        let Some(input) = self.track_input(set) else {
            return;
        };
        self.analysis.push(
            crate::track(Job::Track(set), detections, params, spacing, frame_interval).keyed(input),
        );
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
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(pair) = scene.coloc.pair() else {
            self.notices
                .say(Message::error(Notice::DatasetNeedsTwoChannelsColocalize));
            return;
        };
        if [pair.a(), pair.b()]
            .iter()
            .any(|channel| scene.dataset.channels()[*channel].intensity().span() <= 0.0)
        {
            self.notices.say(Message::error(
                Notice::SelectedChannelsIntensityRangeColocalize,
            ));
            return;
        }
        let region = scene.region;
        if region.enabled() && region.voxel_range(channels.pyramid().level(0)).is_none() {
            self.notices.say(Message::error(Notice::RegionOutside));
            return;
        }
        let settings = scene.coloc.settings();
        let drifts = scene.drifts().clone();
        let mask = scene.mask;
        let roi = match mask {
            None => None,
            Some(mask) => {
                let detected = scene
                    .objects
                    .get(mask)
                    .is_some_and(|set| set.detected() > 0);
                if !detected {
                    self.notices.say(Message::error(Notice::NoDetectedObjects));
                    return;
                }
                match scene.mask_frames() {
                    Ok(Some(frames)) => Some(frames),
                    Ok(None) => {
                        self.notices.say(Message::error(Notice::NoDetectedObjects));
                        return;
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::context(
                            What::Measuring,
                            self.object_name(mask),
                            Notice::fault(detail),
                        )));
                        return;
                    }
                }
            }
        };
        self.record_progress(Job::Coloc, 0, 0, 0);
        let Some(input) = self.coloc_input() else {
            return;
        };
        self.analysis.push(
            crate::coloc(
                Job::Coloc,
                channels,
                grana_pipeline::ColocRequest::new(
                    pair,
                    region,
                    roi,
                    mask.map(|set| set.raw()),
                    settings,
                    drifts,
                    0,
                ),
            )
            .keyed(input),
        );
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
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        if object.detected() == 0 {
            self.notices
                .say(Message::error(Notice::NoObjectsToColocalize(
                    object.name().to_string(),
                )));
            return;
        }
        let Some(pair) = scene.coloc.pair() else {
            self.notices
                .say(Message::error(Notice::DatasetNeedsTwoChannelsColocalize));
            return;
        };
        let measured = object.measured_channels();
        if pair.a() >= measured || pair.b() >= measured {
            self.notices.say(Message::error(Notice::PairChannelsBeyond(
                object.name().to_string(),
                measured,
            )));
            return;
        }
        if [pair.a(), pair.b()]
            .iter()
            .any(|channel| scene.dataset.channels()[*channel].intensity().span() <= 0.0)
        {
            self.notices.say(Message::error(
                Notice::SelectedChannelsIntensityRangeColocalize,
            ));
            return;
        }
        let region = scene.region;
        if region.enabled() && region.voxel_range(channels.pyramid().level(0)).is_none() {
            self.notices.say(Message::error(Notice::RegionOutside));
            return;
        }
        let source = object.source();
        let drifts = scene.drifts().clone();
        self.record_progress(Job::ObjectColoc(set), 0, 0, 0);
        let Some(input) = self.object_coloc_input(set) else {
            return;
        };
        self.analysis.push(
            crate::object_coloc(
                Job::ObjectColoc(set),
                channels,
                grana_pipeline::run::ObjectColocRequest::new(pair, region, source, drifts, 0),
            )
            .keyed(input),
        );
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
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let Some(object) = scene.objects.get(set) else {
            return;
        };
        if object.kind() != grana_scene::ObjectKind::Spots {
            self.notices
                .say(Message::error(Notice::LocalizationDriftAlignsSpotObject));
            return;
        }
        if object.localization().is_none() {
            self.notices
                .say(Message::error(Notice::ObjectSetCarriesLocalizationTable));
            return;
        }
        if scene.frame_count() < 2 {
            self.notices
                .say(Message::error(Notice::DatasetHoldsOneFrameAlign));
            return;
        }
        let channel = object.channel();
        let base = scene.drift(channel).cloned().unwrap_or_default();
        let reference = base.reference();
        let source = object.source();
        let Some(input) = self.localization_drift_input(set) else {
            return;
        };
        self.record_progress(Job::Drift, 0, 0, 0);
        self.analysis.push(
            crate::localization_drift(
                Job::Drift,
                grana_pipeline::run::LocalizationDriftRequest::new(
                    source, reference, channel, base,
                ),
            )
            .keyed(input),
        );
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
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        if scene.frame_count() < 2 {
            self.notices
                .say(Message::error(Notice::DatasetHoldsOneFrameAlign));
            return;
        }
        if channel >= scene.dataset.channels().len() {
            self.notices
                .say(Message::error(Notice::ProtocolAlignsChannelDatasetDoes));
            return;
        }
        if channel >= scene.base_channels() {
            self.notices
                .say(Message::error(Notice::DriftCorrectionAlignsStoredChannel));
            return;
        }
        if reference >= scene.frame_count() {
            self.notices
                .say(Message::error(Notice::ProtocolAlignsFrameDatasetDoes));
            return;
        }
        if scene.dataset.channels()[channel].intensity().span() <= 0.0 {
            self.notices
                .say(Message::error(Notice::SelectedChannelIntensityRangeAlign));
            return;
        }
        self.record_progress(Job::Drift, 0, 0, scene.frame_count() as usize);
        let input = self.drift_input(channel, reference);
        self.analysis.push(
            crate::drift(
                Job::Drift,
                channels,
                grana_pipeline::DriftRequest::new(channel, reference),
            )
            .keyed(input),
        );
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
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        if scene.base_channels() < 2 {
            self.notices
                .say(Message::error(Notice::DatasetHoldsOneChannelRegister));
            return;
        }
        if reference >= scene.base_channels() {
            self.notices.say(Message::error(
                Notice::ChannelRegistrationAlignsStoredChannel,
            ));
            return;
        }
        let fiducial = scene
            .objects
            .iter()
            .filter(|set| {
                set.kind() == grana_scene::ObjectKind::Spots
                    && set.channel() < scene.base_channels()
                    && set.localization().is_some()
            })
            .map(|set| (set.id(), set.channel()))
            .collect::<Vec<_>>();
        let Some(source) = fiducial
            .iter()
            .find(|(_, channel)| *channel == reference)
            .map(|(set, _)| *set)
        else {
            self.notices.say(Message::error(
                Notice::SelectedChannelCarriesLocalizationTable,
            ));
            return;
        };
        let mut moving = Vec::new();
        let mut channels = Vec::new();
        for (set, channel) in &fiducial {
            if *channel == reference || channels.contains(channel) {
                continue;
            }
            channels.push(*channel);
            moving.push(*set);
        }
        if moving.is_empty() {
            self.notices
                .say(Message::error(Notice::AnotherChannelNeedsLocalizationTable));
            return;
        }
        let scale = scene
            .dataset
            .pyramid()
            .level(0)
            .voxel()
            .into_iter()
            .fold(f32::INFINITY, f32::min);
        let fiducial_sets = std::iter::once(source)
            .chain(moving.iter().copied())
            .collect::<Vec<_>>();
        let Some(input) = self.fiducial_input(reference, &fiducial_sets) else {
            return;
        };
        let reference_points = match fiducial_points(scene, source) {
            Ok(points) => points,
            Err(fault) => {
                self.notices.say(Message::error(Notice::fault(fault)));
                return;
            }
        };
        let reference = grana_pipeline::run::FiducialChannel::new(reference, reference_points);
        let mut moving_channels = Vec::new();
        for (set, channel) in moving.into_iter().zip(channels) {
            match fiducial_points(scene, set) {
                Ok(points) => {
                    moving_channels
                        .push(grana_pipeline::run::FiducialChannel::new(channel, points));
                }
                Err(fault) => {
                    self.notices.say(Message::error(Notice::fault(fault)));
                    return;
                }
            }
        }
        let moving = moving_channels;
        let total = moving.len();
        let channels = scene.base_channels();
        self.record_progress(Job::Register, 0, 0, total);
        self.analysis.push(
            crate::fiducial(
                Job::Register,
                grana_pipeline::run::FiducialRequest::new(reference, moving, channels, scale),
            )
            .keyed(input),
        );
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
        let stored = {
            let Some(scene) = self.document.scene.as_ref() else {
                return;
            };
            if scene.base_channels() < 2 {
                self.notices
                    .say(Message::error(Notice::DatasetHoldsOneChannelRegister));
                return;
            }
            if reference >= scene.base_channels() {
                self.notices.say(Message::error(
                    Notice::ChannelRegistrationAlignsStoredChannel,
                ));
                return;
            }
            (scene.base_channels(), scene.time())
        };
        self.record_progress(Job::Register, 0, 0, stored.0);
        let input = self.register_input(reference);
        self.analysis.push(
            crate::register(
                Job::Register,
                channels,
                grana_pipeline::RegisterRequest::new(reference, stored.1),
            )
            .keyed(input),
        );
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

fn fiducial_points(scene: &Scene, set: ObjectSetId) -> Result<Vec<[f32; 3]>, grana_i18n::Fault> {
    let Some(object) = scene.objects.get(set) else {
        return Ok(Vec::new());
    };
    let grouped = object
        .localization()
        .is_some_and(|source| source.clustered());
    if !grouped {
        let mut points = Vec::new();
        for time in 0..object.frame_count() {
            let Some(frame) = object.frame_shared(time)? else {
                continue;
            };
            for (index, spot) in frame.spots_of().iter().enumerate() {
                if object.visible_object(time, index)? {
                    points.push(spot.center());
                }
            }
        }
        return Ok(points);
    }
    let mut groups = std::collections::BTreeMap::<u32, (u32, [f64; 3])>::new();
    for time in 0..object.frame_count() {
        let Some(frame) = object.frame_shared(time)? else {
            continue;
        };
        for (index, spot) in frame.spots_of().iter().enumerate() {
            let Some(group) = spot.group() else {
                continue;
            };
            if !object.visible_object(time, index)? {
                continue;
            }
            let entry = groups.entry(group).or_insert((0, [0.0; 3]));
            entry.0 += 1;
            for (axis, value) in spot.center().iter().enumerate() {
                entry.1[axis] += f64::from(*value);
            }
        }
    }
    Ok(groups
        .values()
        .map(|(count, sum)| [0, 1, 2].map(|axis| (sum[axis] / f64::from(*count)) as f32))
        .collect())
}
