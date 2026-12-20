use std::collections::HashMap;
use std::sync::Arc;

use crate::alignment::Alignment;
use crate::annotation::Annotations;
use crate::channel::Channel;
use crate::coloc::{Coloc, ColocState, MaskKey};
use crate::color::{ColumnKey, effective_extent};
use crate::curation::Curation;
use crate::dataset::Dataset;
use crate::derived::{
    Derived, DerivedSpec, DistanceSpec, Operation, RestoreSpec, distance_halo, distance_limit,
    mask_info, mask_intensity,
};
use crate::distance::DistanceProfiles;
use crate::drift::Drift;
use crate::drifts::Drifts;
use crate::key::ObjectSetKey;
use crate::label_export::LabelExport;
use crate::mask::{MaskFilter, MaskGate, RelationGate};
use crate::morph::MorphProfiles;
use crate::object::{ObjectFrame, ObjectKind, ObjectParams};
use crate::object_set::{ObjectSet, ObjectSetId, Readoption};
use crate::objects::Objects;
use crate::overlay::Overlays;
use crate::presentation::Presentation;
use crate::provenance::{Criteria, Provenance};
use crate::registration::Registration;
use crate::segment::SegmentParams;
use crate::state::{ChannelState, ChannelStateParts, HASH_OFFSET, SetState, mix};
use crate::table_request::TableRequest;
use crate::track_layer::TrackLayer;
use glam::Vec3;
use grana_animation::{ChannelLook, Look, SetLook};
use grana_display::{Coloring, Extent, Material, Shading, identity};
use grana_geometry::ray_hit;
use grana_measure::{
    Aggregate, Classifier, ColocMetric, ColocPair, Column, Group, Grouping, OBJECT_KEY,
    ObjectColoc, Table, Unit, channel_keys,
};
use grana_object::{
    MaskEdit, ObjectId, ObjectIds, RelationFrame, SurfaceEdit, SurfaceFilter, SurfaceParams,
    Threshold, TrackId, TrackParams, TrackSet,
};
use grana_optics::Psf;
use grana_profile::SampleContext;
use grana_volume::{
    Appearance, CHANNEL_LIMIT, Calibration, CalibrationOrigin, ChannelInfo, ChannelSet, Clip,
    Intensity, Projection, Reach, Region, Space, Spacing, Statistics, Stretch, TransferFunction,
    VoxelSemantics,
};

pub type MaskExtent = ([f32; 3], [f32; 3]);

pub(crate) struct CachedTable {
    revision: u64,
    shape: u64,
    table: Arc<Table>,
}

pub const POINT_REACH_VOXELS: f32 = 1.0;

const PERCENTILE_LOW: f32 = 0.005;

const PERCENTILE_HIGH: f32 = 0.995;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Retention {
    #[default]
    Results,
    Scale,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetentionBlock {
    work: String,
    blocked: Option<String>,
}

impl RetentionBlock {
    pub fn work(&self) -> &str {
        &self.work
    }

    pub fn blocked(&self) -> Option<&str> {
        self.blocked.as_deref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Selection {
    pub set: ObjectSetId,
    pub item: Item,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Item {
    Object(ObjectId),
    Track(TrackId),
}

#[derive(Clone)]
pub struct SelectionIndex {
    sorted: Arc<[Selection]>,
}

impl SelectionIndex {
    pub fn contains(&self, selection: &Selection) -> bool {
        self.sorted.binary_search(selection).is_ok()
    }

    pub fn in_set(&self, set: ObjectSetId) -> &[Selection] {
        let start = self.sorted.partition_point(|held| held.set < set);
        let end = self.sorted.partition_point(|held| held.set <= set);
        &self.sorted[start..end]
    }
}

pub struct Scene {
    pub dataset: Dataset,
    pub channels: Vec<Channel>,
    pub selected: usize,
    pub shading: Shading,
    pub exposure: f32,
    pub region: Region,
    pub clip: Clip,
    pub mask: Option<ObjectSetId>,
    pub mask_radius: f32,
    pub mask_filter: Option<MaskFilter>,
    pub annotations: Annotations,
    pub profiles: MorphProfiles,
    pub distance_profiles: DistanceProfiles,
    drifts: Drifts,
    registration: Registration,
    pub objects: Objects,
    pub overlays: Overlays,
    pub coloc: Coloc,
    derived: Vec<Derived>,
    base_channels: usize,
    time: u32,
    pub(crate) calibration_origin: CalibrationOrigin,
    pub(crate) selections: Vec<Selection>,
    selections_epoch: u64,
    selection_cache: grana_sync::Mutex<Option<(u64, usize, SelectionIndex)>>,
    pub(crate) table_cache: grana_sync::Mutex<HashMap<(ObjectSetId, u8, u8), CachedTable>>,
}

impl Scene {
    pub fn new(dataset: Dataset) -> Self {
        let channels = dataset
            .channels()
            .iter()
            .map(channel_of)
            .collect::<Vec<Channel>>();
        let half = 0.5 * dataset.world_size();
        let channel_count = channels.len();
        let region = Region::full(-half, half);
        let mut scene = Self {
            dataset,
            channels,
            selected: 0,
            shading: Shading::default(),
            exposure: 1.0,
            region,
            clip: Clip::none(),
            mask: None,
            mask_radius: 0.0,
            mask_filter: None,
            annotations: Annotations::new(),
            profiles: MorphProfiles::new(),
            distance_profiles: DistanceProfiles::new(),
            drifts: Drifts::new(),
            registration: Registration::default(),
            objects: Objects::new(),
            overlays: Overlays::default(),
            coloc: Coloc::new(channel_count),
            derived: Vec::new(),
            base_channels: channel_count,
            time: 0,
            calibration_origin: CalibrationOrigin::Metadata,
            selections: Vec::new(),
            selections_epoch: 0,
            selection_cache: grana_sync::Mutex::new(None),
            table_cache: grana_sync::Mutex::new(HashMap::new()),
        };
        scene.ensure_traced_objects();
        scene
    }

    pub(crate) fn ensure_traced_objects(&mut self) {
        for channel in 0..self.dataset.channels().len() {
            if !self.dataset.channels()[channel].indexed()
                || self
                    .objects
                    .iter()
                    .any(|set| set.provenance().traced_channel() == Some(channel))
            {
                continue;
            }
            let id = self.objects.traced(channel, &self.dataset);
            self.align(id);
        }
    }

    pub fn traced_object(&self, channel: usize) -> Option<ObjectSetId> {
        self.objects
            .iter()
            .find(|set| set.provenance().traced_channel() == Some(channel))
            .map(ObjectSet::id)
    }

    pub fn channel(&self, index: usize) -> &ChannelInfo {
        &self.dataset.channels()[index]
    }

    pub fn base_channels(&self) -> usize {
        self.base_channels
    }

    pub(crate) fn channel_layout(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        for channel in &self.dataset.channels()[..self.base_channels] {
            hash = mix_name(hash, channel.name());
        }
        for entry in &self.derived {
            hash = mix_name(hash, entry.spec().name());
        }
        hash
    }

    pub fn point_reach(&self) -> Reach {
        Reach::voxels(self.dataset.spacing(), POINT_REACH_VOXELS)
    }

    pub fn sampling_context(&self, time: u32) -> SampleContext {
        let warps = self.drift_warps(time);
        let registration = self.registration();
        let mut digest = mix(HASH_OFFSET, self.channel_layout());
        digest = mix(
            digest,
            match warps.identity() {
                true => 0,
                false => warps.digest(),
            },
        );
        digest = mix(
            digest,
            match registration.aligned() {
                true => registration.digest(),
                false => 0,
            },
        );
        SampleContext::new(time, digest)
    }

    pub fn stored_dataset(&self) -> Dataset {
        self.dataset
            .with_channels(self.dataset.channels()[..self.base_channels].to_vec())
    }

    pub fn derived(&self) -> &[Derived] {
        &self.derived
    }

    pub fn derived_specs(&self) -> Vec<DerivedSpec> {
        self.derived
            .iter()
            .map(|entry| entry.spec().clone())
            .collect()
    }

    pub fn uses_plugin(&self, name: &str) -> bool {
        self.derived.iter().any(|entry| {
            entry
                .spec()
                .operation()
                .plugin()
                .is_some_and(|plugin| plugin.pinned().name() == name)
        }) || self.objects.iter().any(|set| {
            set.provenance()
                .transformed()
                .is_some_and(|(_, pinned, _)| pinned.name() == name)
        })
    }

    pub fn plugin_uses(&self) -> Vec<crate::PluginUse> {
        let mut uses = Vec::new();
        for entry in &self.derived {
            if let Some(plugin) = entry.spec().operation().plugin() {
                uses.push(crate::PluginUse::new(
                    "channel",
                    entry.spec().name(),
                    plugin.pinned().clone(),
                    grana_plugin_api::Capability::Channel,
                    plugin.params().to_vec(),
                ));
            }
        }
        for set in self.objects.iter() {
            if let Some((_, pinned, params)) = set.provenance().transformed() {
                uses.push(crate::PluginUse::new(
                    "object set",
                    set.name(),
                    pinned.clone(),
                    grana_plugin_api::Capability::Transform,
                    params.to_vec(),
                ));
            }
        }
        uses
    }

    pub fn check_plugins(&self) -> Result<(), grana_fault::Fault> {
        crate::check_plugins(&self.plugin_uses())
    }

    pub fn derived_shared(&self) -> Vec<Arc<DerivedSpec>> {
        self.derived.iter().map(Derived::shared).collect()
    }

    pub fn distance_limit(&self) -> f32 {
        distance_limit(self.dataset.spacing(), self.dataset.extent())
    }

    fn validate_operator_geometry(&self, spec: &DerivedSpec) -> Result<(), grana_fault::Fault> {
        if let Some(radius) = spec.median()
            && crate::derived::median_halo(radius, self.dataset.spacing(), self.dataset.extent())
                .is_none()
        {
            return Err(grana_fault::Fault::MedianRadius {
                name: spec.name().to_string(),
            });
        }
        if let Some(morphology) = spec.morphology()
            && crate::derived::morphology_halo(
                morphology.kind(),
                morphology.radius(),
                self.dataset.spacing(),
                self.dataset.extent(),
            )
            .is_none()
        {
            return Err(grana_fault::Fault::MorphologyRadius {
                name: spec.name().to_string(),
            });
        }
        if let Some(enhancement) = spec.enhancement()
            && crate::derived::enhancement_halo(
                enhancement.sigma(),
                self.dataset.spacing(),
                self.dataset.extent(),
            )
            .is_none()
        {
            return Err(grana_fault::Fault::EnhanceSigma {
                name: spec.name().to_string(),
            });
        }
        Ok(())
    }

    fn validate_distance(&self, spec: &DerivedSpec) -> Result<(), grana_fault::Fault> {
        let Some(distance) = spec.distance() else {
            return Ok(());
        };
        let source = self.dataset.channels().get(spec.source()).ok_or_else(|| {
            grana_fault::Fault::DerivedReadsMissing {
                name: spec.name().to_string(),
            }
        })?;
        if let Some(set) = distance.set() {
            if self.objects.get(set).is_none() {
                return Err(grana_fault::Fault::DistanceSetMissing {
                    name: spec.name().to_string(),
                });
            }
        } else if !matches!(
            source.semantics(),
            VoxelSemantics::Presence | VoxelSemantics::Label
        ) {
            return Err(grana_fault::Fault::DistanceSource {
                name: spec.name().to_string(),
            });
        }
        if distance_halo(
            distance.max_distance(),
            self.dataset.spacing(),
            self.dataset.extent(),
        )
        .is_none()
        {
            return Err(grana_fault::Fault::DistanceRange {
                name: spec.name().to_string(),
            });
        }
        Ok(())
    }

    pub fn set_derived_layout(
        &mut self,
        infos: Vec<ChannelInfo>,
    ) -> Result<(), grana_fault::Fault> {
        let base = self.base_channels;
        if base + infos.len() > CHANNEL_LIMIT {
            return Err(grana_fault::Fault::ChannelLimit {
                base,
                limit: CHANNEL_LIMIT,
            });
        }
        let mut channels = self.dataset.channels()[..base].to_vec();
        channels.extend(infos);
        self.dataset = self.dataset.with_channels(channels);
        let mut previous = std::mem::take(&mut self.channels).into_iter();
        self.channels = self
            .dataset
            .channels()
            .iter()
            .enumerate()
            .map(|(index, info)| match previous.next() {
                Some(channel) if index < base => channel,
                Some(_) | None => channel_of(info),
            })
            .collect();
        self.derived.clear();
        self.distance_profiles.clear();
        self.coloc.rebuild_channels(self.channels.len());
        self.clear_object_coloc_from(self.channels.len());
        if self.selected >= self.channels.len() {
            self.selected = 0;
        }
        Ok(())
    }

    fn clear_object_coloc_from(&mut self, channel: usize) {
        let stale = self
            .objects
            .iter()
            .filter(|set| {
                set.object_coloc()
                    .is_some_and(|coloc| coloc.pair().a() >= channel || coloc.pair().b() >= channel)
            })
            .map(|set| set.id())
            .collect::<Vec<_>>();
        for id in stale {
            self.objects.set_object_coloc(id, None);
        }
    }

    pub fn bind_derived(&mut self, specs: Vec<DerivedSpec>) -> Result<(), grana_fault::Fault> {
        assert!(
            self.derived.is_empty(),
            "a scene binds its derived channels once"
        );
        let mut entries = Vec::with_capacity(specs.len());
        for (index, spec) in specs.into_iter().enumerate() {
            let channel = self.base_channels + index;
            let Some(info) = self.dataset.channels().get(channel) else {
                return Err(grana_fault::Fault::DerivedOutsideDataset);
            };
            if info.name() != spec.name() {
                return Err(grana_fault::Fault::DerivedNameMismatch {
                    derived: spec.name().to_string(),
                    channel: info.name().to_string(),
                });
            }
            if self.dataset.channels()[..channel]
                .iter()
                .any(|other| other.name() == spec.name())
            {
                return Err(grana_fault::Fault::DerivedNameRepeat {
                    name: spec.name().to_string(),
                });
            }
            if spec.source() >= channel {
                return Err(grana_fault::Fault::DerivedReadsForward {
                    name: spec.name().to_string(),
                });
            }
            if spec
                .operation()
                .operands()
                .into_iter()
                .any(|operand| operand >= channel)
            {
                return Err(grana_fault::Fault::DerivedReadsForward {
                    name: spec.name().to_string(),
                });
            }
            if let Some(classifier) = spec.pixel_classifier() {
                for stroke in classifier.strokes() {
                    if stroke.frame() >= self.frame_count() {
                        return Err(grana_fault::Fault::PixelStrokeFrame {
                            frame: stroke.frame(),
                        });
                    }
                }
            }
            if let Some(denominator) = spec.ratio_denominator() {
                if denominator >= channel {
                    return Err(grana_fault::Fault::RatioReadsForward {
                        name: spec.name().to_string(),
                    });
                }
                if denominator == spec.source() {
                    return Err(grana_fault::Fault::RatioSelfDivide {
                        name: spec.name().to_string(),
                    });
                }
            }
            self.validate_distance(&spec)?;
            self.validate_operator_geometry(&spec)?;
            entries.push(match spec.bound_set() {
                Some(set) => {
                    let Some(object) = self.objects.get(set) else {
                        return Err(match spec.mask() {
                            Some(_) => grana_fault::Fault::MaskSetMissing {
                                name: spec.name().to_string(),
                            },
                            None => grana_fault::Fault::DistanceSetMissing {
                                name: spec.name().to_string(),
                            },
                        });
                    };
                    let gate = self.mask_gate(object)?;
                    let stamp = self.gate_stamp(object);
                    Derived::masked(spec, gate, self.mask_radius, stamp)
                }
                None => Derived::plain(spec),
            });
        }
        self.derived = entries;
        Ok(())
    }

    pub fn add_mask(
        &mut self,
        set: ObjectSetId,
        channel: usize,
    ) -> Result<usize, grana_fault::Fault> {
        if channel >= self.channels.len() {
            return Err(grana_fault::Fault::MaskChannelDataset);
        }
        let Some(object) = self.objects.get(set) else {
            return Err(grana_fault::Fault::MaskSetAbsent);
        };
        if object.detected() == 0 {
            return Err(grana_fault::Fault::MaskNoObjects {
                name: object.name().to_string(),
            });
        }
        if self
            .derived
            .iter()
            .any(|entry| entry.spec().mask() == Some(set) && entry.spec().source() == channel)
        {
            return Err(grana_fault::Fault::MaskAlready {
                object: object.name().to_string(),
                channel: self.dataset.channels()[channel].name().to_string(),
            });
        }
        let color = object.color();
        let gate = self.mask_gate(object)?;
        let stamp = self.gate_stamp(object);
        let source = self.dataset.channels()[channel].clone();
        let name = self.mask_name(&source, object);
        let intensity = mask_intensity(&source);
        let spec = DerivedSpec::masked(set, channel, name, color, intensity);
        let info = mask_info(spec.name(), color, &source);
        self.push_derived(Derived::masked(spec, gate, self.mask_radius, stamp), info)
    }

    pub fn add_derived(&mut self, spec: DerivedSpec) -> Result<usize, grana_fault::Fault> {
        if spec.mask().is_some() {
            return Err(grana_fault::Fault::MaskChannelBinds);
        }
        if spec.source() >= self.channels.len() {
            return Err(grana_fault::Fault::DerivedReadsDataset);
        }
        if spec
            .operation()
            .operands()
            .into_iter()
            .any(|operand| operand >= self.channels.len())
        {
            return Err(grana_fault::Fault::DerivedReadsDataset);
        }
        if let Some(classifier) = spec.pixel_classifier() {
            for stroke in classifier.strokes() {
                if stroke.frame() >= self.frame_count() {
                    return Err(grana_fault::Fault::PixelStrokeFrame {
                        frame: stroke.frame(),
                    });
                }
            }
        }
        if let Some(denominator) = spec.ratio_denominator() {
            if denominator >= self.channels.len() {
                return Err(grana_fault::Fault::RatioReadsDataset);
            }
            if denominator == spec.source() {
                return Err(grana_fault::Fault::RatioDistinct);
            }
        }
        if self
            .derived
            .iter()
            .any(|entry| entry.spec().name() == spec.name())
        {
            return Err(grana_fault::Fault::DerivedHeld {
                name: spec.name().to_string(),
            });
        }
        self.validate_distance(&spec)?;
        self.validate_operator_geometry(&spec)?;
        let info = spec.info(self.channel(spec.source()));
        let entry = match spec.bound_set() {
            Some(set) => {
                let object = self
                    .objects
                    .get(set)
                    .expect("a validated distance channel names an object set of the scene");
                let gate = self.mask_gate(object)?;
                let stamp = self.gate_stamp(object);
                Derived::masked(spec, gate, self.mask_radius, stamp)
            }
            None => Derived::plain(spec),
        };
        self.push_derived(entry, info)
    }

    fn push_derived(
        &mut self,
        entry: Derived,
        info: ChannelInfo,
    ) -> Result<usize, grana_fault::Fault> {
        if self.channels.len() >= CHANNEL_LIMIT {
            return Err(grana_fault::Fault::ChannelLimit {
                base: self.channels.len(),
                limit: CHANNEL_LIMIT,
            });
        }
        let mut channels = self.dataset.channels().to_vec();
        channels.push(info.clone());
        self.dataset = self.dataset.with_channels(channels);
        self.channels.push(channel_of(&info));
        self.distance_profiles.clear();
        self.coloc.grow_channel(self.channels.len());
        self.derived.push(entry);
        Ok(self.channels.len() - 1)
    }

    pub fn remove_derived(&mut self, channel: usize) -> Result<(), grana_fault::Fault> {
        if channel < self.base_channels || channel >= self.channels.len() {
            return Err(grana_fault::Fault::RemoveDerivedOnly);
        }
        let index = channel - self.base_channels;
        if self
            .derived
            .iter()
            .enumerate()
            .any(|(position, entry)| position > index && entry.spec().reads(channel))
        {
            return Err(grana_fault::Fault::DerivedReadByDerived);
        }
        if self.objects.iter().any(|set| {
            set.channel() >= channel
                || (!set.provenance().is_traced() && set.measured_channels() > channel)
        }) {
            return Err(grana_fault::Fault::DerivedMeasured);
        }
        if self.drifts.get(channel).is_some() {
            return Err(grana_fault::Fault::DerivedAligned);
        }
        self.derived.remove(index);
        self.channels.remove(channel);
        self.rebase_derived(channel);
        let infos = self
            .dataset
            .channels()
            .iter()
            .enumerate()
            .filter(|(position, _)| *position != channel)
            .map(|(_, info)| info.clone())
            .collect::<Vec<_>>();
        self.dataset = self.dataset.with_channels(infos);
        self.distance_profiles.clear();
        self.coloc.remove_channel(channel);
        self.clear_object_coloc_from(channel);
        if self.selected >= channel {
            self.selected = self.selected.saturating_sub(1);
        }
        Ok(())
    }

    fn rebase_derived(&mut self, removed: usize) {
        for entry in &mut self.derived {
            entry.rebase(removed);
        }
    }

    pub fn set_restore(
        &mut self,
        channel: usize,
        psf: Psf,
        iterations: u32,
    ) -> Result<bool, grana_fault::Fault> {
        let operation = Operation::Restore(RestoreSpec::new(psf, iterations));
        self.replace_operation(channel, operation, None, |operation| {
            operation.restore().is_some()
        })
    }

    pub fn set_distance(
        &mut self,
        channel: usize,
        max_distance: f32,
    ) -> Result<bool, grana_fault::Fault> {
        if channel < self.base_channels || channel >= self.channels.len() {
            return Err(grana_fault::Fault::OperatorDerivedOnly);
        }
        let Some(entry) = self.derived.get(channel - self.base_channels) else {
            return Err(grana_fault::Fault::DerivedMissing);
        };
        let Some(distance) = entry.spec().distance() else {
            return Err(grana_fault::Fault::OperatorKind {
                name: entry.spec().name().to_string(),
            });
        };
        if distance_halo(max_distance, self.dataset.spacing(), self.dataset.extent()).is_none() {
            return Err(grana_fault::Fault::DistanceRange {
                name: entry.spec().name().to_string(),
            });
        }
        let operation = Operation::Distance(DistanceSpec::new(max_distance, distance.set()));
        let intensity = Intensity::new(0.0, max_distance);
        self.replace_operation(channel, operation, Some(intensity), |operation| {
            operation.distance().is_some()
        })
    }

    pub fn set_smooth(&mut self, channel: usize, sigma: f32) -> Result<bool, grana_fault::Fault> {
        let operation = Operation::Smooth(crate::derived::SmoothSpec::new(sigma));
        self.replace_operation(channel, operation, None, |operation| {
            operation.smooth().is_some()
        })
    }

    pub fn set_threshold(
        &mut self,
        channel: usize,
        threshold: f32,
    ) -> Result<bool, grana_fault::Fault> {
        if channel < self.base_channels || channel >= self.channels.len() {
            return Err(grana_fault::Fault::OperatorDerivedOnly);
        }
        let Some(entry) = self.derived.get(channel - self.base_channels) else {
            return Err(grana_fault::Fault::DerivedMissing);
        };
        let name = entry.spec().name().to_string();
        if entry.spec().operation().threshold().is_none() {
            return Err(grana_fault::Fault::OperatorKind { name });
        }
        if !threshold.is_finite() {
            return Err(grana_fault::Fault::ThresholdValue { name });
        }
        let operation = Operation::Threshold(crate::derived::ThresholdSpec::new(threshold));
        self.replace_operation(channel, operation, None, |operation| {
            operation.threshold().is_some()
        })
    }

    pub fn set_median(&mut self, channel: usize, radius: f32) -> Result<bool, grana_fault::Fault> {
        if channel < self.base_channels || channel >= self.channels.len() {
            return Err(grana_fault::Fault::OperatorDerivedOnly);
        }
        let Some(entry) = self.derived.get(channel - self.base_channels) else {
            return Err(grana_fault::Fault::DerivedMissing);
        };
        let name = entry.spec().name().to_string();
        if entry.spec().operation().median().is_none() {
            return Err(grana_fault::Fault::OperatorKind { name });
        }
        if crate::derived::median_halo(radius, self.dataset.spacing(), self.dataset.extent())
            .is_none()
        {
            return Err(grana_fault::Fault::MedianRadius { name });
        }
        let operation = Operation::Median(crate::derived::MedianSpec::new(radius));
        self.replace_operation(channel, operation, None, |operation| {
            operation.median().is_some()
        })
    }

    pub fn set_morphology(
        &mut self,
        channel: usize,
        radius: f32,
    ) -> Result<bool, grana_fault::Fault> {
        if channel < self.base_channels || channel >= self.channels.len() {
            return Err(grana_fault::Fault::OperatorDerivedOnly);
        }
        let Some(entry) = self.derived.get(channel - self.base_channels) else {
            return Err(grana_fault::Fault::DerivedMissing);
        };
        let name = entry.spec().name().to_string();
        let Some(morphology) = entry.spec().morphology() else {
            return Err(grana_fault::Fault::OperatorKind { name });
        };
        if crate::derived::morphology_halo(
            morphology.kind(),
            radius,
            self.dataset.spacing(),
            self.dataset.extent(),
        )
        .is_none()
        {
            return Err(grana_fault::Fault::MorphologyRadius { name });
        }
        let operation = Operation::Morphology(crate::derived::MorphologySpec::new(
            morphology.kind(),
            radius,
        ));
        self.replace_operation(channel, operation, None, |operation| {
            operation.morphology().is_some()
        })
    }

    pub fn set_enhancement(
        &mut self,
        channel: usize,
        sigma: f32,
        intensity: Option<Intensity>,
    ) -> Result<bool, grana_fault::Fault> {
        if channel < self.base_channels || channel >= self.channels.len() {
            return Err(grana_fault::Fault::OperatorDerivedOnly);
        }
        let Some(entry) = self.derived.get(channel - self.base_channels) else {
            return Err(grana_fault::Fault::DerivedMissing);
        };
        let name = entry.spec().name().to_string();
        let Some(enhancement) = entry.spec().enhancement() else {
            return Err(grana_fault::Fault::OperatorKind { name });
        };
        if crate::derived::enhancement_halo(sigma, self.dataset.spacing(), self.dataset.extent())
            .is_none()
        {
            return Err(grana_fault::Fault::EnhanceSigma { name });
        }
        let operation =
            Operation::Enhance(crate::derived::EnhanceSpec::new(enhancement.kind(), sigma));
        self.replace_operation(channel, operation, intensity, |operation| {
            operation.enhancement().is_some()
        })
    }

    pub fn set_background(
        &mut self,
        channel: usize,
        radius: f32,
    ) -> Result<bool, grana_fault::Fault> {
        let operation = Operation::Background(crate::derived::BackgroundSpec::new(radius));
        self.replace_operation(channel, operation, None, |operation| {
            operation.background().is_some()
        })
    }

    pub fn set_ratio(
        &mut self,
        channel: usize,
        denominator: usize,
        intensity: Intensity,
    ) -> Result<bool, grana_fault::Fault> {
        if denominator >= self.channels.len()
            || denominator >= channel
            || denominator == self.derived_source(channel)?
        {
            return Err(grana_fault::Fault::RatioChannels);
        }
        let operation = Operation::Ratio(crate::derived::RatioSpec::new(denominator));
        self.replace_operation(channel, operation, Some(intensity), |operation| {
            operation.ratio().is_some()
        })
    }

    pub fn set_plugin_params(
        &mut self,
        channel: usize,
        params: Vec<f32>,
    ) -> Result<bool, grana_fault::Fault> {
        if channel < self.base_channels || channel >= self.channels.len() {
            return Err(grana_fault::Fault::OperatorDerivedOnly);
        }
        let Some(entry) = self.derived.get(channel - self.base_channels) else {
            return Err(grana_fault::Fault::DerivedMissing);
        };
        let Some(plugin) = entry.spec().operation().plugin() else {
            return Err(grana_fault::Fault::OperatorKind {
                name: entry.spec().name().to_string(),
            });
        };
        let operation = Operation::Plugin(crate::derived::PluginSpec::new(
            plugin.pinned().clone(),
            params,
        ));
        self.replace_operation(channel, operation, None, |operation| {
            operation.plugin().is_some()
        })
    }

    pub fn set_pixel_classifier(
        &mut self,
        channel: usize,
        classifier: crate::derived::PixelClassifierSpec,
    ) -> Result<bool, grana_fault::Fault> {
        if channel < self.base_channels
            || channel >= self.channels.len()
            || classifier
                .channels()
                .iter()
                .any(|feature| *feature >= channel)
        {
            return Err(grana_fault::Fault::DerivedReadsForward {
                name: self
                    .dataset
                    .channels()
                    .get(channel)
                    .map_or_else(String::new, |info| info.name().to_string()),
            });
        }
        let operation = Operation::PixelClassifier(classifier);
        self.replace_operation(channel, operation, None, |operation| {
            operation.pixel_classifier().is_some()
        })
    }

    pub fn set_operation(
        &mut self,
        channel: usize,
        operation: Operation,
        intensity: Option<Intensity>,
    ) -> Result<bool, grana_fault::Fault> {
        let kind = std::mem::discriminant(&operation);
        self.replace_operation(channel, operation, intensity, |held| {
            std::mem::discriminant(held) == kind
        })
    }

    fn replace_operation(
        &mut self,
        channel: usize,
        operation: Operation,
        intensity: Option<Intensity>,
        accepts: impl Fn(&Operation) -> bool,
    ) -> Result<bool, grana_fault::Fault> {
        if channel < self.base_channels || channel >= self.channels.len() {
            return Err(grana_fault::Fault::OperatorDerivedOnly);
        }
        let index = channel - self.base_channels;
        let Some(entry) = self.derived.get(index) else {
            return Err(grana_fault::Fault::DerivedMissing);
        };
        if !accepts(entry.spec().operation()) {
            return Err(grana_fault::Fault::OperatorKind {
                name: entry.spec().name().to_string(),
            });
        }
        let intensity = intensity.unwrap_or_else(|| entry.spec().intensity());
        if intensity.span() <= 0.0 {
            return Err(grana_fault::Fault::OperatorIntensity {
                name: entry.spec().name().to_string(),
            });
        }
        let spec = entry.spec().replacing(operation, intensity);
        let changed = spec != *entry.spec();
        if changed {
            let intensity = spec.intensity();
            self.derived[index] = Derived::plain(spec);
            if intensity != self.dataset.channels()[channel].intensity() {
                self.refresh_derived_info(channel);
            }
        }
        Ok(changed)
    }

    fn refresh_derived_info(&mut self, channel: usize) {
        let info = self.dataset.channels()[channel].clone();
        let intensity = self.derived[channel - self.base_channels]
            .spec()
            .intensity();
        let statistics = match info.statistics().semantics() {
            VoxelSemantics::Empty => Statistics::empty(),
            semantics => Statistics::declared(intensity, semantics),
        };
        let mut channels = self.dataset.channels().to_vec();
        channels[channel] = info.with_statistics(statistics);
        self.dataset = self.dataset.with_channels(channels);
        self.reset_window(channel);
    }

    fn derived_source(&self, channel: usize) -> Result<usize, grana_fault::Fault> {
        if channel < self.base_channels || channel >= self.channels.len() {
            return Err(grana_fault::Fault::OperatorDerivedOnly);
        }
        self.derived
            .get(channel - self.base_channels)
            .map(|entry| entry.spec().source())
            .ok_or(grana_fault::Fault::DerivedMissing)
    }

    pub fn sync_masks(&mut self) {
        for entry in &self.derived {
            let (Some(set), Some(channel)) = (entry.spec().bound_set(), entry.mask()) else {
                continue;
            };
            let Some(object) = self.objects.get(set) else {
                continue;
            };
            let stamp = self.gate_stamp(object);
            if channel.stamp() == stamp {
                continue;
            }
            if let Ok(gate) = self.mask_gate(object) {
                channel.refresh(gate, self.mask_radius, stamp);
            }
        }
    }

    pub fn mask_stamps(&self) -> Vec<u64> {
        self.derived
            .iter()
            .map(|entry| entry.mask().map_or(0, |mask| mask.stamp()))
            .collect()
    }

    pub fn damaged_channels(&self, roots: ChannelSet) -> ChannelSet {
        let mut channels = roots;
        for (index, entry) in self.derived.iter().enumerate() {
            let spec = entry.spec();
            if channels.iter().any(|channel| spec.reads(channel)) {
                channels = channels.with(self.base_channels + index);
            }
        }
        channels
    }

    pub fn mask_extents(&self, time: u32) -> Result<Vec<Option<MaskExtent>>, grana_fault::Fault> {
        self.derived
            .iter()
            .map(|entry| {
                let Some(set) = entry.spec().bound_set() else {
                    return Ok(None);
                };
                let Some(set) = self.objects.get(set) else {
                    return Ok(None);
                };
                let Some(frame) = set.frame_shared(time)? else {
                    return Ok(None);
                };
                let shape = frame
                    .shape()
                    .map_err(|error| grana_fault::Fault::external(error.to_string()))?;
                Ok(shape.bounds())
            })
            .collect()
    }

    pub fn mask_damage(
        &self,
        channels: ChannelSet,
        extents: &[Option<MaskExtent>],
        previous: &[Option<MaskExtent>],
    ) -> Option<Region> {
        let voxel = self.dataset.spacing();
        let spacing = Vec3::new(voxel.x(), voxel.y(), voxel.z());
        let mut margin = Vec3::splat(self.mask_radius) + spacing;
        let mut low = Vec3::splat(f32::INFINITY);
        let mut high = Vec3::splat(f32::NEG_INFINITY);
        let mut bounded = false;
        for channel in channels.iter() {
            let Some(index) = channel.checked_sub(self.base_channels) else {
                continue;
            };
            let Some(entry) = self.derived.get(index) else {
                continue;
            };
            margin += Vec3::splat(entry.spec().operation().spread()?);
            let held = extents
                .get(index)
                .copied()
                .flatten()
                .into_iter()
                .chain(previous.get(index).copied().flatten());
            for (near, far) in held {
                low = low.min(Vec3::from(near));
                high = high.max(Vec3::from(far));
                bounded = true;
            }
        }
        if !bounded {
            return None;
        }
        Some(Region::axis_aligned(low - margin, high + margin))
    }

    fn mask_name(&self, source: &ChannelInfo, object: &ObjectSet) -> String {
        self.unique_channel_name(&format!("{} in {}", source.name(), object.name()))
    }

    pub fn unique_channel_name(&self, base: &str) -> String {
        if !self
            .dataset
            .channels()
            .iter()
            .any(|channel| channel.name() == base)
        {
            return base.to_string();
        }
        (2..)
            .map(|ordinal| format!("{base} {ordinal}"))
            .find(|candidate| {
                !self
                    .dataset
                    .channels()
                    .iter()
                    .any(|channel| channel.name() == candidate)
            })
            .expect("a derived channel name is unique")
    }

    pub fn time(&self) -> u32 {
        self.time
    }

    pub fn space(&self) -> Space {
        self.dataset.space()
    }

    pub fn frame_count(&self) -> u32 {
        self.dataset.frame_count()
    }

    pub fn set_time(&mut self, time: u32) {
        assert!(time < self.frame_count(), "the frame lies inside the scene");
        if time == self.time {
            return;
        }
        self.time = time;
        if self
            .selections
            .iter()
            .any(|selection| matches!(selection.item, Item::Object(_)))
        {
            self.selections
                .retain(|selection| matches!(selection.item, Item::Track(_)));
            self.bump_selections();
        }
    }

    pub fn select_channel(&mut self, index: usize) {
        assert!(index < self.channels.len(), "channel index out of bounds");
        self.selected = index;
    }

    pub fn look(&self) -> Look {
        let channels = self
            .channels
            .iter()
            .map(|channel| {
                ChannelLook::toned(
                    channel.enabled,
                    channel.opacity,
                    channel.gamma,
                    channel.window,
                )
                .expect("a scene channel carries a plausible look")
            })
            .collect();
        let sets = self
            .objects
            .iter()
            .map(|set| {
                SetLook::checked(set.key().as_str(), set.visible(), set.opacity())
                    .expect("an object set carries a plausible look")
            })
            .collect();
        Look::complete(channels, sets, Some(self.exposure), Some(self.clip))
            .expect("a scene carries a plausible look")
    }

    pub fn apply_look(&mut self, look: &Look) -> bool {
        let mut changed = false;
        for (index, source) in look.channels().iter().enumerate() {
            let Some(channel) = self.channels.get_mut(index) else {
                break;
            };
            if channel.enabled != source.enabled() {
                channel.enabled = source.enabled();
                changed = true;
            }
            if channel.opacity != source.opacity() {
                channel.opacity = source.opacity();
                changed = true;
            }
            if self.dataset.channels()[index].indexed() {
                continue;
            }
            if let Some(gamma) = source.gamma()
                && channel.gamma != gamma
            {
                channel.set_gamma(gamma);
                changed = true;
            }
            if let Some(window) = source.window()
                && channel.window != window
            {
                channel.window = window;
                changed = true;
            }
        }
        let targets = look
            .sets()
            .iter()
            .filter_map(|source| {
                self.objects
                    .iter()
                    .find(|set| set.key().as_str() == source.key())
                    .map(|set| (set.id(), source))
            })
            .collect::<Vec<_>>();
        for (id, source) in targets {
            let set = self
                .objects
                .get_mut(id)
                .expect("the matched object set remains in the scene");
            let before = (set.visible(), set.opacity());
            set.set_visible(source.visible());
            set.set_opacity(source.opacity());
            changed |= before != (set.visible(), set.opacity());
        }
        if let Some(exposure) = look.exposure()
            && self.exposure != exposure
        {
            self.exposure = exposure;
            changed = true;
        }
        if let Some(clip) = look.clip()
            && self.clip != clip
        {
            self.clip = clip;
            changed = true;
        }
        changed
    }

    pub fn presentation(&self) -> Presentation {
        let channels = self
            .channels
            .iter()
            .enumerate()
            .map(|(index, channel)| {
                ChannelState::new(ChannelStateParts {
                    enabled: channel.enabled,
                    opacity: channel.opacity,
                    window: channel.window,
                    projection: channel.projection(),
                    gamma: channel.gamma,
                    equalized: channel.equalized,
                    tint: Some(channel.tint()),
                    transfer: match self.dataset.channels()[index].indexed() {
                        true => None,
                        false => Some(channel.transfer().clone()),
                    },
                })
            })
            .collect();
        Presentation::new(
            channels,
            self.selected,
            self.shading,
            self.exposure,
            self.clip,
        )
        .expect("a scene carries a plausible presentation")
    }

    pub fn apply_presentation(
        &mut self,
        presentation: &Presentation,
    ) -> Result<bool, crate::validate::SceneFault> {
        let checked = Presentation::new(
            presentation.channels().to_vec(),
            presentation.selected(),
            presentation.shading(),
            presentation.exposure(),
            presentation.clip(),
        )?;
        if checked.channels().len() != self.channels.len() {
            return Err(crate::validate::fault(
                "a view presentation carries another channel layout than its dataset",
            ));
        }
        if checked
            .channels()
            .iter()
            .enumerate()
            .any(|(index, channel)| {
                !self.dataset.channels()[index].indexed() && channel.transfer().is_none()
            })
        {
            return Err(crate::validate::fault(
                "a view presentation drops the transfer of a plain channel",
            ));
        }
        let before = self.presentation();
        let mut tints = Vec::with_capacity(self.channels.len());
        for (index, source) in checked.channels().iter().enumerate() {
            let info = &self.dataset.channels()[index];
            let channel = &mut self.channels[index];
            let tint = source
                .tint()
                .unwrap_or_else(|| self.dataset.channels()[index].tint());
            channel.enabled = source.enabled();
            channel.opacity = source.opacity();
            channel.set_projection(source.projection());
            channel.set_tint(tint);
            match (info.indexed(), source.transfer()) {
                (true, _) => {
                    channel.set_gamma(1.0);
                    channel.equalized = false;
                    channel.window = info.display();
                    channel.set_transfer(initial_transfer(info));
                }
                (false, Some(transfer)) => {
                    channel.set_gamma(source.gamma());
                    channel.equalized = source.equalized() && info.histogram().is_some();
                    channel.window = source.window();
                    channel.set_transfer(transfer.clone());
                }
                (false, None) => unreachable!("the presentation validated every plain channel"),
            }
            tints.push(tint);
        }
        self.retint_dataset(tints);
        self.selected = checked.selected();
        self.shading = checked.shading();
        self.exposure = checked.exposure();
        self.clip = checked.clip();
        Ok(self.presentation() != before)
    }

    pub fn set_window(&mut self, index: usize, start: f32, end: f32) {
        if self.channel(index).indexed() {
            self.channels[index].window = self.channel(index).display();
            return;
        }
        let data = self.dataset.channels()[index].intensity();
        let low = start.min(end).clamp(data.min(), data.max());
        let high = start.max(end).clamp(data.min(), data.max());
        let minimum = (data.span() * 1.0e-3).max(f32::EPSILON);
        let high = if high - low < minimum {
            (low + minimum).min(data.max())
        } else {
            high
        };
        if high - low <= 0.0 {
            return;
        }
        self.channels[index].window = Intensity::new(low, high);
    }

    pub fn reset_window(&mut self, index: usize) {
        let window = self.channel(index).display();
        self.channels[index].window = window;
    }

    pub fn percentile_window(&mut self, index: usize) -> bool {
        let Some(histogram) = self.channel(index).histogram() else {
            return false;
        };
        let low = histogram.quantile(PERCENTILE_LOW);
        let high = histogram.quantile(PERCENTILE_HIGH);
        if high <= low {
            return false;
        }
        self.set_window(index, low, high);
        true
    }

    pub fn set_channel_gamma(&mut self, index: usize, gamma: f32) -> bool {
        if self.channel(index).indexed() {
            return false;
        }
        self.channels[index].set_gamma(gamma);
        true
    }

    pub fn set_channel_equalized(&mut self, index: usize, equalized: bool) -> bool {
        if self.channel(index).indexed() {
            if equalized {
                return false;
            }
            self.channels[index].equalized = false;
            return true;
        }
        if equalized && self.channel(index).histogram().is_none() {
            return false;
        }
        self.channels[index].equalized = equalized;
        true
    }

    pub fn set_transfer(&mut self, index: usize, transfer: TransferFunction) {
        self.channels[index].set_transfer(transfer);
    }

    pub fn set_channel_projection(&mut self, index: usize, projection: Projection) {
        self.channels[index].set_projection(projection);
    }

    pub fn set_channel_tint(&mut self, index: usize, tint: [f32; 3]) {
        if self.channel(index).indexed() {
            return;
        }
        let mut channels = self.dataset.channels().to_vec();
        channels[index] = channels[index].clone().with_tint(tint);
        self.dataset = self.dataset.with_channels(channels);
        self.channels[index].retint(tint);
    }

    pub fn add_object(&mut self, kind: ObjectKind, channel: usize) -> ObjectSetId {
        let id = self.objects.add(kind, channel, &self.dataset);
        self.align(id);
        id
    }

    pub fn add_components(&mut self, channel: usize) -> Result<ObjectSetId, grana_fault::Fault> {
        let info =
            self.dataset
                .channels()
                .get(channel)
                .ok_or(grana_fault::Fault::ComponentsPresence {
                    name: channel.to_string(),
                })?;
        if info.semantics() != VoxelSemantics::Presence {
            return Err(grana_fault::Fault::ComponentsPresence {
                name: info.name().to_string(),
            });
        }
        let params = SurfaceParams::new(
            Threshold::absolute(0.5),
            Reach::of([0.0; 3]),
            0.0,
            0.0,
            SurfaceFilter::new(0.0, 0.0, 0.0, 0.0),
        );
        let mut ordinal = 1;
        let name = loop {
            let name = match ordinal {
                1 => "Components".to_string(),
                ordinal => format!("Components {ordinal}"),
            };
            if !self.objects.iter().any(|set| set.name() == name) {
                break name;
            }
            ordinal += 1;
        };
        let id = self.add_object(ObjectKind::Surfaces, channel);
        if let Some(set) = self.objects.get_mut(id) {
            set.set_params(ObjectParams::Surfaces(params));
        }
        self.rename_object(id, &name);
        Ok(id)
    }

    pub fn add_segment(&mut self, channel: usize, params: SegmentParams) -> ObjectSetId {
        let id = self.objects.segment(params, channel, &self.dataset);
        self.align(id);
        id
    }

    pub fn import_object(&mut self, label: &str) -> ObjectSetId {
        self.objects.import(label, self.selected, &self.dataset)
    }

    pub fn import_tracks(&mut self, file: &str, related: Vec<String>) -> ObjectSetId {
        self.objects
            .import_tracks(file, related, self.selected, &self.dataset)
    }

    pub fn import_graph(
        &mut self,
        file: &str,
        related: Vec<String>,
        kind: ObjectKind,
    ) -> ObjectSetId {
        self.objects
            .import_graph(file, related, kind, self.selected, &self.dataset)
    }

    pub fn import_localizations(&mut self, file: &str) -> ObjectSetId {
        self.objects
            .import_localizations(file, self.selected, &self.dataset)
    }

    pub fn localize_frames(
        &mut self,
        channel: usize,
        params: grana_object::LocalizationParams,
    ) -> ObjectSetId {
        assert!(
            channel < self.channels.len(),
            "a localization detection names an existing channel"
        );
        self.objects.localized(channel, params, &self.dataset)
    }

    pub fn object_state(&self, id: ObjectSetId) -> Option<SetState> {
        self.objects.set_state(id)
    }

    pub fn restore_object(&mut self, state: SetState) -> Result<bool, grana_fault::Fault> {
        if !self.objects.restore_set(state, &self.dataset)? {
            return Ok(false);
        }
        self.prune_mask_filter();
        self.sync_masks();
        self.sync_coloc_mask();
        self.validate_selections();
        Ok(true)
    }

    pub fn remove_object(&mut self, id: ObjectSetId) {
        if self
            .objects
            .get(id)
            .is_some_and(|set| set.provenance().is_traced())
        {
            return;
        }
        self.objects.remove(id);
        self.selections
            .retain(|selection| self.objects.get(selection.set).is_some());
        self.bump_selections();
        if self
            .mask
            .is_some_and(|mask| self.objects.get(mask).is_none())
        {
            self.mask = None;
        }
        self.prune_mask_filter();
        self.sync_coloc_mask();
        self.retain_masks(id);
        self.prune_morph_profiles();
        self.prune_distance_profiles();
    }

    pub fn rename_object(&mut self, id: ObjectSetId, name: &str) -> bool {
        self.objects.rename(id, name)
    }

    pub fn set_object_key(&mut self, id: ObjectSetId, key: ObjectSetKey) -> bool {
        self.objects.set_key(id, key)
    }

    pub fn rekey_object(&mut self, id: ObjectSetId) -> bool {
        self.objects.rekey(id)
    }

    pub fn clear_objects(&mut self) {
        self.derive_objects();
        self.coloc.clear();
        self.sync_coloc_mask();
    }

    fn derive_objects(&mut self) {
        self.objects = Objects::new();
        self.profiles.clear();
        self.distance_profiles.clear();
        self.ensure_traced_objects();
        self.mask = None;
        self.mask_filter = None;
        self.selections.clear();
        self.bump_selections();
        self.set_derived_layout(Vec::new())
            .expect("the base channels fit the channel limit");
    }

    pub fn reorder_object(&mut self, id: ObjectSetId, index: usize) -> bool {
        self.objects.reorder(id, index)
    }

    pub fn delete_object(
        &mut self,
        id: ObjectSetId,
        time: u32,
        object: ObjectId,
    ) -> Result<bool, grana_fault::Fault> {
        self.delete_objects(id, &[(time, vec![object])])
    }

    pub fn delete_objects(
        &mut self,
        id: ObjectSetId,
        plan: &[(u32, Vec<ObjectId>)],
    ) -> Result<bool, grana_fault::Fault> {
        let mut keeps = Vec::with_capacity(plan.len());
        for (time, objects) in plan {
            if objects.is_empty() {
                continue;
            }
            let held = match self.objects.get(id) {
                Some(set) => set.frame_shared(*time)?,
                None => None,
            };
            let frame = held.ok_or(grana_fault::Fault::DeleteFrameMissing { time: *time })?;
            let mut keep = vec![true; frame.object_count()];
            for object in objects {
                let index =
                    frame
                        .index_of(*object)
                        .ok_or(grana_fault::Fault::DeleteObjectMissing {
                            time: *time,
                            object: object.raw(),
                        })?;
                keep[index] = false;
            }
            keeps.push((*time, keep));
        }
        if self.objects.retain_objects(id, &keeps)? == 0 {
            return Ok(false);
        }
        self.settle_install(id);
        self.prune_morph_profiles();
        self.distance_profiles.remove(id);
        self.sync_coloc_mask();
        self.sync_masks();
        Ok(true)
    }

    pub fn copy_object(
        &mut self,
        id: ObjectSetId,
    ) -> Result<Option<ObjectSetId>, grana_fault::Fault> {
        let copied = self.objects.copy(id)?;
        if copied.is_some() {
            self.sync_masks();
        }
        Ok(copied)
    }

    pub fn filter_object(
        &mut self,
        id: ObjectSetId,
        suffix: &str,
        criteria: Criteria,
    ) -> Result<Option<ObjectSetId>, grana_fault::Fault> {
        self.objects.filter(id, suffix, criteria)
    }

    pub fn boolean_object(
        &mut self,
        left: ObjectSetId,
        right: ObjectSetId,
        operator: crate::SetOperator,
    ) -> Result<Option<ObjectSetId>, grana_fault::Fault> {
        self.objects.boolean(left, right, operator)
    }

    pub fn refresh_boolean(&mut self, id: ObjectSetId) -> Result<bool, grana_fault::Fault> {
        let changed = self.objects.refresh_boolean(id)?;
        if changed {
            self.prune_morph_profiles();
            self.distance_profiles.remove(id);
        }
        Ok(changed)
    }

    pub fn transformed_object(
        &mut self,
        id: ObjectSetId,
        suffix: &str,
        pinned: grana_plugin_api::Pinned,
        params: Vec<f32>,
    ) -> Result<Option<ObjectSetId>, grana_fault::Fault> {
        let transformed = self.objects.transformed(id, suffix, pinned, params)?;
        if transformed.is_some() {
            self.sync_masks();
        }
        Ok(transformed)
    }

    pub fn transform_spots(
        &self,
        source: ObjectSetId,
    ) -> Result<Vec<grana_plugin_api::SpotData>, grana_fault::Fault> {
        self.objects.transform_spots(source)
    }

    pub fn apply_transform(
        &mut self,
        set: ObjectSetId,
        moved: &[grana_plugin_api::SpotData],
    ) -> Result<bool, grana_fault::Fault> {
        let applied = self.objects.apply_transform(set, moved)?;
        if applied {
            self.prune_morph_profiles();
            self.distance_profiles.remove(set);
            self.sync_masks();
        }
        Ok(applied)
    }

    pub fn detection_root(&self, id: ObjectSetId) -> Option<ObjectSetId> {
        let mut current = id;
        loop {
            let set = self.objects.get(current)?;
            match set.provenance() {
                Provenance::Filtered { source, .. }
                | Provenance::Edited { source, .. }
                | Provenance::FilamentEdited { source, .. }
                | Provenance::SpotEdited { source, .. }
                | Provenance::Masked { source, .. }
                | Provenance::Transformed { source, .. } => {
                    current = *source;
                }
                Provenance::Detection
                | Provenance::Traced { .. }
                | Provenance::Segmented { .. }
                | Provenance::Imported { .. }
                | Provenance::Interop { .. }
                | Provenance::Localized { .. }
                | Provenance::Attached { .. }
                | Provenance::Copied { .. }
                | Provenance::Spines { .. }
                | Provenance::Merged { .. }
                | Provenance::Boolean { .. } => {
                    return Some(current);
                }
            }
        }
    }

    pub fn dependents(&self, id: ObjectSetId) -> Vec<ObjectSetId> {
        self.objects.dependents(id)
    }

    pub fn masked_object(
        &mut self,
        source: ObjectSetId,
        suffix: &str,
        strokes: Vec<MaskEdit>,
    ) -> Result<Option<ObjectSetId>, grana_fault::Fault> {
        let Some(masked) = self.objects.masked(source, suffix, strokes)? else {
            return Ok(None);
        };
        self.selections.clear();
        self.bump_selections();
        self.sync_coloc_mask();
        self.sync_masks();
        Ok(Some(masked))
    }

    pub fn replan_masked(&mut self, id: ObjectSetId, strokes: Vec<MaskEdit>) -> bool {
        let changed = self.objects.replan_masked(id, strokes);
        if changed {
            self.prune_morph_profiles();
            self.distance_profiles.remove(id);
        }
        changed
    }

    pub fn refresh_filtered(&mut self, id: ObjectSetId) -> Result<bool, grana_fault::Fault> {
        let Some(set) = self.objects.get(id) else {
            return Ok(false);
        };
        let Provenance::Filtered { source, criteria } = set.provenance().clone() else {
            return Ok(false);
        };
        let Some(filtered) = self.objects.get(source) else {
            return Err(grana_fault::Fault::FilterSourceLeft {
                name: set.name().to_string(),
            });
        };
        let ids = filtered.id_frames();
        let params = filtered.params();
        if ids.iter().all(ObjectIds::is_empty) {
            for time in 0..self.frame_count() {
                self.install_optional(id, time, None)?;
            }
            if let Some(set) = self.objects.get_mut(id) {
                set.set_params(params);
            }
            self.prune_morph_profiles();
            self.distance_profiles.remove(id);
            return Ok(true);
        }
        let tracks = filtered.tracks().map(|layer| layer.set());
        let mut groups = Vec::new();
        if criteria.group() == Group::Molecule {
            for time in 0..self.frame_count() {
                let frame = filtered.frame_shared(time)?;
                groups.push(match frame {
                    Some(frame) => frame.spots_of().iter().map(|spot| spot.group()).collect(),
                    None => Vec::new(),
                });
            }
        }
        let table = self.table(source, criteria.group(), Aggregate::MEAN)?;
        let keep = criteria.keep(&table, tracks, &groups, &ids)?;
        if keep.iter().flatten().all(|kept| !kept) {
            return Err(grana_fault::Fault::FilterKeepsNone {
                derived: set.name().to_string(),
                source: filtered.name().to_string(),
            });
        }
        for time in 0..self.frame_count() {
            let frame = match self.objects.get(source) {
                Some(set) => set.frame_shared(time)?,
                None => None,
            };
            let pruned = match frame {
                Some(frame) => frame
                    .retain(&keep[time as usize])
                    .map_err(|error| grana_fault::Fault::external(error.to_string()))?,
                None => None,
            };
            self.install_optional(id, time, pruned)?;
        }
        if let Some(set) = self.objects.get_mut(id) {
            set.set_params(params);
        }
        self.apply_curation(id)?;
        self.prune_morph_profiles();
        self.distance_profiles.remove(id);
        Ok(true)
    }

    pub fn merge_objects(
        &mut self,
        source: ObjectSetId,
        target: ObjectSetId,
    ) -> Result<(), grana_fault::Fault> {
        if self
            .derived
            .iter()
            .any(|entry| entry.spec().mask() == Some(source))
        {
            return Err(grana_fault::Fault::DerivedMasksMerge);
        }
        self.objects.merge(source, target)?;
        if self.mask == Some(source) {
            self.mask = None;
        }
        self.selections.retain(|selection| selection.set != source);
        self.bump_selections();
        self.prune_mask_filter();
        self.sync_coloc_mask();
        self.sync_masks();
        self.prune_morph_profiles();
        self.distance_profiles.remove(source);
        self.distance_profiles.remove(target);
        Ok(())
    }

    pub fn edited_object(
        &mut self,
        source: ObjectSetId,
        suffix: &str,
        edits: Vec<SurfaceEdit>,
    ) -> Result<Option<ObjectSetId>, grana_fault::Fault> {
        let Some(edited) = self.objects.edited(source, suffix, edits)? else {
            return Ok(None);
        };
        self.selections.clear();
        self.bump_selections();
        self.sync_coloc_mask();
        self.sync_masks();
        Ok(Some(edited))
    }

    pub fn replan_object(&mut self, id: ObjectSetId, edits: Vec<SurfaceEdit>) -> bool {
        let changed = self.objects.replan(id, edits);
        if changed {
            self.prune_morph_profiles();
            self.distance_profiles.remove(id);
        }
        changed
    }

    pub fn edited_filament_object(
        &mut self,
        source: ObjectSetId,
        suffix: &str,
        edits: Vec<grana_object::FilamentEdit>,
    ) -> Result<Option<ObjectSetId>, grana_fault::Fault> {
        let Some(edited) = self.objects.filament_edited(source, suffix, edits)? else {
            return Ok(None);
        };
        self.selections.clear();
        self.bump_selections();
        self.sync_coloc_mask();
        self.sync_masks();
        Ok(Some(edited))
    }

    pub fn replan_filament_object(
        &mut self,
        id: ObjectSetId,
        edits: Vec<grana_object::FilamentEdit>,
    ) -> bool {
        let changed = self.objects.replan_filament(id, edits);
        if changed {
            self.prune_morph_profiles();
            self.distance_profiles.remove(id);
        }
        changed
    }

    pub fn spined_object(
        &mut self,
        source: ObjectSetId,
        suffix: &str,
        edits: Vec<grana_object::SpineEdit>,
    ) -> Result<Option<ObjectSetId>, grana_fault::Fault> {
        let Some(spines) = self.objects.spined(source, suffix, edits)? else {
            return Ok(None);
        };
        self.selections.clear();
        self.bump_selections();
        self.sync_coloc_mask();
        self.sync_masks();
        Ok(Some(spines))
    }

    pub fn replan_spines_object(
        &mut self,
        id: ObjectSetId,
        edits: Vec<grana_object::SpineEdit>,
    ) -> bool {
        let changed = self.objects.replan_spines(id, edits);
        if changed {
            self.prune_morph_profiles();
            self.distance_profiles.remove(id);
        }
        changed
    }

    pub fn spot_edited_object(
        &mut self,
        source: ObjectSetId,
        suffix: &str,
        edits: Vec<grana_object::SpotEdit>,
    ) -> Result<Option<ObjectSetId>, grana_fault::Fault> {
        let Some(edited) = self.objects.spot_edited(source, suffix, edits)? else {
            return Ok(None);
        };
        self.selections.clear();
        self.bump_selections();
        self.sync_coloc_mask();
        self.sync_masks();
        Ok(Some(edited))
    }

    pub fn replan_spot_object(
        &mut self,
        id: ObjectSetId,
        edits: Vec<grana_object::SpotEdit>,
    ) -> bool {
        let changed = self.objects.replan_spot_edited(id, edits);
        if changed {
            self.prune_morph_profiles();
            self.distance_profiles.remove(id);
        }
        changed
    }

    pub fn duplicate_object(
        &mut self,
        id: ObjectSetId,
    ) -> Result<Option<ObjectSetId>, grana_fault::Fault> {
        self.copy_object(id)
    }

    pub fn set_detection_mask(&mut self, id: ObjectSetId, mask: Option<ObjectSetId>) {
        if let Some(mask) = mask {
            assert!(mask != id, "an object set is not detected inside itself");
        }
        if let Some(set) = self.objects.get_mut(id) {
            set.set_detection_mask(mask);
        }
    }

    pub fn set_object_meshes(&mut self, id: ObjectSetId, meshes: Vec<grana_mesh::Format>) -> bool {
        self.objects
            .get_mut(id)
            .is_some_and(|set| set.set_meshes(meshes))
    }

    pub fn set_object_track_exports(
        &mut self,
        id: ObjectSetId,
        exports: Vec<crate::TrackExport>,
    ) -> bool {
        self.objects
            .get_mut(id)
            .is_some_and(|set| set.set_track_exports(exports))
    }

    pub fn set_object_spatialdata(&mut self, id: ObjectSetId, spatialdata: bool) -> bool {
        self.objects
            .get_mut(id)
            .is_some_and(|set| set.set_spatialdata(spatialdata))
    }

    pub fn set_mask(&mut self, source: Option<ObjectSetId>) {
        if let Some(source) = source {
            assert!(
                self.objects.get(source).is_some(),
                "an analysis mask names an object set of the scene"
            );
        }
        if self.mask != source {
            self.mask_filter = None;
        }
        self.mask = source;
        self.sync_coloc_mask();
    }

    pub fn set_mask_filter(&mut self, filter: Option<MaskFilter>) -> bool {
        match filter {
            Some(filter) => {
                let Some(mask) = self.mask else {
                    return false;
                };
                let Some(set) = self.objects.get(mask) else {
                    return false;
                };
                if self.objects.get(filter.target()).is_none()
                    || set.relation(filter.target(), filter.shift()).is_none()
                {
                    return false;
                }
                if self.mask_filter == Some(filter) {
                    return false;
                }
                self.mask_filter = Some(filter);
            }
            None => {
                if self.mask_filter.is_none() {
                    return false;
                }
                self.mask_filter = None;
            }
        }
        self.sync_coloc_mask();
        true
    }

    pub(crate) fn mask_filter_held(&self) -> Option<MaskFilter> {
        let filter = self.mask_filter?;
        let set = self.objects.get(self.mask?)?;
        (self.objects.get(filter.target()).is_some()
            && set.relation(filter.target(), filter.shift()).is_some())
        .then_some(filter)
    }

    pub(crate) fn prune_mask_filter(&mut self) {
        self.mask_filter = self.mask_filter_held();
    }

    pub fn set_mask_radius(&mut self, radius: f32) -> bool {
        assert!(
            radius.is_finite() && radius >= 0.0,
            "an analysis mask grows by a finite radius"
        );
        if self.mask_radius == radius {
            return false;
        }
        self.mask_radius = radius;
        self.sync_coloc_mask();
        true
    }

    pub fn set_object_hidden(
        &mut self,
        id: ObjectSetId,
        time: u32,
        ids: &[ObjectId],
        hidden: bool,
    ) -> Result<bool, grana_fault::Fault> {
        self.objects.set_hidden(id, time, ids, hidden)
    }

    pub fn clear_hidden(&mut self, id: ObjectSetId) -> bool {
        self.objects.clear_hidden(id)
    }

    pub fn hidden_count(&self, id: ObjectSetId) -> usize {
        self.objects.get(id).map_or(0, ObjectSet::hidden_count)
    }

    pub fn set_label_metric(&mut self, id: ObjectSetId, metric: Option<ColumnKey>) -> bool {
        let Some(set) = self.objects.get(id) else {
            return false;
        };
        if let Some(metric) = &metric {
            let columns = crate::catalog::object_columns(self, set);
            assert!(
                columns.iter().any(|column| column.key() == metric.key())
                    || self.pending_coloc_column(set, metric),
                "the object label names a column of its measurement table"
            );
        }
        self.objects.set_label_metric(id, metric)
    }

    fn pending_coloc_column(&self, set: &ObjectSet, key: &ColumnKey) -> bool {
        let channels = self.dataset.channels()[..set.measured_channels()]
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>();
        let keys = channel_keys(&channels);
        ColocMetric::ALL.into_iter().any(|metric| {
            (0..channels.len()).any(|a| {
                (0..channels.len()).any(|b| {
                    a != b
                        && metric.column(ColocPair::new(a, b), &channels, &keys).key() == key.key()
                })
            })
        })
    }

    pub fn set_object_material(&mut self, id: ObjectSetId, material: Material) -> bool {
        self.objects.get_mut(id).is_some_and(|set| {
            let previous = set.material();
            set.set_material(material);
            set.material() != previous
        })
    }

    pub fn set_object_coloring(&mut self, id: ObjectSetId, coloring: Coloring<ColumnKey>) -> bool {
        let Some(set) = self.objects.get(id) else {
            return false;
        };
        if let Some(metric) = coloring.metric() {
            let columns = crate::catalog::object_columns(self, set);
            assert!(
                columns.iter().any(|column| column.key() == metric.key())
                    || self.pending_coloc_column(set, &metric),
                "the object color names a column of its measurement table"
            );
        }
        self.objects.set_object_coloring(id, coloring)
    }

    pub fn set_track_coloring(&mut self, id: ObjectSetId, coloring: Coloring<ColumnKey>) -> bool {
        let Some(set) = self.objects.get(id) else {
            return false;
        };
        if let Some(metric) = coloring.metric() {
            let columns = crate::catalog::scene_track_columns(self, set);
            assert!(
                columns.iter().any(|column| column.key() == metric.key())
                    || self.pending_coloc_column(set, &metric),
                "the track color names a column of its track table"
            );
        }
        self.objects
            .get_mut(id)
            .is_some_and(|set| set.set_track_coloring(coloring))
    }

    pub fn object_columns(&self, id: ObjectSetId) -> Result<Vec<Column>, grana_fault::Fault> {
        let set = self.objects.get(id).ok_or(grana_fault::Fault::SetLeft)?;
        Ok(crate::catalog::object_columns(self, set))
    }

    pub fn track_columns(&self, id: ObjectSetId) -> Result<Vec<Column>, grana_fault::Fault> {
        let set = self.objects.get(id).ok_or(grana_fault::Fault::SetLeft)?;
        Ok(crate::catalog::scene_track_columns(self, set))
    }

    pub fn set_label_export(&mut self, id: ObjectSetId, export: Option<LabelExport>) -> bool {
        self.objects
            .get_mut(id)
            .is_some_and(|set| set.set_label_export(export))
    }

    pub fn set_object_provenance(&mut self, id: ObjectSetId, provenance: Provenance) -> bool {
        self.objects.get_mut(id).is_some_and(|set| {
            if set.provenance() == &provenance {
                return false;
            }
            set.set_provenance(provenance);
            true
        })
    }

    fn column_table(
        &self,
        id: ObjectSetId,
        group: Group,
        aggregate: Aggregate,
    ) -> Result<Arc<Table>, grana_fault::Fault> {
        let set = self.objects.get(id).ok_or(grana_fault::Fault::SetLeft)?;
        let revision = self.table_revision(id).ok_or(grana_fault::Fault::SetLeft)?;
        let shape = set.shape().raw();
        let key = (id, group.index(), aggregate.index());
        {
            let cache = self.table_cache.lock_or_reset(|cache| cache.clear());
            if let Some(entry) = cache.get(&key)
                && entry.revision == revision
                && entry.shape == shape
            {
                return Ok(Arc::clone(&entry.table));
            }
        }
        let request = match TableRequest::of(self, id, group, aggregate)? {
            crate::table_request::TableRequestOutcome::Ready(request) => *request,
            crate::table_request::TableRequestOutcome::Missing => {
                return Err(grana_fault::Fault::SetLeft);
            }
            crate::table_request::TableRequestOutcome::Ungrouped => {
                let name = self
                    .objects
                    .get(id)
                    .expect("an ungrouped table names its present object set")
                    .name()
                    .to_string();
                return Err(grana_fault::Fault::TableUngrouped { set: name });
            }
        };
        let table = Arc::new(request.build_columns()?);
        let mut cache = self.table_cache.lock_or_reset(|cache| cache.clear());
        cache.retain(|(set_id, _, _), _| self.objects.get(*set_id).is_some());
        cache.insert(
            key,
            CachedTable {
                revision,
                shape,
                table: Arc::clone(&table),
            },
        );
        Ok(table)
    }

    pub fn object_colors(
        &self,
        set: &ObjectSet,
    ) -> Result<Option<Vec<[f32; 3]>>, grana_fault::Fault> {
        if let Some(channel) = set.provenance().traced_channel() {
            let Some(info) = self.dataset.channels().get(channel) else {
                return Ok(None);
            };
            if let Some(table) = info.color_table() {
                let colors = table.colors();
                let fallback = colors.last().copied().unwrap_or(info.tint());
                let Some(frame) = set.frame_handle(self.time) else {
                    return Ok(None);
                };
                return Ok(Some(
                    frame
                        .ids()
                        .as_slice()
                        .iter()
                        .map(|id| colors.get(id.raw() as usize).copied().unwrap_or(fallback))
                        .collect(),
                ));
            }
        }
        let Some(metric) = set.object_coloring().metric() else {
            return Ok(None);
        };
        let Some(frame) = set.frame_handle(self.time) else {
            return Ok(None);
        };
        if metric.is_object() {
            return Ok(Some(
                frame
                    .ids()
                    .as_slice()
                    .iter()
                    .map(|id| identity(id.raw()))
                    .collect(),
            ));
        }
        let table = self.column_table(set.id(), Group::Object, Aggregate::MEAN)?;
        let Some(column) = table.column(metric.key()) else {
            return Ok(None);
        };
        let data = table.materialize(column);
        let metadata = &table.columns()[column];
        let coloring = set.object_coloring();
        let extent = effective_extent(coloring.manual(), metadata, table.extent(column));
        let values = (0..frame.objects()).map(|object| {
            table
                .row_of_object(self.time, object)
                .and_then(|row| data[row as usize].present())
                .unwrap_or(f64::NAN)
        });
        Ok(Some(crate::color::classify(
            coloring,
            metadata,
            extent,
            values,
            set.color(),
        )))
    }

    pub fn object_extent(&self, set: &ObjectSet) -> Result<Option<Extent>, grana_fault::Fault> {
        let Some(metric) = set.object_coloring().metric() else {
            return Ok(None);
        };
        if metric.is_object() {
            return Ok(None);
        }
        if let Some(manual) = set.object_coloring().manual() {
            return Ok(Some(manual));
        }
        let table = self.column_table(set.id(), Group::Object, Aggregate::MEAN)?;
        let Some(column) = table.column(metric.key()) else {
            return Ok(None);
        };
        if table.columns()[column].categories().is_some() {
            return Ok(None);
        }
        Ok(table
            .extent(column)
            .map(|(low, high)| (low as f32, high as f32)))
    }

    pub fn label_column(&self, set: &ObjectSet) -> Result<Option<Column>, grana_fault::Fault> {
        let Some(metric) = set.label_metric() else {
            return Ok(None);
        };
        if metric.is_object() {
            return Ok(Some(Column::new("object", OBJECT_KEY, Unit::Count, 0)));
        }
        let table = self.column_table(set.id(), Group::Object, Aggregate::MEAN)?;
        Ok(table
            .column(metric.key())
            .map(|column| table.columns()[column].clone()))
    }

    pub fn label_values(
        &self,
        set: &ObjectSet,
    ) -> Result<Option<Arc<Vec<f32>>>, grana_fault::Fault> {
        let Some(metric) = set.label_metric() else {
            return Ok(None);
        };
        let Some(frame) = set.frame_handle(self.time) else {
            return Ok(None);
        };
        if metric.is_object() {
            return Ok(Some(Arc::new(
                frame
                    .ids()
                    .as_slice()
                    .iter()
                    .map(|id| id.raw() as f32)
                    .collect(),
            )));
        }
        let table = self.column_table(set.id(), Group::Object, Aggregate::MEAN)?;
        let Some(column) = table.column(metric.key()) else {
            return Ok(None);
        };
        let data = table.materialize(column);
        let mut values = vec![f32::NAN; frame.objects()];
        for (object, value) in values.iter_mut().enumerate().take(frame.objects()) {
            if let Some(row) = table.row_of_object(self.time, object) {
                *value = data[row as usize]
                    .present()
                    .map_or(f32::NAN, |value| value as f32);
            }
        }
        Ok(Some(Arc::new(values)))
    }

    pub fn track_extent(&self, set: &ObjectSet) -> Result<Option<Extent>, grana_fault::Fault> {
        let Some(metric) = set.track_coloring().metric() else {
            return Ok(None);
        };
        if let Some(manual) = set.track_coloring().manual() {
            return Ok(Some(manual));
        }
        let aggregate = crate::catalog::scene_track_aggregate(self, set, metric.key());
        let table = self.column_table(set.id(), Group::Track, aggregate)?;
        let Some(column) = table.column(metric.key()) else {
            return Ok(None);
        };
        if table.columns()[column].categories().is_some() {
            return Ok(None);
        }
        Ok(table
            .extent(column)
            .map(|(low, high)| (low as f32, high as f32)))
    }

    pub fn track_colors(
        &self,
        set: &ObjectSet,
    ) -> Result<Option<Vec<[f32; 3]>>, grana_fault::Fault> {
        let Some(metric) = set.track_coloring().metric() else {
            return Ok(None);
        };
        let Some(layer) = set.tracks() else {
            return Ok(None);
        };
        let aggregate = crate::catalog::scene_track_aggregate(self, set, metric.key());
        let table = self.column_table(set.id(), Group::Track, aggregate)?;
        let Some(column) = table.column(metric.key()) else {
            return Ok(None);
        };
        let data = table.materialize(column);
        let metadata = &table.columns()[column];
        let coloring = set.track_coloring();
        let extent = effective_extent(coloring.manual(), metadata, table.extent(column));
        let values = layer.set().tracks().iter().map(|track| {
            table
                .row_of_track(track.id())
                .and_then(|row| data[row as usize].present())
                .unwrap_or(f64::NAN)
        });
        Ok(Some(crate::color::classify(
            coloring,
            metadata,
            extent,
            values,
            set.color(),
        )))
    }

    pub fn child_sets(&self, id: ObjectSetId) -> Vec<ObjectSetId> {
        self.objects.child_sets(id)
    }

    pub fn table_revision(&self, id: ObjectSetId) -> Option<u64> {
        self.objects.table_revision(id)
    }

    pub fn child_count(
        &self,
        parent: ObjectSetId,
        child: ObjectSetId,
    ) -> Result<Option<usize>, grana_fault::Fault> {
        let Some(child_set) = self.objects.get(child) else {
            return Ok(None);
        };
        let Some(frame) = child_set.frame_shared(self.time)? else {
            return Ok(None);
        };
        let Some(parent_set) = self.objects.get(parent) else {
            return Ok(None);
        };
        let Some(parents) = parent_set.frame_shared(self.time)? else {
            return Ok(None);
        };
        let Some(query) = self.objects.child(parent, child, self.time, &frame) else {
            return Ok(None);
        };
        let values = query.values(&parents.objects(), grana_measure::ChildField::Count);
        if values.iter().any(|value| !value.is_finite()) {
            return Ok(None);
        }
        Ok(Some(values.iter().sum::<f64>() as usize))
    }

    pub fn set_region(&mut self, region: Region) {
        if self.region == region {
            return;
        }
        self.region = region;
        self.coloc.clear();
        self.clear_object_coloc_all();
        self.distance_profiles.clear();
    }

    pub fn region_scope(&self) -> Option<Region> {
        self.region.enabled().then_some(self.region)
    }

    pub fn measure_bounds(&self) -> (Vec3, Vec3) {
        match self.region_scope() {
            Some(region) => region.bounds(),
            None => {
                let half = 0.5 * self.dataset.world_size();
                (-half, half)
            }
        }
    }

    pub fn set_clip(&mut self, clip: Clip) {
        self.clip = clip;
    }

    pub fn calibration_origin(&self) -> CalibrationOrigin {
        self.calibration_origin
    }

    pub fn set_calibration_origin(&mut self, origin: CalibrationOrigin) -> bool {
        if self.calibration_origin == origin {
            return false;
        }
        self.calibration_origin = origin;
        true
    }

    pub fn recalibrate(
        &mut self,
        spacing: Spacing,
        retention: Retention,
    ) -> Result<bool, grana_fault::Fault> {
        let calibration = self.dataset.pyramid().calibration();
        let calibration = match calibration.measured() {
            true => calibration,
            false => Calibration::Declared,
        };
        if self.dataset.spacing() == spacing && self.dataset.pyramid().calibration() == calibration
        {
            return Ok(false);
        }
        if retention == Retention::Results
            && let Some(block) = self.recalibration_block(spacing)
        {
            return Err(grana_fault::Fault::RecalibrationBlocked {
                work: block.work().to_string(),
            });
        }
        let previous = self.dataset.spacing();
        let stretch = Stretch::between(spacing, previous);
        if retention == Retention::Scale
            && let Some(reason) = self.rescaling_block(stretch)
        {
            return Err(reason);
        }
        if !stretch.is_uniform() && self.mask_radius > 0.0 {
            return Err(grana_fault::Fault::MaskRadiusAxis);
        }
        let Some(region) = self.region.scaled(stretch) else {
            return Err(grana_fault::Fault::RegionRotated);
        };
        let clip = self.clip.scaled(stretch);
        if retention == Retention::None {
            self.discard_results();
        }
        self.dataset = self.dataset.with_calibration(spacing, calibration);
        self.region = region;
        self.clip = clip;
        self.mask_radius = match stretch.scalar() {
            Some(factor) => self.mask_radius * factor,
            None => {
                assert!(
                    self.mask_radius == 0.0,
                    "a non-uniform voxel size cannot carry an analysis mask radius"
                );
                0.0
            }
        };

        match retention {
            Retention::Scale => self.scale_results(stretch)?,
            Retention::Results | Retention::None => self.derive_objects(),
        }
        self.calibration_origin = CalibrationOrigin::User;
        self.coloc.clear();
        self.sync_coloc_mask();
        Ok(true)
    }

    pub fn retime(&mut self, frame_interval: f32) -> Result<bool, grana_fault::Fault> {
        if !(frame_interval.is_finite() && frame_interval > 0.0) {
            return Err(grana_fault::Fault::FrameInterval);
        }
        if self.dataset.frame_interval() == frame_interval {
            return Ok(false);
        }
        self.dataset = self.dataset.with_frame_interval(frame_interval);
        self.objects.retime(frame_interval);
        Ok(true)
    }

    fn scale_results(&mut self, stretch: Stretch) -> Result<(), grana_fault::Fault> {
        self.annotations = self.annotations.scaled(stretch);
        self.drifts = self.drifts.scaled(stretch);
        self.registration = self.registration.scaled(stretch);
        self.overlays = self.overlays.scaled(stretch);
        self.derived = self
            .derived
            .iter()
            .map(|entry| entry.scaled(stretch))
            .collect();

        self.mask_filter = self.mask_filter.map(|filter| filter.scaled(stretch));
        self.objects.scaled(stretch, &self.dataset)?;
        self.refresh_morph_profiles()?;
        match stretch.scalar() {
            Some(factor) => {
                self.distance_profiles.scaled(factor);
            }
            None => {
                self.distance_profiles.clear();
            }
        }
        self.sync_masks();
        Ok(())
    }

    fn rescaling_block(&self, stretch: Stretch) -> Option<grana_fault::Fault> {
        if stretch.is_uniform() {
            return None;
        }
        let mut blocked: Vec<grana_fault::Fault> = Vec::new();
        let holds = |kind: ObjectKind| {
            self.objects
                .iter()
                .any(|set| set.kind() == kind && set.detected() > 0)
        };
        if self.derived.iter().any(|entry| {
            entry.spec().smooth().is_some()
                || entry.spec().median().is_some()
                || entry.spec().morphology().is_some()
                || entry.spec().enhancement().is_some()
                || entry.spec().background().is_some()
        }) {
            blocked.push(grana_fault::Fault::RescaleScalarLength);
        }
        if self
            .derived
            .iter()
            .any(|entry| entry.spec().pixel_classifier().is_some())
        {
            blocked.push(grana_fault::Fault::RescaleClassifier);
        }
        if self.mask_radius > 0.0 {
            blocked.push(grana_fault::Fault::RescaleMaskRadius);
        }
        if self.objects.iter().any(|set| {
            set.kind() == ObjectKind::Surfaces
                && matches!(
                    set.params(),
                    ObjectParams::Surfaces(params)
                        if params.opening() > 0.0 || params.closing() > 0.0
                )
        }) {
            blocked.push(grana_fault::Fault::RescaleSurfaceRadius);
        }
        if self
            .objects
            .iter()
            .any(|set| set.kind() == ObjectKind::Filaments)
        {
            blocked.push(grana_fault::Fault::RescaleFilamentLength);
        }
        if self.objects.iter().any(|set| set.localization().is_some()) {
            blocked.push(grana_fault::Fault::RescaleLocalizationLength);
        }
        if holds(ObjectKind::Cells)
            && let Some(fault) = self.objects.nucleus_fault()
        {
            blocked.push(fault);
        }

        if blocked.is_empty() {
            return None;
        }
        Some(grana_fault::Fault::RecalibrationScaling { blocked })
    }

    fn discard_results(&mut self) {
        self.annotations.clear();
        self.profiles.clear();
        self.distance_profiles.clear();
        self.drifts = Drifts::new();
        self.registration = Registration::default();
        self.overlays.clear();
        self.derived.clear();
    }

    pub fn recalibration_block(&self, spacing: Spacing) -> Option<RetentionBlock> {
        let stretch = Stretch::between(spacing, self.dataset.spacing());
        let mut work = Vec::new();
        let analysed = self
            .objects
            .iter()
            .filter(|set| set.provenance().traced_channel().is_none())
            .count();
        if analysed > 0 {
            work.push(format!("{analysed} analysed object sets"));
        }
        if !self.annotations.is_empty() {
            work.push(format!("{} annotations", self.annotations.len()));
        }
        if !self.profiles.is_empty() {
            work.push(format!("{} morphology profiles", self.profiles.len()));
        }
        if !self.distance_profiles.is_empty() {
            work.push(format!(
                "{} distance profiles",
                self.distance_profiles.len()
            ));
        }
        if !self.drifts.is_empty() {
            work.push("a drift correction".to_string());
        }
        if !self.registration.is_empty() {
            work.push("a channel registration".to_string());
        }
        if !self.derived.is_empty() {
            work.push(format!("{} derived channels", self.derived.len()));
        }
        if self.mask_filter.is_some() {
            work.push("an analysis mask".to_string());
        }
        if !self.overlays.is_empty() {
            work.push("object overlays".to_string());
        }
        if work.is_empty() {
            return None;
        }
        Some(RetentionBlock {
            work: work.join(", "),
            blocked: self.rescaling_block(stretch).map(|fault| fault.to_string()),
        })
    }

    pub fn drifts(&self) -> &Drifts {
        &self.drifts
    }

    pub fn drift(&self, channel: usize) -> Option<&Drift> {
        self.drifts.get(channel)
    }

    pub fn drift_warps(&self, time: u32) -> grana_warp::Warps {
        self.drifts.warps(time, self.base_channels)
    }

    pub fn set_drift(&mut self, drift: Drift) -> Result<bool, grana_fault::Fault> {
        assert!(
            drift.channel() < self.base_channels,
            "a drift correction aligns a stored channel"
        );
        if self.drifts.get(drift.channel()) == Some(&drift) {
            return Ok(false);
        }
        self.drifts = self.drifts.placed(drift);
        self.realigned()?;
        Ok(true)
    }

    pub fn clear_drift(&mut self, channel: usize) -> Result<bool, grana_fault::Fault> {
        if self.drifts.get(channel).is_none() {
            return Ok(false);
        }
        self.drifts = self.drifts.without(channel);
        self.realigned()?;
        Ok(true)
    }

    pub fn set_drifts(&mut self, drifts: Drifts) -> Result<bool, grana_fault::Fault> {
        if self.drifts == drifts {
            return Ok(false);
        }
        self.drifts = drifts.fitted(self.base_channels);
        self.realigned()?;
        Ok(true)
    }

    fn realigned(&mut self) -> Result<(), grana_fault::Fault> {
        self.objects.realign_all(&self.drifts, &self.registration)?;
        self.coloc.clear();
        self.clear_object_coloc_all();
        self.distance_profiles.clear();
        Ok(())
    }

    pub fn alignment(&self, channel: usize) -> Alignment {
        Alignment::new(
            channel,
            self.drifts.get(channel).cloned().unwrap_or_default(),
            self.registration.clone(),
        )
    }

    pub fn align(&mut self, id: ObjectSetId) -> bool {
        let Some(channel) = self.objects.get(id).map(ObjectSet::channel) else {
            return false;
        };
        let next = self.alignment(channel);
        self.objects.align(id, next)
    }

    pub fn set_localization(
        &mut self,
        id: ObjectSetId,
        source: crate::localization::LocalizationSource,
    ) -> bool {
        self.objects.set_localization(id, source)
    }

    pub fn set_localization_spec(
        &mut self,
        id: ObjectSetId,
        spec: grana_object::LocalizationSpec,
    ) -> bool {
        self.objects.set_localization_spec(id, spec)
    }

    pub fn set_localization_group_colored(&mut self, id: ObjectSetId, group_colored: bool) -> bool {
        self.objects
            .set_localization_group_colored(id, group_colored)
    }

    pub fn set_localization_projected(&mut self, id: ObjectSetId, projected: bool) -> bool {
        self.objects.set_localization_projected(id, projected)
    }

    pub fn set_localization_clusters(
        &mut self,
        id: ObjectSetId,
        clusters: grana_object::ClusterSpec,
    ) -> bool {
        self.objects.set_localization_clusters(id, clusters)
    }

    pub(crate) fn regroup(
        &mut self,
        id: ObjectSetId,
        groups: &[Vec<Option<u32>>],
        times: &[u32],
    ) -> Result<bool, grana_fault::Fault> {
        self.objects.regroup(id, groups, times)
    }

    pub fn install_molecules(
        &mut self,
        id: ObjectSetId,
        groups: &[Vec<Option<u32>>],
        times: &[u32],
    ) -> Result<bool, grana_fault::Fault> {
        self.objects.set_localization_clustered(id, true);
        if !self.regroup(id, groups, times)? {
            return Ok(false);
        }
        self.rebuild_molecule_tracks(id)
    }

    pub fn rebuild_molecule_tracks(&mut self, id: ObjectSetId) -> Result<bool, grana_fault::Fault> {
        let Some(object) = self.objects.get(id) else {
            return Ok(false);
        };
        let mut grouped = Vec::new();
        for item in object.frames() {
            let (time, frame) = item?;
            let Some(spots) = frame.spots() else {
                continue;
            };
            for (index, spot) in spots.spots().iter().enumerate() {
                let Some(group) = spot.group() else {
                    continue;
                };
                if object.visible_object(time, index)?
                    && let Some(id) = spots.id(index)
                {
                    grouped.push((group, time, id, spot.center()));
                }
            }
        }
        if grouped.is_empty() {
            return Ok(false);
        }
        let tracks = grana_object::grouped_tracks(self.dataset.frame_interval(), grouped)?;
        self.install_tracks(id, tracks)?;
        Ok(true)
    }

    pub fn registration(&self) -> &Registration {
        &self.registration
    }

    pub fn set_registration(
        &mut self,
        registration: Registration,
    ) -> Result<bool, grana_fault::Fault> {
        if self.registration == registration {
            return Ok(false);
        }
        self.registration = registration;
        self.realigned()?;
        Ok(true)
    }

    pub fn mask_frames(&self) -> Result<Option<grana_object::Roi>, grana_fault::Fault> {
        let Some(set) = self.mask.and_then(|mask| self.objects.get(mask)) else {
            return Ok(None);
        };
        let gate = self.mask_gate(set)?;
        Ok(Some(gate.roi().with_radius(self.mask_radius)))
    }

    fn mask_gate(&self, set: &ObjectSet) -> Result<Arc<MaskGate>, grana_fault::Fault> {
        let filter = self.mask_filter;
        let relation = match filter {
            None => None,
            Some(filter) => {
                let relation = set
                    .relation(filter.target(), filter.shift())
                    .ok_or_else(|| grana_fault::Fault::MaskRelationLeft {
                        name: set.name().to_string(),
                    })?;
                let target = self
                    .objects
                    .get(filter.target())
                    .map_or("the related set", ObjectSet::name);
                Some(RelationGate::new(
                    relation.shared_frames().to_vec(),
                    set.name().to_string(),
                    target.to_string(),
                ))
            }
        };
        Ok(MaskGate::new(set.source(), filter, relation))
    }

    fn gate_stamp(&self, set: &ObjectSet) -> u64 {
        let mut stamp = mix(HASH_OFFSET, set.shape().raw());
        stamp = mix(stamp, u64::from(self.mask_radius.to_bits()));
        stamp = mix(stamp, filter_stamp(self.mask_filter));
        stamp
    }

    pub fn relation_gate(&self, source: ObjectSetId, target: ObjectSetId) -> Reach {
        let spacing = |set: ObjectSetId| {
            let set = self.objects.get(set)?;
            let frame = (0..set.frame_count()).find_map(|time| set.frame_handle(time))?;
            Some(self.dataset.pyramid().level(frame.level()).spacing())
        };
        let mut gate = self.dataset.spacing().axes();
        for spacing in [source, target].into_iter().filter_map(spacing) {
            gate = [0, 1, 2].map(|axis| gate[axis].max(spacing.axes()[axis]));
        }
        Reach::of(gate)
    }

    pub fn add_relation(&mut self, source: ObjectSetId, target: ObjectSetId, shift: i32) -> bool {
        self.add_relation_with_key(
            source,
            target,
            shift,
            crate::relation::key_of(target, shift),
        )
    }

    pub fn add_relation_with_key(
        &mut self,
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
        key: String,
    ) -> bool {
        let valid = self.objects.get(source).is_some() && self.objects.get(target).is_some();
        if !valid {
            return false;
        }
        let frame_count = self.frame_count();
        if (i64::from(shift).unsigned_abs() as usize) >= frame_count as usize {
            return false;
        }
        self.objects
            .add_relation_with_key(source, target, shift, key)
    }

    pub fn move_relation(
        &mut self,
        source: ObjectSetId,
        target: ObjectSetId,
        from: i32,
        to: i32,
    ) -> bool {
        if source == target && to == 0 {
            return false;
        }
        let frame_count = self.frame_count();
        if (i64::from(to).unsigned_abs() as usize) >= frame_count as usize {
            return false;
        }
        if self
            .objects
            .get(source)
            .and_then(|set| set.relation(target, from))
            .is_none()
        {
            return false;
        }
        self.objects.move_relation(source, target, from, to)
    }

    pub fn remove_relation(
        &mut self,
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
    ) -> bool {
        let removed = self.objects.remove_relation(source, target, shift);
        if removed {
            if self.mask == Some(source)
                && self
                    .mask_filter
                    .is_some_and(|filter| filter.target() == target && filter.shift() == shift)
            {
                self.mask_filter = None;
            }
            self.prune_mask_filter();
            self.sync_coloc_mask();
        }
        removed
    }

    pub fn install_relation(
        &mut self,
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
        time: u32,
        frame: RelationFrame,
    ) {
        self.objects
            .install_relation(source, target, shift, time, frame);
    }

    pub fn clear_relations(&mut self, id: ObjectSetId) {
        self.objects.clear_relations(id);
        self.prune_mask_filter();
        self.sync_coloc_mask();
    }

    pub fn table(
        &self,
        id: ObjectSetId,
        group: Group,
        aggregate: Aggregate,
    ) -> Result<Table, grana_fault::Fault> {
        match TableRequest::of(self, id, group, aggregate)? {
            crate::table_request::TableRequestOutcome::Ready(request) => request.build(),
            crate::table_request::TableRequestOutcome::Missing => Err(grana_fault::Fault::SetLeft),
            crate::table_request::TableRequestOutcome::Ungrouped => {
                let set = self
                    .objects
                    .get(id)
                    .expect("an ungrouped table names its present object set")
                    .name()
                    .to_string();
                Err(grana_fault::Fault::TableUngrouped { set })
            }
        }
    }

    pub fn classifier_columns(
        &self,
        id: ObjectSetId,
    ) -> Result<Vec<crate::ClassifierColumn>, grana_fault::Fault> {
        crate::classifier::columns(self, id)
    }

    pub fn train_classifier(
        &mut self,
        id: ObjectSetId,
        features: &[String],
        positives: &[u32],
    ) -> Result<(), grana_fault::Fault> {
        if features.is_empty() {
            return Err(grana_fault::Fault::ClassifierFeatures);
        }
        let table = self.table(id, Group::Object, Aggregate::MEAN)?;
        validate_classifier_features(&table, features)?;
        let classifier = Classifier::train(&table, features, positives)?;
        self.objects.set_classifier(id, Some(classifier));
        Ok(())
    }

    pub fn train_labelled_classifier(
        &mut self,
        id: ObjectSetId,
        features: &[String],
    ) -> Result<(), grana_fault::Fault> {
        if features.is_empty() {
            return Err(grana_fault::Fault::ClassifierFeatures);
        }
        let set = self.objects.get(id).ok_or(grana_fault::Fault::SetLeft)?;
        let column = set
            .manual_label_column()
            .cloned()
            .ok_or(grana_fault::Fault::ClassifierLabels)?;
        let categories = column
            .categories()
            .expect("a manual label column is categorical")
            .to_vec();
        if categories.len() < 2 {
            return Err(grana_fault::Fault::ClassifierLabels);
        }
        let table = self.table(id, Group::Object, Aggregate::MEAN)?;
        validate_classifier_features(&table, features)?;
        let labels = (0..table.rows())
            .map(|row| {
                table
                    .observation(row)
                    .object()
                    .and_then(|object| column.code(object))
            })
            .collect::<Vec<_>>();
        let classifier = Classifier::train_labelled(&table, features, &labels, &categories)?;
        self.objects.set_classifier(id, Some(classifier));
        Ok(())
    }

    pub fn correct_classifier(
        &mut self,
        id: ObjectSetId,
        objects: &[ObjectId],
        class: Option<u32>,
    ) -> Result<bool, grana_fault::Fault> {
        let set = self.objects.get(id).ok_or(grana_fault::Fault::SetLeft)?;
        let classifier = set
            .classifier()
            .ok_or_else(|| grana_fault::Fault::ClassifierMissing {
                name: set.name().to_string(),
            })?;
        if objects.is_empty() {
            return Ok(false);
        }
        for object in objects {
            let held = (0..set.frame_count()).any(|time| {
                set.frame_handle(time)
                    .is_some_and(|frame| frame.index_of(*object).is_some())
            });
            if !held {
                return Err(grana_fault::Fault::ClassifierCorrectionObject {
                    object: object.raw(),
                });
            }
        }
        let next = classifier.corrected(objects, class)?;
        Ok(self.objects.set_classifier(id, Some(next)))
    }

    pub fn refine_classifier(&mut self, id: ObjectSetId) -> Result<(), grana_fault::Fault> {
        let set = self.objects.get(id).ok_or(grana_fault::Fault::SetLeft)?;
        let classifier =
            set.classifier()
                .cloned()
                .ok_or_else(|| grana_fault::Fault::ClassifierMissing {
                    name: set.name().to_string(),
                })?;
        let table = self.table(id, Group::Object, Aggregate::MEAN)?;
        let next = classifier.increment(&table)?;
        self.objects.set_classifier(id, Some(next));
        Ok(())
    }

    pub fn uncertain_objects(
        &self,
        id: ObjectSetId,
        time: u32,
        limit: usize,
    ) -> Result<Vec<ObjectId>, grana_fault::Fault> {
        let set = self.objects.get(id).ok_or(grana_fault::Fault::SetLeft)?;
        let classifier = set
            .classifier()
            .ok_or_else(|| grana_fault::Fault::ClassifierMissing {
                name: set.name().to_string(),
            })?;
        let table = self.table(id, Group::Object, Aggregate::MEAN)?;
        let scores = classifier.scores(&table);
        let mut ranked = Vec::new();
        for (row, score) in scores.into_iter().enumerate() {
            let observation = table.observation(row);
            if observation.time() != Some(time) {
                continue;
            }
            let Some(object) = observation.object() else {
                continue;
            };
            if classifier.correction(object).is_some() {
                continue;
            }
            if let Some(score) = score.present() {
                ranked.push((score, object));
            }
        }
        ranked.sort_by(|left, right| {
            left.0
                .total_cmp(&right.0)
                .then_with(|| left.1.cmp(&right.1))
        });
        Ok(ranked
            .into_iter()
            .take(limit)
            .map(|(_, object)| object)
            .collect())
    }

    pub fn clear_classifier(&mut self, id: ObjectSetId) -> bool {
        self.objects.set_classifier(id, None)
    }

    pub fn set_external_columns(
        &mut self,
        id: ObjectSetId,
        columns: Vec<crate::ExternalColumn>,
    ) -> bool {
        self.objects.set_external(id, columns)
    }

    pub fn install_classifier(&mut self, id: ObjectSetId, classifier: Classifier) -> bool {
        self.objects.set_classifier(id, Some(classifier))
    }

    pub fn set_formula_columns(
        &mut self,
        id: ObjectSetId,
        columns: Vec<crate::FormulaColumn>,
    ) -> Result<bool, grana_fault::Fault> {
        let Some(set) = self.objects.get(id) else {
            return Err(grana_fault::Fault::SetLeft);
        };
        let names = self
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>();
        let keys = grana_measure::channel_keys(&names);
        let mut reserved = set
            .measurements()
            .into_iter()
            .map(|measurement| measurement.key(&keys))
            .collect::<Vec<_>>();
        for fixed in [
            "frame",
            "time_s",
            "object",
            "track",
            "objects",
            "molecule",
            "localizations",
            "first_frame",
            "last_frame",
            grana_measure::CLASS_KEY,
            grana_measure::PROBABILITY_KEY,
            "neighbour_um",
        ] {
            reserved.push(fixed.to_string());
        }
        for column in set.external_columns() {
            reserved.push(column.key().to_string());
        }
        for (index, column) in columns.iter().enumerate() {
            if columns[..index]
                .iter()
                .any(|other| other.key() == column.key())
                || reserved.iter().any(|key| key == column.key())
                || grana_measure::is_classifier_key(column.key())
            {
                return Err(grana_fault::Fault::FormulaDuplicate {
                    key: column.key().to_string(),
                });
            }
        }
        Ok(self.objects.set_formulas(id, columns))
    }

    pub fn set_grouping(&mut self, id: ObjectSetId, grouping: Grouping) -> bool {
        let Some(set) = self.objects.get(id) else {
            return false;
        };
        if let Grouping::Quantile(quantile) = &grouping {
            assert!(
                set.measurements().contains(&quantile.measurement()),
                "a grouping bins a measurement of its object set"
            );
        }
        if let Grouping::Category { column } = &grouping {
            assert!(
                set.external_columns()
                    .iter()
                    .any(|held| held.key() == column && held.is_categorical()),
                "a grouping bins a categorical external column of its object set"
            );
        }
        self.objects.set_grouping(id, grouping)
    }

    pub fn install_object_coloc(&mut self, id: ObjectSetId, coloc: ObjectColoc) -> bool {
        self.objects.set_object_coloc(id, Some(coloc))
    }

    pub fn clear_object_coloc(&mut self, id: ObjectSetId) -> bool {
        self.objects.set_object_coloc(id, None)
    }

    pub fn begin_replace(&mut self, id: ObjectSetId) -> Result<bool, grana_fault::Fault> {
        match self.objects.get_mut(id) {
            Some(set) => set.begin_replace(),
            None => Ok(false),
        }
    }

    pub fn end_replace(&mut self, id: ObjectSetId) {
        if self.objects.get_mut(id).is_some_and(ObjectSet::end_replace) {
            self.settle_install(id);
            self.sync_masks();
        }
    }

    pub fn install(
        &mut self,
        id: ObjectSetId,
        time: u32,
        frame: ObjectFrame,
    ) -> Result<Option<Readoption>, grana_fault::Fault> {
        let report = self.objects.install(id, time, frame)?;
        let Some(report) = report else {
            return Ok(None);
        };
        if !self.replacing(id) {
            self.settle_install(id);
        }
        Ok(Some(report))
    }

    fn replacing(&self, id: ObjectSetId) -> bool {
        self.objects.get(id).is_some_and(ObjectSet::replacing)
    }

    pub fn install_shared(
        &mut self,
        id: ObjectSetId,
        time: u32,
        frame: Arc<ObjectFrame>,
    ) -> Result<Option<Readoption>, grana_fault::Fault> {
        let report = self.objects.install_shared(id, time, frame)?;
        let Some(report) = report else {
            return Ok(None);
        };
        if !self.replacing(id) {
            self.settle_install(id);
        }
        Ok(Some(report))
    }

    pub fn install_optional(
        &mut self,
        id: ObjectSetId,
        time: u32,
        frame: Option<ObjectFrame>,
    ) -> Result<Option<Readoption>, grana_fault::Fault> {
        let report = self
            .objects
            .install_optional(id, time, frame.map(Arc::new))?;
        let Some(report) = report else {
            return Ok(None);
        };
        if !self.replacing(id) {
            self.settle_install(id);
        }
        Ok(Some(report))
    }

    fn settle_install(&mut self, id: ObjectSetId) {
        let held = self
            .objects
            .get(id)
            .map(|set| (0..set.frame_count()).map(|time| set.frame_handle(time)))
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        self.selections.retain(|selection| {
            if selection.set != id {
                return true;
            }
            let Item::Object(id) = selection.item else {
                return true;
            };
            held.iter().any(|frame| {
                frame
                    .as_ref()
                    .is_some_and(|frame| frame.index_of(id).is_some())
            })
        });
        self.bump_selections();
        self.retain_track_selection(id);
        self.sync_coloc_mask();
        self.sync_masks();
    }

    pub fn clear_object(&mut self, id: ObjectSetId) {
        self.objects.clear(id);
        self.objects.clear_relations(id);
        self.selections.retain(|selection| selection.set != id);
        self.bump_selections();
        self.prune_mask_filter();
        self.sync_coloc_mask();
        self.prune_morph_profiles();
        self.distance_profiles.remove(id);
    }

    pub fn install_tracks(
        &mut self,
        id: ObjectSetId,
        set: TrackSet,
    ) -> Result<(), grana_fault::Fault> {
        if self.objects.install_tracks(id, set)? {
            self.retain_track_selection(id);
        }
        Ok(())
    }

    pub fn restore_tracks(
        &mut self,
        id: ObjectSetId,
        tracks: Option<TrackSet>,
    ) -> Result<bool, grana_fault::Fault> {
        if self.objects.get(id).is_none() {
            return Ok(false);
        }
        match tracks {
            Some(tracks) => {
                self.install_tracks(id, tracks)?;
                Ok(true)
            }
            None => {
                self.objects.clear_tracks(id);
                Ok(true)
            }
        }
    }

    pub fn restore_coloc(&mut self, state: ColocState) {
        let mask = self.coloc.mask();
        self.coloc
            .restore(state, self.channels.len(), self.frame_count(), mask);
        self.sync_coloc_mask();
    }

    pub fn restore_coloc_step(
        &mut self,
        pair: grana_measure::ColocPair,
        settings: grana_measure::ColocSettings,
        thresholds: grana_measure::ColocThresholds,
        series: grana_measure::ColocSeries,
    ) -> Result<(), grana_fault::Fault> {
        let fail = |detail: String| grana_fault::Fault::external(detail);
        if pair.a() >= self.channels.len() || pair.b() >= self.channels.len() {
            return Err(fail(format!(
                "the colocalization pair ({}, {}) names a channel outside the {} channels",
                pair.a(),
                pair.b(),
                self.channels.len()
            )));
        }
        if series.pair() != pair {
            return Err(fail(format!(
                "the colocalization series measures ({}, {}) instead of ({}, {})",
                series.pair().a(),
                series.pair().b(),
                pair.a(),
                pair.b()
            )));
        }
        let mask = self.mask_key().map(|mask| mask.set().raw());
        if series.mask() != mask {
            return Err(fail(
                "the colocalization series does not match the analysis mask of its scene"
                    .to_string(),
            ));
        }
        self.coloc.set_settings(settings);
        self.coloc.set_pair(pair, self.channels.len());
        self.coloc.install(series);
        self.coloc.set_thresholds(thresholds);
        self.sync_coloc_mask();
        Ok(())
    }

    pub fn restore_relation(
        &mut self,
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
        time: u32,
        frame: grana_object::RelationFrame,
    ) -> bool {
        let Some(set) = self.objects.get(source) else {
            return false;
        };
        if self.objects.get(target).is_none() || set.relation(target, shift).is_none() {
            return false;
        }
        self.objects
            .install_relation(source, target, shift, time, frame);
        self.objects
            .get(source)
            .and_then(|set| set.relation(target, shift))
            .is_some_and(|relation| relation.frame(time).is_some())
    }

    pub fn restore_object_coloc(
        &mut self,
        id: ObjectSetId,
        coloc: grana_measure::ObjectColoc,
    ) -> bool {
        if self.objects.get(id).is_none() {
            return false;
        }
        self.objects.set_object_coloc(id, Some(coloc));
        true
    }

    pub fn restore_label_export(&mut self, id: ObjectSetId, export: crate::LabelExport) -> bool {
        if self.objects.get(id).is_none() {
            return false;
        }
        self.set_label_export(id, Some(export));
        true
    }

    pub fn apply_curation(&mut self, id: ObjectSetId) -> Result<usize, grana_fault::Fault> {
        let applied = self.objects.apply_curation(id)?;
        self.retain_track_selection(id);
        self.sync_masks();
        Ok(applied)
    }

    pub fn reapply_hidden(&mut self, id: ObjectSetId) -> Result<usize, grana_fault::Fault> {
        let applied = self.objects.reapply_hidden(id)?;
        self.sync_masks();
        Ok(applied)
    }

    pub fn set_curation(&mut self, id: ObjectSetId, curation: Curation) -> bool {
        let changed = self.objects.set_curation(id, curation);
        if changed {
            self.sync_masks();
        }
        changed
    }

    fn retain_masks(&mut self, set: ObjectSetId) {
        if !self
            .derived
            .iter()
            .any(|entry| entry.spec().mask() == Some(set))
        {
            return;
        }
        let mut specs = self.derived_specs();
        while let Some(index) = specs.iter().position(|spec| spec.mask() == Some(set)) {
            let removed = self.base_channels + index;
            specs.remove(index);
            specs = specs
                .into_iter()
                .filter_map(|spec| spec.rebased(removed))
                .collect();
        }
        let infos =
            crate::derived::derived_infos(&specs, &self.dataset.channels()[..self.base_channels])
                .expect("the surviving derived channels read channels the scene holds");
        self.set_derived_layout(infos)
            .expect("removing mask channels leaves room for the survivors");
        self.bind_derived(specs)
            .expect("the surviving derived channels keep their names");
        self.sync_masks();
    }

    pub fn clear_tracks(&mut self, id: ObjectSetId) {
        self.objects.clear_tracks(id);
        self.retain_track_selection(id);
    }

    pub fn cut_track(
        &mut self,
        id: ObjectSetId,
        time: u32,
        object: ObjectId,
    ) -> Result<bool, grana_fault::Fault> {
        if !self.objects.cut_track(id, time, object)? {
            return Ok(false);
        }
        self.retain_track_selection(id);
        Ok(true)
    }

    pub fn join_tracks(
        &mut self,
        id: ObjectSetId,
        source: (u32, ObjectId),
        target: (u32, ObjectId),
    ) -> Result<bool, grana_fault::Fault> {
        if !self.objects.join_tracks(id, source, target)? {
            return Ok(false);
        }
        self.retain_track_selection(id);
        Ok(true)
    }

    pub fn divide_tracks(
        &mut self,
        id: ObjectSetId,
        parent: (u32, ObjectId),
        first: (u32, ObjectId),
        second: (u32, ObjectId),
    ) -> Result<bool, grana_fault::Fault> {
        if !self.objects.divide_tracks(id, parent, first, second)? {
            return Ok(false);
        }
        self.retain_track_selection(id);
        Ok(true)
    }

    pub fn merge_tracks(
        &mut self,
        id: ObjectSetId,
        first: (u32, ObjectId),
        second: (u32, ObjectId),
        child: (u32, ObjectId),
    ) -> Result<bool, grana_fault::Fault> {
        if !self.objects.merge_tracks(id, first, second, child)? {
            return Ok(false);
        }
        self.retain_track_selection(id);
        Ok(true)
    }

    pub fn reparent_track(
        &mut self,
        id: ObjectSetId,
        child: (u32, ObjectId),
        parent: (u32, ObjectId),
    ) -> Result<bool, grana_fault::Fault> {
        if !self.objects.reparent_track(id, child, parent)? {
            return Ok(false);
        }
        self.retain_track_selection(id);
        Ok(true)
    }

    pub fn detach_track(
        &mut self,
        id: ObjectSetId,
        child: (u32, ObjectId),
    ) -> Result<bool, grana_fault::Fault> {
        if !self.objects.detach_track(id, child)? {
            return Ok(false);
        }
        self.retain_track_selection(id);
        Ok(true)
    }

    pub fn set_track_thickness(&mut self, id: ObjectSetId, thickness: f32) {
        self.objects.set_track_thickness(id, thickness);
    }

    pub fn set_track_style(
        &mut self,
        id: ObjectSetId,
        params: TrackParams,
        thickness: f32,
    ) -> bool {
        self.objects.set_track_style(id, params, thickness)
    }

    pub fn seeds(&self, id: ObjectSetId) -> &[[f32; 3]] {
        self.objects.get(id).map_or(&[], |set| set.seeds(self.time))
    }

    pub fn seed_source(&self, id: ObjectSetId) -> Option<ObjectSetId> {
        self.objects.get(id).and_then(ObjectSet::seed_source)
    }

    pub fn seed_count(&self, id: ObjectSetId) -> usize {
        match self.seed_source(id) {
            Some(source) => self
                .objects
                .get(source)
                .map_or(0, |set| set.object_count(self.time)),
            None => self.seeds(id).len(),
        }
    }

    pub fn add_seed(&mut self, id: ObjectSetId, position: [f32; 3]) -> bool {
        self.objects.add_seed(id, self.time, position)
    }

    pub fn remove_seed(&mut self, id: ObjectSetId, index: usize) -> bool {
        self.objects.remove_seed(id, self.time, index)
    }

    pub fn clear_seeds(&mut self, id: ObjectSetId) -> bool {
        self.objects.clear_seeds(id, self.time)
    }

    pub fn set_seed_source(&mut self, id: ObjectSetId, source: Option<ObjectSetId>) -> bool {
        if let Some(source) = source {
            assert!(
                self.objects.get(source).is_some(),
                "a seed source names an object set of the scene"
            );
            if source == id || self.depends_on(source, id) {
                return false;
            }
        } else if self.seed_source(id).is_none() {
            return false;
        }
        self.objects
            .set_seed_source(id, source, self.frame_count() as usize)
    }

    pub fn depends_on(&self, id: ObjectSetId, ancestor: ObjectSetId) -> bool {
        let mut stack = vec![id];
        let mut seen = Vec::new();
        while let Some(current) = stack.pop() {
            if current == ancestor {
                return true;
            }
            if seen.contains(&current) {
                continue;
            }
            seen.push(current);
            let Some(set) = self.objects.get(current) else {
                continue;
            };
            stack.extend(set.provenance().sources());
            stack.extend(set.seed_source());
        }
        false
    }

    pub fn seed_frames(&self, id: ObjectSetId) -> Result<Vec<Vec<[f32; 3]>>, grana_fault::Fault> {
        let Some(set) = self.objects.get(id) else {
            return Ok(Vec::new());
        };
        if let Some(frames) = set.manual_seed_frames() {
            return Ok(frames.to_vec());
        }
        let Some(source) = set.seed_source() else {
            return Ok(Vec::new());
        };
        let Some(source) = self.objects.get(source) else {
            return Ok(vec![Vec::new(); self.frame_count() as usize]);
        };
        (0..self.frame_count())
            .map(|time| match source.frame_shared(time)? {
                Some(frame) => Ok(frame.centroids()),
                None => Ok(Vec::new()),
            })
            .collect()
    }

    pub fn set_seed_frames(&mut self, id: ObjectSetId, seeds: Vec<Vec<[f32; 3]>>) -> bool {
        self.objects.set_seed_frames(id, seeds)
    }

    pub fn surface_ray(
        &self,
        id: ObjectSetId,
        origin: Vec3,
        direction: Vec3,
    ) -> Result<Option<Vec3>, grana_fault::Fault> {
        let frame = match self.objects.get(id) {
            Some(set) => set.frame_shared(self.time)?,
            None => None,
        };
        let Some(frame) = frame else {
            return Ok(None);
        };
        let mesh = frame
            .geometry()
            .map_err(|error| grana_fault::Fault::external(error.to_string()))?;
        Ok(mesh.and_then(|mesh| ray_hit(&mesh, origin, direction)))
    }

    pub fn surface_hit(
        &self,
        origin: Vec3,
        direction: Vec3,
    ) -> Result<Option<Vec3>, grana_fault::Fault> {
        let mut nearest: Option<Vec3> = None;
        for set in self.pickable() {
            let Some(frame) = set.frame_shared(self.time)? else {
                continue;
            };
            let mesh = frame
                .geometry()
                .map_err(|error| grana_fault::Fault::external(error.to_string()))?;
            let Some(hit) = mesh.and_then(|mesh| ray_hit(&mesh, origin, direction)) else {
                continue;
            };
            if nearest.is_none_or(|current| {
                (hit - origin).length_squared() < (current - origin).length_squared()
            }) {
                nearest = Some(hit);
            }
        }
        Ok(nearest)
    }

    fn retain_track_selection(&mut self, id: ObjectSetId) {
        let held = self
            .objects
            .get(id)
            .and_then(ObjectSet::tracks)
            .map(TrackLayer::set);
        self.selections.retain(|selection| {
            if !matches!(selection.item, Item::Track(_)) {
                return true;
            }
            if selection.set != id {
                return true;
            }
            match selection.item {
                Item::Track(track) => held.is_some_and(|set| set.contains(track)),
                Item::Object(_) => true,
            }
        });
        self.bump_selections();
    }

    pub fn selection(&self) -> Option<Selection> {
        self.selections.last().copied()
    }

    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    pub fn selections_epoch(&self) -> u64 {
        self.selections_epoch
    }

    pub(crate) fn bump_selections(&mut self) {
        self.selections_epoch = self.selections_epoch.wrapping_add(1);
    }

    pub fn selection_index(&self) -> SelectionIndex {
        let epoch = self.selections_epoch;
        let len = self.selections.len();
        if let Ok(cache) = self.selection_cache.lock()
            && let Some((held_epoch, held_len, index)) = cache.as_ref()
            && *held_epoch == epoch
            && *held_len == len
        {
            return index.clone();
        }
        let mut sorted = self.selections.clone();
        sorted.sort_unstable();
        let index = SelectionIndex {
            sorted: Arc::from(sorted),
        };
        if let Ok(mut cache) = self.selection_cache.lock() {
            *cache = Some((epoch, len, index.clone()));
        }
        index
    }

    pub fn select(&mut self, selection: Option<Selection>) {
        self.selections.clear();
        self.selections.extend(selection);
        self.bump_selections();
    }

    pub(crate) fn select_many(&mut self, selections: Vec<Selection>) {
        self.selections = selections;
        self.bump_selections();
    }

    pub fn toggle_select(&mut self, selection: Selection) {
        match self.selections.iter().position(|held| *held == selection) {
            Some(position) => {
                self.selections.remove(position);
            }
            None => self.selections.push(selection),
        }
        self.bump_selections();
    }

    pub fn select_track(&mut self, id: ObjectSetId, track: TrackId) {
        assert!(
            self.objects
                .get(id)
                .and_then(ObjectSet::tracks)
                .is_some_and(|layer| layer.set().contains(track)),
            "the selected track exists"
        );
        self.select(Some(Selection {
            set: id,
            item: Item::Track(track),
        }));
    }

    pub fn selected_track(&self, id: ObjectSetId) -> Option<TrackId> {
        match self.selection() {
            Some(Selection {
                set,
                item: Item::Track(track),
            }) if set == id => Some(track),
            _ => None,
        }
    }

    pub fn pickable(&self) -> impl Iterator<Item = &ObjectSet> + '_ {
        self.objects.iter().filter(|set| self.shown(set))
    }

    pub fn shown(&self, set: &ObjectSet) -> bool {
        set.visible()
            && (set.provenance().is_merged()
                || set.provenance().is_external()
                || self.channels[set.channel()].enabled)
    }

    pub fn object_selected(&self, set: ObjectSetId, index: usize) -> bool {
        let Some(id) = self
            .objects
            .get(set)
            .and_then(|set| set.frame_handle(self.time))
            .and_then(|frame| frame.id_of(index))
        else {
            return false;
        };
        self.selections.contains(&Selection {
            set,
            item: Item::Object(id),
        })
    }

    pub fn track_selected(&self, set: ObjectSetId, track: TrackId) -> bool {
        self.selections.contains(&Selection {
            set,
            item: Item::Track(track),
        })
    }

    pub fn mask_key(&self) -> Option<MaskKey> {
        let set = self.objects.get(self.mask?)?;
        Some(MaskKey::new(
            set.id(),
            set.shape().raw(),
            self.mask_radius,
            self.mask_filter,
        ))
    }

    fn sync_coloc_mask(&mut self) {
        let mask = self.mask_key();
        self.coloc.set_mask(mask);
    }

    fn clear_object_coloc_all(&mut self) {
        let stale = self
            .objects
            .iter()
            .filter(|set| set.object_coloc().is_some())
            .map(|set| set.id())
            .collect::<Vec<_>>();
        for id in stale {
            self.objects.set_object_coloc(id, None);
        }
    }
}

fn mix_name(hash: u64, name: &str) -> u64 {
    let mut hash = mix(hash, name.len() as u64);
    for byte in name.bytes() {
        hash = mix(hash, u64::from(byte));
    }
    hash
}

fn filter_stamp(filter: Option<MaskFilter>) -> u64 {
    let Some(filter) = filter else {
        return 0;
    };
    let mut stamp = filter.target().raw();
    stamp = mix(stamp, filter.shift().cast_unsigned() as u64);
    stamp = mix(stamp, u64::from(filter.field().index()));
    stamp = mix(stamp, filter.range()[0].to_bits());
    mix(stamp, filter.range()[1].to_bits())
}

pub(crate) fn initial_transfer(info: &ChannelInfo) -> TransferFunction {
    match (info.color_table(), info.labels()) {
        (Some(color_table), _) => TransferFunction::indexed(color_table.colors()),
        (None, Some(_)) => TransferFunction::identity(),
        (None, None) => {
            let background = info.display().unit(info.statistics().background());
            TransferFunction::anchored(info.tint(), background, info.ramp())
        }
    }
}

fn validate_classifier_features(
    table: &Table,
    features: &[String],
) -> Result<(), grana_fault::Fault> {
    if features
        .iter()
        .any(|key| key.trim().is_empty() || grana_measure::is_classifier_key(key))
        || features
            .iter()
            .enumerate()
            .any(|(index, key)| features[..index].contains(key))
    {
        return Err(grana_fault::Fault::ClassifierFeatureSet);
    }
    for key in features {
        let column = table
            .column(key)
            .ok_or_else(|| grana_fault::Fault::ClassifierMeasurement { key: key.clone() })?;
        if table.columns()[column].is_categorical() {
            return Err(grana_fault::Fault::ClassifierFeatureSet);
        }
    }
    Ok(())
}

pub(crate) fn channel_of(info: &ChannelInfo) -> Channel {
    let recorded = info.appearance();
    let transfer = match recorded.and_then(Appearance::transfer) {
        Some(transfer) => transfer.clone(),
        None => initial_transfer(info),
    };
    let mut channel = Channel::new(info.display(), info.tint(), transfer);
    if let Some(appearance) = recorded {
        channel.enabled = appearance.enabled();
        channel.opacity = appearance.opacity();
    }
    channel
}
