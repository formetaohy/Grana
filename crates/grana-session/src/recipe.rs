use grana_measure::{ColocPair, ColocSettings, ColocThresholds};
use grana_scene::{Job, ObjectSetId};

use grana_protocol::Step;

pub(crate) struct Recipe {
    steps: Vec<Step>,
    sets: Vec<ObjectSetId>,
    pairs: Vec<(ColocPair, ColocThresholds)>,
    settings: ColocSettings,
    step: usize,
    clusters_ready: bool,
}

impl Recipe {
    pub(crate) fn new(
        steps: Vec<Step>,
        sets: Vec<ObjectSetId>,
        pairs: Vec<(ColocPair, ColocThresholds)>,
        settings: ColocSettings,
    ) -> Self {
        assert!(
            steps.last() == Some(&Step::Present),
            "a recipe ends by presenting its analysis"
        );
        assert!(!sets.is_empty(), "a recipe detects at least one object set");
        Self {
            steps,
            sets,
            pairs,
            settings,
            step: 0,
            clusters_ready: false,
        }
    }

    pub(crate) fn sets(&self) -> &[ObjectSetId] {
        &self.sets
    }

    pub(crate) fn settings(&self) -> ColocSettings {
        self.settings
    }

    pub(crate) fn step(&self) -> &Step {
        &self.steps[self.step]
    }

    pub(crate) fn advance(&mut self) {
        self.step = (self.step + 1).min(self.steps.len() - 1);
        self.clusters_ready = false;
    }

    pub(crate) fn clusters_ready(&self) -> bool {
        self.clusters_ready
    }

    pub(crate) fn clusters_done(&mut self) {
        self.clusters_ready = true;
    }

    pub(crate) fn pair(&self, index: usize) -> (ColocPair, ColocThresholds) {
        self.pairs[index]
    }

    pub(crate) fn step_sets(&self) -> Vec<ObjectSetId> {
        match self.step() {
            Step::Drift { .. } | Step::Register { .. } => Vec::new(),
            Step::Detect { set, .. }
            | Step::Import { set }
            | Step::Localize { set, .. }
            | Step::Filter { set, .. }
            | Step::Copy { set, .. }
            | Step::Transform { set, .. }
            | Step::Edit { set, .. }
            | Step::ObjectColoc { set, .. } => {
                vec![*set]
            }
            Step::Merge { set, part } => vec![*set, *part],
            Step::Relation { source, target, .. } => vec![*source, *target],
            Step::Labels { set } => vec![*set],
            Step::Coloc { .. } | Step::Present => Vec::new(),
        }
    }

    pub(crate) fn matches(&self, job: Job) -> bool {
        self.job()
            .is_some_and(|expected| expected == job || follows(expected, job))
    }

    pub(crate) fn job(&self) -> Option<Job> {
        match self.step() {
            Step::Drift { .. } => Some(Job::Drift),
            Step::Register { .. } => Some(Job::Register),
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
            Step::Filter { .. }
            | Step::Copy { .. }
            | Step::Transform { .. }
            | Step::Edit { .. }
            | Step::Merge { .. }
            | Step::Labels { .. }
            | Step::Present => None,
        }
    }
}

fn follows(expected: Job, actual: Job) -> bool {
    match (expected, actual) {
        (Job::Detect(set), Job::Track(track))
        | (Job::Import(set), Job::Track(track))
        | (Job::Recut(set), Job::Track(track)) => set == track,
        _ => false,
    }
}
