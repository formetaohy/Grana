use grana_i18n::what::What;
use std::collections::{BTreeSet, HashMap, VecDeque};

use super::*;

use crate::task::Progress;
use grana_object::{MaskEdit, MaskMode, MaskTool, ObjectAnchor, ObjectId};
use grana_scene::{ObjectKind, ObjectSet, Provenance, SurfaceEdit, SurfaceEditKind};

use grana_i18n::notice::Notice;
type Deletions = (ObjectSetId, Vec<(u32, Vec<ObjectId>)>);
type Edited = Vec<grana_pipeline::run::EditedFrame>;
type EditTask = Progress<Result<Edited, String>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refresh {
    Filter,
    Edit,
    Seed,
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
    task: EditTask,
}

pub(super) enum Rollback {
    Keep,
    Remove,
    Mask(Vec<MaskEdit>),
    Surface(Vec<SurfaceEdit>),
}
pub(super) enum Follow {
    Mask { source: ObjectSetId },
    Surface { source: ObjectSetId },
    Refresh,
}

fn absorb(held: &mut Queued, newer: Queued) {
    held.rollback = newer.rollback;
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
        let Some(scene) = self.scene.as_ref() else {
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
        let Some(scene) = self.scene.as_ref() else {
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
            .frame_shared(time)
            .and_then(|frame| frame.index_of(object));
        if index.is_none_or(|index| !set.visible_object(time, index)) {
            return false;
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
                    Notice::detail(detail),
                )));
                return false;
            }
        };
        let deleted = {
            let Some(scene) = self.scene.as_mut() else {
                return false;
            };
            match scene.delete_objects(set, &deletions) {
                Ok(deleted) => deleted,
                Err(detail) => {
                    self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        self.object_name(set),
                        Notice::detail(detail),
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
    ) -> Result<(ObjectSetId, Vec<Vec<bool>>), String> {
        let scene = self.scene.as_ref().ok_or("no dataset is open")?;
        let set = self
            .measure
            .set()
            .ok_or("choose an object set before filtering objects")?;
        if self.measure.filters().is_empty() && self.measure.lasso().is_none() {
            return Err("a statistics filter or lasso is needed".to_string());
        }
        if self.measure.group() == Group::Timepoint {
            return Err("objects cannot be filtered by a timepoint table".to_string());
        }
        if self.busy(set) {
            return Err("the object set is busy with an analysis".to_string());
        }
        let table = self
            .measure
            .table()
            .ok_or("the object set holds no measurement table")?;
        let object = scene
            .objects
            .get(set)
            .ok_or("the object set is missing from the scene")?;
        let mut keep = (0..scene.frame_count())
            .map(|time| vec![false; object.object_count(time)])
            .collect::<Vec<_>>();
        let rows = if scope {
            self.measure
                .current_rows()
                .ok_or("the object set holds no measurement table")?
                .rows()
                .to_vec()
        } else {
            table.matching(self.measure.filters(), self.measure.lasso(), None)
        };
        match self.measure.group() {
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
                    return Err("the object set carries no tracks".to_string());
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
                for (time, frame) in object.frames() {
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
            return Err("the statistics filters keep no object".to_string());
        }
        Ok((set, keep))
    }

    pub(super) fn filtered_deletions(&self) -> Result<Deletions, String> {
        let (set, keep) = self.filtered_keeps(true)?;
        let scene = self.scene.as_ref().ok_or("no dataset is open")?;
        let current = self.measure.scope() == Scope::Current
            && !matches!(self.measure.group(), Group::Track | Group::Molecule);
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
        if self.recipe.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayKeepsSeedsStaged));
            return false;
        }
        if self.busy(set) {
            self.notices.say(Message::error(Notice::AnalysisBusy));
            return false;
        }
        let Some(scene) = self.scene.as_mut() else {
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
                    Notice::detail(detail),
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
                    Notice::detail(detail),
                )));
                return false;
            }
        };
        let derived = {
            let Some(scene) = self.scene.as_mut() else {
                return false;
            };
            let Some(derived) = scene.filter_object(source, "filtered", criteria) else {
                self.notices.say(Message::error(Notice::ObjectSetBeDerived));
                return false;
            };
            if let Err(detail) = scene.refresh_filtered(derived) {
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.object_name(derived),
                    Notice::detail(detail),
                )));
                return false;
            }
            scene.clear_tracks(derived);
            derived
        };
        self.defer_relations(derived);
        self.resume_relations(derived);
        self.start_tracks(derived);
        if let Some(scene) = self.scene.as_ref() {
            self.measure.select(derived, scene);
        }
        true
    }

    fn filtered_criteria(&self) -> Result<Criteria, String> {
        let table = self
            .measure
            .table()
            .ok_or("the object set holds no measurement table")?;
        let group = self.measure.group();
        if group == Group::Timepoint {
            return Err("objects cannot be filtered by a timepoint table".to_string());
        }
        let key = |column: usize| {
            table
                .columns()
                .get(column)
                .map(|column| column.key().to_string())
                .ok_or_else(|| "the statistics filter names a missing column".to_string())
        };
        let filters = self
            .measure
            .filters()
            .iter()
            .map(|filter| {
                Ok(FilterRange::new(
                    &key(filter.column())?,
                    filter.minimum(),
                    filter.maximum(),
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let lasso = match self.measure.lasso() {
            Some(lasso) => Some(
                LassoPath::new(&key(lasso.x())?, &key(lasso.y())?, lasso.points().to_vec())
                    .ok_or_else(|| "the statistics lasso gates a degenerate polygon".to_string())?,
            ),
            None => None,
        };
        Ok(Criteria::new(group, filters, lasso))
    }

    pub(super) fn reload_filtered(&mut self, set: ObjectSetId) -> Result<(), String> {
        let Some(scene) = self.scene.as_mut() else {
            return Err("no dataset is open".to_string());
        };
        if !scene.refresh_filtered(set)? {
            return Err("the object set holds no statistics filter".to_string());
        }
        scene.clear_tracks(set);
        Ok(())
    }

    pub(super) fn copy_frames(
        &mut self,
        set: ObjectSetId,
        source: ObjectSetId,
    ) -> Result<(), String> {
        let Some(scene) = self.scene.as_mut() else {
            return Err("no dataset is open".to_string());
        };
        let frames = (0..scene.frame_count())
            .map(|time| {
                scene
                    .objects
                    .get(source)
                    .and_then(|object| object.frame_shared(time))
            })
            .collect::<Vec<_>>();
        for (time, frame) in frames.into_iter().enumerate() {
            if let Some(frame) = frame {
                scene.install_shared(set, time as u32, frame);
            }
        }
        scene.apply_curation(set)?;
        scene.clear_tracks(set);
        Ok(())
    }

    pub(super) fn merge_sets(&mut self, set: ObjectSetId, part: ObjectSetId) -> Result<(), String> {
        let Some(scene) = self.scene.as_mut() else {
            return Err("no dataset is open".to_string());
        };
        scene.merge_objects(part, set)?;
        if self.measure.set() == Some(part)
            && let Some(scene) = self.scene.as_ref()
        {
            self.measure.select(set, scene);
        }
        Ok(())
    }

    pub(super) fn refresh_dependents(&mut self, root: ObjectSetId) {
        let dependents = match self.scene.as_ref() {
            Some(scene) => scene.dependents(root),
            None => return,
        };
        for set in dependents {
            match self.refresh_kind(set) {
                Some(Refresh::Filter) => {
                    let refreshed = self.scene.as_mut().map(|scene| scene.refresh_filtered(set));
                    match refreshed {
                        Some(Ok(true)) => {
                            if let Some(scene) = self.scene.as_mut() {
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
                                Notice::detail(detail),
                            )));
                            return;
                        }
                        None => return,
                    }
                }
                Some(Refresh::Edit) => self.enqueue_edit(set, Rollback::Keep, Follow::Refresh),
                Some(Refresh::Seed) => {
                    if self.recipe.is_some() {
                        return;
                    }
                    self.start_detect(set);
                }
                None => {}
            }
        }
    }

    fn refresh_kind(&self, set: ObjectSetId) -> Option<Refresh> {
        let object = self.scene.as_ref()?.objects.get(set)?;
        Some(match object.provenance() {
            grana_scene::Provenance::Filtered { .. } => Refresh::Filter,
            grana_scene::Provenance::Edited { .. } | grana_scene::Provenance::Masked { .. } => {
                Refresh::Edit
            }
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
            if let Some(running) = self.edits.running.as_mut() {
                let outcome = match running.task.poll() {
                    Poll::Event(outcome) => outcome,
                    Poll::Empty => break,
                    Poll::Closed => Err("the edit worker stopped".to_string()),
                };
                let running = self
                    .edits
                    .running
                    .take()
                    .expect("the finished edit holds its request");
                let set = running.queued.set;
                self.finish_edit(running.queued, outcome);
                self.edits.release(set);
                repaint = true;
                continue;
            }
            let Some(queued) = self.edits.queue.pop_front() else {
                break;
            };
            match self.start_edit(&queued) {
                Ok(task) => {
                    self.edits.running = Some(Running { queued, task });
                    repaint = true;
                }
                Err(detail) => {
                    self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        self.object_name(queued.set),
                        Notice::detail(detail),
                    )));
                    repaint = true;
                }
            }
        }
        repaint
    }

    fn start_edit(&self, queued: &Queued) -> Result<EditTask, String> {
        let Some(scene) = self.scene.as_ref() else {
            return Err("the scene left before its edit started".to_string());
        };
        let Some(object) = scene.objects.get(queued.set) else {
            return Err("the object set left the scene".to_string());
        };
        let provenance = object.provenance().clone();
        let voxel = object.voxel();
        let channel = object.channel();
        let source = provenance
            .source()
            .ok_or_else(|| "the object set carries no edits".to_string())?;
        let ids = object.id_source();
        let objects = scene
            .objects
            .get(source)
            .map(|object| object.source())
            .ok_or_else(|| "the edited object set left the scene".to_string())?;
        let task = match provenance {
            Provenance::Edited { edits, .. } => {
                let store = Some(self.store.clone());
                Progress::spawn(grana_exec::Role::Compute, move |cancel, progress| {
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        return Ok(Vec::new());
                    }
                    progress(0, 1);
                    let edited =
                        grana_pipeline::run::edit(&objects, &edits, voxel, store.as_ref(), &ids)?;
                    progress(1, 1);
                    Ok(edited)
                })
            }
            Provenance::Masked { strokes, .. } => {
                let channels = self
                    .analysis_channels()
                    .ok_or_else(|| "open a dataset before painting a mask".to_string())?;
                let drifts = scene.drifts().clone();
                Progress::spawn(grana_exec::Role::Compute, move |cancel, progress| {
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        return Ok(Vec::new());
                    }
                    progress(0, 1);
                    let request = grana_pipeline::run::MaskRequest {
                        channel,
                        strokes: &strokes,
                        drifts: &drifts,
                    };
                    let edited =
                        grana_pipeline::run::mask(channels.as_ref(), &objects, voxel, &request)?;
                    progress(1, 1);
                    Ok(edited)
                })
            }
            _ => return Err("the object set carries no edits".to_string()),
        };
        Ok(task)
    }

    fn finish_edit(&mut self, queued: Queued, outcome: Result<Edited, String>) {
        let frames = match outcome {
            Ok(frames) => frames,
            Err(detail) => {
                self.rollback_edit(&queued);
                self.notices.say(Message::error(Notice::context(
                    What::Applying,
                    self.object_name(queued.set),
                    Notice::detail(detail),
                )));
                if self.recipe_matches_edit(queued.set) {
                    self.abort_recipe();
                }
                return;
            }
        };
        let installed = self.scene.as_mut().is_some_and(|scene| {
            if scene.objects.get(queued.set).is_none() {
                return false;
            }
            for (time, frame) in frames {
                match frame {
                    Some(frame) => scene.install_shared(queued.set, time, frame),
                    None => scene.install_optional(queued.set, time, None),
                };
            }
            scene.clear_tracks(queued.set);
            true
        });
        if !installed {
            return;
        }
        match queued.follow {
            Follow::Mask { source } => {
                if let Some(source) = self.object_mut(source) {
                    source.set_visible(false);
                }
                if let Some(scene) = self.scene.as_ref() {
                    self.measure.select(queued.set, scene);
                }
                let painted = self.edit_strokes(queued.set);
                self.notices
                    .say(Message::info(Notice::PaintedStrokes(painted)));
            }
            Follow::Surface { source } => {
                if let Some(source) = self.object_mut(source) {
                    source.set_visible(false);
                }
                if let Some(scene) = self.scene.as_mut() {
                    scene.select(None);
                }
                if let Some(scene) = self.scene.as_ref() {
                    self.measure.select(queued.set, scene);
                }
                let edited = self.edit_frames(queued.set);
                self.notices
                    .say(Message::info(Notice::EditedSurfaces(edited)));
            }
            Follow::Refresh => {}
        }
        self.defer_relations(queued.set);
        if self.recipe.is_none() {
            self.resume_relations(queued.set);
        }
        self.start_tracks(queued.set);
        if self.recipe_matches_edit(queued.set) {
            self.advance_step();
            self.drive_recipe();
        }
        self.touch();
    }

    fn rollback_edit(&mut self, queued: &Queued) {
        match &queued.rollback {
            Rollback::Keep => {}
            Rollback::Remove => self.remove_object(queued.set),
            Rollback::Mask(strokes) => {
                if let Some(scene) = self.scene.as_mut() {
                    scene.replan_masked(queued.set, strokes.clone());
                }
            }
            Rollback::Surface(edits) => {
                if let Some(scene) = self.scene.as_mut() {
                    scene.replan_object(queued.set, edits.clone());
                }
            }
        }
    }

    fn recipe_matches_edit(&self, set: ObjectSetId) -> bool {
        self.recipe
            .as_ref()
            .is_some_and(|recipe| matches!(recipe.step(), grana_protocol::Step::Edit { set: edited, .. } if *edited == set))
    }

    fn edit_strokes(&self, set: ObjectSetId) -> usize {
        self.scene
            .as_ref()
            .and_then(|scene| scene.objects.get(set))
            .map_or(0, |object| object.provenance().strokes().len())
    }

    fn edit_frames(&self, set: ObjectSetId) -> usize {
        self.scene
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

    pub(super) fn paint_mask(&mut self, request: MaskPaint) -> bool {
        if self.recipe.is_some() {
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
                    Notice::detail(detail),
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
                    Notice::detail(detail),
                )));
                return false;
            }
        };
        let target = match target {
            Some(target) => target,
            None => {
                let Some(target) = self.scene.as_mut().and_then(|scene| {
                    scene.masked_object(request.set, "masked", vec![stroke.clone()])
                }) else {
                    self.notices
                        .say(Message::error(Notice::ObjectSetDerivesMask));
                    return false;
                };
                created = true;
                target
            }
        };
        if !created {
            previous = self
                .scene
                .as_ref()
                .and_then(|scene| scene.objects.get(target))
                .map(|object| object.provenance().strokes().to_vec())
                .unwrap_or_default();
            let mut strokes = previous.clone();
            strokes.push(stroke);
            let replanned = self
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

    fn target(&self, set: ObjectSetId) -> Result<Option<ObjectSetId>, String> {
        let Some(scene) = self.scene.as_ref() else {
            return Ok(None);
        };
        let Some(object) = scene.objects.get(set) else {
            return Err("the object set left the scene".to_string());
        };
        match object.provenance() {
            Provenance::Masked { .. } => Ok(Some(set)),
            Provenance::Edited { .. } => Err("the object set carries surface edits".to_string()),
            _ => Ok(None),
        }
    }

    fn stroke(&self, request: &MaskPaint) -> Result<MaskEdit, String> {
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
        if self.recipe.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayEditsSurfaces));
            return false;
        }
        if self.busy(set) {
            self.notices.say(Message::error(Notice::AnalysisBusy));
            return false;
        }
        let plan = {
            let Some(scene) = self.scene.as_ref() else {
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
                        Notice::detail(detail),
                    )));
                    return false;
                }
            }
        };
        let mut created = false;
        let mut previous = None;
        let (source, target) = match self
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
                let Some(edited) = self
                    .scene
                    .as_mut()
                    .and_then(|scene| scene.edited_object(set, "edited", plan))
                else {
                    self.notices
                        .say(Message::error(Notice::SurfaceEditsDeriveObjectSet));
                    return false;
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

    pub(super) fn merge_objects(&mut self, source: ObjectSetId, target: ObjectSetId) -> bool {
        if self.recipe.is_some() {
            self.notices
                .say(Message::error(Notice::ProtocolReplayMergesObjectSets));
            return false;
        }
        if self.busy(source) || self.busy(target) {
            self.notices.say(Message::error(Notice::AnalysisBusy));
            return false;
        }
        let merged = match self.scene.as_mut() {
            Some(scene) => scene.merge_objects(source, target),
            None => return false,
        };
        match merged {
            Ok(()) => {
                if self.measure.set() == Some(source)
                    && let Some(scene) = self.scene.as_ref()
                {
                    self.measure.select(target, scene);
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
                    Notice::detail(detail),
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
        let masked = self.scene.as_ref().is_some_and(|scene| {
            scene
                .derived()
                .iter()
                .any(|entry| entry.spec().mask() == Some(set))
        });
        if let Some(scene) = self.scene.as_mut() {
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
) -> Result<Vec<SurfaceEdit>, String> {
    let (ids, kind) = match request {
        SurfaceEditRequest::Merge(ids) => (ids, SurfaceEditKind::Merge),
        SurfaceEditRequest::Split(id) => (vec![id], SurfaceEditKind::Split),
    };
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    if unique.len() != ids.len() {
        return Err("the surface edit names one surface twice".to_string());
    }
    if kind == SurfaceEditKind::Merge && unique.len() < 2 {
        return Err("merging needs two distinct surfaces".to_string());
    }
    let Some(frame) = object.frame_shared(time) else {
        return Err("the object set holds no surface here".to_string());
    };
    if frame.kind() != ObjectKind::Surfaces {
        return Err("only surfaces can be merged or split".to_string());
    }
    let anchors = frame.anchors();
    let mut recorded = Vec::with_capacity(unique.len());
    for id in &unique {
        let Some(anchor) = frame.index_of(*id).and_then(|index| anchors.get(index)) else {
            return Err(format!(
                "the frame {time} holds {} surfaces but not the one it edits",
                anchors.len()
            ));
        };
        recorded.push(*anchor);
    }
    let mut plan = Vec::new();
    for current in 0..scene.frame_count() {
        let resolved = if current == time {
            Some(recorded.clone())
        } else {
            counterparts(object, current, time, &unique)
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
        return Err("the edited surfaces share no frame".to_string());
    }
    Ok(plan)
}

fn counterparts(
    object: &ObjectSet,
    current: u32,
    recorded_time: u32,
    ids: &[ObjectId],
) -> Option<Vec<ObjectAnchor>> {
    let frame = object.frame_shared(current)?;
    if frame.kind() != ObjectKind::Surfaces {
        return None;
    }
    let anchors = frame.anchors();
    let tracks = object.tracks()?.set();
    let mut indices = Vec::with_capacity(ids.len());
    for id in ids {
        let track = tracks.track_at(recorded_time, *id)?;
        let node = tracks
            .track(track)?
            .nodes()
            .iter()
            .find(|node| node.time() == current)?;
        indices.push(frame.index_of(node.id())?);
    }
    indices
        .into_iter()
        .map(|index| anchors.get(index).copied())
        .collect()
}
