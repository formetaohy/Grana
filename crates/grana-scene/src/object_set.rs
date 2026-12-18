use std::collections::HashMap;
use std::sync::Arc;

use grana_sync::{Mutex, MutexGuard};

use grana_geometry::Reframe;
use grana_measure::{
    ChildField, ChildMetric, Classifier, Grouping, Mask, Measurement, ObjectColoc, RelationField,
    TrackMeasurement,
};
use grana_object::TrackParams;
use grana_object::match_anchor;
use grana_object::{
    ObjectId, ObjectIdSource, ObjectIds, RelationFrame, SpineParams, SpotSet, SurfaceStatistics,
    TrackId, TrackIds, TrackSet,
};
use grana_store::SpillStore;
use grana_volume::{Spacing, Stretch};

use crate::alignment::{Alignment, displaced};
use crate::color::ObjectColor;
use crate::curation::{Curation, TrackAnchor, TrackEdit};
use crate::dataset::Dataset;
use crate::frame::{Frame, SPOT_PAGE_THRESHOLD, open_store, place};
use crate::key::ObjectSetKey;
use crate::label_export::LabelExport;
use crate::localization::LocalizationSource;
use crate::object::{ObjectFrame, ObjectKind, ObjectParams, TrackStyle};
use crate::provenance::{Provenance, Recipe};
use crate::relation::Relation;
use crate::revision::{GeometryId, Revision, Revisions};
use crate::seed::Seeds;
use crate::source::ObjectSource;
use crate::state::{RelationState, SetState, SetStateParts};
use crate::track_color::TrackColor;
use crate::track_layer::TrackLayer;
use grana_display::{ColorState, Coloring, Extent, Material};

const MIN_THICKNESS: f32 = 0.25;
const MAX_THICKNESS: f32 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectSetId(u64);

impl ObjectSetId {
    pub(crate) fn new(raw: u64) -> Self {
        assert!(raw > 0, "an object set id is positive");
        Self(raw)
    }

    pub fn from_raw(raw: u64) -> Option<Self> {
        (raw > 0).then_some(Self(raw))
    }

    pub fn raw(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Readoption {
    carried: usize,
    fresh: usize,
    vanished: usize,
    purged: usize,
}

impl Readoption {
    pub fn carried(self) -> usize {
        self.carried
    }

    pub fn fresh(self) -> usize {
        self.fresh
    }

    pub fn vanished(self) -> usize {
        self.vanished
    }

    pub fn inherited(self) -> bool {
        self.carried > 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Visibility {
    All,
    Objects(ObjectIds),
    Tracks(TrackIds),
    Molecules {
        mask: Arc<Mask>,
        rows: Arc<HashMap<u32, u32>>,
    },
}

impl Visibility {
    pub(crate) fn objects(ids: ObjectIds) -> Self {
        Self::Objects(ids)
    }

    pub(crate) fn molecules(mask: Arc<Mask>, rows: &HashMap<u32, u32>) -> Self {
        Self::Molecules {
            mask,
            rows: Arc::new(rows.clone()),
        }
    }
}

struct FrameSlot {
    stamp: Revision,
    geometry: GeometryId,
    appearance: Revision,
    frame: Option<Frame>,
}

impl FrameSlot {
    fn new() -> Self {
        Self {
            stamp: Revision::ZERO,
            geometry: GeometryId::NONE,
            appearance: Revision::ZERO,
            frame: None,
        }
    }

    fn objects(&self) -> usize {
        self.frame.as_ref().map_or(0, Frame::objects)
    }

    fn shared(&self) -> Result<Option<Arc<ObjectFrame>>, grana_i18n::Fault> {
        self.frame.as_ref().map(Frame::shared).transpose()
    }

    fn spot_frame(&self) -> Result<Option<Arc<SpotSet>>, grana_i18n::Fault> {
        match self.frame.as_ref() {
            Some(frame) => frame.spot_frame(),
            None => Ok(None),
        }
    }
}

#[derive(Clone, Copy)]
struct TrackBounds {
    revision: Revision,
    metric: TrackColor,
    extent: Option<Extent>,
}

type Adoption = (Option<Arc<ObjectFrame>>, Readoption, Vec<ObjectId>);

pub struct ObjectSet {
    id: ObjectSetId,
    key: ObjectSetKey,
    kind: ObjectKind,
    name: String,
    channel: usize,
    channels: usize,
    color: [f32; 3],
    visible: bool,
    labels: bool,
    label: Option<ObjectColor>,
    hidden: Arc<Vec<ObjectIds>>,
    hidden_total: usize,
    opacity: f32,
    material: Material,
    voxel: Spacing,
    params: ObjectParams,
    track_style: Option<TrackStyle>,
    frames: Vec<FrameSlot>,
    store: Option<Arc<SpillStore>>,
    installed_spots: usize,
    object_coloring: Coloring<ObjectColor>,
    track_coloring: Coloring<TrackColor>,
    classifier: Option<Classifier>,
    external: Vec<crate::ExternalColumn>,
    formulas: Vec<crate::FormulaColumn>,
    grouping: Grouping,
    object_coloc: Option<Arc<ObjectColoc>>,
    label_export: Option<LabelExport>,
    localization: Option<LocalizationSource>,
    alignment: Alignment,
    track_bounds: Mutex<Option<TrackBounds>>,
    revision: Revision,
    shape: Revision,
    document: Revision,
    visibility: Visibility,
    seeds: Seeds,
    tracks: Option<TrackLayer>,
    relations: Vec<Relation>,
    provenance: Provenance,
    version: u32,
    curation: Arc<Curation>,
    source: ObjectIdSource,
    replaced: Option<Arc<Vec<Option<Arc<ObjectFrame>>>>>,
}

impl ObjectSet {
    pub(crate) fn new(
        id: ObjectSetId,
        key: ObjectSetKey,
        kind: ObjectKind,
        name: String,
        channel: usize,
        color: [f32; 3],
        dataset: &Dataset,
    ) -> Self {
        let voxel = dataset.spacing();
        let params = kind.default_params(voxel);
        let track_style = kind.track_style(voxel);
        let frames = (0..dataset.frame_count())
            .map(|_| FrameSlot::new())
            .collect::<Vec<_>>();
        Self {
            id,
            key,
            kind,
            name,
            channel,
            channels: dataset.channels().len(),
            color,
            visible: true,
            labels: false,
            label: None,
            hidden: Arc::new(Vec::new()),
            hidden_total: 0,
            opacity: 1.0,
            material: Material::DEFAULT,
            voxel,
            params,
            track_style,
            frames,
            store: None,
            installed_spots: 0,
            object_coloring: Coloring::new(),
            track_coloring: Coloring::new(),
            classifier: None,
            external: Vec::new(),
            formulas: Vec::new(),
            grouping: Grouping::default(),
            object_coloc: None,
            label_export: None,
            localization: None,
            alignment: Alignment::identity(channel),
            track_bounds: Mutex::new(None),
            revision: Revision::FIRST,
            shape: Revision::FIRST,
            document: Revision::FIRST,
            visibility: Visibility::All,
            seeds: Seeds::points(dataset.frame_count() as usize),
            tracks: None,
            relations: Vec::new(),
            provenance: Provenance::detection(),
            version: grana_object::Algorithm::Detection.version(),
            curation: Arc::new(Curation::default()),
            source: ObjectIdSource::new(),
            replaced: None,
        }
    }

    pub fn id_source(&self) -> ObjectIdSource {
        self.source.clone()
    }

    pub(crate) fn begin_replace(&mut self) -> Result<bool, grana_i18n::Fault> {
        if self.replaced.is_some() {
            return Ok(false);
        }
        let frames = self
            .frames
            .iter()
            .map(FrameSlot::shared)
            .collect::<Result<Vec<_>, grana_i18n::Fault>>()?;
        if frames.iter().all(Option::is_none) {
            return Ok(false);
        }
        self.replaced = Some(Arc::new(frames));
        Ok(true)
    }

    pub(crate) fn end_replace(&mut self) -> bool {
        self.replaced.take().is_some()
    }

    pub(crate) fn replacing(&self) -> bool {
        self.replaced.is_some()
    }

    pub fn id(&self) -> ObjectSetId {
        self.id
    }

    pub fn key(&self) -> &ObjectSetKey {
        &self.key
    }

    pub(crate) fn set_key(&mut self, key: ObjectSetKey) -> bool {
        if self.key == key {
            return false;
        }
        self.key = key;
        self.document = Revision::mint();
        true
    }

    pub fn kind(&self) -> ObjectKind {
        self.kind
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn set_name(&mut self, name: &str) -> bool {
        let name = name.trim();
        assert!(!name.is_empty(), "an object set carries a name");
        if self.name == name {
            return false;
        }
        self.name = name.to_string();
        self.document = Revision::mint();
        true
    }

    pub fn channel(&self) -> usize {
        self.channel
    }

    pub fn measured_channels(&self) -> usize {
        self.channels
    }

    pub fn level(&self) -> usize {
        self.frames
            .iter()
            .find_map(|slot| slot.frame.as_ref().map(crate::frame::Frame::level))
            .unwrap_or(0)
    }

    pub fn voxel(&self) -> Spacing {
        self.voxel
    }

    pub fn sholl_step(&self) -> f32 {
        self.voxel.min_element()
    }

    pub fn provenance(&self) -> &Provenance {
        &self.provenance
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub(crate) fn set_provenance(&mut self, provenance: Provenance) {
        if self.provenance == provenance {
            return;
        }
        self.version = provenance.algorithm().version();
        self.provenance = provenance;
        self.document = Revision::mint();
    }

    pub(crate) fn recipe(&self) -> Recipe {
        Recipe::new(
            self.name.clone(),
            self.channel,
            self.params,
            self.seeds.clone(),
            self.curation.as_ref().clone(),
            self.provenance.clone(),
        )
    }

    pub fn seed_source(&self) -> Option<ObjectSetId> {
        self.seeds.source()
    }

    pub fn surface_seeds(&self) -> &Seeds {
        &self.seeds
    }

    pub(crate) fn redirect_seeds(&mut self, from: ObjectSetId, to: ObjectSetId) -> bool {
        if self.seeds.source() != Some(from) {
            return false;
        }
        self.seeds = Seeds::Source(to);
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_seed_source(&mut self, source: Option<ObjectSetId>, frames: usize) -> bool {
        assert!(
            matches!(
                self.kind,
                ObjectKind::Surfaces | ObjectKind::Cells | ObjectKind::Filaments
            ),
            "only a surface, cell or filament set seeds from another object set"
        );
        let seeds = match source {
            Some(source) => {
                assert_ne!(
                    source, self.id,
                    "an object set seeds from another object set"
                );
                Seeds::Source(source)
            }
            None => Seeds::points(frames),
        };
        if self.seeds == seeds {
            return false;
        }
        self.seeds = seeds;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn forget_copies(&mut self, removed: &[ObjectSetId]) {
        let mut provenance = self.provenance.clone();
        provenance.forget_copied(removed);
        self.set_provenance(provenance);
    }

    pub fn color(&self) -> [f32; 3] {
        self.color
    }

    pub fn set_color(&mut self, color: [f32; 3]) {
        assert!(
            color.iter().all(|value| (0.0..=1.0).contains(value)),
            "an object color is an srgb triple"
        );
        if self.color == color {
            return;
        }
        self.color = color;
        self.document = Revision::mint();
    }

    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    pub fn material(&self) -> Material {
        self.material
    }

    pub fn set_material(&mut self, material: Material) {
        if self.material == material {
            return;
        }
        self.material = material;
        self.document = Revision::mint();
    }
    pub fn set_opacity(&mut self, opacity: f32) {
        let opacity = opacity.clamp(0.0, 1.0);
        if self.opacity == opacity {
            return;
        }
        self.opacity = opacity;
        self.document = Revision::mint();
    }

    pub fn classifier(&self) -> Option<&Classifier> {
        self.classifier.as_ref()
    }

    pub fn external_columns(&self) -> &[crate::ExternalColumn] {
        &self.external
    }

    pub fn formula_columns(&self) -> &[crate::FormulaColumn] {
        &self.formulas
    }

    pub fn grouping(&self) -> &Grouping {
        &self.grouping
    }

    pub fn object_coloc(&self) -> Option<&ObjectColoc> {
        self.object_coloc.as_deref()
    }

    pub(crate) fn shared_object_coloc(&self) -> Option<Arc<ObjectColoc>> {
        self.object_coloc.clone()
    }

    pub fn label_export(&self) -> Option<&LabelExport> {
        self.label_export.as_ref()
    }

    pub fn localization(&self) -> Option<&LocalizationSource> {
        self.localization.as_ref()
    }

    pub(crate) fn set_localization(&mut self, source: LocalizationSource, stamp: Revision) -> bool {
        if self.kind != ObjectKind::Spots {
            return false;
        }
        if self.localization.as_ref() == Some(&source) {
            return false;
        }
        self.localization = Some(source);
        self.shape = stamp;
        self.document = Revision::mint();
        true
    }

    pub fn alignment(&self) -> &Alignment {
        &self.alignment
    }

    pub(crate) fn align(&mut self, alignment: Alignment) -> bool {
        assert_eq!(
            alignment.channel(),
            self.channel,
            "an object set stands in the frame of the channel it was measured in"
        );
        if self.alignment == alignment {
            return false;
        }
        self.alignment = alignment;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_localization_spec(
        &mut self,
        spec: grana_object::LocalizationSpec,
        stamp: Revision,
    ) -> bool {
        let Some(source) = self.localization.as_ref() else {
            return false;
        };
        let next = source.with_spec(spec);
        if self.localization.as_ref() == Some(&next) {
            return false;
        }
        self.localization = Some(next);
        self.shape = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_localization_group_colored(&mut self, group_colored: bool) -> bool {
        let Some(source) = self.localization.as_ref() else {
            return false;
        };
        let next = source.with_group_colored(group_colored);
        if self.localization.as_ref() == Some(&next) {
            return false;
        }
        self.localization = Some(next);
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_localization_projected(&mut self, projected: bool) -> bool {
        let Some(source) = self.localization.as_ref() else {
            return false;
        };
        let next = source.with_projected(projected);
        if self.localization.as_ref() == Some(&next) {
            return false;
        }
        self.localization = Some(next);
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_localization_clustered(&mut self, clustered: bool, stamp: Revision) -> bool {
        let Some(source) = self.localization.as_ref() else {
            return false;
        };
        let next = source.with_clustered(clustered);
        if self.localization.as_ref() == Some(&next) {
            return false;
        }
        self.localization = Some(next);
        self.shape = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_localization_clusters(
        &mut self,
        clusters: grana_object::ClusterSpec,
        stamp: Revision,
    ) -> bool {
        let Some(source) = self.localization.as_ref() else {
            return false;
        };
        let next = source.with_clusters(clusters);
        if self.localization.as_ref() == Some(&next) {
            return false;
        }
        self.localization = Some(next);
        self.shape = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_label_export(&mut self, export: Option<LabelExport>) -> bool {
        if self.label_export == export {
            return false;
        }
        self.label_export = export;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_object_coloc(&mut self, coloc: Option<ObjectColoc>, stamp: Revision) -> bool {
        if self.object_coloc.as_deref() == coloc.as_ref() {
            return false;
        }
        let pair = coloc.as_ref().map(ObjectColoc::pair);
        self.object_coloc = coloc.map(Arc::new);
        match pair {
            Some(pair) => {
                if matches!(
                    self.object_coloring.metric(),
                    Some(ObjectColor::Coloc { pair: held, .. }) if held != pair
                ) {
                    self.object_coloring.set_metric(None);
                }
                if matches!(
                    self.label,
                    Some(ObjectColor::Coloc { pair: held, .. }) if held != pair
                ) {
                    self.label = None;
                }
            }
            None => {
                self.clear_coloc_metrics();
            }
        }
        self.revision = stamp;
        self.document = Revision::mint();
        true
    }

    fn clear_coloc_metrics(&mut self) -> bool {
        let mut cleared = false;
        if matches!(
            self.object_coloring.metric(),
            Some(ObjectColor::Coloc { .. })
        ) {
            self.object_coloring.set_metric(None);
            cleared = true;
        }
        if matches!(self.label, Some(ObjectColor::Coloc { .. })) {
            self.label = None;
            cleared = true;
        }
        cleared
    }

    fn discard_object_coloc(&mut self) -> bool {
        if self.object_coloc.take().is_none() {
            return false;
        }
        self.clear_coloc_metrics();
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_classifier(
        &mut self,
        classifier: Option<Classifier>,
        stamp: Revision,
    ) -> bool {
        if self.classifier == classifier {
            return false;
        }
        self.classifier = classifier;
        if self.classifier.is_none() {
            if self.object_coloring.metric() == Some(ObjectColor::Score) {
                self.object_coloring.set_metric(None);
            }
            if self.label == Some(ObjectColor::Score) {
                self.label = None;
            }
        }
        self.revision = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_external(
        &mut self,
        external: Vec<crate::ExternalColumn>,
        stamp: Revision,
    ) -> bool {
        if self.external == external {
            return false;
        }
        self.external = external;
        let categorical = |index: u32| {
            self.external
                .get(index as usize)
                .is_some_and(crate::ExternalColumn::is_categorical)
        };
        if let Some(ObjectColor::External(index)) = self.object_coloring.metric()
            && !categorical(index)
        {
            self.object_coloring.set_metric(None);
        }
        if let Some(ObjectColor::External(index)) = self.label
            && !categorical(index)
        {
            self.label = None;
        }
        if let Grouping::Category { column } = &self.grouping
            && !self
                .external
                .iter()
                .any(|held| held.key() == column && held.is_categorical())
        {
            self.grouping = Grouping::default();
        }
        self.revision = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_formulas(
        &mut self,
        formulas: Vec<crate::FormulaColumn>,
        stamp: Revision,
    ) -> bool {
        if self.formulas == formulas {
            return false;
        }
        let remap = |metric: ObjectColor| -> Option<ObjectColor> {
            let ObjectColor::Formula(index) = metric else {
                return Some(metric);
            };
            let key = self.formulas.get(index as usize)?.key();
            formulas
                .iter()
                .position(|formula| formula.key() == key)
                .map(|slot| ObjectColor::Formula(slot as u32))
        };
        if let Some(metric) = self.object_coloring.metric()
            && let Some(next) = remap(metric)
            && next != metric
        {
            let mut coloring = self.object_coloring.clone();
            coloring.set_metric(Some(next));
            self.object_coloring = coloring;
        } else if let Some(metric) = self.object_coloring.metric()
            && remap(metric).is_none()
        {
            self.object_coloring.set_metric(None);
        }
        if let Some(metric) = self.label
            && let Some(next) = remap(metric)
            && next != metric
        {
            self.label = Some(next);
        } else if let Some(metric) = self.label
            && remap(metric).is_none()
        {
            self.label = None;
        }
        self.formulas = formulas;
        self.revision = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn set_grouping(&mut self, grouping: Grouping, stamp: Revision) -> bool {
        if self.grouping == grouping {
            return false;
        }
        self.grouping = grouping;
        self.revision = stamp;
        self.document = Revision::mint();
        true
    }

    pub fn object_coloring(&self) -> &Coloring<ObjectColor> {
        &self.object_coloring
    }

    pub fn measurements(&self) -> Vec<Measurement> {
        self.kind.measurements(self.channels)
    }

    pub fn colorable_measurements(&self) -> Vec<Measurement> {
        self.measurements()
            .into_iter()
            .filter(|measurement| measurement.colorable())
            .collect()
    }

    pub fn child_fields(&self) -> Vec<ChildField> {
        let metrics = self
            .kind
            .measurements(self.channels)
            .into_iter()
            .filter_map(ChildMetric::of)
            .collect::<Vec<_>>();
        ChildField::fields(&metrics)
    }

    pub(crate) fn set_object_coloring(&mut self, coloring: Coloring<ObjectColor>) -> bool {
        if self.object_coloring == coloring {
            return false;
        }
        self.object_coloring = coloring;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn color_by_label(&mut self) {
        let mut coloring = self.object_coloring.clone();
        if coloring.set_metric(Some(ObjectColor::Identity)) {
            self.set_object_coloring(coloring);
        }
    }

    pub fn track_coloring(&self) -> &Coloring<TrackColor> {
        &self.track_coloring
    }

    pub fn colorable_track_measurements(&self) -> Vec<TrackMeasurement> {
        TrackMeasurement::ALL
            .into_iter()
            .filter(|measurement| measurement.colorable())
            .collect()
    }

    pub fn set_track_coloring(&mut self, coloring: Coloring<TrackColor>) -> bool {
        match coloring.metric() {
            None => {}
            Some(TrackColor::Measurement(measurement)) => {
                assert!(
                    self.kind.trackable(),
                    "only trackable objects carry track colors"
                );
                assert!(
                    measurement.colorable(),
                    "an identity column does not color tracks"
                );
            }
            Some(TrackColor::Relation {
                target,
                field,
                shift,
                ..
            }) => {
                assert!(
                    self.kind.trackable(),
                    "only trackable objects carry track colors"
                );
                assert!(
                    self.relation(target, shift).is_some(),
                    "the relation colors the tracks of this set"
                );
                assert!(
                    RelationField::CONTINUOUS.contains(&field),
                    "a relation field colors the tracks of this set"
                );
            }
        }
        if self.track_coloring == coloring {
            return false;
        }
        self.track_coloring = coloring;
        self.document = Revision::mint();
        true
    }

    pub fn track_extent(&self) -> Option<Extent> {
        let metric = self.track_coloring.metric()?;
        if let Some(manual) = self.track_coloring.manual() {
            return Some(manual);
        }
        if let Some(cached) = self.cached_track_bounds()
            && cached.revision == self.revision
            && cached.metric == metric
        {
            return cached.extent;
        }
        let extent = self.track_bounds_of(metric);
        *self.lock_track_bounds() = Some(TrackBounds {
            revision: self.revision,
            metric,
            extent,
        });
        extent
    }

    pub fn track_color(&self, track: TrackId) -> [f32; 3] {
        let Some(metric) = self.track_coloring.metric() else {
            return self.color;
        };
        let Some(extent) = self.track_extent() else {
            return self.color;
        };
        let value = self.track_value(track, metric);
        if value.is_finite() {
            self.track_coloring.color(extent, value as f32)
        } else {
            self.color
        }
    }

    fn track_value(&self, track: TrackId, metric: TrackColor) -> f64 {
        let Some(layer) = self.tracks.as_ref() else {
            return f64::NAN;
        };
        let relation = metric
            .relation()
            .and_then(|(target, shift)| self.relation(target, shift));
        metric.value(track, layer.set(), relation)
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn labels(&self) -> bool {
        self.labels
    }

    pub fn label_metric(&self) -> Option<ObjectColor> {
        self.label
    }

    pub fn set_labels(&mut self, labels: bool) {
        if self.labels == labels {
            return;
        }
        self.labels = labels;
        self.document = Revision::mint();
    }

    pub(crate) fn set_label_metric(&mut self, metric: Option<ObjectColor>) -> bool {
        if self.label == metric {
            return false;
        }
        self.label = metric;
        self.document = Revision::mint();
        true
    }

    pub fn hidden_object(&self, time: u32, object: usize) -> bool {
        let Some(hidden) = self.hidden.get(time as usize) else {
            return false;
        };
        self.frames
            .get(time as usize)
            .and_then(|slot| slot.frame.as_ref())
            .and_then(|frame| frame.id_of(object))
            .is_some_and(|id| hidden.contains(id))
    }

    pub fn hidden_count(&self) -> usize {
        self.hidden_total
    }

    pub(crate) fn set_hidden(
        &mut self,
        time: u32,
        ids: &[ObjectId],
        hidden: bool,
        stamp: Revision,
    ) -> Result<bool, grana_i18n::Fault> {
        let changed = self.hide(time, ids, hidden, stamp);
        if changed {
            self.record_hidden(time)?;
        }
        Ok(changed)
    }

    fn hide(&mut self, time: u32, ids: &[ObjectId], hidden: bool, stamp: Revision) -> bool {
        let Some(frame) = self
            .frames
            .get(time as usize)
            .and_then(|slot| slot.frame.as_ref())
        else {
            return false;
        };
        if self.hidden.is_empty() {
            if !hidden {
                return false;
            }
            self.hidden = Arc::new(vec![ObjectIds::empty(); self.frames.len()]);
        }
        let held = self
            .hidden
            .get(time as usize)
            .cloned()
            .unwrap_or_else(ObjectIds::empty);
        let mut next = held.to_vec();
        for id in ids {
            if frame.index_of(*id).is_none() {
                continue;
            }
            match next.binary_search(id) {
                Ok(at) if !hidden => {
                    next.remove(at);
                }
                Ok(_) => {}
                Err(at) if hidden => next.insert(at, *id),
                Err(_) => {}
            }
        }
        if next.len() == held.len() {
            return false;
        }
        let next = ObjectIds::new(next);
        self.hidden_total = self
            .hidden_total
            .saturating_sub(held.len())
            .saturating_add(next.len());
        Arc::make_mut(&mut self.hidden)[time as usize] = next;
        self.shape = stamp;
        self.document = Revision::mint();
        if let Some(slot) = self.frames.get_mut(time as usize) {
            slot.appearance = Revision::mint();
        }
        true
    }

    fn record_hidden(&mut self, time: u32) -> Result<(), grana_i18n::Fault> {
        let Some(frame) = self.frame_shared(time)? else {
            return Ok(());
        };
        let ids = self
            .hidden
            .get(time as usize)
            .cloned()
            .unwrap_or_else(ObjectIds::empty);
        let anchors = frame.anchors();
        let records = ids
            .as_slice()
            .iter()
            .filter_map(|id| frame.index_of(*id))
            .filter_map(|object| anchors.get(object).copied())
            .collect::<Vec<_>>();
        assert_eq!(
            records.len(),
            ids.len(),
            "a hidden object lives in the frame that hides it"
        );
        let counts = self
            .frames
            .iter()
            .map(|slot| slot.objects())
            .collect::<Vec<_>>();
        let curation = Arc::make_mut(&mut self.curation);
        curation.seed(counts.len());
        curation.record_hidden(time, records);
        Ok(())
    }

    pub(crate) fn clear_hidden(&mut self, stamp: Revision) -> bool {
        if self.hidden.is_empty() {
            return false;
        }
        Arc::make_mut(&mut self.hidden).clear();
        self.hidden_total = 0;
        Arc::make_mut(&mut self.curation).clear_hidden();
        self.shape = stamp;
        self.document = Revision::mint();
        self.refresh_appearance();
        true
    }

    fn recount_hidden(&mut self) {
        self.hidden_total = self.hidden.iter().map(ObjectIds::len).sum();
    }

    pub(crate) fn restore_hidden(&mut self, hidden: Arc<Vec<ObjectIds>>) {
        if hidden.is_empty() {
            self.hidden = hidden;
            self.hidden_total = 0;
            return;
        }
        assert_eq!(
            hidden.len(),
            self.frames.len(),
            "the hidden objects cover every frame of the set"
        );
        for (ids, slot) in hidden.iter().zip(&self.frames) {
            let live = match slot.frame.as_ref() {
                Some(frame) => ids
                    .as_slice()
                    .iter()
                    .all(|id| frame.index_of(*id).is_some()),
                None => self.provenance.is_traced(),
            };
            assert!(live, "a hidden object lives in the frame that hides it");
        }
        self.hidden = hidden;
        self.recount_hidden();
        self.refresh_appearance();
    }

    fn refresh_appearance(&mut self) {
        for slot in &mut self.frames {
            slot.appearance = Revision::mint();
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        self.document = Revision::mint();
    }

    pub fn params(&self) -> ObjectParams {
        self.params
    }

    pub fn set_segment_params(&mut self, params: crate::segment::SegmentParams) -> bool {
        let Provenance::Segmented { params: held } = &mut self.provenance else {
            return false;
        };
        if *held == params {
            return false;
        }
        *held = params;
        self.document = Revision::mint();
        true
    }

    pub fn set_params(&mut self, params: ObjectParams) {
        assert_eq!(
            params.kind(),
            self.kind,
            "the parameters match the object kind"
        );
        if self.params == params {
            return;
        }
        self.params = params;
        self.document = Revision::mint();
    }

    pub fn paged(&self) -> bool {
        self.store.is_some()
    }

    pub fn paged_bytes(&self) -> u64 {
        self.store
            .as_ref()
            .map_or(0, |store| store.stats().resident())
    }

    pub fn object_count(&self, time: u32) -> usize {
        self.frames.get(time as usize).map_or(0, FrameSlot::objects)
    }

    pub fn frame_shared(&self, time: u32) -> Result<Option<Arc<ObjectFrame>>, grana_i18n::Fault> {
        match self.frames.get(time as usize) {
            Some(slot) => slot.shared(),
            None => Ok(None),
        }
    }

    pub fn frame_handle(&self, time: u32) -> Option<Frame> {
        self.frames.get(time as usize)?.frame.clone()
    }

    pub fn frame_absent(&self, time: u32) -> bool {
        self.frames
            .get(time as usize)
            .is_some_and(|slot| slot.frame.is_none() && !slot.stamp.is_zero())
    }

    pub fn spot_frame(&self, time: u32) -> Result<Option<Arc<SpotSet>>, grana_i18n::Fault> {
        match self.frames.get(time as usize) {
            Some(slot) => slot.spot_frame(),
            None => Ok(None),
        }
    }

    pub fn source(&self) -> ObjectSource {
        ObjectSource::live(
            self.frame_handles(),
            self.visibility.clone(),
            Arc::clone(&self.hidden),
            self.localization_filter(),
            self.tracks.as_ref().map(TrackLayer::shared_set),
        )
    }

    pub(crate) fn plain_source(&self) -> ObjectSource {
        ObjectSource::plain(self.frame_handles())
    }

    fn frame_handles(&self) -> Vec<Option<Frame>> {
        self.frames
            .iter()
            .map(|slot| slot.frame.clone())
            .collect::<Vec<_>>()
    }

    pub fn frame_stamp(&self, time: u32) -> Option<Revision> {
        self.frames
            .get(time as usize)
            .and_then(|slot| slot.frame.as_ref().map(|_| slot.stamp))
    }

    pub fn frame_geometry(&self, time: u32) -> Option<GeometryId> {
        self.frames
            .get(time as usize)
            .filter(|slot| slot.frame.is_some())
            .map(|slot| slot.geometry)
    }

    pub fn frame_appearance(&self, time: u32) -> Option<Revision> {
        self.frames
            .get(time as usize)
            .filter(|slot| slot.frame.is_some())
            .map(|slot| slot.appearance)
    }

    pub fn frames(
        &self,
    ) -> impl Iterator<Item = Result<(u32, Arc<ObjectFrame>), grana_i18n::Fault>> + '_ {
        self.frames.iter().enumerate().filter_map(|(time, slot)| {
            slot.frame
                .as_ref()
                .map(|frame| frame.shared().map(|shared| (time as u32, shared)))
        })
    }

    pub fn relations(&self) -> &[Relation] {
        &self.relations
    }

    pub fn relation(&self, target: ObjectSetId, shift: i32) -> Option<&Relation> {
        self.relations
            .iter()
            .find(|relation| relation.target() == target && relation.shift() == shift)
    }

    pub(crate) fn add_relation(
        &mut self,
        target: ObjectSetId,
        shift: i32,
        stamp: Revision,
    ) -> bool {
        self.add_relation_with_key(target, shift, crate::relation::key_of(target, shift), stamp)
    }

    pub(crate) fn add_relation_with_key(
        &mut self,
        target: ObjectSetId,
        shift: i32,
        key: String,
        stamp: Revision,
    ) -> bool {
        if self.relation(target, shift).is_some()
            || self.relations.iter().any(|relation| relation.key() == key)
        {
            return false;
        }
        self.relations.push(Relation::new(
            target,
            shift,
            key,
            vec![None; self.frame_count() as usize],
        ));
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn move_relation(
        &mut self,
        target: ObjectSetId,
        from: i32,
        to: i32,
        stamp: Revision,
    ) -> bool {
        if self.relation(target, to).is_some() {
            return false;
        }
        let Some(index) = self
            .relations
            .iter()
            .position(|relation| relation.target() == target && relation.shift() == from)
        else {
            return false;
        };
        let moved = self.relations[index].moved(to);
        self.relations[index] = moved;
        if let Some(ObjectColor::Relation {
            target: current,
            field,
            shift,
        }) = self.object_coloring.metric()
            && current == target
            && shift == from
        {
            self.object_coloring.set_metric(Some(ObjectColor::Relation {
                target,
                field,
                shift: to,
            }));
        }
        if let Some(TrackColor::Relation {
            target: current,
            field,
            aggregate,
            shift,
        }) = self.track_coloring.metric()
            && current == target
            && shift == from
        {
            self.track_coloring.set_metric(Some(TrackColor::Relation {
                target,
                field,
                aggregate,
                shift: to,
            }));
        }
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn remove_relation(
        &mut self,
        target: ObjectSetId,
        shift: i32,
        stamp: Revision,
    ) -> bool {
        let Some(index) = self
            .relations
            .iter()
            .position(|relation| relation.target() == target && relation.shift() == shift)
        else {
            return false;
        };
        self.relations.remove(index);
        if self
            .object_coloring
            .metric()
            .and_then(ObjectColor::relation)
            == Some((target, shift))
        {
            self.object_coloring.set_metric(None);
        }
        if self.track_coloring.metric().and_then(TrackColor::relation) == Some((target, shift)) {
            self.track_coloring.set_metric(None);
        }
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn remove_relations_to(&mut self, target: ObjectSetId, stamp: Revision) -> bool {
        let count = self.relations.len();
        self.relations
            .retain(|relation| relation.target() != target);
        if self.relations.len() == count {
            return false;
        }
        if self.object_coloring.metric().and_then(ObjectColor::target) == Some(target) {
            self.object_coloring.set_metric(None);
        }
        if self.track_coloring.metric().and_then(TrackColor::target) == Some(target) {
            self.track_coloring.set_metric(None);
        }
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn install_relation(
        &mut self,
        target: ObjectSetId,
        shift: i32,
        time: u32,
        frame: RelationFrame,
        stamp: Revision,
    ) {
        let Some(relation) = self
            .relations
            .iter_mut()
            .find(|relation| relation.target() == target && relation.shift() == shift)
        else {
            return;
        };
        if !relation.install(time, frame) {
            return;
        }
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
    }

    pub(crate) fn clear_relations(&mut self, stamp: Revision) {
        if self.relations.is_empty() {
            return;
        }
        self.relations.clear();
        if self
            .object_coloring
            .metric()
            .and_then(ObjectColor::relation)
            .is_some()
        {
            self.object_coloring.set_metric(None);
        }
        if self
            .track_coloring
            .metric()
            .and_then(TrackColor::relation)
            .is_some()
        {
            self.track_coloring.set_metric(None);
        }
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
    }

    pub fn detected(&self) -> usize {
        self.frames
            .iter()
            .filter(|slot| slot.frame.is_some())
            .count()
    }

    pub(crate) fn nucleus_frame(&self, time: u32) -> Option<(ObjectIds, Vec<SurfaceStatistics>)> {
        let frame = self
            .frames
            .get(time as usize)?
            .frame
            .as_ref()?
            .resident_frame()?;
        let ObjectFrame::Surfaces(set) = frame else {
            return None;
        };
        Some((set.ids().clone(), set.objects().to_vec()))
    }

    pub fn frame_count(&self) -> u32 {
        self.frames.len() as u32
    }

    pub fn ids(&self, time: u32) -> ObjectIds {
        self.frames
            .get(time as usize)
            .and_then(|slot| slot.frame.as_ref())
            .map_or_else(ObjectIds::empty, Frame::ids)
    }

    pub(crate) fn id_frames(&self) -> Vec<ObjectIds> {
        (0..self.frames.len())
            .map(|time| self.ids(time as u32))
            .collect()
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    pub fn shape(&self) -> Revision {
        self.shape
    }

    pub fn visibility(&self) -> &Visibility {
        &self.visibility
    }

    pub fn document(&self) -> Revision {
        self.document
    }

    pub(crate) fn state(&self) -> SetState {
        SetState::new(SetStateParts {
            id: self.id.raw(),
            key: self.key.clone(),
            kind: self.kind,
            name: self.name.clone(),
            channel: self.channel,
            color: self.color,
            visible: self.visible,
            labels: self.labels,
            label: self.label,
            hidden: Arc::clone(&self.hidden),
            opacity: self.opacity,
            material: self.material,
            params: self.params,
            track_style: self.track_style,
            tracks: self.tracks.as_ref().map(TrackLayer::shared_set),
            object_color: self.object_coloring.state(),
            track_color: self.track_coloring.state(),
            classifier: self.classifier.as_ref().map(Classifier::state),
            external: self.external.clone(),
            formulas: self.formulas.clone(),
            grouping: self.grouping.clone(),
            object_coloc: self.object_coloc.clone(),
            label_export: self.label_export.clone(),
            localization: self.localization.clone(),
            alignment: self.alignment.clone(),
            seeds: self.seeds.clone(),
            frames: self
                .frames
                .iter()
                .map(|slot| {
                    if self.provenance.is_traced() {
                        None
                    } else {
                        slot.frame.clone()
                    }
                })
                .collect(),
            relations: self
                .relations
                .iter()
                .map(|relation| {
                    RelationState::new(
                        relation.target().raw(),
                        relation.shift(),
                        relation.key().to_string(),
                        relation.shared_frames().to_vec(),
                    )
                })
                .collect(),
            visibility: self.visibility.clone(),
            provenance: self.provenance.clone(),
            version: self.version,
            curation: Arc::clone(&self.curation),
            document: self.document,
        })
    }

    pub(crate) fn restore(
        state: SetState,
        dataset: &Dataset,
        stamps: &mut Revisions,
    ) -> Result<Self, grana_i18n::Fault> {
        let SetStateParts {
            id,
            key,
            kind,
            name,
            channel,
            color,
            visible,
            labels,
            label,
            hidden,
            opacity,
            material,
            params,
            track_style,
            tracks,
            object_color,
            track_color,
            classifier,
            external,
            formulas,
            grouping,
            object_coloc,
            label_export,
            localization,
            alignment,
            seeds,
            frames,
            relations,
            visibility,
            provenance,
            version,
            curation,
            document,
        } = state.into_parts();
        assert_eq!(
            params.kind(),
            kind,
            "an object set state names parameters of its own kind"
        );
        assert_eq!(
            kind.trackable(),
            track_style.is_some(),
            "only trackable object sets carry track parameters"
        );
        assert!(
            tracks.is_none() || track_style.is_some(),
            "a restored track layer carries track parameters"
        );
        let frame_count = frames.len();
        let mut set = Self {
            id: ObjectSetId::new(id),
            key,
            kind,
            name,
            channel,
            channels: dataset.channels().len(),
            color,
            visible,
            labels,
            label,
            hidden: Arc::new(Vec::new()),
            hidden_total: 0,
            opacity,
            material,
            voxel: dataset.spacing(),
            params,
            track_style,
            frames: (0..frame_count).map(|_| FrameSlot::new()).collect(),
            store: None,
            installed_spots: 0,
            object_coloring: Coloring::new(),
            track_coloring: Coloring::new(),
            classifier: classifier
                .map(Classifier::restore)
                .transpose()
                .expect("a restored classifier keeps its coefficients"),
            external,
            formulas,
            grouping,
            object_coloc: None,
            label_export,
            localization,
            alignment,
            track_bounds: Mutex::new(None),
            revision: stamps.mint(),
            shape: stamps.mint(),
            document: Revision::FIRST,
            visibility: Visibility::All,
            seeds: Seeds::points(frame_count),
            tracks: None,
            relations: Vec::new(),
            provenance,
            version,
            curation,
            source: ObjectIdSource::new(),
            replaced: None,
        };
        match &seeds {
            Seeds::Points(frames) => {
                assert_eq!(
                    frames.len(),
                    frame_count,
                    "an object set state covers the seeds of every frame"
                );
                assert!(
                    frames
                        .iter()
                        .flatten()
                        .all(|seed| seed.iter().all(|value| value.is_finite())),
                    "a restored seed point is finite"
                );
                assert!(
                    kind == ObjectKind::Surfaces
                        || kind == ObjectKind::Filaments
                        || frames.iter().all(Vec::is_empty),
                    "only a surface or filament set carries seed points"
                );
            }
            Seeds::Source(source) => {
                assert!(
                    matches!(
                        kind,
                        ObjectKind::Surfaces | ObjectKind::Cells | ObjectKind::Filaments
                    ),
                    "only a surface, cell or filament set seeds from another object set"
                );
                assert!(
                    source.raw() > 0 && *source != ObjectSetId::new(id),
                    "a restored surface seeds from another object set"
                );
            }
        }
        set.seeds = seeds;
        assert_eq!(
            set.frames.len(),
            dataset.frame_count() as usize,
            "an object set state covers every frame of the dataset"
        );
        for (time, frame) in frames.into_iter().enumerate() {
            if let Some(frame) = frame {
                set.install_frame(time as u32, frame, stamps.mint());
            }
        }
        for slot in &set.frames {
            if let Some(frame) = &slot.frame {
                set.source.observe(&frame.ids());
            }
        }
        set.settle_pages()?;
        let curation = Arc::make_mut(&mut set.curation);
        for (time, frame) in set.frames.iter().enumerate() {
            curation.set_applied(time as u32, frame.stamp);
        }
        if let Some(coloc) = object_coloc {
            assert_eq!(
                coloc.frames().len(),
                frame_count,
                "an object colocalization state covers every frame of its set"
            );
            assert!(
                coloc
                    .frames()
                    .iter()
                    .zip(&set.frames)
                    .all(|(values, slot)| values.len() == slot.objects()),
                "an object colocalization state measures every object of its set"
            );
            set.object_coloc = Some(coloc);
        }
        set.restore_hidden(hidden);
        if let Some(channels) = set
            .frames
            .iter()
            .find_map(|slot| slot.frame.as_ref().map(Frame::intensity_channels))
        {
            assert!(
                channels <= dataset.channels().len(),
                "a restored object set measures the channels of the dataset"
            );
            set.channels = channels;
        }
        for relation in relations {
            let (raw, shift, key, frames) = relation.into_parts();
            let target = ObjectSetId::new(raw);
            assert_eq!(
                frames.len(),
                frame_count,
                "a restored relation covers every frame of its set"
            );
            assert!(
                set.relation(target, shift).is_none(),
                "a restored relation measures one offset of its target"
            );
            set.relations
                .push(Relation::new(target, shift, key, frames));
        }
        if let Some(tracks) = tracks {
            let thickness = set
                .track_style
                .expect("a restored track layer carries track parameters")
                .thickness();
            set.tracks = Some(TrackLayer::shared(tracks, thickness, stamps.mint()));
        }
        set.set_visibility(visibility, stamps.mint());
        set.restore_coloring(object_color, track_color);
        set.document = document;
        Ok(set)
    }

    fn restore_coloring(&mut self, object: ColorState<ObjectColor>, track: ColorState<TrackColor>) {
        let object = Coloring::restore(object);
        self.object_coloring = object;
        let track = Coloring::restore(track);
        if let Some(metric) = track.metric() {
            assert!(
                self.kind.trackable(),
                "only trackable objects carry track colors"
            );
            match metric {
                TrackColor::Measurement(measurement) => {
                    assert!(
                        measurement.colorable(),
                        "a restored measurement colors tracks"
                    );
                }
                TrackColor::Relation {
                    target,
                    field,
                    shift,
                    ..
                } => {
                    assert!(
                        self.relation(target, shift).is_some(),
                        "a restored track color names a relation of its set"
                    );
                    assert!(
                        RelationField::CONTINUOUS.contains(&field),
                        "a restored track color names a relation field"
                    );
                }
            }
        }
        self.track_coloring = track;
    }

    pub fn set_visibility(&mut self, visibility: Visibility, stamp: Revision) {
        if self.visibility == visibility {
            return;
        }
        match &visibility {
            Visibility::All | Visibility::Objects(_) => {}
            Visibility::Tracks(ids) => {
                assert!(
                    self.tracks.as_ref().is_some_and(|layer| ids
                        .as_slice()
                        .iter()
                        .all(|id| layer.set().contains(*id))),
                    "the visibility names the tracks of its set"
                );
            }
            Visibility::Molecules { mask, rows } => {
                assert_eq!(
                    mask.rows(),
                    rows.len(),
                    "the visibility covers every molecule"
                );
            }
        }
        self.visibility = visibility;
        self.shape = stamp;
        self.document = Revision::mint();
    }

    pub fn filtered(&self) -> bool {
        self.restricted() || self.localization_filter().active()
    }

    pub fn restricted(&self) -> bool {
        !matches!(self.visibility, Visibility::All) || self.hidden_count() > 0
    }

    pub(crate) fn localization_filter(&self) -> grana_object::LocalizationFilter {
        self.localization
            .as_ref()
            .map_or(grana_object::LocalizationFilter::NONE, |source| {
                source.spec().filter()
            })
    }

    pub fn filtered_object(&self, time: u32, object: usize) -> Result<bool, grana_i18n::Fault> {
        match &self.visibility {
            Visibility::All => Ok(true),
            Visibility::Objects(ids) => Ok(self
                .frames
                .get(time as usize)
                .and_then(|slot| slot.frame.as_ref())
                .and_then(|frame| frame.id_of(object))
                .is_some_and(|id| ids.contains(id))),
            Visibility::Tracks(ids) => Ok(self
                .frames
                .get(time as usize)
                .and_then(|slot| slot.frame.as_ref())
                .and_then(|frame| frame.id_of(object))
                .and_then(|id| self.track_at(time, id))
                .is_some_and(|track| ids.contains(track))),
            Visibility::Molecules { mask, rows } => {
                let spots = match self.frames.get(time as usize) {
                    Some(slot) => slot.spot_frame()?,
                    None => None,
                };
                Ok(spots
                    .and_then(|spots| spots.spots().get(object).and_then(|spot| spot.group()))
                    .and_then(|group| rows.get(&group).copied())
                    .is_some_and(|row| mask.contains(row as usize)))
            }
        }
    }

    pub fn visible_object(&self, time: u32, object: usize) -> Result<bool, grana_i18n::Fault> {
        Ok(self.filtered_object(time, object)?
            && !self.hidden_object(time, object)
            && self.localized_object(time, object)?)
    }

    fn localized_object(&self, time: u32, object: usize) -> Result<bool, grana_i18n::Fault> {
        let filter = self.localization_filter();
        if !filter.active() {
            return Ok(true);
        }
        let spots = match self.frames.get(time as usize) {
            Some(slot) => slot.spot_frame()?,
            None => None,
        };
        Ok(match spots {
            Some(set) => set
                .spots()
                .get(object)
                .is_none_or(|spot| filter.keeps(spot.quality(), spot.sigma())),
            None => true,
        })
    }

    pub fn visible_track(&self, track: TrackId) -> bool {
        match &self.visibility {
            Visibility::Tracks(ids) => ids.contains(track),
            Visibility::All | Visibility::Objects(_) | Visibility::Molecules { .. } => true,
        }
    }

    pub fn seeds(&self, time: u32) -> &[[f32; 3]] {
        self.seeds.frame(time)
    }

    fn manual_seeds(&mut self) -> Option<&mut Vec<Vec<[f32; 3]>>> {
        match &mut self.seeds {
            Seeds::Points(frames) => Some(frames),
            Seeds::Source(_) => None,
        }
    }

    pub(crate) fn add_seed(&mut self, time: u32, position: [f32; 3], stamp: Revision) -> bool {
        if self.kind != ObjectKind::Surfaces && self.kind != ObjectKind::Filaments {
            return false;
        }
        assert!(
            position.iter().all(|value| value.is_finite()),
            "a seed point is finite"
        );
        let Some(frames) = self.manual_seeds() else {
            return false;
        };
        let Some(seeds) = frames.get_mut(time as usize) else {
            return false;
        };
        seeds.push(position);
        self.revision = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn remove_seed(&mut self, time: u32, index: usize, stamp: Revision) -> bool {
        let Some(frames) = self.manual_seeds() else {
            return false;
        };
        let Some(seeds) = frames.get_mut(time as usize) else {
            return false;
        };
        if index >= seeds.len() {
            return false;
        }
        seeds.remove(index);
        self.revision = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn clear_seeds(&mut self, time: u32, stamp: Revision) -> bool {
        let Some(frames) = self.manual_seeds() else {
            return false;
        };
        let Some(seeds) = frames.get_mut(time as usize) else {
            return false;
        };
        if seeds.is_empty() {
            return false;
        }
        seeds.clear();
        self.revision = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn manual_seed_frames(&self) -> Option<&[Vec<[f32; 3]>]> {
        self.seeds.manual()
    }

    pub(crate) fn set_seed_frames(&mut self, seeds: Vec<Vec<[f32; 3]>>, stamp: Revision) -> bool {
        assert_eq!(
            seeds.len(),
            self.frames.len(),
            "the seed points cover every frame of the set"
        );
        assert!(
            self.kind == ObjectKind::Surfaces
                || self.kind == ObjectKind::Filaments
                || seeds.iter().all(Vec::is_empty),
            "only a surface or filament set carries seed points"
        );
        assert!(
            seeds
                .iter()
                .flatten()
                .all(|seed| seed.iter().all(|value| value.is_finite())),
            "a seed point is finite"
        );
        if self.seeds == Seeds::Points(seeds.clone()) {
            return false;
        }
        self.seeds = Seeds::Points(seeds);
        self.revision = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn retain_objects(
        &mut self,
        plan: &[(u32, Vec<bool>)],
        stamp: Revision,
    ) -> Result<usize, grana_i18n::Fault> {
        enum Retained {
            Loaded(Box<Option<ObjectFrame>>, Arc<ObjectFrame>),
            Spilled(Frame, ObjectIds, Vec<grana_object::ObjectAnchor>),
        }
        let mut pruned: Vec<(u32, &Vec<bool>, Retained)> = Vec::with_capacity(plan.len());
        for (time, keep) in plan {
            let Some(slot) = self.frames.get(*time as usize) else {
                return Err(grana_i18n::Fault::DeleteFrameMissing { time: *time });
            };
            if matches!(slot.frame, Some(Frame::Paged { .. })) {
                let frame = slot.frame.as_ref().expect("a paged spot frame exists");
                if keep.len() != frame.objects() {
                    return Err(grana_i18n::Fault::KeepCountMismatch {
                        time: *time,
                        held: frame.objects(),
                        named: keep.len(),
                    });
                }
                if keep.iter().all(|kept| *kept) {
                    continue;
                }
                let (retained, anchors) =
                    frame
                        .retain_spots(keep)
                        .map_err(|error| grana_i18n::Fault::ObjectRetain {
                            time: *time,
                            detail: error.to_string(),
                        })?;
                pruned.push((
                    *time,
                    keep,
                    Retained::Spilled(retained, frame.ids(), anchors),
                ));
                continue;
            }
            let Some(frame) = slot.shared()? else {
                return Err(grana_i18n::Fault::DeleteFrameMissing { time: *time });
            };
            if keep.len() != frame.object_count() {
                return Err(grana_i18n::Fault::KeepCountMismatch {
                    time: *time,
                    held: frame.object_count(),
                    named: keep.len(),
                });
            }
            if keep.iter().all(|kept| *kept) {
                continue;
            }
            let retained = frame
                .retain(keep)
                .map_err(|error| grana_i18n::Fault::ObjectRetain {
                    time: *time,
                    detail: error.to_string(),
                })?;
            pruned.push((*time, keep, Retained::Loaded(Box::new(retained), frame)));
        }
        if pruned.is_empty() {
            return Ok(0);
        }
        if !self.curation.is_empty() {
            self.apply_curation(stamp)?;
        }
        {
            let curation = Arc::make_mut(&mut self.curation);
            curation.seed(self.frames.len());
            for (time, keep, retained) in &pruned {
                match retained {
                    Retained::Loaded(_, frame) => {
                        curation.record(*time, keep, &frame.anchors());
                    }
                    Retained::Spilled(_, _, anchors) => {
                        curation.record(*time, keep, anchors);
                    }
                }
            }
        }
        let mut removed = 0usize;
        let mut installs = Vec::with_capacity(pruned.len());
        for (time, keep, retained) in pruned {
            let (ids, kept, placed) = match retained {
                Retained::Loaded(retained, frame) => {
                    let retained = *retained;
                    let ids = removed_ids(&frame, keep);
                    removed += ids.len();
                    let kept = retained
                        .as_ref()
                        .map_or_else(ObjectIds::empty, |retained| retained.ids().clone());
                    let placed = match retained {
                        Some(retained) if !retained.is_empty() => {
                            Some(self.manage(Arc::new(retained))?)
                        }
                        _ => None,
                    };
                    (ids, kept, placed)
                }
                Retained::Spilled(frame, old_ids, _) => {
                    let ids = old_ids
                        .as_slice()
                        .iter()
                        .copied()
                        .zip(keep.iter())
                        .filter(|(_, kept)| !**kept)
                        .map(|(id, _)| id)
                        .collect::<Vec<_>>();
                    removed += ids.len();
                    let kept = frame.ids();
                    let placed = (frame.objects() > 0).then_some(frame);
                    (ids, kept, placed)
                }
            };
            installs.push((time, placed, kept, ids));
        }
        for (time, placed, kept, ids) in installs {
            self.install_retained(time, placed, &kept, &ids, stamp);
        }
        Ok(removed)
    }

    pub fn curation(&self) -> &Curation {
        &self.curation
    }

    pub(crate) fn set_curation(&mut self, curation: Curation) -> bool {
        if self.curation.as_ref() == &curation {
            return false;
        }
        self.curation = Arc::new(curation);
        self.document = Revision::mint();
        true
    }

    pub(crate) fn apply_curation(&mut self, stamp: Revision) -> Result<usize, grana_i18n::Fault> {
        let mut keeps = Vec::new();
        let mut pending = 0;
        for time in 0..self.frames.len() {
            let slot = &self.frames[time];
            if self.curation.applied(time as u32) == slot.stamp {
                continue;
            }
            let anchors = match slot.shared()? {
                Some(frame) => frame.anchors(),
                None => Vec::new(),
            };
            if let Some(kept) = self.curation.keep(time as u32, &anchors, self.voxel) {
                pending += kept.pending;
                if kept.keep.iter().any(|kept| !kept) {
                    keeps.push((time as u32, kept.keep));
                }
            }
        }
        let mut pruned = Vec::with_capacity(keeps.len());
        for (time, keep) in keeps {
            let Some(frame) = self.frames[time as usize].shared()? else {
                continue;
            };
            let retained = frame
                .retain(&keep)
                .map_err(|error| grana_i18n::Fault::EditRetain {
                    time,
                    detail: error.to_string(),
                })?;
            let ids = removed_ids(&frame, &keep);
            pruned.push((time, ids, retained));
        }
        let mut applied = 0usize;
        let mut installs = Vec::with_capacity(pruned.len());
        for (time, ids, retained) in pruned {
            applied += ids.len();
            let kept = retained
                .as_ref()
                .map_or_else(ObjectIds::empty, |retained| retained.ids().clone());
            let placed = match retained {
                Some(retained) if !retained.is_empty() => Some(self.manage(Arc::new(retained))?),
                _ => None,
            };
            installs.push((time, placed, kept, ids));
        }
        for (time, placed, kept, ids) in installs {
            self.install_retained(time, placed, &kept, &ids, stamp);
        }
        let curation = Arc::make_mut(&mut self.curation);
        for (time, frame) in self.frames.iter().enumerate() {
            curation.set_applied(time as u32, frame.stamp);
        }
        self.reapply_hidden(stamp)?;
        Arc::make_mut(&mut self.curation).set_pending(pending);
        Ok(applied)
    }

    pub(crate) fn reapply_hidden(&mut self, stamp: Revision) -> Result<usize, grana_i18n::Fault> {
        let mut hidden = 0;
        for time in 0..self.frames.len() {
            let Some(frame) = self.frame_shared(time as u32)? else {
                continue;
            };
            let targets = self
                .curation
                .hidden_targets(time as u32, &frame.anchors(), self.voxel);
            let ids = targets
                .into_iter()
                .filter_map(|object| frame.id_of(object))
                .collect::<Vec<_>>();
            if ids.is_empty() {
                continue;
            }
            hidden += ids.len();
            self.hide(time as u32, &ids, true, stamp);
        }
        Ok(hidden)
    }

    pub(crate) fn apply_edits(&mut self, stamp: Revision) -> Result<usize, grana_i18n::Fault> {
        if self.curation.edits().is_empty() {
            return Ok(0);
        }
        if self.tracks.is_none() {
            let dropped = Arc::make_mut(&mut self.curation).forget_edits();
            self.document = Revision::mint();
            return Ok(dropped);
        }
        let Some(thickness) = self.track_thickness() else {
            return Ok(0);
        };
        let edits = self.curation.edits().to_vec();
        let mut applied = 0usize;
        let mut dropped = Vec::new();
        for (index, edit) in edits.into_iter().enumerate() {
            let Some(edit) = self.resolve_edit(edit)? else {
                dropped.push(index);
                continue;
            };
            let Some(layer) = self.tracks.as_mut() else {
                break;
            };
            let done = match edit {
                TrackEdit::Cut(node) => layer.cut(node.time(), node.id(), thickness, stamp),
                TrackEdit::Join { source, target } => layer.join(
                    (source.time(), source.id()),
                    (target.time(), target.id()),
                    thickness,
                    stamp,
                ),
                TrackEdit::Divide {
                    parent,
                    first,
                    second,
                } => layer.divide(
                    (parent.time(), parent.id()),
                    (first.time(), first.id()),
                    (second.time(), second.id()),
                    thickness,
                    stamp,
                ),
                TrackEdit::Merge {
                    first,
                    second,
                    child,
                } => layer.merge(
                    (first.time(), first.id()),
                    (second.time(), second.id()),
                    (child.time(), child.id()),
                    thickness,
                    stamp,
                ),
                TrackEdit::Reparent { child, parent } => layer.reparent(
                    (child.time(), child.id()),
                    (parent.time(), parent.id()),
                    thickness,
                    stamp,
                ),
                TrackEdit::Detach { child } => {
                    layer.detach((child.time(), child.id()), thickness, stamp)
                }
            };
            if done {
                applied += 1;
            } else {
                dropped.push(index);
            }
        }
        if !dropped.is_empty() {
            let curation = Arc::make_mut(&mut self.curation);
            for index in dropped.into_iter().rev() {
                curation.remove_edit(index);
            }
        }
        if applied > 0 || self.curation.dropped() > 0 {
            self.shape = stamp;
            self.document = Revision::mint();
        }
        Ok(applied)
    }

    fn resolve_edit(&self, edit: TrackEdit) -> Result<Option<TrackEdit>, grana_i18n::Fault> {
        let resolve = |node: TrackAnchor| -> Result<Option<TrackAnchor>, grana_i18n::Fault> {
            let frame = match self.frames.get(node.time() as usize) {
                Some(slot) => slot.shared()?,
                None => None,
            };
            let Some(frame) = frame else {
                return Ok(None);
            };
            let id = match frame.index_of(node.id()) {
                Some(_) => node.id(),
                None => {
                    let Some(at) = match_anchor(&frame.anchors(), node.position(), self.voxel)
                    else {
                        return Ok(None);
                    };
                    let Some(id) = frame.id_of(at) else {
                        return Ok(None);
                    };
                    id
                }
            };
            Ok(Some(TrackAnchor::new(node.time(), id, node.position())))
        };
        Ok(match edit {
            TrackEdit::Cut(node) => resolve(node)?.map(TrackEdit::Cut),
            TrackEdit::Join { source, target } => {
                let source = resolve(source)?;
                let target = resolve(target)?;
                match (source, target) {
                    (Some(source), Some(target)) => Some(TrackEdit::Join { source, target }),
                    _ => None,
                }
            }
            TrackEdit::Divide {
                parent,
                first,
                second,
            } => {
                let parent = resolve(parent)?;
                let first = resolve(first)?;
                let second = resolve(second)?;
                match (parent, first, second) {
                    (Some(parent), Some(first), Some(second)) => Some(TrackEdit::Divide {
                        parent,
                        first,
                        second,
                    }),
                    _ => None,
                }
            }
            TrackEdit::Merge {
                first,
                second,
                child,
            } => {
                let first = resolve(first)?;
                let second = resolve(second)?;
                let child = resolve(child)?;
                match (first, second, child) {
                    (Some(first), Some(second), Some(child)) => Some(TrackEdit::Merge {
                        first,
                        second,
                        child,
                    }),
                    _ => None,
                }
            }
            TrackEdit::Reparent { child, parent } => {
                let child = resolve(child)?;
                let parent = resolve(parent)?;
                match (child, parent) {
                    (Some(child), Some(parent)) => Some(TrackEdit::Reparent { child, parent }),
                    _ => None,
                }
            }
            TrackEdit::Detach { child } => resolve(child)?.map(|child| TrackEdit::Detach { child }),
        })
    }

    pub(crate) fn edit_track(&mut self, edit: TrackEdit, stamp: Revision) -> bool {
        let Some(thickness) = self.track_thickness() else {
            return false;
        };
        let Some(layer) = self.tracks.as_mut() else {
            return false;
        };
        let done = match edit {
            TrackEdit::Cut(node) => layer.cut(node.time(), node.id(), thickness, stamp),
            TrackEdit::Join { source, target } => layer.join(
                (source.time(), source.id()),
                (target.time(), target.id()),
                thickness,
                stamp,
            ),
            TrackEdit::Divide {
                parent,
                first,
                second,
            } => layer.divide(
                (parent.time(), parent.id()),
                (first.time(), first.id()),
                (second.time(), second.id()),
                thickness,
                stamp,
            ),
            TrackEdit::Merge {
                first,
                second,
                child,
            } => layer.merge(
                (first.time(), first.id()),
                (second.time(), second.id()),
                (child.time(), child.id()),
                thickness,
                stamp,
            ),
            TrackEdit::Reparent { child, parent } => layer.reparent(
                (child.time(), child.id()),
                (parent.time(), parent.id()),
                thickness,
                stamp,
            ),
            TrackEdit::Detach { child } => {
                layer.detach((child.time(), child.id()), thickness, stamp)
            }
        };
        if !done {
            return false;
        }
        let curation = Arc::make_mut(&mut self.curation);
        curation.seed(self.frames.len());
        curation.record_edit(edit);
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
        self.retain_track_visibility();
        true
    }

    fn install_retained(
        &mut self,
        time: u32,
        placed: Option<Frame>,
        kept: &ObjectIds,
        removed: &[ObjectId],
        stamp: Revision,
    ) {
        self.discard_object_coloc();
        let pruned_tracks = self
            .tracks
            .as_ref()
            .map(|layer| layer.set().without_objects(time, removed));
        let slot = self
            .frames
            .get_mut(time as usize)
            .expect("the pruned object lies inside the time series");
        slot.stamp = stamp;
        slot.geometry = GeometryId::mint();
        slot.appearance = Revision::mint();
        slot.frame = placed;
        self.hide_retained(time, kept);
        if let Some((thickness, pruned)) = self.track_thickness().zip(pruned_tracks.flatten()) {
            self.tracks = (!pruned.is_empty()).then(|| TrackLayer::new(pruned, thickness, stamp));
        }
        let id = self.id;
        for relation in &mut self.relations {
            relation.invalidate(time);
            if relation.target() == id
                && let Some(source) = relation.source_of(time)
            {
                relation.invalidate(source);
            }
        }
        self.revision = stamp;
        self.shape = stamp;
        if !self.provenance.is_traced() {
            self.document = Revision::mint();
        }
        self.reset_object_visibility();
    }

    fn hide_retained(&mut self, time: u32, kept: &ObjectIds) {
        let hidden = Arc::make_mut(&mut self.hidden);
        if let Some(held) = hidden.get_mut(time as usize) {
            *held = ObjectIds::new(
                held.as_slice()
                    .iter()
                    .copied()
                    .filter(|id| kept.contains(*id))
                    .collect::<Vec<_>>(),
            );
        }
        self.recount_hidden();
    }

    pub(crate) fn spined(
        &self,
        id: ObjectSetId,
        key: ObjectSetKey,
        name: String,
        color: [f32; 3],
        provenance: Provenance,
    ) -> Self {
        let mut object_coloring = Coloring::new();
        object_coloring.set_metric(Some(ObjectColor::Measurement(Measurement::SpineType)));
        Self {
            id,
            key,
            kind: ObjectKind::Spines,
            name,
            channel: self.channel,
            channels: self.channels,
            color,
            visible: self.visible,
            labels: self.labels,
            label: None,
            hidden: Arc::new(Vec::new()),
            hidden_total: 0,
            opacity: self.opacity,
            material: self.material,
            voxel: self.voxel,
            params: ObjectParams::Spines(SpineParams),
            track_style: None,
            frames: (0..self.frames.len()).map(|_| FrameSlot::new()).collect(),
            store: None,
            installed_spots: 0,
            object_coloring,
            track_coloring: Coloring::new(),
            classifier: None,
            external: Vec::new(),
            formulas: Vec::new(),
            grouping: Grouping::default(),
            object_coloc: None,
            label_export: None,
            localization: None,
            alignment: Alignment::identity(self.channel),
            track_bounds: Mutex::new(None),
            revision: Revision::FIRST,
            shape: Revision::FIRST,
            document: Revision::FIRST,
            visibility: Visibility::All,
            seeds: Seeds::points(self.frames.len()),
            tracks: None,
            relations: Vec::new(),
            version: provenance.algorithm().version(),
            provenance,
            curation: Arc::new(Curation::default()),
            source: ObjectIdSource::new(),
            replaced: None,
        }
    }

    pub(crate) fn duplicate(
        &self,
        id: ObjectSetId,
        key: ObjectSetKey,
        name: String,
        color: [f32; 3],
        provenance: Provenance,
    ) -> Result<Self, grana_i18n::Fault> {
        let relations = self
            .relations
            .iter()
            .map(|relation| {
                Relation::new(
                    relation.target(),
                    relation.shift(),
                    relation.key().to_string(),
                    vec![None; self.frames.len()],
                )
            })
            .collect::<Vec<_>>();
        let mut object_coloring = self.object_coloring.clone();
        if matches!(object_coloring.metric(), Some(ObjectColor::Coloc { .. })) {
            object_coloring.set_metric(None);
        }
        let label = self
            .label
            .filter(|metric| !matches!(metric, ObjectColor::Coloc { .. }));
        let mut duplicate = Self {
            id,
            key,
            kind: self.kind,
            name,
            channel: self.channel,
            channels: self.channels,
            color,
            visible: self.visible,
            labels: self.labels,
            label,
            hidden: Arc::clone(&self.hidden),
            hidden_total: self.hidden_total,
            opacity: self.opacity,
            material: self.material,
            voxel: self.voxel,
            params: self.params,
            track_style: self.track_style,
            frames: self
                .frames
                .iter()
                .map(|slot| FrameSlot {
                    stamp: Revision::ZERO,
                    geometry: slot.geometry,
                    appearance: slot.appearance,
                    frame: slot.frame.clone(),
                })
                .collect(),
            store: self.store.clone(),
            installed_spots: self.installed_spots,
            object_coloring,
            track_coloring: self.track_coloring.clone(),
            classifier: self.classifier.clone(),
            external: self.external.clone(),
            formulas: self.formulas.clone(),
            grouping: self.grouping.clone(),
            object_coloc: None,
            label_export: None,
            localization: self.localization.clone(),
            alignment: self.alignment.clone(),
            track_bounds: Mutex::new(None),
            revision: Revision::FIRST,
            shape: Revision::FIRST,
            document: Revision::FIRST,
            visibility: Visibility::All,
            seeds: self.seeds.clone(),
            tracks: None,
            relations,
            version: provenance.algorithm().version(),
            provenance,
            curation: Arc::new(Curation::default()),
            source: ObjectIdSource::new(),
            replaced: None,
        };
        for slot in &duplicate.frames {
            if let Some(frame) = slot.frame.as_ref() {
                duplicate.source.observe(&frame.ids());
            }
        }
        if duplicate.hidden.iter().any(|hidden| !hidden.is_empty()) {
            for time in 0..duplicate.frames.len() {
                duplicate.record_hidden(time as u32)?;
            }
        }
        Ok(duplicate)
    }

    pub(crate) fn merged(&self, other: &Self, stamp: Revision) -> Result<Self, grana_i18n::Fault> {
        assert_eq!(self.kind, other.kind, "a merge combines one object kind");
        assert_eq!(
            self.channels, other.channels,
            "a merge measures one set of channels"
        );
        if self.frames.len() != other.frames.len() {
            return Err(grana_i18n::Fault::SetFramesMismatch {
                name: other.name.clone(),
            });
        }
        if self.alignment != other.alignment {
            return Err(grana_i18n::Fault::SetAlignmentMismatch {
                name: other.name.clone(),
            });
        }
        let mut renumber = HashMap::new();
        let mut absorbed_frames = Vec::with_capacity(other.frames.len());
        for slot in &other.frames {
            let Some(frame) = slot.frame.as_ref().map(Frame::shared).transpose()? else {
                absorbed_frames.push(None);
                continue;
            };
            let ids = self.source.commit(frame.object_count());
            for (held, next) in frame.ids().as_slice().iter().zip(ids.as_slice()) {
                renumber.insert(*held, *next);
            }
            absorbed_frames.push(Some(Arc::new(frame.reidentified(ids))));
        }
        let mut frames = Vec::with_capacity(self.frames.len());
        for ((left, right), absorbed) in self.frames.iter().zip(&other.frames).zip(absorbed_frames)
        {
            let shared = left.frame.as_ref().map(Frame::shared).transpose()?;
            let frame = match (shared, absorbed) {
                (Some(carried), Some(absorbed)) => {
                    if carried.level() != absorbed.level() {
                        return Err(grana_i18n::Fault::SetResolutionMismatch {
                            name: other.name.clone(),
                        });
                    }
                    Some(Frame::resident(Arc::new(carried.merge(&absorbed)?)))
                }
                (Some(_), None) => left.frame.clone(),
                (None, Some(absorbed)) => Some(Frame::resident(absorbed)),
                (None, None) => None,
            };
            let _ = right;
            frames.push(FrameSlot {
                stamp,
                geometry: GeometryId::mint(),
                appearance: Revision::mint(),
                frame,
            });
        }
        let absorbed_hidden = other
            .hidden
            .iter()
            .map(|hidden| {
                ObjectIds::new(
                    hidden
                        .as_slice()
                        .iter()
                        .map(|id| {
                            renumber.get(id).copied().unwrap_or_else(|| {
                                panic!("a hidden object stands in the frames it names")
                            })
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>();
        let tracks = match (&self.tracks, &other.tracks) {
            (None, None) => None,
            (Some(layer), None) => Some(layer.set().clone()),
            (None, Some(layer)) => Some(layer.set().renumbered(|id| {
                renumber
                    .get(&id)
                    .copied()
                    .unwrap_or_else(|| panic!("a tracked object stands in the frames it names"))
            })),
            (Some(layer), Some(absorbed)) => {
                Some(layer.set().append(&absorbed.set().renumbered(|id| {
                    renumber
                        .get(&id)
                        .copied()
                        .unwrap_or_else(|| panic!("a tracked object stands in the frames it names"))
                })))
            }
        };
        let tracks = self
            .track_thickness()
            .zip(tracks)
            .map(|(thickness, set)| TrackLayer::new(set, thickness, stamp));
        let mut object_coloring = self.object_coloring.clone();
        if object_coloring.metric().and_then(ObjectColor::target) == Some(other.id)
            || matches!(object_coloring.metric(), Some(ObjectColor::Coloc { .. }))
        {
            object_coloring.set_metric(None);
        }
        let mut track_coloring = self.track_coloring.clone();
        if track_coloring.metric().and_then(TrackColor::target) == Some(other.id) {
            track_coloring.set_metric(None);
        }
        let mut relations = self
            .relations
            .iter()
            .filter(|relation| relation.target() != other.id)
            .map(|relation| {
                Relation::new(
                    relation.target(),
                    relation.shift(),
                    relation.key().to_string(),
                    vec![None; self.frames.len()],
                )
            })
            .collect::<Vec<_>>();
        for relation in &other.relations {
            if relation.target() == self.id
                || relations.iter().any(|existing| {
                    existing.target() == relation.target() && existing.shift() == relation.shift()
                })
            {
                continue;
            }
            let mut key = relation.key().to_string();
            let base = key.clone();
            let mut ordinal = 2;
            while relations.iter().any(|existing| existing.key() == key) {
                key = format!("{base}_{ordinal}");
                ordinal += 1;
            }
            relations.push(Relation::new(
                relation.target(),
                relation.shift(),
                key,
                vec![None; self.frames.len()],
            ));
        }
        let seeds = self.seeds.clone();
        let hidden = self.combined_hidden(&absorbed_hidden, &frames);
        let hidden_total = hidden.iter().map(ObjectIds::len).sum();
        let label = self
            .label
            .filter(|metric| !matches!(metric, ObjectColor::Coloc { .. }));
        let mut external = self.external.clone();
        for column in &other.external {
            match external
                .iter_mut()
                .find(|held| held.key() == column.key() && held.label() == column.label())
            {
                Some(held) => *held = held.merged(column),
                None => external.push(column.clone()),
            }
        }
        let mut merged = Self {
            id: self.id,
            key: self.key.clone(),
            kind: self.kind,
            name: self.name.clone(),
            channel: self.channel,
            channels: self.channels,
            color: self.color,
            visible: self.visible,
            labels: self.labels,
            label,
            hidden: Arc::new(hidden),
            hidden_total,
            opacity: self.opacity,
            material: self.material,
            voxel: self.voxel,
            params: self.params,
            track_style: self.track_style.or(other.track_style),
            frames,
            store: self.store.clone().or_else(|| other.store.clone()),
            installed_spots: self.installed_spots + other.installed_spots,
            object_coloring,
            track_coloring,
            classifier: self.classifier.clone(),
            external,
            formulas: self.formulas.clone(),
            grouping: self.grouping.clone(),
            object_coloc: None,
            label_export: None,
            localization: None,
            alignment: self.alignment.clone(),
            track_bounds: Mutex::new(None),
            revision: stamp,
            shape: stamp,
            document: Revision::mint(),
            visibility: Visibility::All,
            seeds,
            tracks,
            relations,
            provenance: self.provenance.clone(),
            version: self.version,
            curation: Arc::new(self.curation.combined(&other.curation)),
            source: self.source.clone(),
            replaced: None,
        };
        if let Visibility::Tracks(ids) = &self.visibility {
            merged.visibility = Visibility::Tracks(ids.clone());
            merged.retain_track_visibility();
        }
        Ok(merged)
    }

    fn combined_hidden(&self, absorbed: &[ObjectIds], frames: &[FrameSlot]) -> Vec<ObjectIds> {
        if self.hidden.is_empty()
            && absorbed.is_empty()
            && frames.iter().all(|slot| slot.objects() == 0)
        {
            return Vec::new();
        }
        let mut hidden = Vec::with_capacity(frames.len());
        for time in 0..frames.len() {
            let mut ids = self
                .hidden
                .get(time)
                .cloned()
                .unwrap_or_else(ObjectIds::empty)
                .as_slice()
                .to_vec();
            if let Some(source) = absorbed.get(time) {
                ids.extend_from_slice(source.as_slice());
            }
            hidden.push(ObjectIds::new(ids));
        }
        hidden
    }

    pub(crate) fn invalidate_relation(
        &mut self,
        target: ObjectSetId,
        time: u32,
        stamp: Revision,
    ) -> bool {
        let mut cleared = false;
        for relation in self
            .relations
            .iter_mut()
            .filter(|relation| relation.target() == target)
        {
            let Some(source) = relation.source_of(time) else {
                continue;
            };
            cleared |= relation.invalidate(source);
        }
        if !cleared {
            return false;
        }
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn invalidate_relations(&mut self, time: u32, stamp: Revision) -> bool {
        let id = self.id;
        let mut cleared = false;
        for relation in &mut self.relations {
            cleared |= relation.invalidate(time);
            if relation.target() == id
                && let Some(source) = relation.source_of(time)
            {
                cleared |= relation.invalidate(source);
            }
        }
        if !cleared {
            return false;
        }
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn regroup(
        &mut self,
        groups: &[Vec<Option<u32>>],
        times: &[u32],
        stamps: &mut Revisions,
    ) -> Result<bool, grana_i18n::Fault> {
        if self.kind != ObjectKind::Spots || groups.len() != times.len() {
            return Ok(false);
        }
        let store = self.store.clone();
        let mut planned = Vec::new();
        for (held, time) in groups.iter().zip(times.iter()) {
            let Some(slot) = self.frames.get(*time as usize) else {
                return Ok(false);
            };
            let Some(spots) = slot.spot_frame()? else {
                continue;
            };
            if held.len() != spots.len() {
                continue;
            }
            if spots
                .spots()
                .iter()
                .zip(held)
                .all(|(spot, group)| spot.group() == *group)
            {
                continue;
            }
            let placed = place(
                store.as_ref(),
                Arc::new(ObjectFrame::Spots(Arc::new(spots.regrouped(held)))),
            )?;
            planned.push((*time, placed));
        }
        let mut changed = false;
        for (time, placed) in planned {
            let stamp = stamps.mint();
            let slot = &mut self.frames[time as usize];
            slot.frame = Some(placed);
            slot.stamp = stamp;
            slot.geometry = GeometryId::mint();
            slot.appearance = Revision::mint();
            self.revision = stamp;
            self.shape = stamp;
            self.document = Revision::mint();
            changed = true;
        }
        Ok(changed)
    }

    pub(crate) fn realign(
        &mut self,
        next: &Alignment,
        stamps: &mut Revisions,
    ) -> Result<bool, grana_i18n::Fault> {
        assert_eq!(
            next.channel(),
            self.channel,
            "an object set realigns inside the channel it was measured in"
        );
        if &self.alignment == next {
            return Ok(false);
        }
        let previous = (0..self.frames.len())
            .map(|time| self.alignment.warp(time as u32))
            .collect::<Vec<_>>();
        let moved = (0..self.frames.len())
            .map(|time| next.warp(time as u32))
            .collect::<Vec<_>>();
        let store = self.store.clone();
        let held_frames = self
            .frames
            .iter()
            .map(|slot| slot.shared())
            .collect::<Result<Vec<_>, grana_i18n::Fault>>()?;
        let mut track_frames = held_frames
            .iter()
            .map(|frame| {
                frame
                    .as_ref()
                    .map(|frame| (frame.ids().clone(), frame.centroids()))
            })
            .collect::<Vec<_>>();
        let mut planned: Vec<(usize, Frame)> = Vec::new();
        let mut rebased_seed = Vec::new();
        let mut changed = false;
        for (time, frame) in held_frames.iter().enumerate() {
            let from = &previous[time];
            let to = &moved[time];
            if from == to {
                continue;
            }
            changed = true;
            let rebase = |point: [f32; 3]| displaced(from, to, point);
            let reframe = match (from.field_grid(), to.field_grid()) {
                (None, None) if from.affine_parts().is_none() && to.affine_parts().is_none() => {
                    Reframe::Shift(
                        [0, 1, 2].map(|axis| from.translation()[axis] - to.translation()[axis]),
                    )
                }
                _ => Reframe::Warp(&rebase),
            };
            rebased_seed.push((time, from.clone(), to.clone()));
            let Some(frame) = frame else {
                continue;
            };
            let rebased = match frame.as_ref() {
                ObjectFrame::Spots(set) => {
                    let polygons = set
                        .polygons()
                        .iter()
                        .map(|entry| {
                            entry.as_ref().map(|polygon| {
                                polygon.mapped(|point| {
                                    let moved = rebase([point[0], point[1], 0.0]);
                                    [moved[0], moved[1]]
                                })
                            })
                        })
                        .collect::<Vec<_>>();
                    ObjectFrame::Spots(Arc::new(
                        SpotSet::new(
                            set.level(),
                            set.ids().clone(),
                            set.spots()
                                .iter()
                                .map(|spot| spot.moved(rebase(spot.center())))
                                .collect(),
                            set.intensities().clone(),
                        )
                        .with_sources(set.sources().to_vec())
                        .with_polygons(polygons),
                    ))
                }
                ObjectFrame::Surfaces(set) => ObjectFrame::Surfaces(
                    set.rebased(&reframe)
                        .expect("a realigned surface set rebases its geometry"),
                ),
                ObjectFrame::Filaments(set) => ObjectFrame::Filaments(
                    set.rebased(&reframe)
                        .expect("a realigned filament set rebases its geometry"),
                ),
                ObjectFrame::Cells(set) => ObjectFrame::Cells(
                    set.rebased(&reframe)
                        .expect("a realigned cell set rebases its geometry"),
                ),
                ObjectFrame::Spines(set) => ObjectFrame::Spines(
                    set.rebased(&reframe)
                        .expect("a realigned spine set rebases its geometry"),
                ),
            };
            track_frames[time] = Some((rebased.ids().clone(), rebased.centroids()));
            planned.push((time, place(store.as_ref(), Arc::new(rebased))?));
        }
        for (time, from, to) in &rebased_seed {
            let rebase = |point: [f32; 3]| displaced(from, to, point);
            let reframe = match (from.field_grid(), to.field_grid()) {
                (None, None) if from.affine_parts().is_none() && to.affine_parts().is_none() => {
                    Reframe::Shift(
                        [0, 1, 2].map(|axis| from.translation()[axis] - to.translation()[axis]),
                    )
                }
                _ => Reframe::Warp(&rebase),
            };
            self.curation = Arc::new(self.curation.rebased(&reframe, *time as u32));
        }
        if let Seeds::Points(frames) = &mut self.seeds {
            for (time, from, to) in &rebased_seed {
                if let Some(points) = frames.get_mut(*time) {
                    for point in points.iter_mut() {
                        *point = displaced(from, to, *point);
                    }
                }
            }
        }
        for (time, placed) in planned {
            let stamp = stamps.mint();
            let slot = &mut self.frames[time];
            slot.frame = Some(placed);
            slot.stamp = stamp;
            slot.geometry = GeometryId::mint();
            slot.appearance = Revision::mint();
            self.revision = stamp;
            self.shape = stamp;
            self.document = Revision::mint();
        }
        self.alignment = next.clone();
        self.document = Revision::mint();
        if !changed {
            return Ok(false);
        }
        self.move_tracks(track_frames, stamps);
        Ok(true)
    }

    fn move_tracks(
        &mut self,
        held: Vec<Option<(ObjectIds, Vec<[f32; 3]>)>>,
        stamps: &mut Revisions,
    ) {
        let Some(thickness) = self.track_thickness() else {
            return;
        };
        let Some(layer) = self.tracks.take() else {
            return;
        };
        let remapped = layer.set().remapped(|time, id, centroid| {
            let Some((ids, centroids)) = held.get(time as usize).and_then(Option::as_ref) else {
                return centroid;
            };
            ids.index_of(id)
                .and_then(|object| centroids.get(object))
                .copied()
                .unwrap_or(centroid)
        });
        let stamp = stamps.mint();
        self.tracks = Some(TrackLayer::new(remapped, thickness, stamp));
        self.revision = stamp;
        self.shape = stamp;
    }

    pub(crate) fn install_shared(
        &mut self,
        time: u32,
        frame: Arc<ObjectFrame>,
        stamp: Revision,
    ) -> Result<Readoption, grana_i18n::Fault> {
        assert_eq!(
            frame.kind(),
            self.kind,
            "an object frame matches its object set"
        );
        self.channels = frame.intensities().channels();
        self.install_adopted(time, Some(frame), stamp)
    }

    pub(crate) fn install_optional(
        &mut self,
        time: u32,
        frame: Option<Arc<ObjectFrame>>,
        stamp: Revision,
    ) -> Result<Readoption, grana_i18n::Fault> {
        if let Some(frame) = frame.as_ref() {
            assert_eq!(
                frame.kind(),
                self.kind,
                "an object frame matches its object set"
            );
            self.channels = frame.intensities().channels();
        }
        self.install_adopted(time, frame, stamp)
    }

    fn install_adopted(
        &mut self,
        time: u32,
        frame: Option<Arc<ObjectFrame>>,
        stamp: Revision,
    ) -> Result<Readoption, grana_i18n::Fault> {
        let (next, mut report, gone) = self.adopt(time, frame)?;
        let placed = next.map(|frame| self.manage(frame)).transpose()?;
        if let Some(placed) = placed.as_ref() {
            self.source.observe(&placed.ids());
        }
        report.purged = self.purge(time, &gone);
        self.revision = stamp;
        self.shape = stamp;
        if !self.provenance.is_traced() {
            self.document = Revision::mint();
        }
        self.reset_object_visibility();
        self.refresh_appearance();
        let slot = self
            .frames
            .get_mut(time as usize)
            .expect("the object frame lies inside the time series");
        slot.stamp = stamp;
        slot.geometry = GeometryId::mint();
        slot.frame = placed;
        Ok(report)
    }

    fn adopt(
        &self,
        time: u32,
        next: Option<Arc<ObjectFrame>>,
    ) -> Result<Adoption, grana_i18n::Fault> {
        let held = match self
            .replaced
            .as_ref()
            .and_then(|frames| frames.get(time as usize).cloned().flatten())
        {
            Some(held) => Some(held),
            None => match self.frames.get(time as usize) {
                Some(slot) => slot.shared()?,
                None => None,
            },
        };
        let held_ids = held
            .as_ref()
            .map_or_else(ObjectIds::empty, |held| held.ids().clone());
        let (next, carried) = match next {
            Some(next) => {
                let inherits = held
                    .as_ref()
                    .filter(|held| {
                        !held.is_empty() && !next.is_empty() && !self.provenance.is_traced()
                    })
                    .map_or_else(
                        || vec![None; next.object_count()],
                        |held| match_objects(held, &next, self.voxel),
                    );
                let mut ids = Vec::with_capacity(next.object_count());
                let mut carried = 0;
                for (object, inherits) in inherits.iter().enumerate() {
                    match inherits {
                        Some(id) => {
                            ids.push(*id);
                            carried += 1;
                        }
                        None => ids.push(
                            next.id_of(object)
                                .expect("an object of a frame carries its id"),
                        ),
                    }
                }
                let ids =
                    ObjectIds::checked(ids).expect("a readopted frame names every object once");
                (Some(Arc::new(next.reidentified(ids))), carried)
            }
            None => (None, 0),
        };
        let next_ids = next
            .as_ref()
            .map_or_else(ObjectIds::empty, |next| next.ids().clone());
        let mut gone = held_ids
            .as_slice()
            .iter()
            .copied()
            .filter(|id| !next_ids.contains(*id))
            .collect::<Vec<_>>();
        gone.sort_unstable();
        Ok((
            next,
            Readoption {
                carried,
                fresh: next_ids.len() - carried,
                vanished: gone.len(),
                purged: 0,
            },
            gone,
        ))
    }

    fn purge(&mut self, time: u32, gone: &[ObjectId]) -> usize {
        let mut purged = 0;
        if let Some(held) = Arc::make_mut(&mut self.hidden).get_mut(time as usize) {
            let before = held.len();
            *held = ObjectIds::new(
                held.as_slice()
                    .iter()
                    .copied()
                    .filter(|id| gone.binary_search(id).is_err())
                    .collect::<Vec<_>>(),
            );
            purged += before - held.len();
        }
        self.recount_hidden();
        if gone.is_empty() {
            return purged;
        }
        let pruned = self
            .tracks
            .as_ref()
            .and_then(|layer| layer.set().without_objects(time, gone));
        if let Some((thickness, pruned)) = self.track_thickness().zip(pruned) {
            self.tracks =
                (!pruned.is_empty()).then(|| TrackLayer::new(pruned, thickness, self.revision));
        }
        purged
    }
    fn manage(&mut self, frame: Arc<ObjectFrame>) -> Result<Frame, grana_i18n::Fault> {
        let spots = match frame.as_ref() {
            ObjectFrame::Spots(spots) => spots.len(),
            ObjectFrame::Surfaces(_)
            | ObjectFrame::Filaments(_)
            | ObjectFrame::Cells(_)
            | ObjectFrame::Spines(_) => 0,
        };
        self.installed_spots += spots;
        if self.store.is_none() && self.installed_spots <= SPOT_PAGE_THRESHOLD {
            return Ok(Frame::resident(frame));
        }
        let store = match &self.store {
            Some(store) => Arc::clone(store),
            None => {
                let store = open_store()?;
                self.store = Some(Arc::clone(&store));
                self.spill(&store)?;
                store
            }
        };
        place(Some(&store), frame)
    }

    fn settle_pages(&mut self) -> Result<(), grana_i18n::Fault> {
        if self.kind != ObjectKind::Spots || self.store.is_some() {
            return Ok(());
        }
        let total = self.frames.iter().map(FrameSlot::objects).sum::<usize>();
        self.installed_spots = total;
        if total <= SPOT_PAGE_THRESHOLD {
            return Ok(());
        }
        let store = match self
            .frames
            .iter()
            .find_map(|slot| slot.frame.as_ref().and_then(Frame::store))
        {
            Some(store) => store,
            None => open_store()?,
        };
        self.store = Some(Arc::clone(&store));
        self.spill(&store)
    }

    pub(crate) fn scaled_frames(
        &self,
        stretch: Stretch,
    ) -> Result<Vec<Option<Frame>>, grana_i18n::Fault> {
        let mut frames = Vec::with_capacity(self.frames.len());
        for slot in &self.frames {
            frames.push(match slot.frame.as_ref() {
                Some(frame) => Some(frame.scaled(stretch)?),
                None => None,
            });
        }
        Ok(frames)
    }

    pub(crate) fn scaled_cells_frames(
        &self,
        stretch: Stretch,
        nuclei: &[Option<(ObjectIds, Vec<SurfaceStatistics>)>],
    ) -> Vec<Option<Frame>> {
        self.frames
            .iter()
            .enumerate()
            .map(|(time, slot)| {
                let frame = slot.frame.as_ref()?;
                let Frame::Resident(frame) = frame else {
                    panic!("a cell frame stays resident");
                };
                let ObjectFrame::Cells(set) = frame.as_ref() else {
                    panic!("a cell set holds cell frames");
                };
                let bodies = set
                    .scaled_bodies(stretch)
                    .expect("a cell body reloads its geometry");
                let (ids, objects) = nuclei
                    .get(time)
                    .and_then(Option::as_ref)
                    .expect("a cell frame keeps the nuclei of the set it grew from");
                let rebuilt = bodies
                    .renucleated(ids, objects)
                    .expect("a cell keeps the nuclei it grew from");
                Some(Frame::resident(Arc::new(ObjectFrame::Cells(rebuilt))))
            })
            .collect::<Vec<_>>()
    }

    pub(crate) fn rescaled(
        &mut self,
        frames: Vec<Option<Frame>>,
        stretch: Stretch,
        dataset: &Dataset,
    ) {
        for (time, frame) in frames.into_iter().enumerate() {
            if let Some(frame) = frame {
                self.install_frame(time as u32, frame, Revision::mint());
            }
        }
        if let Some(style) = self.track_style {
            self.track_style = Some(style.scaled(stretch));
        }
        if let Some(layer) = self.tracks.as_ref() {
            let thickness = self
                .track_style
                .expect("a tracked set styles its tracks")
                .thickness();
            self.tracks = Some(TrackLayer::new(
                layer.set().scaled(stretch),
                thickness,
                Revision::mint(),
            ));
        }
        self.params = self.params.scaled(stretch);
        self.seeds = self.seeds.scaled(stretch);
        self.relations = self
            .relations
            .iter()
            .map(|relation| relation.invalidated())
            .collect();
        if let Some(localization) = self.localization.as_ref() {
            self.localization = Some(localization.scaled(stretch));
        }
        self.alignment = self.alignment.scaled(stretch);
        self.curation = Arc::new(self.curation.scaled(stretch));
        self.provenance = self
            .provenance
            .scaled(stretch)
            .expect("a validated stretch keeps segment parameters in range");
        self.voxel = dataset.spacing();
        *self.lock_track_bounds() = None;
        self.shape = Revision::mint();
        self.document = Revision::mint();
    }

    fn install_frame(&mut self, time: u32, frame: Frame, stamp: Revision) {
        let slot = self
            .frames
            .get_mut(time as usize)
            .expect("the restored object frame lies inside the time series");
        slot.stamp = stamp;
        slot.geometry = GeometryId::mint();
        slot.appearance = Revision::mint();
        slot.frame = Some(frame);
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
    }

    fn spill(&mut self, store: &Arc<SpillStore>) -> Result<(), grana_i18n::Fault> {
        for slot in &mut self.frames {
            if let Some(Frame::Resident(frame)) = &slot.frame {
                slot.frame = Some(place(Some(store), Arc::clone(frame))?);
            }
        }
        Ok(())
    }

    pub(crate) fn clear(&mut self, stamp: Revision) {
        self.discard_object_coloc();
        for slot in &mut self.frames {
            slot.frame = None;
            slot.geometry = GeometryId::NONE;
            slot.appearance = Revision::ZERO;
        }
        Arc::make_mut(&mut self.hidden).clear();
        self.hidden_total = 0;
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
        self.visibility = Visibility::All;
        self.tracks = None;
    }

    pub fn tracks(&self) -> Option<&TrackLayer> {
        self.tracks.as_ref()
    }

    pub fn track_style(&self) -> Option<TrackStyle> {
        self.track_style
    }

    fn track_thickness(&self) -> Option<f32> {
        self.track_style.map(TrackStyle::thickness)
    }

    fn styled(params: TrackParams, thickness: f32, visible: bool) -> TrackStyle {
        let mut style = TrackStyle::new(params, thickness);
        style.set_visible(visible);
        style
    }

    pub fn set_track_params(&mut self, params: TrackParams) {
        if let Some(style) = self.track_style
            && style.params() != params
        {
            self.track_style = Some(Self::styled(params, style.thickness(), style.visible()));
            self.document = Revision::mint();
        }
    }

    pub fn set_track_style(
        &mut self,
        params: TrackParams,
        thickness: f32,
        stamp: Revision,
    ) -> bool {
        let Some(style) = self.track_style else {
            return false;
        };
        let next = Self::styled(
            params,
            thickness.clamp(self.min_thickness(), self.max_thickness()),
            style.visible(),
        );
        if style == next {
            return false;
        }
        self.track_style = Some(next);
        if let Some(layer) = self.tracks.as_mut() {
            layer.set_thickness(next.thickness(), stamp);
        }
        self.revision = stamp;
        self.document = Revision::mint();
        true
    }

    pub(crate) fn install_tracks(
        &mut self,
        set: TrackSet,
        stamp: Revision,
    ) -> Result<(), grana_i18n::Fault> {
        let thickness = self
            .track_thickness()
            .expect("only trackable objects install tracks");
        let set = match &self.tracks {
            Some(layer) => {
                let owner = track_owners(layer.set());
                set.inherited(|track| inherited_track(track, &owner))
            }
            None => set,
        };
        self.tracks = Some(TrackLayer::new(set, thickness, stamp));
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
        self.apply_edits(stamp)?;
        self.retain_track_visibility();
        Ok(())
    }

    fn retain_track_visibility(&mut self) {
        let Visibility::Tracks(ids) = &self.visibility else {
            return;
        };
        let Some(set) = self.tracks.as_ref().map(TrackLayer::set) else {
            self.visibility = Visibility::All;
            return;
        };
        let kept = ids
            .as_slice()
            .iter()
            .copied()
            .filter(|id| set.contains(*id))
            .collect::<Vec<_>>();
        if kept.len() == ids.len() {
            return;
        }
        self.visibility = Visibility::Tracks(TrackIds::new(kept));
    }

    fn reset_object_visibility(&mut self) {
        match &self.visibility {
            Visibility::Tracks(_) => self.retain_track_visibility(),
            Visibility::All | Visibility::Objects(_) | Visibility::Molecules { .. } => {
                self.visibility = Visibility::All
            }
        }
    }

    pub(crate) fn clear_tracks(&mut self, stamp: Revision) {
        self.revision = stamp;
        self.shape = stamp;
        self.document = Revision::mint();
        if matches!(self.visibility, Visibility::Tracks(_)) {
            self.visibility = Visibility::All;
        }
        self.tracks = None;
    }

    pub(crate) fn cut_track(
        &mut self,
        time: u32,
        id: ObjectId,
        stamp: Revision,
    ) -> Result<bool, grana_i18n::Fault> {
        let Some(position) = self.anchor_at(time, id)? else {
            return Ok(false);
        };
        Ok(self.edit_track(TrackEdit::Cut(TrackAnchor::new(time, id, position)), stamp))
    }

    pub(crate) fn join_tracks(
        &mut self,
        source: (u32, ObjectId),
        target: (u32, ObjectId),
        stamp: Revision,
    ) -> Result<bool, grana_i18n::Fault> {
        let (Some(source_position), Some(target_position)) = (
            self.anchor_at(source.0, source.1)?,
            self.anchor_at(target.0, target.1)?,
        ) else {
            return Ok(false);
        };
        Ok(self.edit_track(
            TrackEdit::Join {
                source: TrackAnchor::new(source.0, source.1, source_position),
                target: TrackAnchor::new(target.0, target.1, target_position),
            },
            stamp,
        ))
    }

    pub(crate) fn divide_tracks(
        &mut self,
        parent: (u32, ObjectId),
        first: (u32, ObjectId),
        second: (u32, ObjectId),
        stamp: Revision,
    ) -> Result<bool, grana_i18n::Fault> {
        let (Some(parent_position), Some(first_position), Some(second_position)) = (
            self.anchor_at(parent.0, parent.1)?,
            self.anchor_at(first.0, first.1)?,
            self.anchor_at(second.0, second.1)?,
        ) else {
            return Ok(false);
        };
        Ok(self.edit_track(
            TrackEdit::Divide {
                parent: TrackAnchor::new(parent.0, parent.1, parent_position),
                first: TrackAnchor::new(first.0, first.1, first_position),
                second: TrackAnchor::new(second.0, second.1, second_position),
            },
            stamp,
        ))
    }

    pub(crate) fn merge_tracks(
        &mut self,
        first: (u32, ObjectId),
        second: (u32, ObjectId),
        child: (u32, ObjectId),
        stamp: Revision,
    ) -> Result<bool, grana_i18n::Fault> {
        let (Some(first_position), Some(second_position), Some(child_position)) = (
            self.anchor_at(first.0, first.1)?,
            self.anchor_at(second.0, second.1)?,
            self.anchor_at(child.0, child.1)?,
        ) else {
            return Ok(false);
        };
        Ok(self.edit_track(
            TrackEdit::Merge {
                first: TrackAnchor::new(first.0, first.1, first_position),
                second: TrackAnchor::new(second.0, second.1, second_position),
                child: TrackAnchor::new(child.0, child.1, child_position),
            },
            stamp,
        ))
    }

    pub(crate) fn reparent_track(
        &mut self,
        child: (u32, ObjectId),
        parent: (u32, ObjectId),
        stamp: Revision,
    ) -> Result<bool, grana_i18n::Fault> {
        let (Some(child_position), Some(parent_position)) = (
            self.anchor_at(child.0, child.1)?,
            self.anchor_at(parent.0, parent.1)?,
        ) else {
            return Ok(false);
        };
        Ok(self.edit_track(
            TrackEdit::Reparent {
                child: TrackAnchor::new(child.0, child.1, child_position),
                parent: TrackAnchor::new(parent.0, parent.1, parent_position),
            },
            stamp,
        ))
    }

    pub(crate) fn detach_track(
        &mut self,
        child: (u32, ObjectId),
        stamp: Revision,
    ) -> Result<bool, grana_i18n::Fault> {
        let Some(child_position) = self.anchor_at(child.0, child.1)? else {
            return Ok(false);
        };
        Ok(self.edit_track(
            TrackEdit::Detach {
                child: TrackAnchor::new(child.0, child.1, child_position),
            },
            stamp,
        ))
    }

    fn anchor_at(&self, time: u32, id: ObjectId) -> Result<Option<[f32; 3]>, grana_i18n::Fault> {
        let frame = match self.frames.get(time as usize) {
            Some(slot) => slot.shared()?,
            None => None,
        };
        let Some(frame) = frame else {
            return Ok(None);
        };
        let Some(object) = frame.index_of(id) else {
            return Ok(None);
        };
        Ok(frame.anchors().get(object).map(|anchor| anchor.position()))
    }

    fn cached_track_bounds(&self) -> Option<TrackBounds> {
        *self.lock_track_bounds()
    }

    fn lock_track_bounds(&self) -> MutexGuard<'_, Option<TrackBounds>> {
        self.track_bounds.lock_or_reset(|bounds| *bounds = None)
    }

    fn track_bounds_of(&self, metric: TrackColor) -> Option<Extent> {
        let set = self.tracks.as_ref()?.set();
        set.tracks().iter().fold(None, |accumulated, track| {
            accumulate(accumulated, self.track_value(track.id(), metric))
        })
    }

    pub fn min_thickness(&self) -> f32 {
        MIN_THICKNESS * self.voxel.min_element()
    }

    pub fn max_thickness(&self) -> f32 {
        MAX_THICKNESS * self.voxel.min_element()
    }

    pub(crate) fn set_track_thickness(&mut self, thickness: f32, stamp: Revision) {
        let Some(style) = self.track_style else {
            return;
        };
        let next = Self::styled(
            style.params(),
            thickness.clamp(self.min_thickness(), self.max_thickness()),
            style.visible(),
        );
        if style == next {
            return;
        }
        self.track_style = Some(next);
        if let Some(layer) = self.tracks.as_mut() {
            layer.set_thickness(next.thickness(), stamp);
        }
        self.revision = stamp;
        self.document = Revision::mint();
    }

    pub fn track_visible(&self) -> bool {
        self.track_style.is_none_or(TrackStyle::visible)
    }

    pub fn set_track_visible(&mut self, visible: bool) {
        let Some(style) = self.track_style.as_mut() else {
            return;
        };
        let previous = style.visible();
        style.set_visible(visible);
        if style.visible() != previous {
            self.document = Revision::mint();
        }
    }

    pub fn track_at(&self, time: u32, id: ObjectId) -> Option<TrackId> {
        self.tracks.as_ref()?.set().track_at(time, id)
    }
}

fn track_owners(set: &TrackSet) -> HashMap<ObjectId, TrackId> {
    let mut owner = HashMap::with_capacity(set.node_count());
    for track in set.tracks() {
        for node in track.nodes() {
            owner.insert(node.id(), track.id());
        }
    }
    owner
}

fn inherited_track(
    track: &grana_object::Track,
    owner: &HashMap<ObjectId, TrackId>,
) -> Option<TrackId> {
    let mut counts = HashMap::<TrackId, usize>::new();
    for node in track.nodes() {
        if let Some(id) = owner.get(&node.id()) {
            *counts.entry(*id).or_default() += 1;
        }
    }
    let mut best = None;
    let mut tied = false;
    for (id, count) in counts {
        match best {
            None => best = Some((count, id)),
            Some((held, _)) if count > held => {
                best = Some((count, id));
                tied = false;
            }
            Some((held, _)) if count == held => tied = true,
            Some(_) => {}
        }
    }
    match best {
        Some((_, id)) if !tied => Some(id),
        _ => None,
    }
}

fn match_objects(held: &ObjectFrame, next: &ObjectFrame, voxel: Spacing) -> Vec<Option<ObjectId>> {
    let anchors = held.anchors();
    let reach = |anchor: &grana_object::ObjectAnchor| {
        let size = voxel.voxels(anchor.bounds().size());
        [0, 1, 2].map(|axis| (0.5 * size[axis]).max(0.5))
    };
    let bvh = grana_geometry::Bvh::new(anchors.iter().enumerate().map(|(object, anchor)| {
        (
            object as u32,
            grana_geometry::Primitive::ellipsoid(grana_geometry::Ellipsoid::new(
                voxel.voxels(anchor.position()),
                reach(anchor),
            )),
        )
    }));
    let mut claims = Vec::new();
    for (object, anchor) in next.anchors().iter().enumerate() {
        let Some((distance, owner)) =
            bvh.nearest(glam::Vec3::from(voxel.voxels(anchor.position())))
        else {
            continue;
        };
        if distance > 1.0 {
            continue;
        }
        let Some(id) = held.id_of(owner as usize) else {
            continue;
        };
        claims.push((distance, object, id));
    }
    claims.sort_unstable_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then(left.1.cmp(&right.1))
            .then(left.2.cmp(&right.2))
    });
    let mut matched = vec![None; next.object_count()];
    let mut taken = std::collections::BTreeSet::new();
    for (_, object, id) in claims {
        if taken.insert(id) {
            matched[object] = Some(id);
        }
    }
    matched
}

fn removed_ids(frame: &ObjectFrame, keep: &[bool]) -> Vec<ObjectId> {
    let mut ids = keep
        .iter()
        .enumerate()
        .filter(|(_, kept)| !**kept)
        .filter_map(|(object, _)| frame.id_of(object))
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids
}

fn accumulate(accumulated: Option<Extent>, value: f64) -> Option<Extent> {
    if !value.is_finite() {
        return accumulated;
    }
    let value = value as f32;
    Some(match accumulated {
        None => (value, value),
        Some((minimum, maximum)) => (minimum.min(value), maximum.max(value)),
    })
}

#[cfg(test)]
mod tests {
    use grana_animation::{ChannelLook, Look, SetLook};
    use grana_volume::{
        Calibration, ChannelInfo, Clip, Extent, Intensity, Level, Pyramid, Spacing, Statistics,
        VoxelFormat,
    };

    use crate::{Dataset, ObjectKind, Objects, Scene};

    fn scalar_dataset(channels: usize) -> Dataset {
        let level = Level::new(Extent::new(16, 16, 4), Spacing::new(1.0, 1.0, 1.0));
        let channels = (0..channels)
            .map(|index| {
                ChannelInfo::new(
                    format!("channel {index}"),
                    [1.0, 1.0, 1.0],
                    Statistics::of(Intensity::new(0.0, 255.0), 256),
                    VoxelFormat::U8,
                )
                .with_window(Intensity::new(0.0, 255.0))
            })
            .collect();
        let pyramid = Pyramid::new(vec![level], 1, channels, 1, 1.0, Calibration::Recorded);
        Dataset::tiff("look", pyramid)
    }

    #[test]
    fn a_scene_look_round_trips_channels_and_sets() {
        let mut scene = Scene::new(scalar_dataset(2));
        let id = scene.add_object(ObjectKind::Spots, 0);
        let key = scene
            .objects
            .get(id)
            .expect("the object set exists")
            .key()
            .as_str()
            .to_string();
        scene.channels[0].enabled = false;
        scene.channels[0].opacity = 0.25;
        scene.channels[0].set_gamma(2.0);
        scene.channels[0].window = Intensity::new(10.0, 200.0);
        scene.exposure = 2.5;
        scene.set_clip(Clip::new([0.0, 1.0, 0.0].into(), 3.0));
        scene
            .objects
            .get_mut(id)
            .expect("the object set exists")
            .set_opacity(0.4);
        let captured = scene.look();
        assert_eq!(captured.channels().len(), 2);
        assert!(!captured.channels()[0].enabled());
        assert!((captured.channels()[0].opacity() - 0.25).abs() < 1.0e-6);
        assert!(
            (captured.channels()[0]
                .gamma()
                .expect("the gamma is captured")
                - 2.0)
                .abs()
                < 1.0e-6
        );
        let window = captured.channels()[0]
            .window()
            .expect("the window is captured");
        assert!((window.min() - 10.0).abs() < 1.0e-6 && (window.max() - 200.0).abs() < 1.0e-6);
        assert!((captured.exposure().expect("the exposure is captured") - 2.5).abs() < 1.0e-6);
        let clip = captured.clip().expect("the clip is captured");
        assert!((clip.offset() - 3.0).abs() < 1.0e-6 && clip.normal().y == 1.0);
        assert_eq!(captured.sets().len(), 1);
        assert_eq!(captured.sets()[0].key(), key);
        assert!((captured.sets()[0].opacity() - 0.4).abs() < 1.0e-6);

        let target = Look::complete(
            vec![
                ChannelLook::toned(true, 0.75, 1.5, Intensity::new(20.0, 100.0))
                    .expect("a channel look"),
                ChannelLook::checked(false, 0.5).expect("a channel look"),
                ChannelLook::new(true, 0.1),
            ],
            vec![SetLook::checked(key, false, 0.6).expect("a set look")],
            Some(0.5),
            Some(Clip::new([1.0, 0.0, 0.0].into(), 1.0)),
        )
        .expect("a look");
        assert!(scene.apply_look(&target));
        assert!(scene.channels[0].enabled);
        assert!((scene.channels[0].opacity - 0.75).abs() < 1.0e-6);
        assert!((scene.channels[0].gamma - 1.5).abs() < 1.0e-6);
        assert_eq!(scene.channels[0].window, Intensity::new(20.0, 100.0));
        assert!(!scene.channels[1].enabled);
        assert!((scene.channels[1].opacity - 0.5).abs() < 1.0e-6);
        assert!((scene.exposure - 0.5).abs() < 1.0e-6);
        assert_eq!(scene.clip, Clip::new([1.0, 0.0, 0.0].into(), 1.0));
        let set = scene.objects.get(id).expect("the object set exists");
        assert!(!set.visible());
        assert!((set.opacity() - 0.6).abs() < 1.0e-6);
        assert!(
            !scene.apply_look(&target),
            "a second application holds still"
        );
    }

    fn labelled_dataset() -> Dataset {
        let level = Level::new(Extent::new(64, 64, 8), Spacing::new(1.0, 1.0, 1.0));
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![ChannelInfo::new(
                "labels",
                [0.2, 0.8, 0.2],
                Statistics::labelled(2),
                VoxelFormat::U8,
            )],
            1,
            1.0,
            Calibration::Recorded,
        );
        Dataset::synthetic("labels", pyramid)
    }

    #[test]
    fn a_pending_traced_frame_is_not_absent_but_an_installed_empty_one_is() {
        let dataset = labelled_dataset();
        let mut objects = Objects::new();
        let id = objects.traced(0, &dataset);
        let pending = objects.get(id).expect("the traced set exists");
        assert!(
            !pending.frame_absent(0),
            "a frame nobody installed yet is pending, not absent"
        );
        assert!(
            objects.install_optional(id, 0, None).is_ok(),
            "installing the empty trace outcome succeeds"
        );
        let settled = objects.get(id).expect("the traced set exists");
        assert!(
            settled.frame_absent(0),
            "an installed empty frame is absent"
        );
    }
}
