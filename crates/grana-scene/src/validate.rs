use std::collections::HashSet;

use grana_measure::{ChildField, ChildMetric, Grouping, RelationField};
use grana_volume::CHANNEL_LIMIT;

use crate::object_set::ObjectSetId;
use crate::state::{ItemState, SceneState, SetState};
use crate::{ObjectColor, ObjectKind, Seeds, SetOperator, TrackColor};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneShape {
    indexed: Vec<bool>,
    frame_count: u32,
}

impl SceneShape {
    pub fn new(channels: &[grana_volume::ChannelInfo], frame_count: u32) -> Self {
        assert!(
            !channels.is_empty() && frame_count > 0,
            "a dataset holds a channel and a frame"
        );
        Self {
            indexed: channels.iter().map(|channel| channel.indexed()).collect(),
            frame_count,
        }
    }

    fn base_channels(&self) -> usize {
        self.indexed.len()
    }

    fn is_indexed(&self, channel: usize) -> bool {
        self.indexed.get(channel).copied().unwrap_or(false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneFault(&'static str);

impl SceneFault {
    pub fn detail(self) -> &'static str {
        self.0
    }
}

impl SceneState {
    pub fn check(&self) -> Result<(), SceneFault> {
        self.check_channels()?;
        self.check_annotations()?;
        self.check_profiles()?;
        self.check_distance_profiles()?;
        self.check_sets()?;
        self.check_coloc()?;
        self.check_mask_filter()?;
        self.check_selections()?;
        Ok(())
    }

    pub fn validate(&self, shape: SceneShape) -> Result<(), SceneFault> {
        self.check()?;
        if self.channels().len() != shape.base_channels() + self.derived().len() {
            return Err(fault(
                "the scene state carries another channel layout than its dataset",
            ));
        }
        if self
            .channels()
            .iter()
            .enumerate()
            .any(|(index, channel)| channel.transfer().is_none() && !shape.is_indexed(index))
        {
            return Err(fault(
                "the scene state drops the transfer of a plain channel",
            ));
        }
        if self.time() >= shape.frame_count {
            return Err(fault(
                "the scene state names a frame the dataset does not hold",
            ));
        }
        let frames = shape.frame_count as usize;
        if self
            .coloc()
            .results
            .iter()
            .any(|result| result.series().frames().len() != frames)
        {
            return Err(fault(
                "a colocalization result covers another set of frames than its dataset",
            ));
        }
        if self.sets().iter().any(|set| {
            set.frames().len() != frames
                || set
                    .relations()
                    .iter()
                    .any(|relation| relation.frames().len() != frames)
        }) {
            return Err(fault(
                "the scene state carries another frame count than its dataset",
            ));
        }
        if self.drifts().held().any(|drift| {
            drift.frames() != shape.frame_count
                || drift.reference() >= shape.frame_count
                || drift.channel() >= shape.base_channels()
        }) || self.drifts().channels() > shape.base_channels()
        {
            return Err(fault(
                "the drift correction covers another time series than its dataset",
            ));
        }
        if !self.registration().is_empty()
            && (self.registration().channels() != shape.base_channels()
                || self.registration().reference() >= self.registration().channels())
        {
            return Err(fault(
                "the registration aligns another channel layout than its dataset",
            ));
        }
        if self
            .coloc()
            .results
            .iter()
            .any(|result| result.series().frames().len() != frames)
        {
            return Err(fault(
                "the colocalization result covers another time series than its dataset",
            ));
        }
        if self.annotations().entries.iter().any(|entry| {
            entry
                .frame()
                .is_some_and(|frame| frame >= shape.frame_count)
        }) {
            return Err(fault(
                "an annotation names a frame the dataset does not hold",
            ));
        }
        if self
            .profiles()
            .iter()
            .any(|profile| profile.frame() >= shape.frame_count)
        {
            return Err(fault(
                "a morphology profile names a frame the dataset does not hold",
            ));
        }
        if self.derived().iter().any(|spec| {
            spec.pixel_classifier().is_some_and(|classifier| {
                classifier
                    .strokes()
                    .iter()
                    .any(|stroke| stroke.frame() >= shape.frame_count)
            })
        }) {
            return Err(fault(
                "a pixel annotation names a frame the dataset does not hold",
            ));
        }
        Ok(())
    }

    fn check_channels(&self) -> Result<(), SceneFault> {
        let channels = self.channels().len();
        if channels == 0 || channels > CHANNEL_LIMIT {
            return Err(fault("the scene state carries an impossible channel count"));
        }
        let Some(base) = channels.checked_sub(self.derived().len()) else {
            return Err(fault(
                "the scene state carries more derived channels than channels",
            ));
        };
        for (index, spec) in self.derived().iter().enumerate() {
            let channel = base + index;
            if spec.source() >= channel {
                return Err(fault(
                    "a derived channel reads itself or a channel that follows it",
                ));
            }
            if spec
                .operation()
                .operands()
                .into_iter()
                .any(|operand| operand >= channel)
            {
                return Err(fault(
                    "a derived channel reads itself or a channel that follows it",
                ));
            }
            if spec
                .ratio_denominator()
                .is_some_and(|denominator| denominator == spec.source())
            {
                return Err(fault("a ratio channel divides itself"));
            }
            if spec.bound_set().is_some_and(|set| {
                !self
                    .sets()
                    .iter()
                    .any(|candidate| candidate.id() == set.raw())
            }) {
                return Err(fault("a mask channel names an object set of the scene"));
            }
            if spec.name().trim().is_empty() {
                return Err(fault("a derived channel carries a name of its own"));
            }
            if let Some(classifier) = spec.pixel_classifier() {
                if classifier.channels().is_empty()
                    || classifier
                        .channels()
                        .iter()
                        .any(|feature| *feature >= channel)
                {
                    return Err(fault("a pixel classifier reads a channel it cannot see"));
                }
                if classifier.classes().len() < 2
                    || classifier.target() >= classifier.classes().len()
                    || classifier.strokes().iter().any(|stroke| {
                        stroke
                            .class()
                            .class()
                            .is_some_and(|code| code as usize >= classifier.classes().len())
                    })
                    || classifier.model().is_some_and(|model| {
                        model.weights().len() != classifier.classes().len()
                            || model
                                .weights()
                                .iter()
                                .any(|row| row.len() != classifier.feature_count())
                            || model
                                .mean()
                                .iter()
                                .chain(model.scale())
                                .chain(model.weights().iter().flatten())
                                .chain(model.bias())
                                .any(|value| !value.is_finite())
                            || model.scale().iter().any(|value| *value <= 0.0)
                            || !model.accuracy().is_finite()
                    })
                {
                    return Err(fault("a pixel classifier carries malformed coefficients"));
                }
            }
            if self.derived()[..index]
                .iter()
                .any(|other| other.name() == spec.name())
            {
                return Err(fault("the scene state names a derived channel twice"));
            }
        }
        if self.selected() >= channels {
            return Err(fault(
                "the scene state selects a channel the dataset does not hold",
            ));
        }
        if !(self.mask_radius().is_finite() && self.mask_radius() >= 0.0) {
            return Err(fault("the analysis mask grows by a finite radius"));
        }
        if self.channels().iter().any(|channel| {
            !(channel.gamma().is_finite()
                && (grana_volume::GAMMA_MINIMUM..=grana_volume::GAMMA_MAXIMUM)
                    .contains(&channel.gamma()))
        }) {
            return Err(fault("a channel gamma sits in the display gamma domain"));
        }
        Ok(())
    }

    fn check_annotations(&self) -> Result<(), SceneFault> {
        if self
            .annotations()
            .selected
            .is_some_and(|index| index >= self.annotations().entries.len())
        {
            return Err(fault(
                "the scene state selects an annotation it does not hold",
            ));
        }
        Ok(())
    }

    fn check_profiles(&self) -> Result<(), SceneFault> {
        for profile in self.profiles() {
            let Some(set) = self
                .sets()
                .iter()
                .find(|set| set.id() == profile.set().raw())
            else {
                return Err(fault(
                    "a morphology profile names an object set the scene does not hold",
                ));
            };
            let frame = profile.frame() as usize;
            let Some(Some(held)) = set.frames().get(frame) else {
                return Err(fault(
                    "a morphology profile names a frame the object set does not hold",
                ));
            };
            if held.index_of(profile.object()).is_none() {
                return Err(fault(
                    "a morphology profile names an object the frame does not hold",
                ));
            }
        }
        Ok(())
    }

    fn check_distance_profiles(&self) -> Result<(), SceneFault> {
        let mut sets = HashSet::with_capacity(self.distance_profiles().len());
        for entry in self.distance_profiles() {
            if !sets.insert(entry.set()) {
                return Err(fault("a distance profile names an object set twice"));
            }
            if !self.sets().iter().any(|set| set.id() == entry.set().raw()) {
                return Err(fault(
                    "a distance profile names an object set the scene does not hold",
                ));
            }
            if entry.profile().names().len() != self.channels().len() {
                return Err(fault(
                    "a distance profile measures another channel layout than its scene",
                ));
            }
        }
        Ok(())
    }

    fn check_sets(&self) -> Result<(), SceneFault> {
        let channels = self.channels().len();
        let mut ids = HashSet::with_capacity(self.sets().len());
        let mut keys = HashSet::with_capacity(self.sets().len());
        let frames = self.sets().first().map(|set| set.frames().len());
        for set in self.sets() {
            if set.id() == 0 {
                return Err(fault("an object set carries an impossible identity"));
            }
            if !ids.insert(set.id()) {
                return Err(fault("the scene state names an object set twice"));
            }
            if !keys.insert(set.key().as_str()) {
                return Err(fault("the scene state names an object set key twice"));
            }
            if set.name().trim().is_empty() {
                return Err(fault("an object set carries a name of its own"));
            }
            if set.channel() >= channels {
                return Err(fault(
                    "an object set detects on a channel the dataset does not hold",
                ));
            }
            if frames.is_some_and(|frames| set.frames().len() != frames) {
                return Err(fault("the object sets cover another set of frames"));
            }
            if set.document().is_zero() {
                return Err(fault("an object set carries an impossible document"));
            }
            if set.params().kind() != set.kind() {
                return Err(fault("an object set detects another kind than it holds"));
            }
            self.set_contents(set)?;
            self.set_relations(set)?;
            self.set_seeds(set)?;
            self.set_metrics(set)?;
            self.set_provenance(set)?;
        }
        if !provenance_acyclic(self.sets()) {
            return Err(fault("the object sets derive from each other in a cycle"));
        }
        for set in self.sets() {
            if set
                .provenance()
                .sources()
                .iter()
                .any(|source| source.raw() == set.id() || !ids.contains(&source.raw()))
            {
                return Err(fault(
                    "an object set derives from a set the scene does not hold",
                ));
            }
            if set.relations().iter().any(|relation| {
                !ids.contains(&relation.target())
                    || (relation.target() == set.id() && relation.shift() == 0)
            }) {
                return Err(fault(
                    "a relation names an object set the scene does not hold",
                ));
            }
        }
        Ok(())
    }

    fn set_contents(&self, set: &SetState) -> Result<(), SceneFault> {
        if set.kind().trackable() != set.track_style().is_some()
            || (set.tracks().is_some() && set.track_style().is_none())
            || (!set.kind().trackable() && set.track_color().metric.is_some())
        {
            return Err(fault(
                "an object set carries a track style that its kind does not track",
            ));
        }
        if set
            .frames()
            .iter()
            .flatten()
            .any(|frame| frame.kind() != set.kind())
        {
            return Err(fault("an object set holds a frame of another kind"));
        }
        if !set.hidden().is_empty()
            && (set.hidden().len() != set.frames().len()
                || set
                    .hidden()
                    .iter()
                    .zip(set.frames())
                    .any(|(hidden, frame)| {
                        hidden.as_slice().iter().any(|id| {
                            frame.as_ref().map_or_else(
                                || !set.provenance().is_traced(),
                                |frame| frame.index_of(*id).is_none(),
                            )
                        })
                    }))
        {
            return Err(fault("the hidden objects cover another set of frames"));
        }
        if !set.curation().is_empty() && set.curation().frames() != set.frames().len() {
            return Err(fault("the manual edits cover another set of frames"));
        }
        if let Some(coloc) = set.object_coloc()
            && (coloc.pair().a() >= self.channels().len()
                || coloc.pair().b() >= self.channels().len()
                || coloc.frames().len() != set.frames().len()
                || coloc
                    .frames()
                    .iter()
                    .zip(set.frames())
                    .any(|(values, frame)| values.len() != object_count(frame)))
        {
            return Err(fault(
                "the object colocalization covers another set of frames",
            ));
        }
        if let Some(mask) = set.detection_mask()
            && (mask == set.id() || !self.sets().iter().any(|other| other.id() == mask))
        {
            return Err(fault(
                "an object set names an analysis mask outside the scene",
            ));
        }
        if set
            .meshes()
            .iter()
            .enumerate()
            .any(|(index, format)| set.meshes()[..index].contains(format))
        {
            return Err(fault("an object set requests a mesh format twice"));
        }
        if set.alignment().channel() != set.channel()
            || !set.alignment().drift().is_empty()
                && (set.alignment().drift().channel() != set.channel()
                    || set.alignment().drift().frames() as usize != set.frames().len()
                    || set.alignment().drift().reference() as usize >= set.frames().len())
        {
            return Err(fault("the object set stands in another frame"));
        }
        if let Some(localization) = set.localization().as_ref() {
            if set.kind() != ObjectKind::Spots
                || localization.spec()
                    != localization.spec().fitted(set.frames().len().max(1) as u32)
            {
                return Err(fault(
                    "the localization source covers another set of frames",
                ));
            }
            if localization.spec().filter().photons() > 0.0 && !localization.photons() {
                return Err(fault(
                    "the localization filter reads photons the table does not carry",
                ));
            }
        }
        Ok(())
    }

    fn set_relations(&self, set: &SetState) -> Result<(), SceneFault> {
        let frames = set.frames().len();
        let mut pairs = HashSet::with_capacity(set.relations().len());
        let mut keys = HashSet::with_capacity(set.relations().len());
        for relation in set.relations() {
            if !pairs.insert((relation.target(), relation.shift()))
                || !keys.insert(relation.key())
                || relation.frames().len() != frames
                || relation.shift().unsigned_abs() as usize >= frames
            {
                return Err(fault("the scene state carries an impossible relation"));
            }
            if relation
                .frames()
                .iter()
                .zip(set.frames())
                .any(|(frame, objects)| {
                    frame
                        .as_ref()
                        .is_some_and(|frame| frame.sources() != &object_ids(objects))
                })
            {
                return Err(fault(
                    "a relation measures another set of objects than its frame",
                ));
            }
        }
        Ok(())
    }

    fn set_seeds(&self, set: &SetState) -> Result<(), SceneFault> {
        match set.seeds() {
            Seeds::Points(frames) => {
                if frames.len() != set.frames().len() {
                    return Err(fault("the seeds cover another set of frames"));
                }
                if frames.iter().any(|frame| {
                    frame
                        .iter()
                        .any(|seed| seed.iter().any(|value| !value.is_finite()))
                }) {
                    return Err(fault("a seed names a finite position"));
                }
                if set.kind() != ObjectKind::Surfaces
                    && set.kind() != ObjectKind::Filaments
                    && frames.iter().any(|frame| !frame.is_empty())
                {
                    return Err(fault("only a surface or filament set carries seeds"));
                }
            }
            Seeds::Source(source) => {
                if !matches!(
                    set.kind(),
                    ObjectKind::Surfaces | ObjectKind::Cells | ObjectKind::Filaments
                ) || source.raw() == set.id()
                {
                    return Err(fault(
                        "a seed source names another surface, cell or filament set",
                    ));
                }
                let Some(mut current) = self
                    .sets()
                    .iter()
                    .find(|candidate| candidate.id() == source.raw())
                else {
                    return Err(fault(
                        "a seed source names an object set the scene does not hold",
                    ));
                };
                while let Seeds::Source(next) = current.seeds() {
                    if next.raw() == set.id() {
                        return Err(fault("a seed source closes a cycle of object sets"));
                    }
                    let Some(candidate) = self
                        .sets()
                        .iter()
                        .find(|candidate| candidate.id() == next.raw())
                    else {
                        return Err(fault(
                            "a seed source names an object set the scene does not hold",
                        ));
                    };
                    current = candidate;
                }
            }
        }
        Ok(())
    }

    fn set_metrics(&self, set: &SetState) -> Result<(), SceneFault> {
        let channels = self.channels().len();
        for (index, formula) in set.formulas().iter().enumerate() {
            if set
                .external()
                .iter()
                .any(|column| column.key() == formula.key())
                || set.formulas()[..index]
                    .iter()
                    .any(|other| other.key() == formula.key())
            {
                return Err(fault("an object set carries two columns with the same key"));
            }
        }
        if let Some(classifier) = set.classifier().as_ref() {
            if classifier.features.is_empty()
                || classifier.classes.len() < 2
                || classifier.classes.iter().any(|name| name.trim().is_empty())
                || classifier.mean.len() != classifier.features.len()
                || classifier.scale.len() != classifier.features.len()
                || classifier.weights.len() != classifier.classes.len()
                || classifier
                    .weights
                    .iter()
                    .any(|row| row.len() != classifier.features.len())
                || classifier.bias.len() != classifier.classes.len()
                || classifier.counts.len() != classifier.classes.len()
                || !classifier
                    .mean
                    .iter()
                    .chain(&classifier.scale)
                    .chain(classifier.weights.iter().flatten())
                    .chain(&classifier.bias)
                    .all(|value| value.is_finite())
                || !classifier.accuracy.is_finite()
                || classifier.scale.iter().any(|value| *value <= 0.0)
                || classifier
                    .corrections
                    .iter()
                    .any(|(_, code)| *code as usize >= classifier.classes.len())
                || classifier
                    .corrections
                    .iter()
                    .enumerate()
                    .any(|(index, (object, _))| {
                        classifier.corrections[..index]
                            .iter()
                            .any(|(other, _)| other == object)
                    })
            {
                return Err(fault("a classifier keeps finite coefficients per feature"));
            }
            if classifier.features.iter().any(|feature| {
                feature.trim().is_empty()
                    || feature == grana_measure::CLASS_KEY
                    || feature == grana_measure::PROBABILITY_KEY
            }) || classifier
                .features
                .iter()
                .enumerate()
                .any(|(index, feature)| classifier.features[..index].contains(feature))
            {
                return Err(fault(
                    "a classifier names a distinct numeric column its set carries",
                ));
            }
        }
        if let Grouping::Quantile(quantile) = set.grouping()
            && !set
                .kind()
                .measurements(channels)
                .contains(&quantile.measurement())
        {
            return Err(fault(
                "a grouping bins a measurement its set does not carry",
            ));
        }
        if let Grouping::Category { column } = set.grouping()
            && !set
                .external()
                .iter()
                .any(|held| held.key() == column && held.is_categorical())
        {
            return Err(fault(
                "a grouping bins a categorical external column its set does not carry",
            ));
        }
        if set
            .object_color()
            .metric
            .is_some_and(|metric| !color_applies(self.sets(), set, channels, metric))
        {
            return Err(fault(
                "an object color names a measurement its set does not carry",
            ));
        }
        if set
            .label()
            .is_some_and(|metric| !color_applies(self.sets(), set, channels, metric))
        {
            return Err(fault(
                "an object label names a measurement its set does not carry",
            ));
        }
        if set
            .track_color()
            .metric
            .is_some_and(|metric| !track_color_applies(set, metric))
        {
            return Err(fault(
                "a track color names a measurement its set does not carry",
            ));
        }
        Ok(())
    }

    fn set_provenance(&self, set: &SetState) -> Result<(), SceneFault> {
        let channels = self.channels().len();
        if set
            .provenance()
            .parts()
            .iter()
            .any(|part| part.channel() >= channels || part.kind() != set.kind())
        {
            return Err(fault(
                "an object set merges a part of another channel or kind",
            ));
        }
        for part in set.provenance().parts() {
            match part.seeds() {
                Seeds::Points(frames) => {
                    if frames.is_empty() {
                        continue;
                    }
                    if frames.len() != set.frames().len() {
                        return Err(fault("a merged part covers another set of frames"));
                    }
                }
                Seeds::Source(_) => {
                    if !matches!(
                        part.kind(),
                        ObjectKind::Surfaces | ObjectKind::Cells | ObjectKind::Filaments
                    ) {
                        return Err(fault(
                            "only a surface, cell or filament part carries a seed source",
                        ));
                    }
                }
            }
        }
        if let Some((operator, left, right)) = set.provenance().boolean() {
            if left == right || left.raw() == set.id() || right.raw() == set.id() {
                return Err(fault(
                    "a boolean object set combines itself or one source twice",
                ));
            }
            if operator == SetOperator::Union
                && self
                    .sets()
                    .iter()
                    .find(|candidate| candidate.id() == right.raw())
                    .is_some_and(|right| right.kind() != set.kind())
            {
                return Err(fault(
                    "a boolean union combines an object set of another kind",
                ));
            }
        }
        Ok(())
    }

    fn check_coloc(&self) -> Result<(), SceneFault> {
        let channels = self.channels().len();
        let frames = self.sets().first().map(|set| set.frames().len());
        if self
            .coloc()
            .pair
            .is_some_and(|pair| pair.a() >= channels || pair.b() >= channels)
        {
            return Err(fault(
                "the colocalization pair names a channel the dataset does not hold",
            ));
        }
        if self.coloc().revision.is_zero() {
            return Err(fault(
                "the colocalization state carries an impossible document",
            ));
        }
        for (index, result) in self.coloc().results.iter().enumerate() {
            let pair = result.pair();
            if pair.a() >= channels
                || pair.b() >= channels
                || frames.is_some_and(|frames| result.series().frames().len() != frames)
                || result.mask() != self.mask()
                || result
                    .mask()
                    .is_some_and(|mask| !self.sets().iter().any(|set| set.id() == mask))
                || self.coloc().results[index + 1..]
                    .iter()
                    .any(|other| other.pair() == pair)
            {
                return Err(fault(
                    "the colocalization result names a channel or mask the scene does not hold",
                ));
            }
        }
        Ok(())
    }

    fn check_mask_filter(&self) -> Result<(), SceneFault> {
        let Some(filter) = self.mask_filter() else {
            return Ok(());
        };
        let Some(mask) = self
            .mask()
            .and_then(|mask| self.sets().iter().find(|set| set.id() == mask))
        else {
            return Err(fault(
                "an analysis filter names an analysis mask that is missing",
            ));
        };
        if !self
            .sets()
            .iter()
            .any(|set| set.id() == filter.target().raw())
            || !mask.relations().iter().any(|relation| {
                relation.target() == filter.target().raw() && relation.shift() == filter.shift()
            })
        {
            return Err(fault(
                "an analysis filter names a relation the analysis mask does not measure",
            ));
        }
        Ok(())
    }

    fn check_selections(&self) -> Result<(), SceneFault> {
        for selection in self.selections() {
            let Some(set) = self.sets().iter().find(|set| set.id() == selection.set()) else {
                return Err(fault(
                    "the scene state selects an object set it does not hold",
                ));
            };
            let valid = match selection.item() {
                ItemState::Object(id) => set.frames().iter().any(|frame| {
                    frame
                        .as_ref()
                        .is_some_and(|frame| frame.index_of(id).is_some())
                }),
                ItemState::Track(track) => {
                    set.tracks().is_some_and(|tracks| tracks.contains(track))
                }
            };
            if !valid {
                return Err(fault(
                    "the scene state selects an object its set does not hold",
                ));
            }
        }
        Ok(())
    }
}

fn object_count(frame: &Option<crate::frame::Frame>) -> usize {
    frame.as_ref().map_or(0, crate::frame::Frame::objects)
}

fn object_ids(frame: &Option<crate::frame::Frame>) -> grana_object::ObjectIds {
    frame
        .as_ref()
        .map_or_else(grana_object::ObjectIds::empty, crate::frame::Frame::ids)
}

fn provenance_acyclic(sets: &[SetState]) -> bool {
    let mut remaining = sets
        .iter()
        .map(|set| {
            (
                set.id(),
                set.provenance()
                    .sources()
                    .into_iter()
                    .map(ObjectSetId::raw)
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    while !remaining.is_empty() {
        let removable = remaining
            .iter()
            .enumerate()
            .filter(|(_, (_, sources))| {
                sources
                    .iter()
                    .all(|source| !remaining.iter().any(|(id, _)| id == source))
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if removable.is_empty() {
            return false;
        }
        for index in removable.into_iter().rev() {
            remaining.remove(index);
        }
    }
    true
}

fn color_applies(sets: &[SetState], set: &SetState, channels: usize, metric: ObjectColor) -> bool {
    match metric {
        ObjectColor::Identity => true,
        ObjectColor::Measurement(measurement) => {
            measurement.colorable() && set.kind().measurements(channels).contains(&measurement)
        }
        ObjectColor::Relation {
            target,
            field,
            shift,
        } => {
            RelationField::CONTINUOUS.contains(&field)
                && set
                    .relations()
                    .iter()
                    .any(|relation| relation.target() == target.raw() && relation.shift() == shift)
        }
        ObjectColor::ClassifierClass | ObjectColor::ClassifierProbability => {
            set.classifier().is_some()
        }
        ObjectColor::Coloc { pair, .. } => pair.a() < channels && pair.b() < channels,
        ObjectColor::External(index) => set
            .external()
            .get(index as usize)
            .is_some_and(crate::ExternalColumn::is_categorical),
        ObjectColor::Formula(index) => set.formulas().get(index as usize).is_some(),
        ObjectColor::Child { target, field } => {
            let Some(child) = sets.iter().find(|candidate| candidate.id() == target.raw()) else {
                return false;
            };
            let metrics = child
                .kind()
                .measurements(channels)
                .into_iter()
                .filter_map(ChildMetric::of)
                .collect::<Vec<_>>();
            child.id() != set.id()
                && child
                    .relations()
                    .iter()
                    .any(|relation| relation.target() == set.id() && relation.shift() == 0)
                && ChildField::fields(&metrics).contains(&field)
        }
    }
}

fn track_color_applies(set: &SetState, metric: TrackColor) -> bool {
    match metric {
        TrackColor::Measurement(measurement) => measurement.colorable(),
        TrackColor::Relation {
            target,
            field,
            shift,
            ..
        } => {
            RelationField::CONTINUOUS.contains(&field)
                && set
                    .relations()
                    .iter()
                    .any(|relation| relation.target() == target.raw() && relation.shift() == shift)
        }
    }
}

pub(crate) fn fault(detail: &'static str) -> SceneFault {
    SceneFault(detail)
}
