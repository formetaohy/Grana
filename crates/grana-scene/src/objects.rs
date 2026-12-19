use std::collections::HashMap;
use std::sync::Arc;

use grana_sync::{Mutex, MutexGuard};

use grana_display::{CATEGORICAL as PALETTE, Extent};
use grana_measure::{Child, ObjectColoc, RelationField};
use grana_object::{
    FilamentEdit, MaskEdit, ObjectId, RelationFrame, SpineEdit, Spot, SpotEdit, SpotSet,
    SurfaceEdit, TrackSet,
};
use grana_plugin_api::Pinned;
use grana_volume::Stretch;

use crate::alignment::Alignment;
use crate::color::ObjectColor;
use crate::curation::Curation;
use crate::dataset::Dataset;
use crate::drifts::Drifts;
use crate::key::ObjectSetKey;
use crate::localization::LocalizationSource;
use crate::object::{ObjectFrame, ObjectKind};
use crate::object_set::{ObjectSet, ObjectSetId, Readoption, Visibility};
use crate::provenance::{Criteria, Provenance, SetOperator};
use crate::registration::Registration;
use crate::revision::Revisions;
use crate::segment::SegmentParams;
use crate::slug::slug;
use crate::state::SetState;

pub struct Objects {
    sets: Vec<ObjectSet>,
    next_id: u64,
    ordinals: [u64; ObjectKind::COUNT],
    revisions: Revisions,
    extents: Mutex<HashMap<ObjectSetId, ExtentEntry>>,
    values: Mutex<HashMap<(ObjectSetId, ObjectColor), Values>>,
}

type ExtentEntry = (u64, ObjectColor, Option<Extent>);

#[derive(Clone)]
struct Values {
    revision: u64,
    time: u32,
    values: Arc<Vec<f32>>,
}

impl Default for Objects {
    fn default() -> Self {
        Self::new()
    }
}

impl Objects {
    pub fn new() -> Self {
        Self {
            sets: Vec::new(),
            next_id: 1,
            ordinals: [0; ObjectKind::COUNT],
            revisions: Revisions::new(),
            extents: Mutex::new(HashMap::new()),
            values: Mutex::new(HashMap::new()),
        }
    }

    pub fn add(&mut self, kind: ObjectKind, channel: usize, dataset: &Dataset) -> ObjectSetId {
        assert!(
            channel < dataset.channels().len(),
            "every object set names an existing channel"
        );
        let id = ObjectSetId::new(self.next_id);
        self.next_id += 1;
        let mut ordinal = self.ordinals[kind.index()] + 1;
        while self.occupied(&format!("{} {ordinal}", kind.name()), None) {
            ordinal += 1;
        }
        self.ordinals[kind.index()] = ordinal;
        let color = PALETTE[(id.raw() as usize - 1) % PALETTE.len()];
        let name = format!("{} {ordinal}", kind.name());
        let key = self.key_for(&name, None);
        self.sets
            .push(ObjectSet::new(id, key, kind, name, channel, color, dataset));
        id
    }

    pub fn traced(&mut self, channel: usize, dataset: &Dataset) -> ObjectSetId {
        assert!(
            dataset
                .channels()
                .get(channel)
                .is_some_and(|info| info.indexed()),
            "a traced object set names an indexed channel"
        );
        let id = ObjectSetId::new(self.next_id);
        self.next_id += 1;
        let info = &dataset.channels()[channel];
        let base = match info.name().trim() {
            "" => format!("Labels {}", channel + 1),
            name => format!("{name} labels"),
        };
        let mut name = base.clone();
        let mut ordinal = 2;
        while self.occupied(&name, None) {
            name = format!("{base} {ordinal}");
            ordinal += 1;
        }
        let key = self.key_for(&name, None);
        let mut set = ObjectSet::new(
            id,
            key,
            ObjectKind::Surfaces,
            name,
            channel,
            info.tint(),
            dataset,
        );
        set.set_provenance(Provenance::traced(channel));
        set.color_by_label();
        set.set_visible(false);
        self.sets.push(set);
        id
    }

    pub fn import(&mut self, label: &str, channel: usize, dataset: &Dataset) -> ObjectSetId {
        assert!(
            !label.trim().is_empty(),
            "an imported object set names its label image"
        );
        assert!(
            channel < dataset.channels().len(),
            "every object set names an existing channel"
        );
        let id = ObjectSetId::new(self.next_id);
        self.next_id += 1;
        let base = format!(
            "Labels {}",
            label.rsplit('/').next().unwrap_or(label).trim()
        );
        let mut name = base.clone();
        let mut ordinal = 2;
        while self.occupied(&name, None) {
            name = format!("{base} {ordinal}");
            ordinal += 1;
        }
        let key = self.key_for(&name, None);
        let color = PALETTE[(id.raw() as usize - 1) % PALETTE.len()];
        let mut set = ObjectSet::new(id, key, ObjectKind::Surfaces, name, channel, color, dataset);
        set.set_provenance(Provenance::imported(label));
        set.color_by_label();
        self.sets.push(set);
        id
    }

    pub fn segment(
        &mut self,
        params: SegmentParams,
        channel: usize,
        dataset: &Dataset,
    ) -> ObjectSetId {
        assert!(
            channel < dataset.channels().len(),
            "every object set names an existing channel"
        );
        let id = ObjectSetId::new(self.next_id);
        self.next_id += 1;
        let mut ordinal = 1;
        let mut name = format!("Segments {ordinal}");
        while self.occupied(&name, None) {
            ordinal += 1;
            name = format!("Segments {ordinal}");
        }
        let key = self.key_for(&name, None);
        let color = PALETTE[(id.raw() as usize - 1) % PALETTE.len()];
        let mut set = ObjectSet::new(id, key, ObjectKind::Surfaces, name, channel, color, dataset);
        set.set_provenance(Provenance::segmented(params));
        set.color_by_label();
        self.sets.push(set);
        id
    }

    pub fn attached(
        &mut self,
        kind: ObjectKind,
        name: &str,
        file: &str,
        intensities: crate::IntensitySource,
        dataset: &Dataset,
    ) -> ObjectSetId {
        assert!(
            !name.trim().is_empty(),
            "an attached object set carries a name"
        );
        assert!(
            !file.trim().is_empty(),
            "an attached object set names its file"
        );
        let id = ObjectSetId::new(self.next_id);
        self.next_id += 1;
        let base = name.trim().to_string();
        let mut label = base.clone();
        let mut ordinal = 2;
        while self.occupied(&label, None) {
            label = format!("{base} {ordinal}");
            ordinal += 1;
        }
        let key = self.key_for(&label, None);
        let color = PALETTE[(id.raw() as usize - 1) % PALETTE.len()];
        let mut set = ObjectSet::new(id, key, kind, label, 0, color, dataset);
        set.set_provenance(Provenance::attached(file, intensities));
        self.sets.push(set);
        id
    }

    pub fn import_tracks(
        &mut self,
        file: &str,
        related: Vec<String>,
        channel: usize,
        dataset: &Dataset,
    ) -> ObjectSetId {
        self.import_graph(file, related, ObjectKind::Spots, channel, dataset)
    }

    pub fn import_graph(
        &mut self,
        file: &str,
        related: Vec<String>,
        kind: ObjectKind,
        channel: usize,
        dataset: &Dataset,
    ) -> ObjectSetId {
        assert!(
            !file.trim().is_empty(),
            "an imported track set names its file"
        );
        assert!(
            channel < dataset.channels().len(),
            "every object set names an existing channel"
        );
        let id = ObjectSetId::new(self.next_id);
        self.next_id += 1;
        let base = format!("Tracks {}", stem(file));
        let mut name = base.clone();
        let mut ordinal = 2;
        while self.occupied(&name, None) {
            name = format!("{base} {ordinal}");
            ordinal += 1;
        }
        let key = self.key_for(&name, None);
        let color = PALETTE[(id.raw() as usize - 1) % PALETTE.len()];
        let mut set = ObjectSet::new(id, key, kind, name, channel, color, dataset);
        set.set_provenance(Provenance::interop(file, related));
        self.sets.push(set);
        id
    }

    pub fn import_localizations(
        &mut self,
        file: &str,
        channel: usize,
        dataset: &Dataset,
    ) -> ObjectSetId {
        assert!(
            !file.trim().is_empty(),
            "an imported localization table names its file"
        );
        assert!(
            channel < dataset.channels().len(),
            "every object set names an existing channel"
        );
        let id = ObjectSetId::new(self.next_id);
        self.next_id += 1;
        let base = format!("Localizations {}", stem(file));
        let mut name = base.clone();
        let mut ordinal = 2;
        while self.occupied(&name, None) {
            name = format!("{base} {ordinal}");
            ordinal += 1;
        }
        let key = self.key_for(&name, None);
        let color = PALETTE[(id.raw() as usize - 1) % PALETTE.len()];
        let mut set = ObjectSet::new(id, key, ObjectKind::Spots, name, channel, color, dataset);
        set.set_provenance(Provenance::interop(file, Vec::new()));
        self.sets.push(set);
        id
    }

    pub fn localized(
        &mut self,
        channel: usize,
        params: grana_object::LocalizationParams,
        dataset: &Dataset,
    ) -> ObjectSetId {
        assert!(
            channel < dataset.channels().len(),
            "every object set names an existing channel"
        );
        let id = ObjectSetId::new(self.next_id);
        self.next_id += 1;
        let mut ordinal = 1;
        let mut name = format!("Localizations {ordinal}");
        while self.occupied(&name, None) {
            ordinal += 1;
            name = format!("Localizations {ordinal}");
        }
        let key = self.key_for(&name, None);
        let color = PALETTE[(id.raw() as usize - 1) % PALETTE.len()];
        let mut set = ObjectSet::new(id, key, ObjectKind::Spots, name, channel, color, dataset);
        set.set_provenance(Provenance::localized(params));
        self.sets.push(set);
        id
    }

    fn key_for(&self, name: &str, except: Option<ObjectSetId>) -> ObjectSetKey {
        let slug = slug(name).to_ascii_lowercase();
        let trimmed = slug.trim_matches(|character| character == '-' || character == '_');
        let base = trimmed
            .chars()
            .take(80)
            .collect::<String>()
            .trim_end_matches(['-', '_'])
            .to_string();
        let base = if base.is_empty() {
            "set".to_string()
        } else {
            base
        };
        let mut key = base.clone();
        let mut ordinal = 2;
        while self
            .sets
            .iter()
            .any(|set| Some(set.id()) != except && set.key().as_str() == key.as_str())
        {
            key = format!("{base}-{ordinal}");
            ordinal += 1;
        }
        ObjectSetKey::new(key)
    }

    pub fn set_key(&mut self, id: ObjectSetId, key: ObjectSetKey) -> bool {
        if self
            .sets
            .iter()
            .any(|set| set.id() != id && set.key() == &key)
        {
            return false;
        }
        self.get_mut(id).is_some_and(|set| set.set_key(key))
    }

    pub(crate) fn rekey(&mut self, id: ObjectSetId) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        let key = self.key_for(&format!("part {}", id.raw()), Some(id));
        self.get_mut(id).is_some_and(|set| set.set_key(key))
    }

    pub fn scaled(&mut self, stretch: Stretch, dataset: &Dataset) -> Result<(), grana_i18n::Fault> {
        let cells = self
            .sets
            .iter()
            .filter(|set| set.kind() == ObjectKind::Cells && set.detected() > 0)
            .filter_map(|set| set.seed_source().map(|source| (set.id(), source)))
            .collect::<Vec<_>>();
        for set in &self.sets {
            set.provenance().scaled(stretch)?;
        }
        let mut planned = Vec::new();
        for set in &self.sets {
            if set.kind() == ObjectKind::Cells {
                continue;
            }
            planned.push((set.id(), set.scaled_frames(stretch)?));
        }
        let mut cell_planned = Vec::new();
        for (set, source) in &cells {
            let nuclei = planned
                .iter()
                .find(|(candidate, _)| candidate == source)
                .map(|(_, frames)| {
                    frames
                        .iter()
                        .map(|frame| {
                            frame
                                .as_ref()
                                .and_then(|frame| frame.resident_frame())
                                .and_then(|frame| match frame {
                                    ObjectFrame::Surfaces(surfaces) => {
                                        Some((surfaces.ids().clone(), surfaces.objects().to_vec()))
                                    }
                                    _ => None,
                                })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if let Some(cells) = self.sets.iter().find(|candidate| candidate.id() == *set) {
                cell_planned.push((*set, cells.scaled_cells_frames(stretch, &nuclei)));
            }
        }
        for (id, frames) in planned {
            if let Some(set) = self.get_mut(id) {
                set.rescaled(frames, stretch, dataset);
            }
        }
        for (id, frames) in cell_planned {
            if let Some(set) = self.get_mut(id) {
                set.rescaled(frames, stretch, dataset);
            }
        }
        self.lock_extents().clear();
        self.lock_values().clear();
        Ok(())
    }

    pub fn retime(&mut self, frame_interval: f32) {
        for set in &mut self.sets {
            let stamp = self.revisions.mint();
            set.retimed(frame_interval, stamp);
        }
        self.lock_extents().clear();
        self.lock_values().clear();
    }

    pub fn remove(&mut self, id: ObjectSetId) {
        let mut doomed = vec![id];
        let mut index = 0;
        while index < doomed.len() {
            let dependency = doomed[index];
            index += 1;
            for set in &self.sets {
                let depends = set.provenance().depends_on(dependency)
                    || set.seed_source() == Some(dependency);
                if depends && !doomed.contains(&set.id()) {
                    doomed.push(set.id());
                }
            }
        }
        self.sets.retain(|set| !doomed.contains(&set.id()));
        for set in &mut self.sets {
            set.forget_copies(&doomed);
            set.forget_detection_mask(&doomed);
        }
        for dependency in doomed {
            self.clear_relations(dependency);
        }
        self.forget_caches();
        self.prune_children();
    }

    pub fn reorder(&mut self, id: ObjectSetId, index: usize) -> bool {
        let Some(position) = self.sets.iter().position(|set| set.id() == id) else {
            return false;
        };
        let target = index.min(self.sets.len() - 1);
        if position == target {
            return false;
        }
        let set = self.sets.remove(position);
        self.sets.insert(target, set);
        true
    }

    pub fn rename(&mut self, id: ObjectSetId, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() || self.occupied(name, Some(id)) {
            return false;
        }
        self.get_mut(id).is_some_and(|set| set.set_name(name))
    }

    fn occupied(&self, name: &str, except: Option<ObjectSetId>) -> bool {
        let key = slug(name).to_ascii_lowercase();
        self.sets
            .iter()
            .any(|set| Some(set.id()) != except && slug(set.name()).to_ascii_lowercase() == key)
    }

    pub(crate) fn retain_objects(
        &mut self,
        id: ObjectSetId,
        plan: &[(u32, Vec<bool>)],
    ) -> Result<usize, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        let removed = match self.get_mut(id) {
            Some(set) => set.retain_objects(plan, stamp)?,
            None => return Ok(0),
        };
        if removed == 0 {
            return Ok(0);
        }
        let targets = self
            .sets
            .iter()
            .filter(|set| {
                set.id() != id
                    && set
                        .relations()
                        .iter()
                        .any(|relation| relation.target() == id)
            })
            .map(ObjectSet::id)
            .collect::<Vec<_>>();
        for target in targets {
            for (time, keep) in plan {
                if keep.iter().all(|kept| *kept) {
                    continue;
                }
                let stamp = self.revisions.mint();
                if let Some(set) = self.get_mut(target) {
                    set.invalidate_relation(id, *time, stamp);
                }
            }
        }
        Ok(removed)
    }

    pub fn copy(&mut self, id: ObjectSetId) -> Result<Option<ObjectSetId>, grana_i18n::Fault> {
        self.derive(id, "copy", || Provenance::Copied { source: id })
    }

    pub fn filter(
        &mut self,
        id: ObjectSetId,
        suffix: &str,
        criteria: Criteria,
    ) -> Result<Option<ObjectSetId>, grana_i18n::Fault> {
        self.derive(id, suffix, || Provenance::Filtered {
            source: id,
            criteria,
        })
    }

    pub fn boolean(
        &mut self,
        left: ObjectSetId,
        right: ObjectSetId,
        operator: SetOperator,
    ) -> Result<Option<ObjectSetId>, grana_i18n::Fault> {
        if left == right {
            return Err(grana_i18n::Fault::BooleanSameSource);
        }
        let (left_name, left_kind, left_color, left_position) = match self.get(left) {
            Some(set) => (
                set.name().to_string(),
                set.kind(),
                set.color(),
                self.sets
                    .iter()
                    .position(|candidate| candidate.id() == left)
                    .expect("the left source exists"),
            ),
            None => return Ok(None),
        };
        let Some((right_name, right_kind, right_position)) = self.get(right).map(|set| {
            (
                set.name().to_string(),
                set.kind(),
                self.sets
                    .iter()
                    .position(|candidate| candidate.id() == right)
                    .expect("the right source exists"),
            )
        }) else {
            return Ok(None);
        };
        if operator == SetOperator::Union && left_kind != right_kind {
            return Err(grana_i18n::Fault::BooleanKind { name: right_name });
        }
        let derived = ObjectSetId::new(self.next_id);
        let base = format!("{left_name} {} {right_name}", operator.name());
        let mut name = base.clone();
        let mut ordinal = 2;
        while self.occupied(&name, None) {
            name = format!("{base} {ordinal}");
            ordinal += 1;
        }
        let key = self.key_for(&name, None);
        let copy = self.get(left).expect("the left source exists").duplicate(
            derived,
            key,
            name,
            left_color,
            Provenance::Boolean {
                operator,
                left,
                right,
            },
        )?;
        let position = left_position.max(right_position) + 1;
        self.next_id += 1;
        self.sets.insert(position, copy);
        self.prune_children();
        Ok(Some(derived))
    }

    pub(crate) fn refresh_boolean(&mut self, id: ObjectSetId) -> Result<bool, grana_i18n::Fault> {
        let Some(set) = self.get(id) else {
            return Ok(false);
        };
        let Some((operator, left, right)) = set.provenance().boolean() else {
            return Ok(false);
        };
        let name = set.name().to_string();
        let frames = set.frame_count();
        let Some(left_set) = self.get(left) else {
            return Err(grana_i18n::Fault::BooleanSourceLeft { name });
        };
        let Some(right_set) = self.get(right) else {
            return Err(grana_i18n::Fault::BooleanSourceLeft { name });
        };
        let right_name = right_set.name().to_string();
        if right_set.frame_count() != frames {
            return Err(grana_i18n::Fault::SetFramesMismatch { name: right_name });
        }
        if operator == SetOperator::Union {
            if left_set.kind() != right_set.kind() {
                return Err(grana_i18n::Fault::BooleanKind { name: right_name });
            }
            if left_set.measured_channels() != right_set.measured_channels() {
                return Err(grana_i18n::Fault::BooleanChannels { name: right_name });
            }
            let aligned = (0..frames)
                .all(|time| left_set.alignment().warp(time) == right_set.alignment().warp(time));
            if !aligned {
                return Err(grana_i18n::Fault::SetAlignmentMismatch { name: right_name });
            }
        }
        let ids = set.id_source();
        let params = left_set.params();
        let mut next_frames = Vec::with_capacity(frames as usize);
        for time in 0..frames {
            let left_frame = left_set.frame_shared(time)?;
            let right_frame = right_set.frame_shared(time)?;
            let next = match operator {
                SetOperator::Intersect | SetOperator::Difference => {
                    let Some(left_frame) = left_frame else {
                        next_frames.push(None);
                        continue;
                    };
                    let hits = match &right_frame {
                        Some(right_frame) => Some(grana_object::overlap(
                            &left_frame
                                .shape()
                                .map_err(|error| grana_i18n::Fault::external(error.to_string()))?,
                            &right_frame
                                .shape()
                                .map_err(|error| grana_i18n::Fault::external(error.to_string()))?,
                        )),
                        None => None,
                    };
                    let keep = (0..left_frame.object_count())
                        .map(|object| {
                            let hit = hits.as_ref().is_some_and(|overlap| overlap.left()[object]);
                            hit == (operator == SetOperator::Intersect)
                        })
                        .collect::<Vec<_>>();
                    left_frame
                        .retain(&keep)
                        .map_err(|error| grana_i18n::Fault::ObjectRetain {
                            time,
                            detail: error.to_string(),
                        })?
                        .map(Arc::new)
                }
                SetOperator::Union => {
                    if let Some(frame) = &left_frame {
                        ids.observe(frame.ids());
                    }
                    let right_kept = match (&left_frame, &right_frame) {
                        (Some(left_frame), Some(right_frame)) => {
                            let hits = grana_object::overlap(
                                &left_frame.shape().map_err(|error| {
                                    grana_i18n::Fault::external(error.to_string())
                                })?,
                                &right_frame.shape().map_err(|error| {
                                    grana_i18n::Fault::external(error.to_string())
                                })?,
                            );
                            let keep = hits.right().iter().map(|hit| !hit).collect::<Vec<_>>();
                            right_frame
                                .retain(&keep)
                                .map_err(|error| grana_i18n::Fault::ObjectRetain {
                                    time,
                                    detail: error.to_string(),
                                })?
                                .map(Arc::new)
                        }
                        (None, Some(right_frame)) => Some(Arc::clone(right_frame)),
                        _ => None,
                    };
                    match (left_frame, right_kept) {
                        (None, None) => None,
                        (Some(left_frame), None) => Some(left_frame),
                        (None, Some(right_frame)) => {
                            let identity = ids.commit(right_frame.object_count());
                            Some(Arc::new(right_frame.reidentified(identity)))
                        }
                        (Some(left_frame), Some(right_frame)) => {
                            if left_frame.level() != right_frame.level() {
                                return Err(grana_i18n::Fault::SetResolutionMismatch {
                                    name: right_name,
                                });
                            }
                            let identity = ids.commit(right_frame.object_count());
                            let fresh = right_frame.reidentified(identity);
                            Some(Arc::new(left_frame.merge(&fresh)?))
                        }
                    }
                }
            };
            next_frames.push(next);
        }
        for (time, frame) in next_frames.into_iter().enumerate() {
            self.install_optional(id, time as u32, frame)?;
        }
        if let Some(set) = self.get_mut(id) {
            set.set_params(params);
        }
        Ok(true)
    }

    pub fn transformed(
        &mut self,
        id: ObjectSetId,
        suffix: &str,
        pinned: Pinned,
        params: Vec<f32>,
    ) -> Result<Option<ObjectSetId>, grana_i18n::Fault> {
        let Some(source) = self.get(id) else {
            return Ok(None);
        };
        if source.kind() != ObjectKind::Spots {
            return Err(grana_i18n::Fault::external(format!(
                "the plugin transform of {} needs a spot object set",
                source.name()
            )));
        }
        self.derive(id, suffix, || Provenance::Transformed {
            source: id,
            pinned,
            params,
        })
    }

    pub fn transform_spots(
        &self,
        source: ObjectSetId,
    ) -> Result<Vec<grana_plugin_api::SpotData>, grana_i18n::Fault> {
        let Some(source_set) = self.get(source) else {
            return Err(grana_i18n::Fault::external(
                "the source of the plugin transform left the scene".to_string(),
            ));
        };
        let mut spots = Vec::new();
        for time in 0..source_set.frame_count() {
            let Some(frame) = source_set.frame_shared(time)? else {
                continue;
            };
            let ObjectFrame::Spots(frame) = frame.as_ref() else {
                return Err(grana_i18n::Fault::external(format!(
                    "the plugin transform of {} meets a frame that is not spots",
                    source_set.name()
                )));
            };
            for (index, spot) in frame.spots().iter().enumerate() {
                let object = frame.id(index).expect("every spot carries an object id");
                spots.push(grana_plugin_api::SpotData {
                    id: u64::from(object.raw()),
                    frame: time,
                    position: spot.center(),
                    radius: spot.equivalent_radius(),
                });
            }
        }
        Ok(spots)
    }

    pub fn apply_transform(
        &mut self,
        set: ObjectSetId,
        moved: &[grana_plugin_api::SpotData],
    ) -> Result<bool, grana_i18n::Fault> {
        let Some(target) = self.get(set) else {
            return Ok(false);
        };
        let frames = target.frame_count();
        let moved: HashMap<(u64, u32), &grana_plugin_api::SpotData> = moved
            .iter()
            .map(|spot| ((spot.id, spot.frame), spot))
            .collect();
        for time in 0..frames {
            let Some(frame) = self
                .get(set)
                .expect("the transformed set stays in the scene")
                .frame_shared(time)?
            else {
                continue;
            };
            let ObjectFrame::Spots(spots) = frame.as_ref() else {
                return Err(grana_i18n::Fault::external(format!(
                    "the plugin transform of {} meets a frame that is not spots",
                    self.get(set).expect("the set stays").name()
                )));
            };
            let mut keep = Vec::with_capacity(spots.len());
            let mut transformed = Vec::with_capacity(spots.len());
            let mut polygons = Vec::with_capacity(spots.len());
            for (index, spot) in spots.spots().iter().enumerate() {
                let id = spots.id(index).expect("every spot carries an object id");
                match moved.get(&(u64::from(id.raw()), time)) {
                    Some(entry) => {
                        keep.push(true);
                        let scale = entry.radius / spot.equivalent_radius();
                        let sigma = spot.sigma().map(|value| value * scale);
                        transformed.push(Spot::grouped(
                            entry.position,
                            sigma,
                            spot.quality(),
                            spot.group(),
                        ));
                        if !spots.polygons().is_empty() {
                            polygons.push(spots.polygon(index).map(|polygon| {
                                let old = spot.center();
                                polygon.mapped(|point| {
                                    [
                                        entry.position[0] + (point[0] - old[0]) * scale,
                                        entry.position[1] + (point[1] - old[1]) * scale,
                                    ]
                                })
                            }));
                        }
                    }
                    None => keep.push(false),
                }
            }
            let rebuilt = SpotSet::new(
                spots.level(),
                spots.ids().retained(&keep),
                transformed,
                spots.intensities().retain(&keep),
            )
            .with_polygons(polygons);
            self.install_shared(set, time, Arc::new(ObjectFrame::Spots(Arc::new(rebuilt))))?;
        }
        Ok(true)
    }

    fn derive(
        &mut self,
        id: ObjectSetId,
        suffix: &str,
        provenance: impl FnOnce() -> Provenance,
    ) -> Result<Option<ObjectSetId>, grana_i18n::Fault> {
        let Some(source) = self.get(id) else {
            return Ok(None);
        };
        let derived = ObjectSetId::new(self.next_id);
        let base = format!("{} {suffix}", source.name());
        let mut name = base.clone();
        let mut ordinal = 2;
        while self.occupied(&name, None) {
            name = format!("{base} {ordinal}");
            ordinal += 1;
        }
        let color = source.color();
        let key = self.key_for(&name, None);
        let copy = source.duplicate(derived, key, name, color, provenance())?;
        let position = self
            .sets
            .iter()
            .position(|set| set.id() == id)
            .expect("the derived object set exists");
        self.next_id += 1;
        self.sets.insert(position + 1, copy);
        self.prune_children();
        Ok(Some(derived))
    }

    pub fn edited(
        &mut self,
        id: ObjectSetId,
        suffix: &str,
        edits: Vec<SurfaceEdit>,
    ) -> Result<Option<ObjectSetId>, grana_i18n::Fault> {
        if edits.is_empty() {
            return Ok(None);
        }
        self.derive(id, suffix, || Provenance::Edited { source: id, edits })
    }

    pub(crate) fn replan(&mut self, id: ObjectSetId, edits: Vec<SurfaceEdit>) -> bool {
        if edits.is_empty() {
            return false;
        }
        let Some(source) = self
            .get(id)
            .and_then(|set| set.provenance().editing())
            .map(|(source, _)| source)
        else {
            return false;
        };
        self.get_mut(id).is_some_and(|set| {
            set.set_provenance(Provenance::Edited { source, edits });
            true
        })
    }

    pub fn filament_edited(
        &mut self,
        id: ObjectSetId,
        suffix: &str,
        edits: Vec<FilamentEdit>,
    ) -> Result<Option<ObjectSetId>, grana_i18n::Fault> {
        if edits.is_empty() {
            return Ok(None);
        }
        self.derive(id, suffix, || Provenance::FilamentEdited {
            source: id,
            edits,
        })
    }

    pub(crate) fn replan_filament(&mut self, id: ObjectSetId, edits: Vec<FilamentEdit>) -> bool {
        if edits.is_empty() {
            return false;
        }
        let Some(source) = self
            .get(id)
            .and_then(|set| set.provenance().filament_editing())
            .map(|(source, _)| source)
        else {
            return false;
        };
        self.get_mut(id).is_some_and(|set| {
            set.set_provenance(Provenance::FilamentEdited { source, edits });
            true
        })
    }

    pub fn spined(
        &mut self,
        id: ObjectSetId,
        suffix: &str,
        edits: Vec<SpineEdit>,
    ) -> Result<Option<ObjectSetId>, grana_i18n::Fault> {
        let Some(source) = self.get(id) else {
            return Ok(None);
        };
        if source.kind() != ObjectKind::Filaments {
            return Err(grana_i18n::Fault::SpineSourceOnly);
        }
        let derived = ObjectSetId::new(self.next_id);
        let base = format!("{} {suffix}", source.name());
        let mut name = base.clone();
        let mut ordinal = 2;
        while self.occupied(&name, None) {
            name = format!("{base} {ordinal}");
            ordinal += 1;
        }
        let color = source.color();
        let key = self.key_for(&name, None);
        let copy = source.spined(
            derived,
            key,
            name,
            color,
            Provenance::Spines { source: id, edits },
        );
        let position = self
            .sets
            .iter()
            .position(|set| set.id() == id)
            .expect("the source object set exists");
        self.next_id += 1;
        self.sets.insert(position + 1, copy);
        self.prune_children();
        Ok(Some(derived))
    }

    pub(crate) fn replan_spines(&mut self, id: ObjectSetId, edits: Vec<SpineEdit>) -> bool {
        let Some(source) = self
            .get(id)
            .and_then(|set| set.provenance().spines())
            .map(|(source, _)| source)
        else {
            return false;
        };
        self.get_mut(id).is_some_and(|set| {
            set.set_provenance(Provenance::Spines { source, edits });
            true
        })
    }

    pub fn spot_edited(
        &mut self,
        id: ObjectSetId,
        suffix: &str,
        edits: Vec<SpotEdit>,
    ) -> Result<Option<ObjectSetId>, grana_i18n::Fault> {
        let Some(source) = self.get(id) else {
            return Ok(None);
        };
        if source.kind() != ObjectKind::Spots {
            return Err(grana_i18n::Fault::SpotEditKindOnly);
        }
        if edits.is_empty() {
            return Ok(None);
        }
        self.derive(id, suffix, || Provenance::SpotEdited { source: id, edits })
    }

    pub(crate) fn replan_spot_edited(&mut self, id: ObjectSetId, edits: Vec<SpotEdit>) -> bool {
        if edits.is_empty() {
            return false;
        }
        let Some(source) = self
            .get(id)
            .and_then(|set| set.provenance().spot_editing())
            .map(|(source, _)| source)
        else {
            return false;
        };
        self.get_mut(id).is_some_and(|set| {
            set.set_provenance(Provenance::SpotEdited { source, edits });
            true
        })
    }

    pub fn masked(
        &mut self,
        id: ObjectSetId,
        suffix: &str,
        strokes: Vec<MaskEdit>,
    ) -> Result<Option<ObjectSetId>, grana_i18n::Fault> {
        if strokes.is_empty() {
            return Ok(None);
        }
        let Some(masked) = self.derive(id, suffix, || Provenance::Masked {
            source: id,
            strokes,
        })?
        else {
            return Ok(None);
        };
        if let Some(set) = self.get_mut(masked) {
            set.color_by_label();
        }
        Ok(Some(masked))
    }

    pub fn replan_masked(&mut self, id: ObjectSetId, strokes: Vec<MaskEdit>) -> bool {
        if strokes.is_empty() {
            return false;
        }
        let Some(source) = self
            .get(id)
            .and_then(|set| set.provenance().masking())
            .map(|(source, _)| source)
        else {
            return false;
        };
        self.get_mut(id).is_some_and(|set| {
            set.set_provenance(Provenance::Masked { source, strokes });
            true
        })
    }

    pub fn merge(
        &mut self,
        source: ObjectSetId,
        target: ObjectSetId,
    ) -> Result<(), grana_i18n::Fault> {
        if source == target {
            return Err(grana_i18n::Fault::SetMergeItself);
        }
        let source_index = self
            .sets
            .iter()
            .position(|set| set.id() == source)
            .ok_or(grana_i18n::Fault::MergeSourceMissing)?;
        let target_index = self
            .sets
            .iter()
            .position(|set| set.id() == target)
            .ok_or(grana_i18n::Fault::MergeTargetMissing)?;
        if self.sets[source_index].kind() != self.sets[target_index].kind() {
            return Err(grana_i18n::Fault::SetMergeKind);
        }
        if self
            .sets
            .iter()
            .any(|set| set.provenance().depends_on(source))
        {
            return Err(grana_i18n::Fault::MergeFiltered);
        }
        if self.sets[source_index].provenance().depends_on(target) {
            return Err(grana_i18n::Fault::MergeDerived);
        }
        if self.sets[target_index].seed_source() == Some(source) {
            return Err(grana_i18n::Fault::MergeSeeded);
        }
        for set in &self.sets {
            if set.seed_source() != Some(source) || set.id() == target {
                continue;
            }
            let mut held = self.sets[target_index].seed_source();
            while let Some(current) = held {
                if current == set.id() {
                    return Err(grana_i18n::Fault::MergeSeedCycle);
                }
                held = self
                    .sets
                    .iter()
                    .find(|candidate| candidate.id() == current)
                    .and_then(ObjectSet::seed_source);
            }
        }
        let stamp = self.revisions.mint();
        let mut merged = self.sets[target_index].merged(&self.sets[source_index], stamp)?;
        let mut parts = match merged.provenance() {
            Provenance::Merged { parts } => parts.clone(),
            Provenance::Detection
            | Provenance::Traced { .. }
            | Provenance::Segmented { .. }
            | Provenance::Imported { .. }
            | Provenance::Interop { .. }
            | Provenance::Localized { .. }
            | Provenance::Attached { .. }
            | Provenance::Filtered { .. }
            | Provenance::Copied { .. }
            | Provenance::Edited { .. }
            | Provenance::FilamentEdited { .. }
            | Provenance::Spines { .. }
            | Provenance::SpotEdited { .. }
            | Provenance::Masked { .. }
            | Provenance::Boolean { .. }
            | Provenance::Transformed { .. } => {
                vec![self.sets[target_index].recipe()]
            }
        };
        parts.push(self.sets[source_index].recipe());
        for part in &mut parts {
            part.forget_copied(&[source, target]);
        }
        merged.set_provenance(Provenance::Merged { parts });
        self.sets.remove(source_index);
        let position = if source_index < target_index {
            target_index - 1
        } else {
            target_index
        };
        self.sets[position] = merged;
        for set in &mut self.sets {
            set.forget_copies(&[source]);
            set.redirect_seeds(source, target);
            set.redirect_detection_mask(source, target);
        }
        self.clear_relations(source);
        Ok(())
    }

    pub(crate) fn nucleus_fault(&self) -> Option<grana_i18n::Fault> {
        for set in &self.sets {
            if set.kind() != ObjectKind::Cells || set.detected() == 0 {
                continue;
            }
            let Some(source) = set.seed_source().and_then(|id| self.get(id)) else {
                return Some(grana_i18n::Fault::CellNucleusMissing {
                    name: set.name().to_string(),
                });
            };
            for time in 0..set.frame_count() {
                let frame = match set.frame_handle(time) {
                    Some(crate::frame::Frame::Resident(frame)) => frame,
                    _ => continue,
                };
                let ObjectFrame::Cells(cells) = frame.as_ref() else {
                    continue;
                };
                let Some((ids, objects)) = source.nucleus_frame(time) else {
                    return Some(grana_i18n::Fault::CellNucleusFrame {
                        name: set.name().to_string(),
                        time,
                    });
                };
                let missing = cells
                    .nucleus_ids()
                    .iter()
                    .enumerate()
                    .find(|(_, id)| ids.index_of(**id).is_none())
                    .map(|(cell, id)| (cell, *id, objects.len()));
                if let Some((cell, id, held)) = missing {
                    return Some(grana_i18n::Fault::CellNucleusIndex {
                        name: set.name().to_string(),
                        nucleus: id.raw(),
                        cell,
                        time,
                        held,
                    });
                }
            }
        }
        None
    }

    pub fn dependents(&self, id: ObjectSetId) -> Vec<ObjectSetId> {
        let mut ordered = Vec::new();
        let mut frontier = vec![id];
        while !frontier.is_empty() {
            let mut next = Vec::new();
            for set in &self.sets {
                let derived = match set.provenance() {
                    Provenance::Boolean { left, right, .. } => {
                        frontier.contains(left) || frontier.contains(right)
                    }
                    Provenance::Copied { .. } => false,
                    provenance => provenance
                        .source()
                        .is_some_and(|source| frontier.contains(&source)),
                } || set
                    .seed_source()
                    .is_some_and(|source| frontier.contains(&source));
                if derived && !ordered.contains(&set.id()) {
                    ordered.push(set.id());
                    next.push(set.id());
                }
            }
            frontier = next;
        }
        ordered
    }

    pub fn morph_profile(
        &self,
        set: ObjectSetId,
        frame: u32,
        object: ObjectId,
        axis: grana_object::MorphAxis,
        station: Option<usize>,
    ) -> Result<Option<grana_object::MorphProfile>, grana_i18n::Fault> {
        let Some(target) = self.get(set) else {
            return Ok(None);
        };
        let Some(held) = target.frame_shared(frame)? else {
            return Ok(None);
        };
        let Some(index) = held.index_of(object) else {
            return Ok(None);
        };
        held.morph_profile(index, axis, station)
    }

    pub fn morph_section(
        &self,
        set: ObjectSetId,
        frame: u32,
        object: ObjectId,
        direction: [f32; 3],
        start: [f32; 3],
        offset: f32,
    ) -> Result<Option<Vec<Vec<[f32; 2]>>>, grana_i18n::Fault> {
        let Some(target) = self.get(set) else {
            return Ok(None);
        };
        let Some(held) = target.frame_shared(frame)? else {
            return Ok(None);
        };
        let Some(index) = held.index_of(object) else {
            return Ok(None);
        };
        held.morph_section(index, direction, start, offset)
    }

    pub fn add_relation(&mut self, id: ObjectSetId, target: ObjectSetId, shift: i32) -> bool {
        let stamp = self.revisions.mint();
        let added = self
            .get_mut(id)
            .is_some_and(|set| set.add_relation(target, shift, stamp));
        if added {
            self.settle_relation_change();
        }
        added
    }

    pub fn add_relation_with_key(
        &mut self,
        id: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
        key: String,
    ) -> bool {
        let stamp = self.revisions.mint();
        let added = self
            .get_mut(id)
            .is_some_and(|set| set.add_relation_with_key(target, shift, key, stamp));
        if added {
            self.settle_relation_change();
        }
        added
    }

    pub fn move_relation(
        &mut self,
        id: ObjectSetId,
        target: ObjectSetId,
        from: i32,
        to: i32,
    ) -> bool {
        let stamp = self.revisions.mint();
        let moved = self
            .get_mut(id)
            .is_some_and(|set| set.move_relation(target, from, to, stamp));
        if moved {
            self.settle_relation_change();
        }
        moved
    }

    pub fn remove_relation(&mut self, id: ObjectSetId, target: ObjectSetId, shift: i32) -> bool {
        let stamp = self.revisions.mint();
        let removed = self
            .get_mut(id)
            .is_some_and(|set| set.remove_relation(target, shift, stamp));
        if removed {
            self.settle_relation_change();
        }
        removed
    }

    pub fn install_relation(
        &mut self,
        id: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
        time: u32,
        frame: RelationFrame,
    ) -> bool {
        let stamp = self.revisions.mint();
        let Some(set) = self.get_mut(id) else {
            return false;
        };
        set.install_relation(target, shift, time, frame, stamp);
        true
    }

    pub fn clear_relations(&mut self, id: ObjectSetId) {
        let stamp = self.revisions.mint();
        for set in &mut self.sets {
            if set.id() == id {
                set.clear_relations(stamp);
            } else {
                set.remove_relations_to(id, stamp);
            }
        }
        self.prune_children();
    }

    pub fn install(
        &mut self,
        id: ObjectSetId,
        time: u32,
        frame: ObjectFrame,
    ) -> Result<Option<Readoption>, grana_i18n::Fault> {
        self.install_shared(id, time, Arc::new(frame))
    }

    pub fn install_shared(
        &mut self,
        id: ObjectSetId,
        time: u32,
        frame: Arc<ObjectFrame>,
    ) -> Result<Option<Readoption>, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        let Some(set) = self.get_mut(id) else {
            return Ok(None);
        };
        let report = set.install_shared(time, frame, stamp)?;
        self.invalidate_relations(id, time);
        Ok(Some(report))
    }

    pub fn install_optional(
        &mut self,
        id: ObjectSetId,
        time: u32,
        frame: Option<Arc<ObjectFrame>>,
    ) -> Result<Option<Readoption>, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        let Some(set) = self.get_mut(id) else {
            return Ok(None);
        };
        let report = set.install_optional(time, frame, stamp)?;
        self.invalidate_relations(id, time);
        Ok(Some(report))
    }

    fn settle_relation_change(&mut self) {
        self.prune_children();
    }

    fn invalidate_relations(&mut self, id: ObjectSetId, time: u32) {
        for index in 0..self.sets.len() {
            let stamp = self.revisions.mint();
            let set = &mut self.sets[index];
            if set.id() == id {
                set.invalidate_relations(time, stamp);
            } else {
                set.invalidate_relation(id, time, stamp);
            }
        }
    }

    pub fn clear(&mut self, id: ObjectSetId) {
        let stamp = self.revisions.mint();
        if let Some(set) = self.get_mut(id) {
            set.clear(stamp);
        }
    }

    pub fn install_tracks(
        &mut self,
        id: ObjectSetId,
        tracks: TrackSet,
    ) -> Result<bool, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        let Some(set) = self.get_mut(id) else {
            return Ok(false);
        };
        set.install_tracks(tracks, stamp)?;
        Ok(true)
    }

    pub fn set_localization(&mut self, id: ObjectSetId, source: LocalizationSource) -> bool {
        let stamp = self.revisions.mint();
        self.get_mut(id)
            .is_some_and(|set| set.set_localization(source, stamp))
    }

    pub fn set_localization_spec(
        &mut self,
        id: ObjectSetId,
        spec: grana_object::LocalizationSpec,
    ) -> bool {
        let stamp = self.revisions.mint();
        self.get_mut(id)
            .is_some_and(|set| set.set_localization_spec(spec, stamp))
    }

    pub fn set_localization_group_colored(&mut self, id: ObjectSetId, group_colored: bool) -> bool {
        self.get_mut(id)
            .is_some_and(|set| set.set_localization_group_colored(group_colored))
    }

    pub fn set_localization_projected(&mut self, id: ObjectSetId, projected: bool) -> bool {
        self.get_mut(id)
            .is_some_and(|set| set.set_localization_projected(projected))
    }

    pub(crate) fn set_localization_clustered(&mut self, id: ObjectSetId, clustered: bool) -> bool {
        let stamp = self.revisions.mint();
        self.get_mut(id)
            .is_some_and(|set| set.set_localization_clustered(clustered, stamp))
    }

    pub fn set_localization_clusters(
        &mut self,
        id: ObjectSetId,
        clusters: grana_object::ClusterSpec,
    ) -> bool {
        let stamp = self.revisions.mint();
        self.get_mut(id)
            .is_some_and(|set| set.set_localization_clusters(clusters, stamp))
    }

    pub(crate) fn set_hidden(
        &mut self,
        id: ObjectSetId,
        time: u32,
        ids: &[ObjectId],
        hidden: bool,
    ) -> Result<bool, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        match self.get_mut(id) {
            Some(set) => set.set_hidden(time, ids, hidden, stamp),
            None => Ok(false),
        }
    }

    pub fn clear_hidden(&mut self, id: ObjectSetId) -> bool {
        let stamp = self.revisions.mint();
        self.get_mut(id).is_some_and(|set| set.clear_hidden(stamp))
    }

    pub fn set_visibility(&mut self, id: ObjectSetId, visibility: Visibility) -> bool {
        if self
            .get(id)
            .is_none_or(|set| set.visibility() == &visibility)
        {
            return false;
        }
        let stamp = self.revisions.mint();
        self.get_mut(id).is_some_and(|set| {
            set.set_visibility(visibility, stamp);
            true
        })
    }

    pub(crate) fn regroup(
        &mut self,
        id: ObjectSetId,
        groups: &[Vec<Option<u32>>],
        times: &[u32],
    ) -> Result<bool, grana_i18n::Fault> {
        let mut frames = 0;
        if let Some(set) = self.sets.iter_mut().find(|set| set.id() == id) {
            let count = set.frame_count();
            if set.regroup(groups, times, &mut self.revisions)? {
                frames = count;
            }
        }
        for time in 0..frames {
            self.invalidate_relations(id, time);
        }
        Ok(frames > 0)
    }

    pub fn align(&mut self, id: ObjectSetId, next: Alignment) -> bool {
        self.get_mut(id).is_some_and(|set| set.align(next))
    }

    pub(crate) fn realign_all(
        &mut self,
        drifts: &Drifts,
        registration: &Registration,
    ) -> Result<(), grana_i18n::Fault> {
        let mut aligned = Vec::new();
        for set in &mut self.sets {
            let channel = set.channel();
            let next = Alignment::new(
                channel,
                drifts.get(channel).cloned().unwrap_or_default(),
                registration.clone(),
            );
            if set.realign(&next, &mut self.revisions)? {
                aligned.push((set.id(), set.frame_count()));
            }
        }
        for (id, frames) in aligned {
            for time in 0..frames {
                self.invalidate_relations(id, time);
            }
        }
        Ok(())
    }

    pub fn clear_tracks(&mut self, id: ObjectSetId) {
        let stamp = self.revisions.mint();
        if let Some(set) = self.get_mut(id) {
            set.clear_tracks(stamp);
        }
    }

    pub fn apply_curation(&mut self, id: ObjectSetId) -> Result<usize, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        self.get_mut(id)
            .map_or(Ok(0), |set| set.apply_curation(stamp))
    }

    pub fn reapply_hidden(&mut self, id: ObjectSetId) -> Result<usize, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        self.get_mut(id)
            .map_or(Ok(0), |set| set.reapply_hidden(stamp))
    }

    pub fn set_curation(&mut self, id: ObjectSetId, curation: Curation) -> bool {
        self.get_mut(id)
            .is_some_and(|set| set.set_curation(curation))
    }

    pub fn cut_track(
        &mut self,
        id: ObjectSetId,
        time: u32,
        object: ObjectId,
    ) -> Result<bool, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        match self.get_mut(id) {
            Some(set) => set.cut_track(time, object, stamp),
            None => Ok(false),
        }
    }

    pub fn add_seed(&mut self, id: ObjectSetId, time: u32, position: [f32; 3]) -> bool {
        let stamp = self.revisions.mint();
        self.get_mut(id)
            .is_some_and(|set| set.add_seed(time, position, stamp))
    }

    pub fn remove_seed(&mut self, id: ObjectSetId, time: u32, index: usize) -> bool {
        let stamp = self.revisions.mint();
        self.get_mut(id)
            .is_some_and(|set| set.remove_seed(time, index, stamp))
    }

    pub fn clear_seeds(&mut self, id: ObjectSetId, time: u32) -> bool {
        let stamp = self.revisions.mint();
        self.get_mut(id)
            .is_some_and(|set| set.clear_seeds(time, stamp))
    }

    pub fn set_seed_source(
        &mut self,
        id: ObjectSetId,
        source: Option<ObjectSetId>,
        frames: usize,
    ) -> bool {
        self.get_mut(id)
            .is_some_and(|set| set.set_seed_source(source, frames))
    }

    pub fn set_seed_frames(&mut self, id: ObjectSetId, seeds: Vec<Vec<[f32; 3]>>) -> bool {
        let stamp = self.revisions.mint();
        self.get_mut(id)
            .is_some_and(|set| set.set_seed_frames(seeds, stamp))
    }

    pub fn join_tracks(
        &mut self,
        id: ObjectSetId,
        source: (u32, ObjectId),
        target: (u32, ObjectId),
    ) -> Result<bool, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        match self.get_mut(id) {
            Some(set) => set.join_tracks(source, target, stamp),
            None => Ok(false),
        }
    }

    pub fn divide_tracks(
        &mut self,
        id: ObjectSetId,
        parent: (u32, ObjectId),
        first: (u32, ObjectId),
        second: (u32, ObjectId),
    ) -> Result<bool, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        match self.get_mut(id) {
            Some(set) => set.divide_tracks(parent, first, second, stamp),
            None => Ok(false),
        }
    }

    pub fn merge_tracks(
        &mut self,
        id: ObjectSetId,
        first: (u32, ObjectId),
        second: (u32, ObjectId),
        child: (u32, ObjectId),
    ) -> Result<bool, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        match self.get_mut(id) {
            Some(set) => set.merge_tracks(first, second, child, stamp),
            None => Ok(false),
        }
    }

    pub fn reparent_track(
        &mut self,
        id: ObjectSetId,
        child: (u32, ObjectId),
        parent: (u32, ObjectId),
    ) -> Result<bool, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        match self.get_mut(id) {
            Some(set) => set.reparent_track(child, parent, stamp),
            None => Ok(false),
        }
    }

    pub fn detach_track(
        &mut self,
        id: ObjectSetId,
        child: (u32, ObjectId),
    ) -> Result<bool, grana_i18n::Fault> {
        let stamp = self.revisions.mint();
        match self.get_mut(id) {
            Some(set) => set.detach_track(child, stamp),
            None => Ok(false),
        }
    }

    pub fn set_track_thickness(&mut self, id: ObjectSetId, thickness: f32) {
        let stamp = self.revisions.mint();
        if let Some(set) = self.get_mut(id) {
            set.set_track_thickness(thickness, stamp);
        }
    }

    pub fn set_track_style(
        &mut self,
        id: ObjectSetId,
        params: grana_object::TrackParams,
        thickness: f32,
    ) -> bool {
        let stamp = self.revisions.mint();
        self.get_mut(id)
            .is_some_and(|set| set.set_track_style(params, thickness, stamp))
    }

    pub(crate) fn set_state(&self, id: ObjectSetId) -> Option<SetState> {
        self.sets
            .iter()
            .find(|set| set.id() == id)
            .map(ObjectSet::state)
    }

    pub(crate) fn restore_set(
        &mut self,
        state: SetState,
        dataset: &Dataset,
    ) -> Result<bool, grana_i18n::Fault> {
        let Some(index) = self
            .sets
            .iter()
            .position(|set| set.id().raw() == state.id())
        else {
            return Ok(false);
        };
        let restored = ObjectSet::restore(state, dataset, &mut self.revisions)?;
        self.forget_caches();
        self.sets[index] = restored;
        Ok(true)
    }

    pub(crate) fn restore(
        &mut self,
        states: Vec<SetState>,
        dataset: &Dataset,
    ) -> Result<(), grana_i18n::Fault> {
        self.sets.clear();
        self.ordinals = [0; ObjectKind::COUNT];
        self.forget_caches();
        for state in states {
            assert!(state.id() > 0, "an object set id is positive");
            assert!(
                !self.sets.iter().any(|set| set.id().raw() == state.id()),
                "object set ids are unique"
            );
            assert!(
                !self.sets.iter().any(|set| set.key() == state.key()),
                "object set keys are unique"
            );
            self.next_id = self.next_id.max(state.id() + 1);
            self.ordinals[state.kind().index()] += 1;
            let restored = ObjectSet::restore(state, dataset, &mut self.revisions)?;
            self.sets.push(restored);
        }
        for set in &self.sets {
            for relation in set.relations() {
                assert!(
                    self.sets
                        .iter()
                        .any(|target| target.id() == relation.target()),
                    "a relation names an object set of the scene"
                );
                assert!(
                    relation.target() != set.id() || relation.shift() != 0,
                    "a relation names another object set or shifts in time"
                );
            }
        }
        for set in &self.sets {
            for source in set.provenance().sources() {
                assert!(
                    source != set.id(),
                    "an object set never derives from itself"
                );
                assert!(
                    self.sets.iter().any(|candidate| candidate.id() == source),
                    "a provenance names an object set of the scene"
                );
            }
            assert!(
                set.provenance()
                    .parts()
                    .iter()
                    .all(|part| { part.params().kind() == set.kind() }),
                "a merged object set holds parts of its own kind"
            );
        }
        for set in &self.sets {
            let mut source = set.seed_source();
            while let Some(current) = source {
                assert_ne!(current, set.id(), "an object set never seeds from itself");
                assert!(
                    self.sets.iter().any(|candidate| candidate.id() == current),
                    "a seed source names an object set of the scene"
                );
                source = self
                    .sets
                    .iter()
                    .find(|candidate| candidate.id() == current)
                    .and_then(ObjectSet::seed_source);
            }
        }
        let ids = self.sets.iter().map(ObjectSet::id).collect::<Vec<_>>();
        for id in &ids {
            let set = self.get(*id).expect("the restored object set exists");
            self.check_object_metric(*id, set.object_coloring().metric());
            self.check_object_metric(*id, set.label_metric());
        }
        Ok(())
    }

    pub fn child_sets(&self, parent: ObjectSetId) -> Vec<ObjectSetId> {
        self.sets
            .iter()
            .filter(|set| set.id() != parent && set.relation(parent, 0).is_some())
            .map(ObjectSet::id)
            .collect()
    }

    pub fn child<'a>(
        &'a self,
        parent: ObjectSetId,
        child: ObjectSetId,
        time: u32,
        frame: &'a ObjectFrame,
    ) -> Option<Child<'a>> {
        let set = self.get(child)?;
        let relation = set.relation(parent, 0)?;
        let members = relation
            .frame(time)
            .filter(|relation| relation.sources() == frame.ids())
            .map(members_of);
        Some(Child::new(
            set.key().as_str(),
            set.name(),
            set.child_fields(),
            Some(frame.objects()),
            members,
        ))
    }

    pub fn table_revision(&self, id: ObjectSetId) -> Option<u64> {
        let set = self.get(id)?;
        let mut revision = set.revision().raw();
        for child in self.child_sets(id) {
            if let Some(child) = self.get(child) {
                revision = crate::state::mix(revision, child.revision().raw());
            }
        }
        Some(revision)
    }

    pub(crate) fn metric_values(
        &self,
        id: ObjectSetId,
        metric: ObjectColor,
        time: u32,
    ) -> Result<Option<Arc<Vec<f32>>>, grana_i18n::Fault> {
        let Some(revision) = self.cache_revision(id, metric) else {
            return Ok(None);
        };
        if let Some(entry) = self.cached_values(id, metric)
            && entry.revision == revision
            && entry.time == time
        {
            return Ok(Some(entry.values));
        }
        let Some(computed) = self.compute_values(id, metric, time)? else {
            return Ok(None);
        };
        let values = Arc::new(computed);
        self.lock_values().insert(
            (id, metric),
            Values {
                revision,
                time,
                values: Arc::clone(&values),
            },
        );
        Ok(Some(values))
    }

    fn compute_values(
        &self,
        id: ObjectSetId,
        metric: ObjectColor,
        time: u32,
    ) -> Result<Option<Vec<f32>>, grana_i18n::Fault> {
        let Some(set) = self.get(id) else {
            return Ok(None);
        };
        let Some(frame) = set.frame_shared(time)? else {
            return Ok(None);
        };
        let step = set.sholl_step();
        match metric {
            ObjectColor::Identity => Ok(Some(
                (0..frame.object_count())
                    .map(|object| object as f32)
                    .collect(),
            )),
            ObjectColor::Measurement(measurement) => Ok(Some(
                (0..frame.object_count())
                    .map(|object| measurement.value(frame.objects(), object, step) as f32)
                    .collect(),
            )),
            ObjectColor::Relation {
                target,
                field,
                shift,
            } => {
                let relation = set
                    .relation(target, shift)
                    .and_then(|relation| relation.frame(time));
                let objects = frame.objects();
                Ok(Some(
                    (0..frame.object_count())
                        .map(|object| {
                            crate::track_color::relation_value(
                                field,
                                relation,
                                Some(objects.id(object)),
                            ) as f32
                        })
                        .collect(),
                ))
            }
            ObjectColor::Child { target, field } => {
                let Some(child_set) = self.get(target) else {
                    return Ok(None);
                };
                let Some(child_frame) = child_set.frame_shared(time)? else {
                    return Ok(None);
                };
                let Some(child) = self.child(id, target, time, &child_frame) else {
                    return Ok(None);
                };
                Ok(Some(
                    child
                        .values(&frame.objects(), field)
                        .into_iter()
                        .map(|value| value as f32)
                        .collect(),
                ))
            }
            ObjectColor::Coloc { pair, metric } => {
                let Some(coloc) = set.object_coloc().filter(|coloc| coloc.pair() == pair) else {
                    return Ok(None);
                };
                Ok(Some(
                    (0..frame.object_count())
                        .map(|object| {
                            coloc
                                .metric(time, object, metric)
                                .map_or(f32::NAN, |value| value as f32)
                        })
                        .collect(),
                ))
            }
            ObjectColor::ClassifierProbability => {
                let Some(classifier) = set.classifier() else {
                    return Ok(None);
                };
                Ok(Some(
                    (0..frame.object_count())
                        .map(|object| classifier.score(frame.objects(), object, step) as f32)
                        .collect(),
                ))
            }
            ObjectColor::ClassifierClass => {
                let Some(classifier) = set.classifier() else {
                    return Ok(None);
                };
                Ok(Some(
                    (0..frame.object_count())
                        .map(|object| {
                            classifier
                                .class_code(frame.objects(), object, step)
                                .map_or(f32::NAN, |code| code as f32)
                        })
                        .collect(),
                ))
            }
            ObjectColor::External(index) => {
                let Some(column) = set.external_columns().get(index as usize) else {
                    return Ok(None);
                };
                let Some(_) = column.categories() else {
                    return Ok(None);
                };
                Ok(Some(
                    (0..frame.object_count())
                        .map(|object| {
                            column
                                .code(frame.objects().id(object))
                                .map_or(f32::NAN, |code| code as f32)
                        })
                        .collect(),
                ))
            }
            ObjectColor::Formula(_) => {
                unreachable!("a formula color reads the measurement table of its set")
            }
        }
    }

    pub(crate) fn set_classifier(
        &mut self,
        id: ObjectSetId,
        classifier: Option<grana_measure::Classifier>,
    ) -> bool {
        let stamp = self.revisions.mint();
        let Some(set) = self.get_mut(id) else {
            return false;
        };
        set.set_classifier(classifier, stamp)
    }

    pub(crate) fn set_external(
        &mut self,
        id: ObjectSetId,
        external: Vec<crate::ExternalColumn>,
    ) -> bool {
        let stamp = self.revisions.mint();
        let Some(set) = self.get_mut(id) else {
            return false;
        };
        set.set_external(external, stamp)
    }

    pub(crate) fn set_grouping(
        &mut self,
        id: ObjectSetId,
        grouping: grana_measure::Grouping,
    ) -> bool {
        let stamp = self.revisions.mint();
        let Some(set) = self.get_mut(id) else {
            return false;
        };
        set.set_grouping(grouping, stamp)
    }

    pub(crate) fn set_formulas(
        &mut self,
        id: ObjectSetId,
        formulas: Vec<crate::FormulaColumn>,
    ) -> bool {
        let stamp = self.revisions.mint();
        let Some(set) = self.get_mut(id) else {
            return false;
        };
        set.set_formulas(formulas, stamp)
    }

    pub(crate) fn set_object_coloc(&mut self, id: ObjectSetId, coloc: Option<ObjectColoc>) -> bool {
        let stamp = self.revisions.mint();
        let Some(set) = self.get_mut(id) else {
            return false;
        };
        set.set_object_coloc(coloc, stamp)
    }

    pub fn set_object_coloring(
        &mut self,
        id: ObjectSetId,
        coloring: grana_display::Coloring<ObjectColor>,
    ) -> bool {
        self.check_object_metric(id, coloring.metric());
        self.get_mut(id)
            .is_some_and(|set| set.set_object_coloring(coloring))
    }

    pub fn set_label_metric(&mut self, id: ObjectSetId, metric: Option<ObjectColor>) -> bool {
        self.check_object_metric(id, metric);
        self.get_mut(id)
            .is_some_and(|set| set.set_label_metric(metric))
    }

    fn check_object_metric(&self, id: ObjectSetId, metric: Option<ObjectColor>) {
        let Some(set) = self.get(id) else {
            return;
        };
        match metric {
            None => {}
            Some(ObjectColor::Identity) => {}
            Some(ObjectColor::Measurement(measurement)) => assert!(
                set.colorable_measurements().contains(&measurement),
                "the measurement colors the objects of its set"
            ),
            Some(ObjectColor::Relation {
                target,
                field,
                shift,
            }) => {
                assert!(
                    self.get(target).is_some(),
                    "the relation target of a metric is an object set of the scene"
                );
                assert!(
                    set.relation(target, shift).is_some(),
                    "the relation of a metric is measured by its set"
                );
                assert!(
                    RelationField::CONTINUOUS.contains(&field),
                    "a relation field colors the objects of its set"
                );
            }
            Some(ObjectColor::ClassifierClass | ObjectColor::ClassifierProbability) => assert!(
                set.classifier().is_some(),
                "a classifier metric colors a classified object set"
            ),
            Some(ObjectColor::Coloc { pair, .. }) => {
                assert!(
                    pair.a() < set.measured_channels() && pair.b() < set.measured_channels(),
                    "an object colocalization names channels of its set"
                );
            }
            Some(ObjectColor::Child { target, field }) => {
                assert_ne!(
                    target, id,
                    "an object set colors by the children of another set"
                );
                let Some(child) = self.get(target) else {
                    panic!("the child of a metric is an object set of the scene")
                };
                assert!(
                    child.relation(id, 0).is_some(),
                    "the child of a metric relates to its parent set"
                );
                assert!(
                    child.child_fields().contains(&field),
                    "a child field colors the objects of its parent set"
                );
            }
            Some(ObjectColor::External(index)) => assert!(
                set.external_columns()
                    .get(index as usize)
                    .is_some_and(|column| column.is_categorical()),
                "an external color names a categorical external column of its set"
            ),
            Some(ObjectColor::Formula(index)) => assert!(
                set.formula_columns().get(index as usize).is_some(),
                "a formula color names a formula column of its set"
            ),
        }
    }

    fn child_still_relates(&self, parent: ObjectSetId, child: ObjectSetId) -> bool {
        self.get(child)
            .is_some_and(|child| child.relation(parent, 0).is_some())
    }

    fn prune_children(&mut self) {
        let ids = self.sets.iter().map(ObjectSet::id).collect::<Vec<_>>();
        for id in ids {
            let Some(set) = self.get(id) else {
                continue;
            };
            let clear_coloring = matches!(
                set.object_coloring().metric(),
                Some(ObjectColor::Child { target, .. }) if !self.child_still_relates(id, target)
            );
            let clear_label = matches!(
                set.label_metric(),
                Some(ObjectColor::Child { target, .. }) if !self.child_still_relates(id, target)
            );
            if !clear_coloring && !clear_label {
                continue;
            }
            let Some(set) = self.get_mut(id) else {
                continue;
            };
            if clear_coloring {
                let mut coloring = set.object_coloring().clone();
                coloring.set_metric(None);
                set.set_object_coloring(coloring);
            }
            if clear_label {
                set.set_label_metric(None);
            }
        }
    }

    pub fn object_extent(&self, id: ObjectSetId) -> Result<Option<Extent>, grana_i18n::Fault> {
        let Some(set) = self.get(id) else {
            return Ok(None);
        };
        let Some(metric) = set.object_coloring().metric() else {
            return Ok(None);
        };
        if let Some(manual) = set.object_coloring().manual() {
            return Ok(Some(manual));
        }
        let Some(revision) = self.cache_revision(id, metric) else {
            return Ok(None);
        };
        if let Some((cached_revision, cached_metric, extent)) = self.cached_extent(id)
            && cached_revision == revision
            && cached_metric == metric
        {
            return Ok(extent);
        }
        let extent = self.merged_extent(id, metric)?;
        self.lock_extents().insert(id, (revision, metric, extent));
        Ok(extent)
    }

    fn cache_revision(&self, id: ObjectSetId, metric: ObjectColor) -> Option<u64> {
        let revision = self.get(id)?.revision().raw();
        match metric {
            ObjectColor::Child { target, .. } => Some(crate::state::mix(
                revision,
                self.get(target)?.revision().raw(),
            )),
            _ => Some(revision),
        }
    }

    fn merged_extent(
        &self,
        id: ObjectSetId,
        metric: ObjectColor,
    ) -> Result<Option<Extent>, grana_i18n::Fault> {
        let Some(set) = self.get(id) else {
            return Ok(None);
        };
        let mut accumulated = None;
        for time in 0..set.frame_count() {
            accumulated = merge(accumulated, self.extent_at(id, time, metric)?);
        }
        Ok(accumulated)
    }

    fn extent_at(
        &self,
        id: ObjectSetId,
        time: u32,
        metric: ObjectColor,
    ) -> Result<Option<Extent>, grana_i18n::Fault> {
        let Some(set) = self.get(id) else {
            return Ok(None);
        };
        match metric {
            ObjectColor::Child { target, field } => {
                let Some(parents) = set.frame_shared(time)? else {
                    return Ok(None);
                };
                let Some(child_set) = self.get(target) else {
                    return Ok(None);
                };
                let Some(child_frame) = child_set.frame_shared(time)? else {
                    return Ok(None);
                };
                let Some(child) = self.child(id, target, time, &child_frame) else {
                    return Ok(None);
                };
                Ok(extent_of(&child.values(&parents.objects(), field)))
            }
            ObjectColor::Formula(_) => {
                unreachable!("a formula color reads the measurement table of its set")
            }
            ObjectColor::External(_)
            | ObjectColor::Identity
            | ObjectColor::ClassifierClass
            | ObjectColor::Measurement(grana_measure::Measurement::SpineType) => Ok(None),
            ObjectColor::Coloc { .. } | ObjectColor::ClassifierProbability => {
                let Some(values) = self.metric_values(id, metric, time)? else {
                    return Ok(None);
                };
                Ok(extent_of(
                    &values
                        .iter()
                        .map(|value| f64::from(*value))
                        .collect::<Vec<_>>(),
                ))
            }
            _ => {
                let Some(frame) = set.frame_shared(time)? else {
                    return Ok(None);
                };
                let relation = metric
                    .relation()
                    .and_then(|(target, shift)| set.relation(target, shift))
                    .and_then(|relation| relation.frame(time));
                Ok(metric.extent(&frame, relation, set.sholl_step()))
            }
        }
    }

    fn cached_extent(&self, id: ObjectSetId) -> Option<ExtentEntry> {
        self.lock_extents().get(&id).copied()
    }

    fn lock_extents(&self) -> MutexGuard<'_, HashMap<ObjectSetId, ExtentEntry>> {
        self.extents.lock_or_reset(|extents| extents.clear())
    }

    fn cached_values(&self, id: ObjectSetId, metric: ObjectColor) -> Option<Values> {
        self.lock_values().get(&(id, metric)).cloned()
    }

    fn lock_values(&self) -> MutexGuard<'_, HashMap<(ObjectSetId, ObjectColor), Values>> {
        self.values.lock_or_reset(|values| values.clear())
    }

    fn forget_caches(&mut self) {
        self.lock_extents().clear();
        self.lock_values().clear();
    }

    pub fn get(&self, id: ObjectSetId) -> Option<&ObjectSet> {
        self.sets.iter().find(|set| set.id() == id)
    }

    pub fn get_mut(&mut self, id: ObjectSetId) -> Option<&mut ObjectSet> {
        self.sets.iter_mut().find(|set| set.id() == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &ObjectSet> + '_ {
        self.sets.iter()
    }

    pub fn len(&self) -> usize {
        self.sets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sets.is_empty()
    }
}

pub(crate) fn members_of(relation: &RelationFrame) -> Vec<Option<ObjectId>> {
    relation
        .sources()
        .as_slice()
        .iter()
        .map(|source| {
            relation
                .reading(*source)
                .filter(|reading| reading.inside() > 0.0)
                .and_then(grana_object::RelationReading::partner)
        })
        .collect()
}

fn extent_of(values: &[f64]) -> Option<Extent> {
    let bound = values
        .iter()
        .copied()
        .filter(|value| value.is_finite())
        .fold(None::<(f64, f64)>, |accumulated, value| {
            Some(match accumulated {
                None => (value, value),
                Some((minimum, maximum)) => (minimum.min(value), maximum.max(value)),
            })
        });
    bound.map(|(minimum, maximum)| (minimum as f32, maximum as f32))
}

fn merge(accumulated: Option<Extent>, bound: Option<Extent>) -> Option<Extent> {
    match (accumulated, bound) {
        (None, bound) => bound,
        (accumulated, None) => accumulated,
        (Some((low, high)), Some((minimum, maximum))) => {
            Some((low.min(minimum), high.max(maximum)))
        }
    }
}

fn stem(file: &str) -> String {
    let name = file
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(file);
    name.rsplit_once('.')
        .map_or(name, |(stem, _)| stem)
        .trim()
        .to_string()
}
