use std::sync::Arc;

use grana_display::Shading;
use grana_measure::{Grouping, ObjectColoc};
use grana_object::{ObjectId, ObjectIds, RelationFrame, TrackId, TrackSet};
use grana_volume::{
    CalibrationOrigin, ChannelInfo, Clip, Intensity, Projection, Region, TransferFunction,
};

use crate::alignment::Alignment;
use crate::annotation::AnnotationState;
use crate::coloc::{ColocState, MaskKey};
use crate::color::ObjectColor;
use crate::curation::Curation;
use crate::derived::{DerivedSpec, Operation};
use crate::drifts::Drifts;
use crate::frame::Frame;
use crate::key::ObjectSetKey;
use crate::label_export::LabelExport;
use crate::localization::LocalizationSource;
use crate::mask::MaskFilter;
use crate::object::{ObjectKind, ObjectParams, TrackStyle};
use crate::object_set::{ObjectSetId, Visibility};
use crate::provenance::Provenance;
use crate::registration::Registration;
use crate::revision::Revision;
use crate::scene::{Item, Scene, Selection};
use crate::seed::Seeds;
use crate::track_color::TrackColor;
use crate::validate::SceneShape;
use grana_display::{ColorState, Material};

pub(crate) const HASH_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const HASH_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Debug, PartialEq)]
pub struct SceneState {
    pub channels: Vec<ChannelState>,
    pub derived: Vec<Arc<DerivedSpec>>,
    pub selected: usize,
    pub shading: Shading,
    pub exposure: f32,
    pub region: Region,
    pub clip: Clip,
    pub drifts: Drifts,
    pub registration: Registration,
    pub mask: Option<u64>,
    pub mask_filter: Option<MaskFilter>,
    pub mask_radius: f32,
    pub annotations: AnnotationState,
    pub time: u32,
    pub selections: Vec<SelectionState>,
    pub sets: Vec<SetState>,
    pub coloc: ColocState,
    pub calibration: CalibrationOrigin,
}

#[derive(Debug, PartialEq)]
pub struct ChannelState {
    enabled: bool,
    opacity: f32,
    window: Intensity,
    projection: Projection,
    gamma: f32,
    equalized: bool,
    tint: Option<[f32; 3]>,
    transfer: Option<TransferFunction>,
}

impl ChannelState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        enabled: bool,
        opacity: f32,
        window: Intensity,
        projection: Projection,
        gamma: f32,
        equalized: bool,
        tint: Option<[f32; 3]>,
        transfer: Option<TransferFunction>,
    ) -> Self {
        Self {
            enabled,
            opacity,
            window,
            projection,
            gamma,
            equalized,
            tint,
            transfer,
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    pub fn window(&self) -> Intensity {
        self.window
    }

    pub fn projection(&self) -> Projection {
        self.projection
    }

    pub fn gamma(&self) -> f32 {
        self.gamma
    }

    pub fn equalized(&self) -> bool {
        self.equalized
    }

    pub fn tint(&self) -> Option<[f32; 3]> {
        self.tint
    }

    pub fn transfer(&self) -> Option<&TransferFunction> {
        self.transfer.as_ref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionState {
    set: u64,
    item: ItemState,
}

impl SelectionState {
    pub fn new(set: u64, item: ItemState) -> Self {
        Self { set, item }
    }

    pub fn set(&self) -> u64 {
        self.set
    }

    pub fn item(&self) -> ItemState {
        self.item
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemState {
    Object(ObjectId),
    Track(TrackId),
}

#[derive(Debug, PartialEq)]
pub struct RelationState {
    target: u64,
    shift: i32,
    key: String,
    frames: Vec<Option<Arc<RelationFrame>>>,
}

impl RelationState {
    pub fn new(
        target: u64,
        shift: i32,
        key: String,
        frames: Vec<Option<Arc<RelationFrame>>>,
    ) -> Self {
        Self {
            target,
            shift,
            key,
            frames,
        }
    }

    pub fn target(&self) -> u64 {
        self.target
    }

    pub fn shift(&self) -> i32 {
        self.shift
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn frames(&self) -> &[Option<Arc<RelationFrame>>] {
        &self.frames
    }

    pub fn into_parts(self) -> (u64, i32, String, Vec<Option<Arc<RelationFrame>>>) {
        (self.target, self.shift, self.key, self.frames)
    }
}

#[derive(Debug, PartialEq)]
pub struct SetState {
    pub id: u64,
    pub key: ObjectSetKey,
    pub kind: ObjectKind,
    pub name: String,
    pub channel: usize,
    pub color: [f32; 3],
    pub visible: bool,
    pub labels: bool,
    pub label: Option<ObjectColor>,
    pub hidden: Arc<Vec<ObjectIds>>,
    pub opacity: f32,
    pub material: Material,
    pub params: ObjectParams,
    pub track_style: Option<TrackStyle>,
    pub tracks: Option<Arc<TrackSet>>,
    pub object_color: ColorState<ObjectColor>,
    pub track_color: ColorState<TrackColor>,
    pub classifier: Option<grana_measure::ClassifierState>,
    pub grouping: Grouping,
    pub object_coloc: Option<Arc<ObjectColoc>>,
    pub label_export: Option<LabelExport>,
    pub localization: Option<LocalizationSource>,
    pub alignment: Alignment,
    pub seeds: Seeds,
    pub frames: Vec<Option<Frame>>,
    pub relations: Vec<RelationState>,
    pub visibility: Visibility,
    pub provenance: Provenance,
    pub version: u32,
    pub curation: Arc<Curation>,
    pub document: Revision,
}

impl Scene {
    pub fn state(&self) -> SceneState {
        SceneState {
            channels: self
                .channels
                .iter()
                .enumerate()
                .map(|(index, channel)| {
                    ChannelState::new(
                        channel.enabled,
                        channel.opacity,
                        channel.window,
                        channel.projection(),
                        channel.gamma,
                        channel.equalized,
                        Some(channel.tint()),
                        match self.dataset.channels()[index].indexed() {
                            true => None,
                            false => Some(channel.transfer().clone()),
                        },
                    )
                })
                .collect(),
            derived: self.derived_shared(),
            selected: self.selected,
            shading: self.shading,
            exposure: self.exposure,
            region: self.region,
            clip: self.clip,
            drifts: self.drifts().clone(),
            registration: self.registration().clone(),
            mask: self.mask.map(|set| set.raw()),
            mask_filter: self.mask_filter_held(),
            mask_radius: self.mask_radius,
            annotations: self.annotations.state(),
            time: self.time(),
            selections: self
                .selections()
                .iter()
                .map(|selection| {
                    SelectionState::new(
                        selection.set.raw(),
                        match selection.item {
                            Item::Object(index) => ItemState::Object(index),
                            Item::Track(track) => ItemState::Track(track),
                        },
                    )
                })
                .collect(),
            sets: self.objects.iter().map(|set| set.state()).collect(),
            coloc: self.coloc.state(),
            calibration: self.calibration_origin(),
        }
    }

    fn retint_dataset(&mut self, tints: Vec<[f32; 3]>) {
        if self
            .dataset
            .channels()
            .iter()
            .map(ChannelInfo::tint)
            .eq(tints.iter().copied())
        {
            return;
        }
        let mut channels = self.dataset.channels().to_vec();
        for (info, tint) in channels.iter_mut().zip(tints) {
            *info = info.clone().with_tint(tint);
        }
        self.dataset = self.dataset.with_channels(channels);
    }

    pub fn restore(&mut self, state: SceneState) -> Result<(), crate::validate::SceneFault> {
        let shape = SceneShape::new(
            &self.dataset.channels()[..self.base_channels()],
            self.frame_count(),
        );
        state.validate(shape)?;
        let derived = state.derived != self.derived_shared();
        if derived {
            let specs = state
                .derived
                .iter()
                .map(|spec| spec.as_ref().clone())
                .collect::<Vec<_>>();
            let infos = crate::derived::derived_infos(
                &specs,
                &self.dataset.channels()[..self.base_channels()],
            )
            .expect("a scene state names a derived layout of its dataset");
            self.set_derived_layout(infos)
                .expect("a scene state fits the channel limit of its dataset");
        }
        let tints = state
            .channels
            .iter()
            .enumerate()
            .map(|(index, channel)| {
                channel
                    .tint()
                    .unwrap_or_else(|| self.dataset.channels()[index].tint())
            })
            .collect::<Vec<_>>();
        for (index, (channel, source)) in self.channels.iter_mut().zip(state.channels).enumerate() {
            let info = &self.dataset.channels()[index];
            channel.enabled = source.enabled();
            channel.opacity = source.opacity();
            channel.set_projection(source.projection());
            channel.set_tint(source.tint().unwrap_or_else(|| info.tint()));
            match (info.indexed(), source.transfer()) {
                (true, _) => {
                    channel.set_gamma(1.0);
                    channel.equalized = false;
                    channel.window = info.display();
                    channel.set_transfer(crate::scene::initial_transfer(info));
                }
                (false, Some(transfer)) => {
                    channel.set_gamma(source.gamma());
                    channel.equalized = source.equalized() && info.histogram().is_some();
                    channel.window = source.window();
                    channel.set_transfer(transfer.clone());
                }
                (false, None) => {
                    panic!("a scene state carries the transfer of every plain channel")
                }
            }
        }
        self.retint_dataset(tints);
        self.selected = state.selected;
        self.shading = state.shading;
        self.exposure = state.exposure;
        self.region = state.region;
        self.clip = state.clip;
        self.set_drifts(state.drifts).map_err(|_| {
            crate::validate::fault("a restored scene cannot realign its object sets")
        })?;
        self.set_registration(state.registration).map_err(|_| {
            crate::validate::fault("a restored scene cannot realign its object sets")
        })?;
        self.objects
            .restore(state.sets, &self.dataset)
            .map_err(|_| {
                crate::validate::fault("a restored scene cannot spill its localized frames")
            })?;
        self.ensure_traced_objects();
        if derived {
            let specs = state
                .derived
                .iter()
                .map(|spec| spec.as_ref().clone())
                .collect::<Vec<_>>();
            self.bind_derived(specs)
                .expect("a scene state binds the derived channels of its objects");
        }
        self.mask = state
            .mask
            .and_then(ObjectSetId::from_raw)
            .filter(|set| self.objects.get(*set).is_some());
        self.mask_filter = state.mask_filter;
        self.prune_mask_filter();
        self.mask_radius = state.mask_radius;
        self.calibration_origin = state.calibration;
        self.annotations.restore(state.annotations);
        let mask = self.mask.and_then(|set| self.objects.get(set)).map(|set| {
            MaskKey::new(
                set.id(),
                set.shape().raw(),
                state.mask_radius,
                self.mask_filter,
            )
        });
        self.coloc
            .restore(state.coloc, self.channels.len(), self.frame_count(), mask);
        self.set_time(state.time);
        self.select_many(
            state
                .selections
                .into_iter()
                .map(|selection| Selection {
                    set: ObjectSetId::new(selection.set()),
                    item: match selection.item() {
                        ItemState::Object(index) => Item::Object(index),
                        ItemState::Track(track) => Item::Track(track),
                    },
                })
                .collect(),
        );
        self.validate_selections();
        self.sync_masks();
        Ok(())
    }

    pub fn document_hash(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        let spacing = self.dataset.spacing();
        for value in [spacing.x(), spacing.y(), spacing.z()] {
            hash = mix(hash, u64::from(value.to_bits()));
        }
        hash = mix(
            hash,
            u64::from(self.dataset.pyramid().calibration().index()),
        );
        for entry in self.derived() {
            let spec = entry.spec();
            hash = mix(hash, spec.source() as u64);
            for byte in spec.name().bytes() {
                hash = mix(hash, u64::from(byte));
            }
            for component in spec.tint() {
                hash = mix(hash, u64::from(component.to_bits()));
            }
            hash = mix(hash, u64::from(spec.intensity().min().to_bits()));
            hash = mix(hash, u64::from(spec.intensity().max().to_bits()));
            match spec.operation() {
                Operation::Mask { set } => hash = mix(hash, set.raw()),
                Operation::Restore(restore) => {
                    hash = mix(hash, restore.psf().digest());
                    hash = mix(hash, u64::from(restore.iterations()));
                }
                Operation::Smooth(smooth) => {
                    hash = mix(hash, u64::from(smooth.sigma().to_bits()));
                }
                Operation::Background(background) => {
                    hash = mix(hash, u64::from(background.radius().to_bits()));
                }
                Operation::Ratio(ratio) => {
                    hash = mix(hash, ratio.denominator() as u64);
                }
                Operation::Linear(linear) => {
                    for term in linear.terms() {
                        hash = mix(hash, term.channel() as u64);
                        hash = mix(hash, u64::from(term.coefficient().to_bits()));
                    }
                    hash = mix(hash, u64::from(linear.offset().to_bits()));
                }
                Operation::Boolean(boolean) => {
                    hash = mix(hash, u64::from(boolean.operator().code()));
                    for channel in boolean.channels() {
                        hash = mix(hash, *channel as u64);
                    }
                }
                Operation::Bleach => {}
            }
        }
        for channel in &self.channels {
            hash = mix(hash, u64::from(u8::from(channel.enabled)));
            hash = mix(hash, u64::from(channel.opacity.to_bits()));
            hash = mix(hash, u64::from(channel.window.min().to_bits()));
            hash = mix(hash, u64::from(channel.window.max().to_bits()));
            hash = mix(hash, channel.projection().index() as u64);
            hash = mix(hash, u64::from(channel.gamma.to_bits()));
            hash = mix(hash, u64::from(u8::from(channel.equalized)));
            hash = mix(hash, u64::from(channel.transfer().stops().is_some()));
            for stop in channel.transfer().stops().unwrap_or_default() {
                hash = mix(hash, u64::from(stop.position().to_bits()));
                hash = mix(hash, u64::from(stop.opacity().to_bits()));
                for component in stop.color() {
                    hash = mix(hash, u64::from(component.to_bits()));
                }
            }
            for color in channel.transfer().colors() {
                for component in color {
                    hash = mix(hash, u64::from(component.to_bits()));
                }
            }
        }
        hash = mix(hash, u64::from(self.exposure.to_bits()));
        for value in [
            self.shading.ambient,
            self.shading.diffuse,
            self.shading.shadows,
            self.shading.azimuth,
            self.shading.elevation,
        ] {
            hash = mix(hash, u64::from(value.to_bits()));
        }
        for index in 0..3 {
            let axis = self.region.axis(index);
            for component in [axis.x, axis.y, axis.z, self.region.half()[index]] {
                hash = mix(hash, u64::from(component.to_bits()));
            }
        }
        for value in [
            self.region.center().x,
            self.region.center().y,
            self.region.center().z,
        ] {
            hash = mix(hash, u64::from(value.to_bits()));
        }
        hash = mix(hash, u64::from(u8::from(self.region.enabled())));
        for value in self
            .clip
            .normal()
            .to_array()
            .into_iter()
            .chain([self.clip.offset()])
        {
            hash = mix(hash, u64::from(value.to_bits()));
        }
        for set in self.objects.iter() {
            hash = mix(hash, set.id().raw());
            hash = mix(hash, u64::from(set.material().roughness().to_bits()));
            hash = mix(hash, u64::from(set.material().metallic().to_bits()));
            hash = mix(hash, set.kind().index() as u64);
            hash = mix(hash, set.document().raw());
            hash = mix(hash, set.seed_source().map_or(0, ObjectSetId::raw));
        }
        hash = mix(hash, self.mask.map_or(0, ObjectSetId::raw));
        hash = mix(hash, u64::from(self.mask_radius.to_bits()));
        hash = mix(hash, self.annotations.document());
        if let Some(filter) = self.mask_filter {
            hash = mix(hash, 1);
            hash = mix(hash, filter.target().raw());
            hash = mix(hash, u64::from(filter.shift() as u32));
            hash = mix(hash, u64::from(filter.field().index()));
            for value in filter.range() {
                hash = mix(hash, value.to_bits());
            }
        } else {
            hash = mix(hash, 0);
        }
        hash = mix(hash, self.drifts().digest());
        hash = mix(hash, self.registration().digest());
        hash = mix(hash, self.coloc.revision().raw());
        hash
    }

    pub(crate) fn validate_selections(&mut self) {
        let objects = &self.objects;
        self.selections.retain(|selection| {
            objects
                .get(selection.set)
                .is_some_and(|set| match selection.item {
                    Item::Object(id) => (0..set.frame_count())
                        .filter_map(|time| set.frame_handle(time))
                        .any(|frame| frame.index_of(id).is_some()),
                    Item::Track(track) => set
                        .tracks()
                        .is_some_and(|layer| layer.set().contains(track)),
                })
        });
    }
}

pub(crate) fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(HASH_PRIME)
}
