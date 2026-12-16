use std::path::Path;
use std::sync::Arc;

use grana_analysis::Budget;
use grana_analysis::localization::LocalizationReport;
use grana_i18n::Fault;
use grana_i18n::Language;
use grana_i18n::notice::Notice;
use grana_i18n::what::What;
use grana_measure::{ColocPair, ColocSettings, ColocThresholds};
use grana_protocol::{Protocol, Step};
use grana_scene::{
    Alignment, Drift, Job, ObjectParams, ObjectSetId, Provenance, Registration, Revision, Scene,
};
use grana_store::SpillStore;

use crate::channels::Channels;
use crate::run;

pub mod work;

pub use work::Work;
use work::{
    ClustersWork, ColocFields, ColocWork, DetectJob, DetectWork, EditTarget, EditWork,
    ImportInteropWork, ImportLabelsWork, ImportLocalizationsWork, LabelWork, LocalizeWork,
    ObjectColocWork, RelationSpec, RelationWork, TrackWork,
};

pub enum ReplayError {
    Fault(Fault),
    Notice(Notice),
}

impl From<Fault> for ReplayError {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

impl ReplayError {
    pub fn into_fault(self) -> Fault {
        match self {
            Self::Fault(fault) => fault,
            Self::Notice(notice) => Fault::external(notice.text(Language::English)),
        }
    }

    pub fn into_notice(self) -> Notice {
        match self {
            Self::Fault(fault) => Notice::fault(fault),
            Self::Notice(notice) => notice,
        }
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
}

pub struct Env<'a> {
    pub channels: &'a Arc<Channels>,
    pub store: &'a Arc<SpillStore>,
    pub workers: usize,
    pub path: Option<&'a Path>,
    pub group: Option<&'a str>,
}

pub enum Next {
    Continue,
    Drift,
    Register,
    Work(Arc<Work>),
    Present,
    Done,
}

#[derive(Clone, Copy)]
enum Phase {
    Enter,
    Track(ObjectSetId),
}

pub struct Replay {
    sets: Vec<ObjectSetId>,
    pairs: Vec<ColocPair>,
    thresholds: Vec<ColocThresholds>,
    steps: Vec<Step>,
    settings: ColocSettings,
    cursor: usize,
    clusters_ready: bool,
    phase: Phase,
    waiting: bool,
}

impl Replay {
    pub fn stage(protocol: &Protocol, scene: &mut Scene) -> Result<Self, Fault> {
        let base = scene.base_channels();
        let infos = protocol
            .derived_infos(&scene.dataset.channels()[..base])
            .map_err(|error| Fault::external(error.to_string()))?;
        if base + infos.len() > grana_volume::CHANNEL_LIMIT {
            return Err(Fault::ProtocolChannelLimit {
                derived: infos.len(),
                base,
                limit: grana_volume::CHANNEL_LIMIT,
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
                .map(|spec| ColocThresholds::new(spec.thresholds()[0], spec.thresholds()[1]))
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
        Ok(Self {
            sets,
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

    pub fn pairs(&self) -> &[ColocPair] {
        &self.pairs
    }

    pub fn settings(&self) -> ColocSettings {
        self.settings
    }

    pub fn pair(&self, index: usize) -> (ColocPair, ColocThresholds) {
        (self.pairs[index], self.thresholds[index])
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
            | Step::Register { .. }
            | Step::Filter { .. }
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
                    if let Some(work) = track_work(scene, set)? {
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
                    let work = plan_detect(scene, env, set, mask, mask_radius, filter)?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Import { set } => {
                    let work = plan_import(scene, env, set)?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Localize { set, molecules } => {
                    match plan_localize(scene, self.clusters_ready, set, &molecules)? {
                        LocalizePlan::Clusters(work) => {
                            self.waiting = true;
                            return Ok(Next::Work(Arc::new(work)));
                        }
                        LocalizePlan::Report(work) => {
                            self.waiting = true;
                            return Ok(Next::Work(Arc::new(work)));
                        }
                    }
                }
                Step::Relation {
                    source,
                    target,
                    shift,
                    ..
                } => {
                    let work = plan_relation(scene, env, source, target, shift)?;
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
                    let work = plan_coloc(
                        scene,
                        ColocPlan {
                            env,
                            settings: self.settings,
                            pair,
                            thresholds,
                            mask,
                            mask_radius,
                            filter,
                        },
                    )?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::ObjectColoc { set, pair } => {
                    let work = plan_object_coloc(scene, env, set, pair)?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Labels { set } => {
                    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
                    let name = object.name().to_string();
                    let job = crate::label::prepare(
                        scene,
                        set,
                        env.path.map(Path::to_path_buf),
                        env.group.unwrap_or("/"),
                    )?;
                    let work = Work::Label(LabelWork::new(set, name, job));
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Filter { set, .. } => {
                    let name = object_name(scene, set);
                    if !scene.refresh_filtered(set).map_err(ReplayError::Fault)? {
                        return Err(context_fault(name, Fault::ObjectSetNoFilter));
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
                    let spots = scene.transform_spots(source).map_err(ReplayError::Fault)?;
                    let runtime = grana_plugin_api::installed().ok_or_else(|| {
                        context_fault(
                            name,
                            Fault::external("the plugin runtime is not installed".to_string()),
                        )
                    })?;
                    let moved = runtime
                        .transform(&pinned, &spots, &params)
                        .map_err(|error| Fault::external(error.to_string()))
                        .map_err(ReplayError::Fault)?;
                    scene.apply_transform(set, &moved)?;
                    scene.apply_curation(set)?;
                    scene.clear_tracks(set);
                    self.phase = Phase::Track(set);
                    continue;
                }
                Step::Edit { set, source } => {
                    let work = plan_edit(scene, env, set, source)?;
                    self.waiting = true;
                    return Ok(Next::Work(Arc::new(work)));
                }
                Step::Merge { set, part } => {
                    scene.merge_objects(part, set)?;
                    scene.apply_curation(set)?;
                    self.advance();
                    continue;
                }
                Step::Present => return Ok(Next::Present),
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
            return Err(ReplayError::Fault(fault));
        }
        let applied = work.settle(scene).map_err(ReplayError::Fault)?;
        match work {
            Work::Detect(_)
            | Work::ImportLabels(_)
            | Work::ImportLocalizations(_)
            | Work::ImportInterop(_)
            | Work::Edit(_) => {
                let set = work.set().expect("an installed object set names its set");
                self.phase = Phase::Track(set);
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
            | Work::Label(_) => {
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
    ReplayError::Notice(Notice::context(What::Replaying, name, Notice::fault(fault)))
}

fn plan_detect(
    scene: &mut Scene,
    env: &Env<'_>,
    set: ObjectSetId,
    mask: Option<ObjectSetId>,
    mask_radius: f32,
    filter: Option<grana_scene::MaskFilter>,
) -> Result<Work, ReplayError> {
    scene.set_mask(mask);
    scene.set_mask_radius(mask_radius);
    scene.set_mask_filter(filter);
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let channel = object.channel();
    let ids = object.id_source();
    let name = object.name().to_string();
    if channel >= scene.base_channels()
        && let Some(masked_set) = scene.derived()[channel - scene.base_channels()]
            .spec()
            .mask()
        && scene
            .objects
            .get(masked_set)
            .is_none_or(|held| held.detected() == 0)
    {
        return Err(ReplayError::Notice(Notice::MaskChannelNeedsObjectSet));
    }
    let params = object.params();
    let segment = object.provenance().segment().cloned();
    let region = scene.region;
    let drifts = scene.drifts().clone();
    let seed_source = scene.seed_source(set);
    let seeds = scene.seed_frames(set)?;
    if let Some(source) = seed_source
        && !matches!(params, ObjectParams::Cells(_))
        && seeds.iter().all(|frame| frame.is_empty())
    {
        let source_name = scene
            .objects
            .get(source)
            .map_or("the seed source", |held| held.name())
            .to_string();
        return Err(ReplayError::Notice(Notice::SeedDetectedNone(source_name)));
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
                    return Err(ReplayError::Notice(Notice::ObjectSetBeLimitedOwn));
                }
                let detected = scene
                    .objects
                    .get(source)
                    .is_some_and(|held| held.detected() > 0);
                if !detected {
                    return Err(ReplayError::Notice(Notice::NoDetectedObjects));
                }
                match scene.mask_frames() {
                    Ok(Some(frames)) => Some(frames),
                    Ok(None) => return Err(ReplayError::Notice(Notice::NoDetectedObjects)),
                    Err(fault) => {
                        let subject = scene
                            .objects
                            .get(source)
                            .map_or("the analysis mask", |held| held.name())
                            .to_string();
                        return Err(ReplayError::Notice(Notice::context(
                            What::Detecting,
                            subject,
                            Notice::fault(fault),
                        )));
                    }
                }
            }
        }
    };
    if scene.dataset.channels()[channel].intensity().span() <= 0.0 {
        return Err(ReplayError::Notice(
            Notice::SelectedChannelIntensityRangeDetect,
        ));
    }
    if region.enabled()
        && region
            .voxel_range(env.channels.pyramid().level(0))
            .is_none()
    {
        return Err(ReplayError::Notice(Notice::RegionOutside));
    }
    let job = match (params, segment) {
        (ObjectParams::Cells(params), _) => {
            let Some(source) = seed_source else {
                return Err(ReplayError::Notice(Notice::CellsGrowNucleusObjectSet));
            };
            let nuclei = scene.objects.get(source).ok_or(Fault::SetLeft)?;
            if nuclei.detected() == 0 {
                return Err(ReplayError::Notice(Notice::NucleusObjectSetHoldsDetected));
            }
            DetectJob::Grow(run::GrowRequest::new(
                channel,
                ids,
                params,
                region,
                drifts,
                roi,
                nuclei.source(),
            ))
        }
        (_, Some(segment)) => {
            let request = run::SegmentRequest::new(channel, ids, segment, region, drifts, roi);
            DetectJob::Segment(if seeds.iter().any(|frame| !frame.is_empty()) {
                request.with_seeds(seeds)
            } else {
                request
            })
        }
        (params, None) => {
            let policy = match seed_source {
                Some(_) => crate::SeedPolicy::Sourced,
                None if seeds.iter().any(|frame| !frame.is_empty()) => crate::SeedPolicy::Strict,
                None => crate::SeedPolicy::Unseeded,
            };
            DetectJob::Detect(
                run::DetectRequest::new(
                    channel,
                    params,
                    region,
                    run::DetectSources {
                        roi,
                        drifts,
                        budget: Budget::new(env.workers),
                        store: Arc::clone(env.store),
                        ids,
                    },
                )
                .with_seeds(seeds, policy),
            )
        }
    };
    scene.clear_tracks(set);
    scene.begin_replace(set)?;
    Ok(Work::Detect(DetectWork::new(
        set,
        name,
        Arc::clone(env.channels),
        job,
    )))
}

fn localization_table(file: &str) -> bool {
    let path = Path::new(file);
    path.is_file() && grana_format::readout::localization::has_extension(path)
}

fn plan_import(scene: &mut Scene, env: &Env<'_>, set: ObjectSetId) -> Result<Work, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    let channel = object.channel();
    let ids = object.id_source();
    let provenance = object.provenance().clone();
    let channels = Arc::clone(env.channels);
    match provenance {
        Provenance::Imported { label } => {
            let drifts = scene.drifts().clone();
            let request = run::ImportRequest::new(channel, &label, drifts, ids);
            Ok(Work::ImportLabels(ImportLabelsWork::new(
                set, name, channels, request,
            )))
        }
        Provenance::Interop { file, .. } => {
            if localization_table(&file) {
                let alignment = Alignment::new(
                    channel,
                    scene.drift(channel).cloned().unwrap_or_default(),
                    scene.registration().clone(),
                );
                let request = run::LocalizationRequest::new(&file, alignment, ids);
                Ok(Work::ImportLocalizations(ImportLocalizationsWork::new(
                    set, name, channels, request,
                )))
            } else {
                let drifts = scene.drifts().clone();
                let request = run::InteropRequest::new(&file, drifts, Arc::clone(env.store));
                Ok(Work::ImportInterop(ImportInteropWork::new(
                    set, name, channels, request,
                )))
            }
        }
        _ => Err(ReplayError::Notice(Notice::OnlyImportedObjectSetReads)),
    }
}

enum LocalizePlan {
    Clusters(Work),
    Report(Work),
}

fn plan_localize(
    scene: &mut Scene,
    clusters_ready: bool,
    set: ObjectSetId,
    molecules: &grana_protocol::MoleculesSpec,
) -> Result<LocalizePlan, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    if molecules.filter().photons() > 0.0 {
        let supported = object.localization().is_some_and(|source| source.photons());
        if !supported {
            return Err(ReplayError::Notice(
                Notice::LocalizationTableCarriesPhotonCount,
            ));
        }
    }
    let spec = molecules.localization();
    scene.set_localization_spec(set, spec);
    scene.set_localization_clusters(set, molecules.clusters());
    scene.set_localization_group_colored(set, molecules.group_colored());
    scene.set_localization_projected(set, molecules.projected());
    if molecules.clustered() && !clusters_ready {
        let plan = run::cluster_plan(scene, set).map_err(ReplayError::Fault)?;
        let request = run::LocalizationClusterRequest::new(
            set,
            plan.revision,
            plan.window,
            plan.clusters,
            plan.filter,
            plan.grouped,
        );
        return Ok(LocalizePlan::Clusters(Work::Clusters(ClustersWork::new(
            set, name, request,
        ))));
    }
    let plan = run::render_plan(scene, set).map_err(ReplayError::Fault)?;
    let region = scene.region_scope();
    let request = run::LocalizationReportRequest::new(
        set,
        plan.revision,
        plan.window,
        plan.spec,
        region,
        plan.pixel,
        plan.grouped,
    );
    Ok(LocalizePlan::Report(Work::Localize(LocalizeWork::new(
        set, name, request,
    ))))
}

fn plan_relation(
    scene: &mut Scene,
    env: &Env<'_>,
    source: ObjectSetId,
    target: ObjectSetId,
    shift: i32,
) -> Result<Work, ReplayError> {
    let (Some(from), Some(to)) = (scene.objects.get(source), scene.objects.get(target)) else {
        return Err(Fault::SetLeft.into());
    };
    if to.detected() == 0 {
        return Err(ReplayError::Notice(Notice::TargetObjectSetHoldsObjects));
    }
    let source_name = from.name().to_string();
    let target_name = to.name().to_string();
    let gate = scene.relation_gate(source, target);
    let same = source == target;
    Ok(Work::Relation(RelationWork::new(RelationSpec {
        source_set: source,
        target_set: target,
        shift,
        source: from.source(),
        target: to.source(),
        request: run::RelationRequest {
            shift,
            same,
            gate,
            workers: env.workers,
        },
        source_name,
        target_name,
    })))
}

struct ColocPlan<'a> {
    env: &'a Env<'a>,
    settings: ColocSettings,
    pair: ColocPair,
    thresholds: ColocThresholds,
    mask: Option<ObjectSetId>,
    mask_radius: f32,
    filter: Option<grana_scene::MaskFilter>,
}

fn plan_coloc(scene: &mut Scene, plan: ColocPlan<'_>) -> Result<Work, ReplayError> {
    let ColocPlan {
        env,
        settings,
        pair,
        thresholds,
        mask,
        mask_radius,
        filter,
    } = plan;
    scene.set_mask(mask);
    scene.set_mask_radius(mask_radius);
    scene.set_mask_filter(filter);
    scene.coloc.set_settings(settings);
    scene.coloc.set_pair(pair, scene.channels.len());
    if [pair.a(), pair.b()]
        .iter()
        .any(|channel| scene.dataset.channels()[*channel].intensity().span() <= 0.0)
    {
        return Err(ReplayError::Notice(
            Notice::SelectedChannelsIntensityRangeColocalize,
        ));
    }
    let region = scene.region;
    if region.enabled()
        && region
            .voxel_range(env.channels.pyramid().level(0))
            .is_none()
    {
        return Err(ReplayError::Notice(Notice::RegionOutside));
    }
    let mask_id = scene.mask.map(|mask| mask.raw());
    let roi = match scene.mask {
        None => None,
        Some(mask) => {
            let detected = scene
                .objects
                .get(mask)
                .is_some_and(|held| held.detected() > 0);
            if !detected {
                return Err(ReplayError::Notice(Notice::NoDetectedObjects));
            }
            match scene.mask_frames() {
                Ok(Some(frames)) => Some(frames),
                Ok(None) => return Err(ReplayError::Notice(Notice::NoDetectedObjects)),
                Err(fault) => {
                    let subject = scene
                        .objects
                        .get(mask)
                        .map_or("the analysis mask", |held| held.name())
                        .to_string();
                    return Err(ReplayError::Notice(Notice::context(
                        What::Measuring,
                        subject,
                        Notice::fault(fault),
                    )));
                }
            }
        }
    };
    let first = scene.dataset.channels()[pair.a()].name().to_string();
    let second = scene.dataset.channels()[pair.b()].name().to_string();
    let drifts = scene.drifts().clone();
    let request = run::ColocRequest::new(pair, region, roi, mask_id, settings, drifts, env.workers);
    Ok(Work::Coloc(ColocWork::new(ColocFields {
        pair,
        thresholds,
        first,
        second,
        channels: Arc::clone(env.channels),
        request,
    })))
}

fn plan_object_coloc(
    scene: &mut Scene,
    env: &Env<'_>,
    set: ObjectSetId,
    pair: ColocPair,
) -> Result<Work, ReplayError> {
    scene.coloc.set_pair(pair, scene.channels.len());
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    if object.detected() == 0 {
        return Err(ReplayError::Notice(Notice::NoObjectsToColocalize(name)));
    }
    let measured = object.measured_channels();
    if pair.a() >= measured || pair.b() >= measured {
        return Err(ReplayError::Notice(Notice::PairChannelsBeyond(
            name, measured,
        )));
    }
    if [pair.a(), pair.b()]
        .iter()
        .any(|channel| scene.dataset.channels()[*channel].intensity().span() <= 0.0)
    {
        return Err(ReplayError::Notice(
            Notice::SelectedChannelsIntensityRangeColocalize,
        ));
    }
    let region = scene.region;
    if region.enabled()
        && region
            .voxel_range(env.channels.pyramid().level(0))
            .is_none()
    {
        return Err(ReplayError::Notice(Notice::RegionOutside));
    }
    let drifts = scene.drifts().clone();
    let source = object.source();
    let request = run::ObjectColocRequest::new(pair, region, source, drifts, env.workers);
    Ok(Work::ObjectColoc(ObjectColocWork::new(
        set,
        name,
        Arc::clone(env.channels),
        request,
    )))
}

fn plan_edit(
    scene: &mut Scene,
    env: &Env<'_>,
    set: ObjectSetId,
    source: ObjectSetId,
) -> Result<Work, ReplayError> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    let provenance = object.provenance().clone();
    let voxel = object.voxel();
    let channel = object.channel();
    let ids = object.id_source();
    let objects = scene.objects.get(source).ok_or(Fault::SetLeft)?.source();
    let target = EditTarget {
        set,
        name: name.clone(),
        channels: Arc::clone(env.channels),
        store: Arc::clone(env.store),
        objects,
        voxel,
        ids,
    };
    match provenance {
        Provenance::Edited { edits, .. } => Ok(Work::Edit(EditWork::edited(target, edits))),
        Provenance::Masked { strokes, .. } => {
            let drifts = scene.drifts().clone();
            Ok(Work::Edit(EditWork::masked(
                target, channel, strokes, drifts,
            )))
        }
        _ => Err(context_fault(name.clone(), Fault::NoEdits { name })),
    }
}

fn track_work(scene: &Scene, set: ObjectSetId) -> Result<Option<Work>, ReplayError> {
    let Some(object) = scene.objects.get(set) else {
        return Ok(None);
    };
    if scene.frame_count() < 2 || !object.kind().trackable() || object.detected() == 0 {
        return Ok(None);
    }
    let Some(style) = object.track_style() else {
        return Ok(None);
    };
    let mut detections = vec![Vec::new(); scene.frame_count() as usize];
    for item in object.frames() {
        let (time, frame) = item?;
        detections[time as usize] = frame.detections();
    }
    let params = style.params();
    let spacing = scene.dataset.spacing();
    let frame_interval = scene.dataset.frame_interval();
    let name = object.name().to_string();
    Ok(Some(Work::Track(TrackWork::new(
        set,
        name,
        params,
        spacing,
        frame_interval,
        detections,
    ))))
}
