use std::path::Path;
use std::sync::Arc;

use grana_analysis::localization::LocalizationReport;
use grana_base::fault::Fault;
use grana_measure::{ColocPair, ColocSettings};
use grana_optics::MeasuredPsf;
use grana_protocol::{ColocThresholdSpec, Protocol, SourceSpec, Step};
use grana_scene::{Drift, Job, ObjectSetId, Registration, Revision, Scene};
use grana_store::SpillStore;

use crate::channels::Channels;

mod notice;
pub mod plan;
pub mod work;

use notice::{Notice, What};

pub use work::{Work, report_current};

pub struct ReplayError(Fault);

impl From<Fault> for ReplayError {
    fn from(fault: Fault) -> Self {
        Self(fault)
    }
}

impl ReplayError {
    pub(crate) fn notice(notice: Notice) -> Self {
        Self(Fault::external(notice.text()))
    }

    pub fn into_fault(self) -> Fault {
        self.0
    }
}

pub enum Applied {
    None,
    Progress {
        time: u32,
        done: usize,
        total: usize,
    },
    Report {
        set: ObjectSetId,
        revision: Revision,
        report: Box<LocalizationReport>,
    },
    Stale,
    Clusters {
        set: ObjectSetId,
        localizations: u64,
        molecules: u32,
    },
    Label {
        set: ObjectSetId,
        path: String,
        name: String,
        frames: usize,
        labels: usize,
    },
    Drift {
        drift: Drift,
        summary: Option<(usize, usize)>,
    },
    Registration {
        registration: Registration,
        summary: Option<(usize, usize, f32)>,
    },
    Calibration {
        source: usize,
        psf: Box<MeasuredPsf>,
        beads: usize,
        iterations: u32,
    },
}

pub struct Env<'a> {
    pub channels: &'a Arc<Channels>,
    pub store: &'a Arc<SpillStore>,
    pub workers: usize,
    pub memory: Option<u64>,
    pub path: Option<&'a Path>,
    pub group: Option<&'a str>,
    pub output: Option<&'a Path>,
}

pub enum Next {
    Continue,
    Drift,
    Register,
    Work(Arc<Work>),
    Present,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Enter { cursor: usize },
    Track { cursor: usize, set: ObjectSetId },
}

impl Position {
    pub fn cursor(self) -> usize {
        match self {
            Self::Enter { cursor } | Self::Track { cursor, .. } => cursor,
        }
    }

    pub fn track(self) -> Option<ObjectSetId> {
        match self {
            Self::Enter { .. } => None,
            Self::Track { set, .. } => Some(set),
        }
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Enter,
    Track(ObjectSetId),
}

pub struct Replay {
    sets: Vec<ObjectSetId>,
    tracking: Vec<ObjectSetId>,
    pairs: Vec<ColocPair>,
    thresholds: Vec<ColocThresholdSpec>,
    steps: Vec<Step>,
    settings: ColocSettings,
    cursor: usize,
    clusters_ready: bool,
    phase: Phase,
    waiting: bool,
}

impl Replay {
    pub fn stage(protocol: &Protocol, scene: &mut Scene) -> Result<Self, Fault> {
        let protocol = protocol
            .effective()
            .map_err(|error| Fault::external(error.to_string()))?;
        let protocol = &protocol;
        let base = scene.base_channels();
        let infos = protocol
            .derived_infos(&scene.dataset.channels()[..base])
            .map_err(|error| Fault::external(error.to_string()))?;
        if base + infos.len() > grana_core::CHANNEL_LIMIT {
            return Err(Fault::ProtocolChannelLimit {
                derived: infos.len(),
                base,
                limit: grana_core::CHANNEL_LIMIT,
            });
        }
        scene.set_derived_layout(infos)?;
        let staged = protocol
            .stage(scene)
            .map_err(|error| Fault::external(error.to_string()))?;
        let derived = protocol
            .derived_specs(scene, &staged)
            .map_err(|error| Fault::external(error.to_string()))?;
        scene.bind_derived(derived)?;
        let settings = protocol
            .coloc()
            .map_or_else(Default::default, |coloc| coloc.settings());
        let thresholds = protocol.coloc().map_or_else(Vec::new, |coloc| {
            coloc
                .pairs()
                .iter()
                .map(|spec| spec.thresholds().clone())
                .collect()
        });
        let steps = staged.steps().to_vec();
        let sets = staged.sets().to_vec();
        let pairs = staged.pairs().to_vec();
        assert!(
            steps.last() == Some(&Step::Present),
            "a protocol ends with its presentation"
        );
        assert!(
            !sets.is_empty(),
            "a protocol detects at least one object set"
        );
        let tracking = protocol
            .sets()
            .iter()
            .zip(&sets)
            .filter(|(spec, _)| {
                spec.track().is_some()
                    || !matches!(
                        spec.source(),
                        SourceSpec::Localizations { .. } | SourceSpec::FrameLocalizations { .. }
                    )
            })
            .map(|(_, set)| *set)
            .collect();
        Ok(Self {
            sets,
            tracking,
            pairs,
            thresholds,
            steps,
            settings,
            cursor: 0,
            clusters_ready: false,
            phase: Phase::Enter,
            waiting: false,
        })
    }

    pub fn sets(&self) -> &[ObjectSetId] {
        &self.sets
    }

    pub fn steps_len(&self) -> usize {
        self.steps.len()
    }

    pub fn step_at(&self, index: usize) -> &Step {
        &self.steps[index]
    }

    pub fn position(&self) -> Position {
        match self.phase {
            Phase::Enter => Position::Enter {
                cursor: self.cursor,
            },
            Phase::Track(set) => Position::Track {
                cursor: self.cursor,
                set,
            },
        }
    }

    pub fn seek(&mut self, position: Position) {
        assert!(
            !self.waiting,
            "a replay only seeks while no step job is running"
        );
        match position {
            Position::Enter { cursor } => {
                assert!(
                    cursor <= self.steps.len(),
                    "a replay position lies inside its steps"
                );
                self.cursor = cursor;
                self.phase = Phase::Enter;
            }
            Position::Track { cursor, set } => {
                assert!(
                    cursor < self.steps.len(),
                    "a tracking position names a protocol step"
                );
                assert!(
                    self.sets.contains(&set),
                    "a tracking position names an object set of the protocol"
                );
                self.cursor = cursor;
                self.phase = Phase::Track(set);
            }
        }
        self.clusters_ready = false;
    }

    pub fn pairs(&self) -> &[ColocPair] {
        &self.pairs
    }

    pub fn settings(&self) -> ColocSettings {
        self.settings
    }

    pub fn pair(&self, index: usize) -> (ColocPair, ColocThresholdSpec) {
        (self.pairs[index], self.thresholds[index].clone())
    }

    pub fn step(&self) -> &Step {
        &self.steps[self.cursor.min(self.steps.len() - 1)]
    }

    pub fn advance(&mut self) {
        self.cursor = (self.cursor + 1).min(self.steps.len());
        self.clusters_ready = false;
    }

    pub fn job(&self) -> Option<Job> {
        if self.cursor >= self.steps.len() {
            return None;
        }
        match self.step() {
            Step::Detect { set, .. } => Some(Job::Detect(*set)),
            Step::Import { set } => Some(Job::Import(*set)),
            Step::Localize { set, molecules } => {
                if molecules.clustered() && !self.clusters_ready {
                    Some(Job::Clusters(*set))
                } else {
                    Some(Job::Localizations(*set))
                }
            }
            Step::Relation {
                source,
                target,
                shift,
                ..
            } => Some(Job::Relation {
                source: *source,
                target: *target,
                shift: *shift,
            }),
            Step::Coloc { .. } => Some(Job::Coloc),
            Step::ObjectColoc { set, .. } => Some(Job::ObjectColoc(*set)),
            Step::Labels { set } => Some(Job::Label(*set)),
            Step::Edit { set, .. } => Some(Job::Edit(*set)),
            Step::Drift { .. }
            | Step::AutoDrift { .. }
            | Step::Register { .. }
            | Step::Filter { .. }
            | Step::Boolean { .. }
            | Step::Copy { .. }
            | Step::Transform { .. }
            | Step::Merge { .. }
            | Step::Present => None,
        }
    }

    pub fn localizations(&self) -> Vec<ObjectSetId> {
        let mut sets = Vec::new();
        for step in &self.steps {
            if let Step::Localize { set, .. } = step
                && !sets.contains(set)
            {
                sets.push(*set);
            }
        }
        sets
    }

    pub fn next(&mut self, scene: &mut Scene, env: &Env<'_>) -> Result<Next, ReplayError> {
        assert!(!self.waiting, "a replay runs one step job at a time");
        loop {
            match self.phase {
                Phase::Track(set) => {
                    if self.tracking.contains(&set)
                        && let Some(work) = plan::track(scene, set)?
                    {
                        self.waiting = true;
                        return Ok(Next::Work(Arc::new(work)));
                    }
                    self.phase = Phase::Enter;
                    self.advance();
                    continue;
                }
                Phase::Enter => {}
            }
            if self.cursor >= self.steps.len() {
                return Ok(Next::Done);
            }
            let step = self.steps[self.cursor].clone();
            match step {
                Step::Drift {
                    channel,
                    reference,
                    warps,
                } => {
                    scene.set_drift(Drift::new(channel, reference, warps))?;
                    self.advance();
                    return Ok(Next::Drift);
                }
                Step::AutoDrift {
                    channel,
                    reference,
                    localization,
                } => {
                    let work = match localization {
                        Some(set) => plan::localization_drift(scene, set, reference)?,
                        None => plan::drift(scene, env, channel, reference)?,
                    };
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Register { reference, warps } => {
                    scene.set_registration(Registration::new(reference, warps))?;
                    self.advance();
                    return Ok(Next::Register);
                }
                Step::Detect {
                    set,
                    mask,
                    mask_radius,
                    filter,
                } => {
                    scene.set_mask(mask);
                    scene.set_mask_radius(mask_radius);
                    scene.set_mask_filter(filter);
                    let work = plan::detect(scene, env, set)?;
                    plan::begin_detect(scene, set)?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Import { set } => {
                    let work = plan::import(scene, env, set)?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Localize { set, molecules } => {
                    scene.set_localization_spec(set, molecules.localization());
                    scene.set_localization_clusters(set, molecules.clusters());
                    scene.set_localization_group_colored(set, molecules.group_colored());
                    scene.set_localization_projected(set, molecules.projected());
                    let work = if molecules.clustered() && !self.clusters_ready {
                        plan::clusters(scene, set)?
                    } else {
                        plan::localize(scene, set)?
                    };
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Relation {
                    source,
                    target,
                    shift,
                    ..
                } => {
                    let work = plan::relation(scene, env, source, target, shift)?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Coloc {
                    pair,
                    mask,
                    mask_radius,
                    filter,
                } => {
                    let (pair, thresholds) = self.pair(pair);
                    scene.set_mask(mask);
                    scene.set_mask_radius(mask_radius);
                    scene.set_mask_filter(filter);
                    scene.coloc.set_settings(self.settings);
                    scene.coloc.set_pair(pair, scene.channels.len());
                    let work = plan::coloc(scene, env, Some(thresholds))?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::ObjectColoc { set, pair } => {
                    scene.coloc.set_pair(pair, scene.channels.len());
                    let work = plan::object_coloc(scene, env, set)?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Labels { set } => {
                    let work = plan::label(scene, env, set)?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Filter { set, .. } => {
                    let name = object_name(scene, set);
                    if !scene.refresh_filtered(set).map_err(ReplayError::from)? {
                        return Err(context_fault(name, Fault::ObjectSetNoFilter));
                    }
                    scene.clear_tracks(set);
                    self.phase = Phase::Track(set);
                    continue;
                }
                Step::Boolean { set, .. } => {
                    let name = object_name(scene, set);
                    if !scene.refresh_boolean(set).map_err(ReplayError::from)? {
                        return Err(context_fault(name, Fault::SetLeft));
                    }
                    scene.clear_tracks(set);
                    self.phase = Phase::Track(set);
                    continue;
                }
                Step::Copy { set, source } => {
                    let frames = {
                        let source_set = scene.objects.get(source).ok_or(Fault::SetLeft)?;
                        let mut frames = Vec::with_capacity(scene.frame_count() as usize);
                        for time in 0..scene.frame_count() {
                            frames.push(source_set.frame_shared(time)?);
                        }
                        frames
                    };
                    for (time, frame) in frames.into_iter().enumerate() {
                        if let Some(frame) = frame {
                            scene.install_shared(set, time as u32, frame)?;
                        }
                    }
                    scene.apply_curation(set)?;
                    scene.clear_tracks(set);
                    self.phase = Phase::Track(set);
                    continue;
                }
                Step::Transform {
                    set,
                    source,
                    pinned,
                    params,
                } => {
                    let name = object_name(scene, set);
                    let spots = scene.transform_spots(source).map_err(ReplayError::from)?;
                    let runtime = grana_plugin_api::installed().ok_or_else(|| {
                        context_fault(
                            name.clone(),
                            Fault::external(format!(
                                "the plugin {} needs the plugin runtime",
                                pinned.name()
                            )),
                        )
                    })?;
                    let moved = runtime
                        .transform(&pinned, &spots, &params)
                        .map_err(|error| {
                            context_fault(
                                name.clone(),
                                Fault::external(format!(
                                    "the plugin {} transform failed: {error}",
                                    pinned.name()
                                )),
                            )
                        })?;
                    scene.apply_transform(set, &moved)?;
                    scene.apply_curation(set)?;
                    scene.clear_tracks(set);
                    self.phase = Phase::Track(set);
                    continue;
                }
                Step::Edit { set, .. } => {
                    let name = object_name(scene, set);
                    let work = plan::edit(scene, env, set)
                        .map_err(|error| context_fault(name, error.into_fault()))?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Merge { set, part } => {
                    scene.merge_objects(part, set)?;
                    scene.apply_curation(set)?;
                    self.advance();
                    continue;
                }
                Step::Present => {
                    scene.refresh_morph_profiles().map_err(ReplayError::from)?;
                    return Ok(Next::Present);
                }
            }
        }
    }

    pub fn complete(
        &mut self,
        scene: &mut Scene,
        work: &Work,
        outcome: Result<(), Fault>,
    ) -> Result<Applied, ReplayError> {
        assert!(self.waiting, "a replay only completes its running job");
        self.waiting = false;
        if let Err(fault) = outcome {
            return Err(ReplayError::from(fault));
        }
        let applied = work.settle(scene).map_err(ReplayError::from)?;
        match work {
            Work::Detect(_)
            | Work::ImportLabels(_)
            | Work::ImportLocalizations(_)
            | Work::DetectLocalizations(_)
            | Work::Edit(_) => {
                let set = work.set().expect("an installed object set names its set");
                self.phase = Phase::Track(set);
            }
            Work::ImportInterop(_) => {
                let set = work.set().expect("an installed object set names its set");
                let carried = scene
                    .objects
                    .get(set)
                    .is_some_and(|object| object.tracks().is_some());
                if carried {
                    self.phase = Phase::Enter;
                    self.advance();
                } else {
                    self.phase = Phase::Track(set);
                }
            }
            Work::Track(_) => {
                self.phase = Phase::Enter;
                self.advance();
            }
            Work::Clusters(_) => {
                self.phase = Phase::Enter;
                self.clusters_ready = true;
            }
            Work::Localize(_)
            | Work::Relation(_)
            | Work::Coloc(_)
            | Work::ObjectColoc(_)
            | Work::DistanceProfile(_)
            | Work::Label(_)
            | Work::Drift(_)
            | Work::Register(_)
            | Work::Calibrate(_)
            | Work::Recut(_) => {
                self.phase = Phase::Enter;
                self.advance();
            }
        }
        Ok(applied)
    }
}

fn object_name(scene: &Scene, set: ObjectSetId) -> String {
    scene
        .objects
        .get(set)
        .map_or_else(String::new, |object| object.name().to_string())
}

fn context_fault(name: String, fault: Fault) -> ReplayError {
    ReplayError::notice(Notice::context(What::Replaying, name, Notice::fault(fault)))
}
