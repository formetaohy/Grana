use grana_i18n::what::What;
use std::collections::{BTreeSet, HashMap, VecDeque};

use super::*;

use crate::task::{Poll, Task};
use grana_object::{
    FilamentEdit, MaskEdit, MaskMode, MaskTool, ObjectAnchor, ObjectId, SpineEdit, SpineEditKind,
    SpotEdit,
};
use grana_pipeline::Event as PipelineEvent;
use grana_pipeline::replay::{Env as ReplayEnv, ReplayError, Work};
use grana_scene::{ObjectKind, ObjectSet, Provenance, SurfaceEdit, SurfaceEditKind};

use grana_i18n::notice::Notice;
type Deletions = (ObjectSetId, Vec<(u32, Vec<ObjectId>)>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refresh {
    Filter,
    Edit,
    Seed,
    Transform,
}

#[derive(Default)]
pub(super) struct Edits {
    queue: VecDeque<Queued>,
    deferred: HashMap<ObjectSetId, Queued>,
    running: Option<Running>,
}

struct Queued {
    set: ObjectSetId,
    rollback: Rollback,
    follow: Follow,
}

struct Running {
    queued: Queued,
    work: Arc<Work>,
    task: Task<PipelineEvent>,
    events: Vec<PipelineEvent>,
    terminal: Option<Result<(), Fault>>,
}

pub(super) enum Rollback {
    Keep,
    Remove,
    Mask(Vec<MaskEdit>),
    Surface(Vec<SurfaceEdit>),
    Filament(Vec<FilamentEdit>),
    Spine(Vec<SpineEdit>),
    Spot(Vec<SpotEdit>),
}
pub(super) enum Follow {
    Mask {
        source: ObjectSetId,
    },
    Surface {
        source: ObjectSetId,
    },
    Filament {
        source: ObjectSetId,
    },
    Spines {
        source: ObjectSetId,
        created: bool,
        selected: Option<usize>,
    },
    Spot {
        source: ObjectSetId,
    },
    Refresh,
}

fn absorb(held: &mut Queued, newer: Queued) {
    if matches!(held.rollback, Rollback::Keep) {
        held.rollback = newer.rollback;
    }
    if matches!(held.follow, Follow::Refresh) {
        held.follow = newer.follow;
    }
}

impl Edits {
    fn push(&mut self, queued: Queued) {
        if self
            .running
            .as_ref()
            .is_some_and(|running| running.queued.set == queued.set)
        {
            match self.deferred.entry(queued.set) {
                Entry::Occupied(mut held) => absorb(held.get_mut(), queued),
                Entry::Vacant(held) => {
                    held.insert(queued);
                }
            }
            return;
        }
        match self.queue.iter().position(|held| held.set == queued.set) {
            Some(position) => absorb(&mut self.queue[position], queued),
            None => self.queue.push_back(queued),
        }
    }

    fn release(&mut self, set: ObjectSetId) {
        if let Some(queued) = self.deferred.remove(&set) {
            self.push(queued);
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.running.is_some() || !self.queue.is_empty() || !self.deferred.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.queue.clear();
        self.deferred.clear();
        self.running = None;
    }

    pub(super) fn retain(&mut self, keep: impl Fn(ObjectSetId) -> bool) {
        self.queue.retain(|queued| keep(queued.set));
        self.deferred.retain(|set, _| keep(*set));
        if self
            .running
            .as_ref()
            .is_some_and(|running| !keep(running.queued.set))
        {
            self.running = None;
        }
    }
}

pub(super) struct MaskPaint {
    pub set: ObjectSetId,
    pub frame: u32,
    pub anchor: ObjectAnchor,
    pub tool: MaskTool,
    pub mode: MaskMode,
    pub radius: f32,
    pub tolerance: f32,
    pub points: Vec<[f32; 3]>,
}

#[derive(Clone, Debug)]
pub(super) enum SurfaceEditRequest {
    Merge(Vec<ObjectId>),
    Split(ObjectId),
}

impl Session {
    pub fn delete_selected(&mut self) -> bool {
        let Some(scene) = self.document.scene.as_ref() else {
            return false;
        };
        let Some(selection) = scene.selection() else {
            return false;
        };
        let Item::Object(object) = selection.item else {
            return false;
        };
        let time = scene.time();
        self.execute(Command::DeleteObject {
            set: selection.set,
            time,
            object,
        });
        true
    }

    pub fn hide_selected(&mut self) -> bool {
        let Some(scene) = self.document.scene.as_ref() else {
            return false;
        };
        let Some(selection) = scene.selection() else {
            return false;
        };
        let Item::Object(object) = selection.item else {
            return false;
        };
        let time = scene.time();
        let Some(set) = scene.objects.get(selection.set) else {
            return false;
        };
        let index = set
            .frame_handle(time)
            .and_then(|frame| frame.index_of(object));
        match index {
            Some(index) => match set.visible_object(time, index) {
                Ok(true) => {}
                Ok(false) => return false,
                Err(fault) => {
                    self.notices.say(Message::error(Notice::fault(fault)));
                    return false;
                }
            },
            None => return false,
        }
        self.execute(Command::SetObjectHidden {
            set: selection.set,
            time,
            objects: vec![object],
            hidden: true,
        });
        true
    }

    pub(super) fn delete_filtered(&mut self) -> bool {
        let (set, deletions) = match self.filtered_deletions() {
            Ok(plan) => plan,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.measure_name(),
                    Notice::fault(detail),
                )));
                return false;
            }
        };
        let deleted = {
            let Some(scene) = self.document.scene.as_mut() else {
                return false;
            };
            match scene.delete_objects(set, &deletions) {
                Ok(deleted) => deleted,
                Err(detail) => {
                    self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        self.object_name(set),
                        Notice::fault(detail),
                    )));
                    return false;
                }
            }
        };
        if !deleted {
            self.notices
                .say(Message::error(Notice::EveryObjectMatchesStatisticsFilters));
            return false;
        }
        self.defer_relations(set);
        self.refresh_dependents(set);
        self.resume_relations(set);
        true
    }

    pub(super) fn filtered_keeps(
        &self,
        scope: bool,
    ) -> Result<(ObjectSetId, Vec<Vec<bool>>), Fault> {
        let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
        let set = self.document.measure.set().ok_or(Fault::FilterObjectSet)?;
        if self.document.measure.filters().is_empty() && self.document.measure.lasso().is_none() {
            return Err(Fault::FilterInputNeeded);
        }
        if self.document.measure.group() == Group::Timepoint {
            return Err(Fault::FilterTimepoint);
        }
        if self.busy(set) {
            return Err(Fault::ObjectSetBusy);
        }
        let table = self
            .document
            .measure
            .table()
            .ok_or(Fault::MeasurementTableMissing)?;
        let object = scene.objects.get(set).ok_or(Fault::ObjectSetMissing)?;
        let mut keep = (0..scene.frame_count())
            .map(|time| vec![false; object.object_count(time)])
            .collect::<Vec<_>>();
        let rows = if scope {
            self.document
                .measure
                .current_rows()
                .ok_or(Fault::MeasurementTableMissing)?
                .rows()
                .to_vec()
        } else {
            table.matching(
                self.document.measure.filters(),
                self.document.measure.lasso(),
                None,
            )
        };
        match self.document.measure.group() {
            Group::Object => {
                for row in rows {
                    let observation = table.observation(row as usize);
                    if let (Some(time), Some(id)) = (observation.time(), observation.object())
                        && let Some(mask) = keep.get_mut(time as usize)
                        && let Some(index) = object.ids(time).index_of(id)
                    {
                        mask[index] = true;
                    }
                }
            }
            Group::Track => {
                let Some(tracks) = object.tracks().map(|layer| layer.set()) else {
                    return Err(Fault::ObjectTracksMissing);
                };
                for row in rows {
                    let Some(track) = table.observation(row as usize).track() else {
                        continue;
                    };
                    let Some(track) = tracks.track(track) else {
                        continue;
                    };
                    for node in track.nodes() {
                        if let Some(mask) = keep.get_mut(node.time() as usize)
                            && let Some(index) = object.ids(node.time()).index_of(node.id())
                        {
                            mask[index] = true;
                        }
                    }
                }
            }
            Group::Molecule => {
                let admitted = rows
                    .into_iter()
                    .filter_map(|row| table.observation(row as usize).molecule())
                    .collect::<BTreeSet<_>>();
                for item in object.frames() {
                    let (time, frame) = item?;
                    let Some(spots) = frame.spots() else {
                        continue;
                    };
                    for (index, spot) in spots.spots().iter().enumerate() {
                        if spot.group().is_some_and(|group| admitted.contains(&group)) {
                            keep[time as usize][index] = true;
                        }
                    }
                }
            }
            Group::Timepoint => unreachable!("the timepoint group is rejected above"),
        }
        if keep.iter().flatten().all(|kept| !kept) {
            return Err(Fault::FilterKeepsNoObject);
        }
        Ok((set, keep))
    }

    pub(super) fn filtered_deletions(&self) -> Result<Deletions, Fault> {
        let (set, keep) = self.filtered_keeps(true)?;
        let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
        let current = self.document.measure.scope() == Scope::Current
            && !matches!(
                self.document.measure.group(),
                Group::Track | Group::Molecule
            );
        let mut deletions = Vec::new();
        for (time, mask) in keep.iter().enumerate() {
            if current && time != scene.time() as usize {
                continue;
            }
            let ids = scene.objects.get(set).map(|object| object.ids(time as u32));
            let objects = (0..mask.len())
                .filter(|object| !mask[*object])
                .filter_map(|object| ids.as_ref().and_then(|ids| ids.get(object)))
                .collect::<Vec<_>>();
            if !objects.is_empty() {
                deletions.push((time as u32, objects));
            }
        }
        Ok((set, deletions))
    }

    pub(super) fn set_seed_source(
        &mut self,
        set: ObjectSetId,
        source: Option<ObjectSetId>,
    ) -> bool {
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayKeepsSeedsStaged));
            return false;
        }
        if self.busy(set) {
            self.notices.say(Message::error(Notice::AnalysisBusy));
            return false;
        }
        let Some(scene) = self.document.scene.as_mut() else {
            return false;
        };
        let Some(object) = scene.objects.get(set) else {
            return false;
        };
        if !matches!(
            object.kind(),
            grana_scene::ObjectKind::Surfaces | grana_scene::ObjectKind::Cells
        ) {
            self.notices
                .say(Message::error(Notice::OnlySurfacesCellsSeedAnother));
            return false;
        }
        if object.kind() == grana_scene::ObjectKind::Cells
            && source.is_some_and(|source| {
                scene
                    .objects
                    .get(source)
                    .is_none_or(|source| source.kind() != grana_scene::ObjectKind::Surfaces)
            })
        {
            self.notices
                .say(Message::error(Notice::CellsGrowSurfaceNucleusObject));
            return false;
        }
        if let Some(source) = source {
            if source == set {
                self.notices
                    .say(Message::error(Notice::ObjectSetSeedItself));
                return false;
            }
            if scene.objects.get(source).is_none() {
                self.notices
                    .say(Message::error(Notice::SeedSourceLeftScene));
                return false;
            }
            if scene.depends_on(source, set) {
                self.notices
                    .say(Message::error(Notice::SeedSourceAlreadyDerivesObject));
                return false;
            }
        }
        scene.set_seed_source(set, source)
    }

    pub(super) fn extract_filtered(&mut self) -> bool {
        let (source, _) = match self.filtered_keeps(false) {
            Ok(plan) => plan,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.measure_name(),
                    Notice::fault(detail),
                )));
                return false;
            }
        };
        let criteria = match self.filtered_criteria() {
            Ok(criteria) => criteria,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.measure_name(),
                    Notice::fault(detail),
                )));
                return false;
            }
        };
        let derived = {
            let Some(scene) = self.document.scene.as_mut() else {
                return false;
            };
            let derived = match scene.filter_object(source, "filtered", criteria) {
                Ok(Some(derived)) => derived,
                Ok(None) => {
                    self.notices.say(Message::error(Notice::ObjectSetBeDerived));
                    return false;
                }
                Err(detail) => {
                    self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        self.measure_name(),
                        Notice::fault(detail),
                    )));
                    return false;
                }
            };
            if let Err(detail) = scene.refresh_filtered(derived) {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.object_name(derived),
                    Notice::fault(detail),
                )));
                return false;
            }
            scene.clear_tracks(derived);
            derived
        };
        self.defer_relations(derived);
        self.resume_relations(derived);
        self.start_tracks(derived);
        if let Some(scene) = self.document.scene.as_ref() {
            self.document.measure.select(derived, scene);
        }
        true
    }

    fn filtered_criteria(&self) -> Result<Criteria, Fault> {
        let table = self
            .document
            .measure
            .table()
            .ok_or(Fault::MeasurementTableMissing)?;
        let group = self.document.measure.group();
        if group == Group::Timepoint {
            return Err(Fault::FilterTimepoint);
        }
        let key = |column: usize| {
            table
                .columns()
                .get(column)
                .map(|column| column.key().to_string())
                .ok_or(Fault::FilterColumnIndex)
        };
        let filters = self
            .document
            .measure
            .filters()
            .iter()
            .map(|filter| Ok(FilterRange::from_filter(&key(filter.column())?, filter)))
            .collect::<Result<Vec<_>, Fault>>()?;
        let lasso = match self.document.measure.lasso() {
            Some(lasso) => Some(
                LassoPath::new(&key(lasso.x())?, &key(lasso.y())?, lasso.points().to_vec())
                    .ok_or(Fault::LassoPolygon)?,
            ),
            None => None,
        };
        Ok(Criteria::new(group, filters, lasso))
    }

    fn moved_spots(
        &self,
        source: ObjectSetId,
        pinned: &grana_plugin_api::Pinned,
        params: &[f32],
    ) -> Result<Vec<grana_plugin_api::SpotData>, Fault> {
        let spots = {
            let Some(scene) = self.document.scene.as_ref() else {
                return Err(Fault::DatasetNotOpen);
            };
            scene.transform_spots(source)?
        };
        let runtime = grana_plugin_api::installed()
            .ok_or_else(|| Fault::external("the plugin runtime is not installed".to_string()))?;
        runtime
            .transform(pinned, &spots, params)
            .map_err(|error| Fault::external(error.to_string()))
    }

    pub(super) fn transform_frames(
        &mut self,
        set: ObjectSetId,
        source: ObjectSetId,
        pinned: &grana_plugin_api::Pinned,
        params: &[f32],
    ) -> Result<(), Fault> {
        let moved = self.moved_spots(source, pinned, params)?;
        let Some(scene) = self.document.scene.as_mut() else {
            return Err(Fault::DatasetNotOpen);
        };
        scene.apply_transform(set, &moved)?;
        scene.apply_curation(set)?;
        scene.clear_tracks(set);
        Ok(())
    }

    pub(super) fn apply_plugin_transform(
        &mut self,
        set: ObjectSetId,
        pinned: grana_plugin_api::Pinned,
        params: Vec<f32>,
    ) {
        if self.replay.is_some() {
            self.notices.say(Message::error(Notice::ProtocolChannels));
            return;
        }
        let subject = self.object_name(set);
        let moved = match self.moved_spots(set, &pinned, &params) {
            Ok(moved) => moved,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    subject,
                    Notice::fault(detail),
                )));
                return;
            }
        };
        let derived = {
            let Some(scene) = self.document.scene.as_mut() else {
                return;
            };
            match scene.transformed_object(set, "transformed", pinned.clone(), params) {
                Ok(Some(derived)) => derived,
                Ok(None) => {
                    self.notices.say(Message::error(Notice::ObjectSetBeDerived));
                    return;
                }
                Err(detail) => {
                    self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        subject,
                        Notice::fault(detail),
                    )));
                    return;
                }
            }
        };
        let applied = {
            let Some(scene) = self.document.scene.as_mut() else {
                return;
            };
            scene
                .apply_transform(derived, &moved)
                .and_then(|_| scene.apply_curation(derived).map(|_| ()))
        };
        if let Err(detail) = applied {
            self.notices.say(Message::error(Notice::context(
                What::Applying,
                subject,
                Notice::fault(detail),
            )));
            return;
        }
        if let Some(scene) = self.document.scene.as_mut() {
            scene.clear_tracks(derived);
        }
        self.defer_relations(derived);
        self.resume_relations(derived);
        self.start_tracks(derived);
        let name = self.object_name(derived);
        self.notices.say(Message::info(Notice::PluginTransformed(
            name,
            pinned.name().to_string(),
        )));
    }

    pub(super) fn refresh_dependents(&mut self, root: ObjectSetId) {
        let dependents = match self.document.scene.as_ref() {
            Some(scene) => scene.dependents(root),
            None => return,
        };
        for set in dependents {
            match self.refresh_kind(set) {
                Some(Refresh::Filter) => {
                    let refreshed = self
                        .document
                        .scene
                        .as_mut()
                        .map(|scene| scene.refresh_filtered(set));
                    match refreshed {
                        Some(Ok(true)) => {
                            if let Some(scene) = self.document.scene.as_mut() {
                                scene.clear_tracks(set);
                            }
                            self.defer_relations(set);
                            self.resume_relations(set);
                            self.start_tracks(set);
                        }
                        Some(Ok(false)) => {}
                        Some(Err(detail)) => {
                            self.notices.say(Message::error(Notice::context(
                                What::Applying,
                                self.object_name(set),
                                Notice::fault(detail),
                            )));
                            return;
                        }
                        None => return,
                    }
                }
                Some(Refresh::Transform) => {
                    let transformed = self.document.scene.as_ref().and_then(|scene| {
                        scene.objects.get(set).and_then(|object| {
                            object
                                .provenance()
                                .transformed()
                                .map(|(source, pinned, params)| {
                                    (source, pinned.clone(), params.to_vec())
                                })
                        })
                    });
                    let Some((source, pinned, params)) = transformed else {
                        continue;
                    };
                    match self.transform_frames(set, source, &pinned, &params) {
                        Ok(()) => {
                            if let Some(scene) = self.document.scene.as_mut() {
                                scene.clear_tracks(set);
                            }
                            self.defer_relations(set);
                            self.resume_relations(set);
                            self.start_tracks(set);
                        }
                        Err(detail) => {
                            self.notices.say(Message::error(Notice::context(
                                What::Applying,
                                self.object_name(set),
                                Notice::fault(detail),
                            )));
                            return;
                        }
                    }
                }
                Some(Refresh::Edit) => self.enqueue_edit(set, Rollback::Keep, Follow::Refresh),
                Some(Refresh::Seed) => {
                    if self.replay.is_some() {
                        return;
                    }
                    self.start_detect(set);
                }
                None => {}
            }
        }
    }

    fn refresh_kind(&self, set: ObjectSetId) -> Option<Refresh> {
        let object = self.document.scene.as_ref()?.objects.get(set)?;
        Some(match object.provenance() {
            grana_scene::Provenance::Filtered { .. } => Refresh::Filter,
            grana_scene::Provenance::Transformed { .. } => Refresh::Transform,
            grana_scene::Provenance::Edited { .. }
            | grana_scene::Provenance::FilamentEdited { .. }
            | grana_scene::Provenance::Spines { .. }
            | grana_scene::Provenance::SpotEdited { .. }
            | grana_scene::Provenance::Masked { .. } => Refresh::Edit,
            grana_scene::Provenance::Detection
            | grana_scene::Provenance::Segmented { .. }
            | grana_scene::Provenance::Copied { .. } => {
                object.seed_source().map(|_| Refresh::Seed)?
            }
            grana_scene::Provenance::Traced { .. }
            | grana_scene::Provenance::Imported { .. }
            | grana_scene::Provenance::Interop { .. }
            | grana_scene::Provenance::Attached { .. }
            | grana_scene::Provenance::Merged { .. } => return None,
        })
    }

    pub(super) fn enqueue_edit(&mut self, set: ObjectSetId, rollback: Rollback, follow: Follow) {
        self.edits.push(Queued {
            set,
            rollback,
            follow,
        });
    }

    pub(super) fn poll_edits(&mut self) -> bool {
        let mut repaint = false;
        loop {
            if self.edits.running.is_some() {
                let outcome = {
                    let running = self
                        .edits
                        .running
                        .as_mut()
                        .expect("a running edit holds its request");
                    loop {
                        if running.terminal.is_some() {
                            break;
                        }
                        match running.task.poll() {
                            Poll::Event(Ok(PipelineEvent::Progress { .. })) => {}
                            Poll::Event(Ok(PipelineEvent::Done)) => {
                                running.terminal = Some(Ok(()));
                            }
                            Poll::Event(Ok(PipelineEvent::Failed(fault))) => {
                                running.terminal = Some(Err(fault));
                            }
                            Poll::Event(Ok(event)) => running.events.push(event),
                            Poll::Event(Err(fault)) => {
                                running.terminal = Some(Err(fault.describe("the edit worker")));
                            }
                            Poll::Empty => break,
                            Poll::Closed => {
                                running.terminal = Some(Err(Fault::InternalFault {
                                    subject: "the edit worker".to_string(),
                                    detail: "the worker stopped".to_string(),
                                }));
                                break;
                            }
                        }
                    }
                    running.terminal.take()
                };
                let Some(outcome) = outcome else {
                    break;
                };
                let running = self
                    .edits
                    .running
                    .take()
                    .expect("the finished edit holds its request");
                let set = running.queued.set;
                self.finish_edit(running.queued, running.work, running.events, outcome);
                self.edits.release(set);
                repaint = true;
                continue;
            }
            let Some(queued) = self.edits.queue.pop_front() else {
                break;
            };
            match self.start_edit(&queued) {
                Ok(work) => {
                    let task = crate::job::work_task(Arc::clone(&work));
                    self.edits.running = Some(Running {
                        queued,
                        work,
                        task,
                        events: Vec::new(),
                        terminal: None,
                    });
                    repaint = true;
                }
                Err(error) => {
                    let notice = match error {
                        ReplayError::Notice(notice) => notice,
                        ReplayError::Fault(fault) => Notice::context(
                            What::Applying,
                            self.object_name(queued.set),
                            Notice::fault(fault),
                        ),
                    };
                    self.notices.say(Message::error(notice));
                    repaint = true;
                }
            }
        }
        repaint
    }

    fn start_edit(&self, queued: &Queued) -> Result<Arc<Work>, ReplayError> {
        let Some(scene) = self.document.scene.as_ref() else {
            return Err(ReplayError::Fault(Fault::EditSceneLeft));
        };
        let channels = self.analysis_channels().ok_or(Fault::DatasetBeforePaint)?;
        let store = self.store();
        let env = ReplayEnv {
            channels: &channels,
            store: &store,
            workers: 0,
            path: None,
            group: None,
        };
        Ok(Arc::new(grana_pipeline::replay::plan::edit(
            scene, &env, queued.set,
        )?))
    }

    fn finish_edit(
        &mut self,
        queued: Queued,
        work: Arc<Work>,
        events: Vec<PipelineEvent>,
        outcome: Result<(), Fault>,
    ) {
        if let Err(detail) = outcome {
            self.rollback_edit(&queued);
            self.notices.say(Message::error(Notice::context(
                What::Applying,
                self.object_name(queued.set),
                Notice::fault(detail),
            )));
            return;
        }
        let mut install_failure = None;
        let installed = self.document.scene.as_mut().is_some_and(|scene| {
            if scene.objects.get(queued.set).is_none() {
                return false;
            }
            for event in events {
                if let Err(detail) = work.apply(scene, event) {
                    install_failure = Some(detail);
                    return false;
                }
            }
            if let Err(detail) = work.settle(scene) {
                install_failure = Some(detail);
                return false;
            }
            true
        });
        if !installed {
            if let Some(detail) = install_failure {
                self.rollback_edit(&queued);
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.object_name(queued.set),
                    Notice::fault(detail),
                )));
            }
            return;
        }
        match queued.follow {
            Follow::Mask { source } => {
                if let Some(source) = self.object_mut(source) {
                    source.set_visible(false);
                }
                if let Some(scene) = self.document.scene.as_ref() {
                    self.document.measure.select(queued.set, scene);
                }
                let painted = self.edit_strokes(queued.set);
                self.notices
                    .say(Message::info(Notice::PaintedStrokes(painted)));
            }
            Follow::Surface { source } => {
                if let Some(source) = self.object_mut(source) {
                    source.set_visible(false);
                }
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.select(None);
                }
                if let Some(scene) = self.document.scene.as_ref() {
                    self.document.measure.select(queued.set, scene);
                }
                let edited = self.edit_frames(queued.set);
                self.notices
                    .say(Message::info(Notice::EditedSurfaces(edited)));
            }
            Follow::Filament { source } => {
                if let Some(source) = self.object_mut(source) {
                    source.set_visible(false);
                }
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.select(None);
                }
                if let Some(scene) = self.document.scene.as_ref() {
                    self.document.measure.select(queued.set, scene);
                }
                let edited = self.filament_edit_frames(queued.set);
                self.notices
                    .say(Message::info(Notice::EditedFilaments(edited)));
            }
            Follow::Spines {
                source,
                created,
                selected,
            } => {
                if !created && let Some(scene) = self.document.scene.as_mut() {
                    let chosen = selected.and_then(|index| {
                        let object = scene.objects.get(queued.set)?;
                        let time = scene.time();
                        let frame = object.frame_handle(time)?;
                        frame.id_of(index)
                    });
                    scene.select(chosen.map(|id| grana_scene::Selection {
                        set: queued.set,
                        item: grana_scene::Item::Object(id),
                    }));
                }
                if let Some(scene) = self.document.scene.as_ref() {
                    self.document.measure.select(queued.set, scene);
                }
                let _ = source;
                if created {
                    let (spines, frames) = self.spine_counts(queued.set);
                    self.notices
                        .say(Message::info(Notice::DetectedSpines { spines, frames }));
                } else {
                    let edited = self.spine_edit_count(queued.set);
                    self.notices
                        .say(Message::info(Notice::EditedSpines(edited)));
                }
            }
            Follow::Spot { source } => {
                if let Some(source) = self.object_mut(source) {
                    source.set_visible(false);
                }
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.select(None);
                }
                if let Some(scene) = self.document.scene.as_ref() {
                    self.document.measure.select(queued.set, scene);
                }
                let edited = self.spot_edit_count(queued.set);
                self.notices.say(Message::info(Notice::EditedSpots(edited)));
            }
            Follow::Refresh => {}
        }
        self.defer_relations(queued.set);
        if self.replay.is_none() {
            self.resume_relations(queued.set);
        }
        self.start_tracks(queued.set);
        self.touch();
    }

    fn rollback_edit(&mut self, queued: &Queued) {
        match &queued.rollback {
            Rollback::Keep => {}
            Rollback::Remove => self.remove_object(queued.set),
            Rollback::Mask(strokes) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.replan_masked(queued.set, strokes.clone());
                }
            }
            Rollback::Surface(edits) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.replan_object(queued.set, edits.clone());
                }
            }
            Rollback::Filament(edits) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.replan_filament_object(queued.set, edits.clone());
                }
            }
            Rollback::Spine(edits) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.replan_spines_object(queued.set, edits.clone());
                }
            }
            Rollback::Spot(edits) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.replan_spot_object(queued.set, edits.clone());
                }
            }
        }
    }

    fn spine_counts(&self, set: ObjectSetId) -> (usize, usize) {
        self.document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .map_or((0, 0), |object| {
                let frames = (0..object.frame_count())
                    .filter(|time| object.frame_stamp(*time).is_some())
                    .count();
                let spines = (0..object.frame_count())
                    .map(|time| object.object_count(time))
                    .sum();
                (spines, frames)
            })
    }

    fn spine_edit_count(&self, set: ObjectSetId) -> usize {
        self.document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .and_then(|object| object.provenance().spines())
            .map_or(0, |(_, edits)| edits.len())
    }

    fn spot_edit_count(&self, set: ObjectSetId) -> usize {
        self.document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .and_then(|object| object.provenance().spot_editing())
            .map_or(0, |(_, edits)| edits.len())
    }

    fn edit_strokes(&self, set: ObjectSetId) -> usize {
        self.document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .map_or(0, |object| object.provenance().strokes().len())
    }

    fn edit_frames(&self, set: ObjectSetId) -> usize {
        self.document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .map_or(0, |object| {
                let mut frames = object
                    .provenance()
                    .edits()
                    .iter()
                    .map(|edit| edit.frame())
                    .collect::<Vec<_>>();
                frames.sort_unstable();
                frames.dedup();
                frames.len()
            })
    }

    fn filament_edit_frames(&self, set: ObjectSetId) -> usize {
        self.document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .map_or(0, |object| {
                let mut frames = object
                    .provenance()
                    .filament_edits()
                    .iter()
                    .map(|edit| edit.frame())
                    .collect::<Vec<_>>();
                frames.sort_unstable();
                frames.dedup();
                frames.len()
            })
    }

    pub(super) fn paint_mask(&mut self, request: MaskPaint) -> bool {
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayPaintsMasks));
            return false;
        }
        if self.busy(request.set) {
            self.notices.say(Message::error(Notice::AnalysisBusy));
            return false;
        }
        let stroke = match self.stroke(&request) {
            Ok(stroke) => stroke,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.object_name(request.set),
                    Notice::fault(detail),
                )));
                return false;
            }
        };
        let mut created = false;
        let mut previous = Vec::new();
        let target = match self.target(request.set) {
            Ok(target) => target,
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.object_name(request.set),
                    Notice::fault(detail),
                )));
                return false;
            }
        };
        let target = match target {
            Some(target) => target,
            None => {
                let outcome = match self.document.scene.as_mut() {
                    Some(scene) => scene.masked_object(request.set, "masked", vec![stroke.clone()]),
                    None => Ok(None),
                };
                let target = match outcome {
                    Ok(Some(target)) => target,
                    Ok(None) => {
                        self.notices
                            .say(Message::error(Notice::ObjectSetDerivesMask));
                        return false;
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::fault(detail)));
                        return false;
                    }
                };
                created = true;
                target
            }
        };
        if !created {
            previous = self
                .document
                .scene
                .as_ref()
                .and_then(|scene| scene.objects.get(target))
                .map(|object| object.provenance().strokes().to_vec())
                .unwrap_or_default();
            let mut strokes = previous.clone();
            strokes.push(stroke);
            let replanned = self
                .document
                .scene
                .as_mut()
                .is_some_and(|scene| scene.replan_masked(target, strokes));
            if !replanned {
                self.notices
                    .say(Message::error(Notice::ObjectSetCarriesMaskEdits));
                return false;
            }
        }
        let rollback = if created {
            Rollback::Remove
        } else {
            Rollback::Mask(previous)
        };
        self.enqueue_edit(
            target,
            rollback,
            Follow::Mask {
                source: request.set,
            },
        );
        true
    }

    fn target(&self, set: ObjectSetId) -> Result<Option<ObjectSetId>, Fault> {
        let Some(scene) = self.document.scene.as_ref() else {
            return Ok(None);
        };
        let Some(object) = scene.objects.get(set) else {
            return Err(Fault::SetLeft);
        };
        match object.provenance() {
            Provenance::Masked { .. } => Ok(Some(set)),
            Provenance::Edited { .. } => Err(Fault::SurfaceEditedSet),
            Provenance::FilamentEdited { .. } => Err(Fault::FilamentEditedSet),
            Provenance::Spines { .. } => Err(Fault::SpineEditedSet),
            Provenance::SpotEdited { .. } => Err(Fault::SpotEditedSet),
            _ => Ok(None),
        }
    }

    fn stroke(&self, request: &MaskPaint) -> Result<MaskEdit, Fault> {
        match request.tool {
            MaskTool::Brush => MaskEdit::brush(
                request.frame,
                request.anchor,
                request.mode,
                request.radius,
                request.points.clone(),
            ),
            MaskTool::Wand => MaskEdit::wand(
                request.frame,
                request.anchor,
                request.mode,
                request.tolerance,
                request.points.first().copied().unwrap_or([0.0; 3]),
            ),
        }
    }

    pub(super) fn clear_mask(&mut self, set: ObjectSetId) -> bool {
        let source = self
            .document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .and_then(|object| object.provenance().masking())
            .map(|(source, _)| source);
        let Some(source) = source else {
            self.notices
                .say(Message::error(Notice::ObjectSetCarriesMaskEdits));
            return false;
        };
        if let Some(source) = self.object_mut(source) {
            source.set_visible(true);
        }
        self.remove_object(set);
        true
    }

    pub(super) fn edit_surfaces(
        &mut self,
        set: ObjectSetId,
        time: u32,
        request: SurfaceEditRequest,
    ) -> bool {
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayEditsSurfaces));
            return false;
        }
        if self.busy(set) {
            self.notices.say(Message::error(Notice::AnalysisBusy));
            return false;
        }
        let plan = {
            let Some(scene) = self.document.scene.as_ref() else {
                return false;
            };
            let Some(object) = scene.objects.get(set) else {
                return false;
            };
            match surface_plan(scene, object, time, request) {
                Ok(plan) => plan,
                Err(detail) => {
                    self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        self.object_name(set),
                        Notice::fault(detail),
                    )));
                    return false;
                }
            }
        };
        let mut created = false;
        let mut previous = None;
        let (source, target) = match self
            .document
            .scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .and_then(|object| {
                object
                    .provenance()
                    .editing()
                    .map(|(source, edits)| (source, edits.to_vec()))
            }) {
            Some((source, mut edits)) => {
                let held = edits.clone();
                edits.extend(plan);
                let replanned = self
                    .document
                    .scene
                    .as_mut()
                    .is_some_and(|scene| scene.replan_object(set, edits));
                if !replanned {
                    self.notices
                        .say(Message::error(Notice::ObjectSetHoldsSurfaceEdits));
                    return false;
                }
                previous = Some(held);
                (source, set)
            }
            None => {
                let outcome = match self.document.scene.as_mut() {
                    Some(scene) => scene.edited_object(set, "edited", plan),
                    None => Ok(None),
                };
                let edited = match outcome {
                    Ok(Some(edited)) => edited,
                    Ok(None) => {
                        self.notices
                            .say(Message::error(Notice::SurfaceEditsDeriveObjectSet));
                        return false;
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::fault(detail)));
                        return false;
                    }
                };
                created = true;
                (set, edited)
            }
        };
        let rollback = if created {
            Rollback::Remove
        } else {
            Rollback::Surface(previous.unwrap_or_default())
        };
        self.enqueue_edit(target, rollback, Follow::Surface { source });
        true
    }

    pub(super) fn edit_filament(&mut self, set: ObjectSetId, edit: FilamentEdit) -> bool {
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayEditsFilaments));
            return false;
        }
        if self.busy(set) {
            self.notices.say(Message::error(Notice::AnalysisBusy));
            return false;
        }
        let existing = {
            let Some(scene) = self.document.scene.as_ref() else {
                return false;
            };
            let Some(object) = scene.objects.get(set) else {
                return false;
            };
            let time = edit.frame();
            let frame = match object.frame_shared(time) {
                Ok(Some(frame)) => frame,
                Ok(None) => {
                    self.notices
                        .say(Message::error(Notice::fault(Fault::FilamentEditMissing {
                            time,
                            filaments: object.object_count(time),
                        })));
                    return false;
                }
                Err(detail) => {
                    self.notices.say(Message::error(Notice::fault(detail)));
                    return false;
                }
            };
            if frame.kind() != ObjectKind::Filaments {
                self.notices
                    .say(Message::error(Notice::fault(Fault::FilamentEditKindOnly)));
                return false;
            }
            let resolved = grana_object::assign(&[edit.object()], &frame.anchors(), object.voxel());
            if !matches!(resolved.first(), Some(Some(_))) {
                self.notices
                    .say(Message::error(Notice::fault(Fault::FilamentEditMissing {
                        time,
                        filaments: frame.object_count(),
                    })));
                return false;
            }
            object
                .provenance()
                .filament_editing()
                .map(|(source, edits)| (source, edits.to_vec()))
        };
        let mut created = false;
        let mut previous = Vec::new();
        let (source, target) = match existing {
            Some((source, mut edits)) => {
                let held = edits.clone();
                edits.push(edit);
                let replanned = self
                    .document
                    .scene
                    .as_mut()
                    .is_some_and(|scene| scene.replan_filament_object(set, edits));
                if !replanned {
                    self.notices
                        .say(Message::error(Notice::ObjectSetHoldsFilamentEdits));
                    return false;
                }
                previous = held;
                (source, set)
            }
            None => {
                let outcome = match self.document.scene.as_mut() {
                    Some(scene) => scene.edited_filament_object(set, "edited", vec![edit]),
                    None => Ok(None),
                };
                let edited = match outcome {
                    Ok(Some(edited)) => edited,
                    Ok(None) => {
                        self.notices
                            .say(Message::error(Notice::FilamentEditsDeriveObjectSet));
                        return false;
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::fault(detail)));
                        return false;
                    }
                };
                created = true;
                (set, edited)
            }
        };
        let rollback = if created {
            Rollback::Remove
        } else {
            Rollback::Filament(previous)
        };
        self.enqueue_edit(target, rollback, Follow::Filament { source });
        true
    }

    pub(super) fn detect_spines(&mut self, source: ObjectSetId) -> bool {
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayEditsSpines));
            return false;
        }
        if self.busy(source) {
            self.notices.say(Message::error(Notice::AnalysisBusy));
            return false;
        }
        let derived = {
            let Some(scene) = self.document.scene.as_mut() else {
                return false;
            };
            let Some(object) = scene.objects.get(source) else {
                return false;
            };
            if object.kind() != ObjectKind::Filaments {
                self.notices
                    .say(Message::error(Notice::fault(Fault::SpineSourceOnly)));
                return false;
            }
            match scene.spined_object(source, "spines", Vec::new()) {
                Ok(Some(derived)) => derived,
                Ok(None) => return false,
                Err(detail) => {
                    self.notices.say(Message::error(Notice::fault(detail)));
                    return false;
                }
            }
        };
        self.enqueue_edit(
            derived,
            Rollback::Remove,
            Follow::Spines {
                source,
                created: true,
                selected: None,
            },
        );
        true
    }

    pub(super) fn edit_spot(&mut self, set: ObjectSetId, edit: SpotEdit) -> bool {
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayEditsSpots));
            return false;
        }
        if self.busy(set) {
            self.notices.say(Message::error(Notice::AnalysisBusy));
            return false;
        }
        let existing = {
            let Some(scene) = self.document.scene.as_ref() else {
                return false;
            };
            let Some(object) = scene.objects.get(set) else {
                return false;
            };
            if object.kind() != ObjectKind::Spots {
                self.notices
                    .say(Message::error(Notice::fault(Fault::SpotEditKindOnly)));
                return false;
            }
            let time = edit.frame();
            if let Some(anchor) = edit.object() {
                let frame =
                    match object.frame_shared(time) {
                        Ok(Some(frame)) => frame,
                        Ok(None) => {
                            self.notices.say(Message::error(Notice::fault(
                                Fault::SpotEditMissing { time, spots: 0 },
                            )));
                            return false;
                        }
                        Err(detail) => {
                            self.notices.say(Message::error(Notice::fault(detail)));
                            return false;
                        }
                    };
                let resolved = grana_object::assign(&[anchor], &frame.anchors(), object.voxel());
                if !matches!(resolved.first(), Some(Some(_))) {
                    self.notices
                        .say(Message::error(Notice::fault(Fault::SpotEditMissing {
                            time,
                            spots: frame.object_count(),
                        })));
                    return false;
                }
            }
            object
                .provenance()
                .spot_editing()
                .map(|(source, edits)| (source, edits.to_vec()))
        };
        let mut created = false;
        let mut previous = Vec::new();
        let (source, target) = match existing {
            Some((source, mut edits)) => {
                let held = edits.clone();
                edits.push(edit);
                let replanned = self
                    .document
                    .scene
                    .as_mut()
                    .is_some_and(|scene| scene.replan_spot_object(set, edits));
                if !replanned {
                    self.notices
                        .say(Message::error(Notice::ObjectSetHoldsSpotEdits));
                    return false;
                }
                previous = held;
                (source, set)
            }
            None => {
                let outcome = match self.document.scene.as_mut() {
                    Some(scene) => scene.spot_edited_object(set, "edited", vec![edit]),
                    None => Ok(None),
                };
                let edited = match outcome {
                    Ok(Some(edited)) => edited,
                    Ok(None) => {
                        self.notices
                            .say(Message::error(Notice::SpotEditsDeriveObjectSet));
                        return false;
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::fault(detail)));
                        return false;
                    }
                };
                created = true;
                (set, edited)
            }
        };
        let rollback = if created {
            Rollback::Remove
        } else {
            Rollback::Spot(previous)
        };
        self.enqueue_edit(target, rollback, Follow::Spot { source });
        true
    }

    pub(super) fn edit_spine(&mut self, set: ObjectSetId, edit: SpineEdit) -> bool {
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayEditsSpines));
            return false;
        }
        if self.busy(set) {
            self.notices.say(Message::error(Notice::AnalysisBusy));
            return false;
        }
        let existing = {
            let Some(scene) = self.document.scene.as_ref() else {
                return false;
            };
            let Some(object) = scene.objects.get(set) else {
                return false;
            };
            if object.kind() != ObjectKind::Spines {
                self.notices
                    .say(Message::error(Notice::fault(Fault::SpineEditKindOnly)));
                return false;
            }
            let time = edit.frame();
            let frame = match object.frame_shared(time) {
                Ok(Some(frame)) => frame,
                Ok(None) => {
                    self.notices
                        .say(Message::error(Notice::fault(Fault::SpineEditMissing {
                            time,
                            spines: object.object_count(time),
                        })));
                    return false;
                }
                Err(detail) => {
                    self.notices.say(Message::error(Notice::fault(detail)));
                    return false;
                }
            };
            if frame.kind() != ObjectKind::Spines {
                self.notices
                    .say(Message::error(Notice::fault(Fault::SpineEditKindOnly)));
                return false;
            }
            if matches!(edit.kind(), SpineEditKind::Remove | SpineEditKind::Classify) {
                let resolved = grana_object::assign(
                    &[edit.anchor().expect("a spine edit carries an anchor")],
                    &frame.anchors(),
                    object.voxel(),
                );
                if !matches!(resolved.first(), Some(Some(_))) {
                    self.notices
                        .say(Message::error(Notice::fault(Fault::SpineEditMissing {
                            time,
                            spines: frame.object_count(),
                        })));
                    return false;
                }
            }
            let Some((source, edits)) = object.provenance().spines() else {
                self.notices
                    .say(Message::error(Notice::fault(Fault::SpineEditedSet)));
                return false;
            };
            (source, edits.to_vec())
        };
        let (source, previous) = existing;
        let selected = if edit.kind() == SpineEditKind::Remove {
            None
        } else {
            self.document.scene.as_ref().and_then(|scene| {
                let selection = scene.selection()?;
                if selection.set != set {
                    return None;
                }
                let grana_scene::Item::Object(id) = selection.item else {
                    return None;
                };
                let object = scene.objects.get(set)?;
                let frame = object.frame_handle(scene.time())?;
                frame.index_of(id)
            })
        };
        let mut edits = previous.clone();
        edits.push(edit);
        let replanned = self
            .document
            .scene
            .as_mut()
            .is_some_and(|scene| scene.replan_spines_object(set, edits));
        if !replanned {
            self.notices
                .say(Message::error(Notice::fault(Fault::SpineEditedSet)));
            return false;
        }
        self.enqueue_edit(
            set,
            Rollback::Spine(previous),
            Follow::Spines {
                source,
                created: false,
                selected,
            },
        );
        true
    }

    pub(super) fn merge_objects(&mut self, source: ObjectSetId, target: ObjectSetId) -> bool {
        if self.replay.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayMergesObjectSets));
            return false;
        }
        if self.busy(source) || self.busy(target) {
            self.notices.say(Message::error(Notice::AnalysisBusy));
            return false;
        }
        let merged = match self.document.scene.as_mut() {
            Some(scene) => scene.merge_objects(source, target),
            None => return false,
        };
        match merged {
            Ok(()) => {
                if self.document.measure.set() == Some(source)
                    && let Some(scene) = self.document.scene.as_ref()
                {
                    self.document.measure.select(target, scene);
                }
                self.defer_relations(target);
                self.resume_relations(target);
                self.refresh_dependents(target);
                true
            }
            Err(detail) => {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.object_name(source),
                    Notice::fault(detail),
                )));
                false
            }
        }
    }

    pub(super) fn busy(&self, set: ObjectSetId) -> bool {
        self.analysis
            .iter()
            .any(|analysis| analysis.job().involves(set))
            || self.recut.is_some_and(|(pending, _)| pending == set)
    }

    pub(super) fn remove_object(&mut self, set: ObjectSetId) {
        self.edits.retain(|edited| edited != set);
        let _ = self.halt(Job::Detect(set));
        let _ = self.halt(Job::Import(set));
        let _ = self.halt(Job::Recut(set));
        let _ = self.halt(Job::Track(set));
        if self.recut.is_some_and(|(pending, _)| pending == set) {
            self.recut = None;
        }
        self.clear_relations(set);
        let masked = self.document.scene.as_ref().is_some_and(|scene| {
            scene
                .derived()
                .iter()
                .any(|entry| entry.spec().mask() == Some(set))
        });
        if let Some(scene) = self.document.scene.as_mut() {
            scene.remove_object(set);
        }
        if masked {
            self.relayout_channels();
        }
    }
}

fn surface_plan(
    scene: &Scene,
    object: &ObjectSet,
    time: u32,
    request: SurfaceEditRequest,
) -> Result<Vec<SurfaceEdit>, Fault> {
    let (ids, kind) = match request {
        SurfaceEditRequest::Merge(ids) => (ids, SurfaceEditKind::Merge),
        SurfaceEditRequest::Split(id) => (vec![id], SurfaceEditKind::Split),
    };
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    if unique.len() != ids.len() {
        return Err(Fault::EditSurfaceTwice);
    }
    if kind == SurfaceEditKind::Merge && unique.len() < 2 {
        return Err(Fault::MergeTwoSurfaces);
    }
    let Some(frame) = object.frame_shared(time)? else {
        return Err(Fault::EditNoSurface);
    };
    if frame.kind() != ObjectKind::Surfaces {
        return Err(Fault::SurfaceEditKindOnly);
    }
    let anchors = frame.anchors();
    let mut recorded = Vec::with_capacity(unique.len());
    for id in &unique {
        let Some(anchor) = frame.index_of(*id).and_then(|index| anchors.get(index)) else {
            return Err(Fault::SurfaceEditMissing {
                time,
                surfaces: anchors.len(),
            });
        };
        recorded.push(*anchor);
    }
    let mut plan = Vec::new();
    for current in 0..scene.frame_count() {
        let resolved = if current == time {
            Some(recorded.clone())
        } else {
            counterparts(object, current, time, &unique)?
        };
        let Some(resolved) = resolved else {
            continue;
        };
        if resolved
            .iter()
            .enumerate()
            .any(|(index, anchor)| resolved[..index].contains(anchor))
        {
            continue;
        }
        plan.push(match kind {
            SurfaceEditKind::Merge => SurfaceEdit::merge(current, resolved),
            SurfaceEditKind::Split => SurfaceEdit::split(current, resolved[0]),
        });
    }
    if plan.is_empty() {
        return Err(Fault::EditSurfacesFrame);
    }
    Ok(plan)
}

fn counterparts(
    object: &ObjectSet,
    current: u32,
    recorded_time: u32,
    ids: &[ObjectId],
) -> Result<Option<Vec<ObjectAnchor>>, Fault> {
    let Some(frame) = object.frame_shared(current)? else {
        return Ok(None);
    };
    if frame.kind() != ObjectKind::Surfaces {
        return Ok(None);
    }
    let anchors = frame.anchors();
    let Some(tracks) = object.tracks().map(|layer| layer.set()) else {
        return Ok(None);
    };
    let mut indices = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(track) = tracks.track_at(recorded_time, *id) else {
            return Ok(None);
        };
        let Some(node) = tracks
            .track(track)
            .and_then(|track| track.nodes().iter().find(|node| node.time() == current))
        else {
            return Ok(None);
        };
        let Some(index) = frame.index_of(node.id()) else {
            return Ok(None);
        };
        indices.push(index);
    }
    Ok(indices
        .into_iter()
        .map(|index| anchors.get(index).copied())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set() -> ObjectSetId {
        ObjectSetId::from_raw(1).expect("a positive raw id names a set")
    }

    fn anchor() -> ObjectAnchor {
        ObjectAnchor::new(
            [1.0, 1.0, 1.0],
            grana_geometry::Bounds::new([0.0; 3], [2.0; 3]),
        )
    }

    fn stroke(frame: u32) -> MaskEdit {
        MaskEdit::wand(frame, anchor(), MaskMode::Add, 0.5, [1.0; 3])
            .expect("a wand stroke accepts the tolerance")
    }

    fn queued(rollback: Rollback) -> Queued {
        Queued {
            set: set(),
            rollback,
            follow: Follow::Mask {
                source: ObjectSetId::from_raw(2).expect("a positive raw id names a set"),
            },
        }
    }

    #[test]
    fn merging_two_strokes_keeps_the_earliest_rollback() {
        let first = vec![stroke(0)];
        let second = vec![stroke(0), stroke(1)];
        let mut held = queued(Rollback::Mask(first.clone()));
        absorb(&mut held, queued(Rollback::Mask(second)));
        match held.rollback {
            Rollback::Mask(strokes) => assert_eq!(
                strokes, first,
                "the merged edit rolls back to the state before the earliest stroke"
            ),
            _ => panic!("a mask edit keeps its rollback kind"),
        }
    }

    #[test]
    fn merging_three_strokes_keeps_the_rollback_of_the_first() {
        let initial = vec![stroke(0)];
        let middle = vec![stroke(0), stroke(1)];
        let latest = vec![stroke(0), stroke(1), stroke(2)];
        let mut held = queued(Rollback::Mask(initial.clone()));
        absorb(&mut held, queued(Rollback::Mask(middle)));
        absorb(&mut held, queued(Rollback::Mask(latest)));
        match held.rollback {
            Rollback::Mask(strokes) => assert_eq!(
                strokes, initial,
                "repeated merging never drifts past the first rollback"
            ),
            _ => panic!("a mask edit keeps its rollback kind"),
        }
    }

    #[test]
    fn a_created_set_keeps_its_removal_rollback() {
        let mut held = queued(Rollback::Remove);
        absorb(&mut held, queued(Rollback::Mask(vec![stroke(0)])));
        assert!(
            matches!(held.rollback, Rollback::Remove),
            "a set the first stroke created is removed entirely on rollback"
        );
    }

    #[test]
    fn a_plain_refresh_adopts_the_rollback_of_the_edit_it_joins() {
        let strokes = vec![stroke(0)];
        let mut held = queued(Rollback::Keep);
        absorb(&mut held, queued(Rollback::Mask(strokes.clone())));
        match held.rollback {
            Rollback::Mask(held) => assert_eq!(
                held, strokes,
                "a refresh carries no rollback of its own and adopts the edit's"
            ),
            _ => panic!("a merged paint keeps its rollback kind"),
        }
    }

    #[test]
    fn a_refresh_joining_a_stroke_never_strips_its_rollback() {
        let strokes = vec![stroke(0)];
        let mut held = queued(Rollback::Mask(strokes.clone()));
        absorb(&mut held, queued(Rollback::Keep));
        match held.rollback {
            Rollback::Mask(held) => assert_eq!(
                held, strokes,
                "a later refresh cannot downgrade a rollback the first stroke earned"
            ),
            _ => panic!("a merged paint keeps its rollback kind"),
        }
    }

    #[test]
    fn a_plugin_transform_derives_a_transformed_set() {
        use std::sync::{Arc, Once};

        static RUNTIME: Once = Once::new();
        RUNTIME.call_once(|| {
            let mut registry = grana_plugin_host::Registry::default();
            registry.register(
                grana_plugin_reference::reference_manifest(),
                grana_plugin_reference::reference_wasm().to_vec(),
            );
            let _ = grana_plugin_api::install(Arc::new(registry));
        });
        let pyramid = grana_volume::Pyramid::new(
            vec![grana_volume::Level::new(
                grana_volume::Extent::new(16, 16, 4),
                grana_volume::Spacing::new(1.0, 1.0, 1.0),
            )],
            1,
            vec![grana_volume::ChannelInfo::declared(
                "channel",
                [1.0, 0.0, 0.0],
                grana_volume::Intensity::new(0.0, 255.0),
                grana_volume::VoxelFormat::U8,
            )],
            1,
            1.0,
            grana_volume::Calibration::Uncalibrated,
        );
        let mut scene = Scene::new(grana_scene::Dataset::synthetic("fixture", pyramid));
        let source = scene.add_object(grana_scene::ObjectKind::Spots, 0);
        let spots = grana_object::SpotSet::new(
            0,
            grana_object::ObjectIds::new([
                grana_object::ObjectId::new(1),
                grana_object::ObjectId::new(2),
            ]),
            vec![
                grana_object::Spot::new([1.0, 1.0, 1.0], 2.0, 0.9),
                grana_object::Spot::new([5.0, 5.0, 5.0], 1.0, 0.8),
            ],
            grana_object::IntensityTable::new(1, vec![None, None]),
        );
        scene
            .objects
            .install(source, 0, grana_scene::ObjectFrame::Spots(Arc::new(spots)))
            .expect("the spot frame installs")
            .expect("the spot set is present");
        let digest = grana_plugin_api::Digest::of(grana_plugin_reference::reference_wasm());
        let pinned = grana_plugin_api::Pinned::new("reference", digest);
        let mut session = Session::new();
        session.document.scene = Some(scene);
        session.apply_plugin_transform(source, pinned, vec![1.0, 0.0, 0.0, 1.5, 2.0]);
        let scene = session.scene().expect("the scene is open");
        let transformed = scene
            .objects
            .iter()
            .find(|candidate| candidate.provenance().transformed().is_some())
            .expect("the transform derives a set");
        let (recorded_source, recorded_pinned, _) = transformed
            .provenance()
            .transformed()
            .expect("the set pins its plugin");
        assert_eq!(recorded_source, source);
        assert_eq!(recorded_pinned.digest(), digest);
        let frame = transformed
            .frame_shared(0)
            .expect("the frame reads")
            .expect("one frame");
        let grana_scene::ObjectFrame::Spots(spots) = frame.as_ref() else {
            panic!("the transformed frame holds spots");
        };
        assert_eq!(spots.len(), 1, "the small spot is dropped by the threshold");
        assert_eq!(spots.spots()[0].center(), [2.0, 1.0, 1.0]);
    }
}
