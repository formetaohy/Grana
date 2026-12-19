use std::collections::HashMap;
use std::path::Path;

use grana_display::Coloring;
use grana_measure::{ChildField, ColocPair, Group, TrackMeasurement, channel_keys, relation_keys};
use grana_scene::{
    Annotation, AnnotationState, Criteria, FilterRange, LassoPath, MaskFilter, ObjectColor,
    ObjectKind, ObjectSetId, ObjectSetKey, Scene, TrackColor,
};
use grana_volume::Region;
use grana_warp::Warp;

use crate::step::Step;
use crate::{ColorSpec, DerivedSpec, FilterSpec, LassoSpec, Protocol, ProtocolError, SourceSpec};

pub struct Staged {
    sets: Vec<ObjectSetId>,
    pairs: Vec<ColocPair>,
    steps: Vec<Step>,
}

impl Staged {
    pub fn len(&self) -> usize {
        self.sets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sets.is_empty()
    }

    pub fn set(&self, index: usize) -> ObjectSetId {
        self.sets[index]
    }

    pub fn sets(&self) -> &[ObjectSetId] {
        &self.sets
    }

    pub fn pairs(&self) -> &[ColocPair] {
        &self.pairs
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }
}

struct Builder<'a> {
    scene: &'a mut Scene,
    names: &'a [String],
    ids: HashMap<String, ObjectSetId>,
    steps: Vec<Step>,
    mask_radius: f32,
}

impl Protocol {
    pub fn validate(&self, scene: &Scene) -> Result<(), ProtocolError> {
        let names = scene
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>();
        if !self.channels.is_empty() && self.channels.len() != names.len() {
            return Err(ProtocolError::Invalid(format!(
                "the protocol presents {} channels and the dataset holds {}",
                self.channels.len(),
                names.len()
            )));
        }
        for spec in &self.channels {
            channel(&names, &spec.name)?;
        }
        for view in &self.views {
            view.presentation().layout(&names)?;
        }
        let mut aligned = Vec::new();
        for drift in &self.drifts {
            let channel = channel(&names, drift.channel())?;
            if channel >= scene.base_channels() {
                return Err(ProtocolError::Invalid(format!(
                    "the drift correction aligns the derived channel {}",
                    drift.channel()
                )));
            }
            if aligned.contains(&channel) {
                return Err(ProtocolError::Invalid(format!(
                    "the drift correction aligns the channel {} twice",
                    drift.channel()
                )));
            }
            aligned.push(channel);
            if drift.reference() >= scene.frame_count() {
                return Err(ProtocolError::Invalid(format!(
                    "the drift correction aligns to frame {}, which the dataset does not hold",
                    drift.reference()
                )));
            }
            if drift.warps().len() != scene.frame_count() as usize {
                return Err(ProtocolError::Invalid(format!(
                    "the drift correction aligns {} frames and the dataset holds {}",
                    drift.warps().len(),
                    scene.frame_count()
                )));
            }
            if !drift
                .built()
                .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?
                [drift.reference() as usize]
                .identity()
            {
                return Err(ProtocolError::Invalid(
                    "the drift reference frame holds still".to_string(),
                ));
            }
        }
        if let Some(registration) = &self.registration {
            channel(&names, registration.reference())?;
            if registration.warps().len() != scene.base_channels() {
                return Err(ProtocolError::Invalid(format!(
                    "the channel registration aligns {} channels and the dataset holds {}",
                    registration.warps().len(),
                    scene.base_channels()
                )));
            }
            let built = registration
                .built()
                .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
            let reference = built.iter().position(Warp::identity).ok_or_else(|| {
                ProtocolError::Invalid(
                    "the channel registration holds no still reference channel".to_string(),
                )
            })?;
            if names
                .get(reference)
                .is_none_or(|name| name != registration.reference())
            {
                return Err(ProtocolError::Invalid(
                    "the channel registration holds still on a channel other than its reference"
                        .to_string(),
                ));
            }
        }
        for spec in &self.derived {
            if let DerivedSpec::PixelClassifier(classifier) = spec
                && classifier.model.is_none()
            {
                for stroke in &classifier.strokes {
                    if stroke.frame >= scene.frame_count() {
                        return Err(ProtocolError::Invalid(format!(
                            "the pixel classifier {} annotates frame {}, which the dataset does not hold",
                            classifier.name, stroke.frame
                        )));
                    }
                }
            }
        }
        for spec in &self.sets {
            self.validate_source(&spec.source, &names, scene.frame_count())?;
            if let Some(mask) = &spec.mask
                && !self.sets.iter().any(|other| other.key == *mask)
            {
                return Err(ProtocolError::Invalid(format!(
                    "the set {} is masked by {mask}, which is not an object set of the protocol",
                    spec.name
                )));
            }
            if let Some(pair) = &spec.object_coloc {
                channel(&names, &pair.a)?;
                channel(&names, &pair.b)?;
                if pair.a == pair.b {
                    return Err(ProtocolError::Invalid(format!(
                        "the object colocalization of {} names one channel twice",
                        spec.name
                    )));
                }
            }
        }
        for relation in &self.relations {
            if (i64::from(relation.shift).unsigned_abs() as usize) >= scene.frame_count() as usize {
                return Err(ProtocolError::Invalid(format!(
                    "the relation of {} to {} shifts within the frames of the dataset",
                    relation.source, relation.target
                )));
            }
        }
        if let Some(coloc) = &self.coloc {
            for pair in &coloc.pairs {
                channel(&names, &pair.a)?;
                channel(&names, &pair.b)?;
            }
            if let Some(mask) = &coloc.mask
                && !self.sets.iter().any(|set| set.key == *mask)
            {
                return Err(ProtocolError::Invalid(format!(
                    "the colocalization mask {mask} is not an object set of the protocol"
                )));
            }
        }
        for profile in &self.profiles {
            profile.checked()?;
            if profile.frame >= scene.frame_count() {
                return Err(ProtocolError::Invalid(format!(
                    "the morphology profile of {} names frame {}, which the dataset does not hold",
                    profile.set, profile.frame
                )));
            }
            if !self.sets.iter().any(|set| set.key == profile.set) {
                return Err(ProtocolError::Invalid(format!(
                    "the morphology profile names the object set {}, which the protocol does not hold",
                    profile.set
                )));
            }
        }
        let mut profiled = std::collections::HashSet::with_capacity(self.distance_profiles.len());
        for profile in &self.distance_profiles {
            profile.checked()?;
            if !self.sets.iter().any(|set| set.key == profile.set) {
                return Err(ProtocolError::Invalid(format!(
                    "the distance profile names the object set {}, which the protocol does not hold",
                    profile.set
                )));
            }
            if !profiled.insert(profile.set.as_str()) {
                return Err(ProtocolError::Invalid(format!(
                    "the distance profiles name the object set {} twice",
                    profile.set
                )));
            }
            let channels = scene.dataset.channels().len();
            if profile.channels.len() != channels {
                return Err(ProtocolError::Invalid(format!(
                    "the distance profile of {} measures {} channels while the dataset holds {channels}",
                    profile.set,
                    profile.channels.len(),
                )));
            }
        }
        Ok(())
    }

    fn validate_seeds(
        &self,
        seeds: &[Vec<[f32; 3]>],
        seed_source: &Option<String>,
        frames: u32,
    ) -> Result<(), ProtocolError> {
        if !seeds.is_empty() && seeds.len() != frames as usize {
            return Err(ProtocolError::Invalid(
                "the seeds of an object set cover every frame of the dataset".to_string(),
            ));
        }
        if let Some(source) = seed_source
            && !self.sets.iter().any(|set| set.key == *source)
        {
            return Err(ProtocolError::Invalid(format!(
                "the seed source {source} is not an object set of the protocol"
            )));
        }
        Ok(())
    }

    fn validate_source(
        &self,
        source: &SourceSpec,
        names: &[String],
        frames: u32,
    ) -> Result<(), ProtocolError> {
        match source {
            SourceSpec::Spots { channel: name, .. }
            | SourceSpec::Filaments { channel: name, .. } => {
                channel(names, name)?;
            }
            SourceSpec::Empty {
                object,
                channel: name,
            } => {
                channel(names, name)?;
                if ObjectKind::from_key(object).is_none() {
                    return Err(ProtocolError::Invalid(format!(
                        "an empty object set names the unknown object kind {object}"
                    )));
                }
            }
            SourceSpec::Segments {
                channel: name,
                seeds,
                seed_source,
                ..
            } => {
                channel(names, name)?;
                self.validate_seeds(seeds, seed_source, frames)?;
            }
            SourceSpec::Surfaces {
                channel: name,
                seeds,
                seed_source,
                ..
            } => {
                channel(names, name)?;
                self.validate_seeds(seeds, seed_source, frames)?;
            }
            SourceSpec::Cells {
                channel: name,
                seed_source,
                ..
            } => {
                channel(names, name)?;
                self.validate_seeds(&[], &Some(seed_source.clone()), frames)?;
            }
            SourceSpec::Filtered { source, .. }
            | SourceSpec::Copy { source }
            | SourceSpec::Transformed { source, .. } => {
                if !self.sets.iter().any(|set| set.key == *source) {
                    return Err(ProtocolError::Invalid(format!(
                        "{source} is not an object set of the protocol"
                    )));
                }
            }
            SourceSpec::Spines { source, edits } => {
                if !self.sets.iter().any(|set| set.key == *source) {
                    return Err(ProtocolError::Invalid(format!(
                        "{source} is not an object set of the protocol"
                    )));
                }
                for edit in edits {
                    if edit.frame() >= frames {
                        return Err(ProtocolError::Invalid(format!(
                            "the spine edits name frame {} of {frames}",
                            edit.frame()
                        )));
                    }
                }
            }
            SourceSpec::SpotEdited { source, edits } => {
                if !self.sets.iter().any(|set| set.key == *source) {
                    return Err(ProtocolError::Invalid(format!(
                        "{source} is not an object set of the protocol"
                    )));
                }
                for edit in edits {
                    if edit.frame() >= frames {
                        return Err(ProtocolError::Invalid(format!(
                            "the spot edits name frame {} of {frames}",
                            edit.frame()
                        )));
                    }
                }
            }
            SourceSpec::Localizations { molecules, .. } => {
                if molecules.frames[1] >= frames {
                    return Err(ProtocolError::Invalid(format!(
                        "the localization table renders the frame {} and the dataset holds {frames}",
                        molecules.frames[1]
                    )));
                }
            }
            SourceSpec::FrameLocalizations {
                channel: name,
                molecules,
                ..
            } => {
                channel(names, name)?;
                if molecules.frames[1] >= frames {
                    return Err(ProtocolError::Invalid(format!(
                        "the localization detection renders the frame {} and the dataset holds {frames}",
                        molecules.frames[1]
                    )));
                }
            }
            SourceSpec::Edited { source, edits } => {
                if !self.sets.iter().any(|set| set.key == *source) {
                    return Err(ProtocolError::Invalid(format!(
                        "{source} is not an object set of the protocol"
                    )));
                }
                for edit in edits {
                    if edit.frame() >= frames {
                        return Err(ProtocolError::Invalid(format!(
                            "the surface edits name frame {} of {frames}",
                            edit.frame()
                        )));
                    }
                }
            }
            SourceSpec::FilamentEdited { source, edits } => {
                if !self.sets.iter().any(|set| set.key == *source) {
                    return Err(ProtocolError::Invalid(format!(
                        "{source} is not an object set of the protocol"
                    )));
                }
                for edit in edits {
                    if edit.frame() >= frames {
                        return Err(ProtocolError::Invalid(format!(
                            "the filament edits name frame {} of {frames}",
                            edit.frame()
                        )));
                    }
                }
            }
            SourceSpec::Masked { source, edits } => {
                if !self.sets.iter().any(|set| set.key == *source) {
                    return Err(ProtocolError::Invalid(format!(
                        "{source} is not an object set of the protocol"
                    )));
                }
                for edit in edits {
                    if edit.frame() >= frames {
                        return Err(ProtocolError::Invalid(format!(
                            "the mask edits name frame {} of {frames}",
                            edit.frame()
                        )));
                    }
                }
            }
            SourceSpec::Boolean { left, right, .. } => {
                for key in [left, right] {
                    if !self.sets.iter().any(|set| set.key == *key) {
                        return Err(ProtocolError::Invalid(format!(
                            "{key} is not an object set of the protocol"
                        )));
                    }
                }
            }
            SourceSpec::Labels { label } => {
                if label.trim().is_empty() {
                    return Err(ProtocolError::Invalid(
                        "a label import names a label image".to_string(),
                    ));
                }
            }
            SourceSpec::External { file } => {
                if file.trim().is_empty() {
                    return Err(ProtocolError::Invalid(
                        "an external object import names its file".to_string(),
                    ));
                }
            }
            SourceSpec::Merged { parts } => {
                for part in parts {
                    self.validate_source(&part.source, names, frames)?;
                }
            }
        }
        Ok(())
    }

    fn stage_annotations(&self, scene: &mut Scene) {
        let mut entries = Vec::with_capacity(self.annotations.len());
        let mut counts = [0u32; 5];
        for spec in &self.annotations {
            let kind = spec.kind();
            match kind.tag() {
                grana_scene::AnnotationTag::Point => counts[0] += 1,
                grana_scene::AnnotationTag::Distance => counts[1] += 1,
                grana_scene::AnnotationTag::Angle => counts[2] += 1,
                grana_scene::AnnotationTag::Polyline => counts[3] += 1,
                grana_scene::AnnotationTag::Contour => counts[4] += 1,
                grana_scene::AnnotationTag::Text => {}
            }
            let mut annotation = Annotation::new(spec.name(), spec.frame(), kind.clone())
                .with_visible(spec.visible());
            if let (Some(profile), Some(end)) = (spec.profile(), kind.end()) {
                annotation.set_profile(Some(
                    profile.profile(grana_profile::Line::new(kind.anchor(), end)),
                ));
            }
            if let (Some(kymograph), Some(end)) = (spec.kymograph(), kind.end()) {
                annotation.set_kymograph(Some(
                    kymograph.kymograph(grana_profile::Line::new(kind.anchor(), end)),
                ));
            }
            entries.push(annotation);
        }
        scene.annotations.restore(AnnotationState {
            entries,
            selected: None,
            counts,
        });
    }

    pub fn stage(&self, scene: &mut Scene) -> Result<Staged, ProtocolError> {
        assert!(scene.objects.is_empty(), "a protocol stages an empty scene");
        self.validate(scene)?;
        let names = scene
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>();
        let keys = channel_keys(&names);
        self.stage_channels(scene, &names)?;
        self.stage_annotations(scene);
        if let Some(render) = self.render {
            scene.exposure = render.exposure;
            scene.shading = render.shading();
            scene.set_clip(render.clip());
        }
        let world = scene.dataset.world_size();
        scene.set_region(match self.region {
            Some(region) => region.region(world),
            None => Region::full(-0.5 * world, 0.5 * world),
        });
        scene.set_mask_radius(self.mask_radius);
        let mut builder = Builder {
            scene,
            names: &names,
            ids: HashMap::new(),
            steps: Vec::new(),
            mask_radius: self.mask_radius,
        };
        builder
            .scene
            .set_drifts(grana_scene::Drifts::new())
            .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
        builder
            .scene
            .set_registration(grana_scene::Registration::default())
            .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
        if let Some(registration) = &self.registration {
            let warps = registration
                .built()
                .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
            let reference = channel(&names, registration.reference())?;
            builder.steps.push(Step::Register { reference, warps });
        }
        for drift in &self.drifts {
            let warps = drift
                .built()
                .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
            builder.steps.push(Step::Drift {
                channel: channel(&names, drift.channel())?,
                reference: drift.reference(),
                warps,
            });
        }
        let mut sets = Vec::new();
        let mut masks = Vec::new();
        for spec in &self.sets {
            let mask = spec
                .mask
                .as_deref()
                .and_then(|key| builder.ids.get(key).copied());
            let id = builder.build(&spec.source, &spec.name, true, spec.track, mask)?;
            builder.assign_key(id, &spec.key, &spec.name)?;
            {
                let set = builder
                    .scene
                    .objects
                    .get_mut(id)
                    .expect("the staged object set exists");
                set.set_color(spec.color);
                set.set_opacity(spec.opacity);
                set.set_material(spec.material());
                set.set_visible(spec.visible);
                set.set_labels(spec.labels);
            }
            if !spec.external.is_empty() {
                let columns = spec
                    .external
                    .iter()
                    .map(crate::spec::ExternalColumnSpec::column)
                    .collect();
                builder.scene.set_external_columns(id, columns);
            }
            if !spec.formulas.is_empty() {
                let columns = spec
                    .formulas
                    .iter()
                    .map(crate::spec::FormulaSpec::column)
                    .collect::<Result<Vec<_>, ProtocolError>>()?;
                builder
                    .scene
                    .set_formula_columns(id, columns)
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
            }
            if let Some(classifier) = &spec.classifier {
                let classifier = classifier.classifier()?;
                builder.scene.install_classifier(id, classifier);
            }
            let grouping = {
                let set = builder
                    .scene
                    .objects
                    .get(id)
                    .expect("the staged object set exists");
                match &spec.grouping {
                    Some(grouping) => grouping.grouping(set, &keys)?,
                    None => grana_measure::Grouping::default(),
                }
            };
            builder.scene.set_grouping(id, grouping);
            if let Some(curation) = &spec.curation {
                builder.apply_curation(id, Some(curation), &spec.name)?;
            }
            if let Some(pair) = &spec.object_coloc {
                let pair = ColocPair::new(channel(&names, &pair.a)?, channel(&names, &pair.b)?);
                builder.steps.push(Step::ObjectColoc { set: id, pair });
            }
            builder.ids.insert(spec.key.clone(), id);
            masks.push(mask);
            sets.push(id);
        }
        if !self.profiles.is_empty() {
            let profiles = self
                .profiles
                .iter()
                .map(|spec| {
                    let set = builder.ids[&spec.set];
                    let object =
                        grana_object::ObjectId::from_raw(spec.object).ok_or_else(|| {
                            ProtocolError::Invalid(
                                "a morphology profile names a zero object".to_string(),
                            )
                        })?;
                    Ok(grana_scene::MorphProfile::new(
                        set,
                        object,
                        spec.frame,
                        spec.shape(),
                    ))
                })
                .collect::<Result<Vec<_>, ProtocolError>>()?;
            builder.scene.profiles.restore(profiles);
        }
        if !self.distance_profiles.is_empty() {
            let profiles = self
                .distance_profiles
                .iter()
                .map(|spec| {
                    grana_scene::DistanceProfileEntry::new(builder.ids[&spec.set], spec.profile())
                })
                .collect();
            builder.scene.distance_profiles.restore(profiles);
        }
        for relation in &self.relations {
            let source = builder.ids[&relation.source];
            let target = builder.ids[&relation.target];
            if !builder.scene.add_relation_with_key(
                source,
                target,
                relation.shift,
                relation.key.clone(),
            ) {
                return Err(ProtocolError::Invalid(format!(
                    "{} cannot relate to {} at the offset {}",
                    relation.source, relation.target, relation.shift
                )));
            }
            builder.steps.push(Step::Relation {
                source,
                target,
                shift: relation.shift,
                key: relation.key.clone(),
            });
        }
        let mask_filter = self.mask_filter.as_ref().map(|spec| {
            let source = builder.ids[&spec.source];
            let target = builder.ids[&spec.target];
            let field = spec
                .field()
                .expect("a checked mask filter names a continuous relation field");
            (
                source,
                MaskFilter::new(target, spec.shift, field, spec.minimum, spec.maximum),
            )
        });
        for spec in &self.sets {
            let id = builder.ids[&spec.key];
            if let Some(color) = &spec.color_by {
                let coloring = object_coloring(color, builder.scene, id, &keys)?;
                builder.scene.set_object_coloring(id, coloring);
            }
            if let Some(color) = &spec.track_by {
                let coloring = track_coloring(color, builder.scene)?;
                builder
                    .scene
                    .objects
                    .get_mut(id)
                    .expect("the staged object set exists")
                    .set_track_coloring(coloring);
            }
            if let Some(label) = &spec.label {
                let set = builder
                    .scene
                    .objects
                    .get(id)
                    .expect("the staged object set exists");
                let metric = label.metric(set, builder.scene, &keys)?;
                builder.scene.set_label_metric(id, Some(metric));
            }
        }
        let mask = masks.iter().rev().flatten().next().copied();
        builder.scene.set_mask(mask);
        if let Some((source, filter)) = mask_filter
            && mask == Some(source)
        {
            builder.scene.set_mask_filter(Some(filter));
        }
        let pairs = match &self.coloc {
            Some(coloc) => coloc
                .pairs
                .iter()
                .map(|pair| {
                    Ok(ColocPair::new(
                        channel(&names, &pair.a)?,
                        channel(&names, &pair.b)?,
                    ))
                })
                .collect::<Result<Vec<_>, ProtocolError>>()?,
            None => Vec::new(),
        };
        if let Some(coloc) = &self.coloc {
            let mask = coloc
                .mask
                .as_deref()
                .and_then(|key| builder.ids.get(key).copied());
            for pair in 0..coloc.pairs.len() {
                builder.steps.push(Step::Coloc {
                    pair,
                    mask,
                    mask_radius: builder.mask_radius,
                    filter: None,
                });
            }
        }
        for key in &self.label_images {
            let set = builder.ids.get(key).copied().ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "the label image of {key} names an object set of the protocol"
                ))
            })?;
            builder.steps.push(Step::Labels { set });
        }
        if let Some((source, filter)) = mask_filter {
            for step in &mut builder.steps {
                match step {
                    Step::Detect {
                        mask, filter: slot, ..
                    }
                    | Step::Coloc {
                        mask, filter: slot, ..
                    } if *mask == Some(source) => {
                        *slot = Some(filter);
                    }
                    _ => {}
                }
            }
        }
        builder.steps.push(Step::Present);
        let steps = ordered_steps(builder.steps, builder.scene)?;
        Ok(Staged { sets, pairs, steps })
    }

    fn stage_channels(&self, scene: &mut Scene, names: &[String]) -> Result<(), ProtocolError> {
        if self.channels.is_empty() {
            return Ok(());
        }
        if self.channels.len() != names.len() {
            return Err(ProtocolError::Invalid(format!(
                "the protocol presents {} channels and the dataset holds {}",
                self.channels.len(),
                names.len()
            )));
        }
        for spec in &self.channels {
            let index = channel(names, &spec.name)?;
            scene.channels[index].enabled = spec.enabled;
            scene.channels[index].opacity = spec.opacity;
            if let Some(projection) = spec.projection {
                scene.set_channel_projection(index, projection.projection());
            }
            if !scene.set_channel_gamma(index, spec.gamma) && spec.gamma != 1.0 {
                return Err(ProtocolError::Invalid(format!(
                    "the channel {} is indexed and cannot carry a gamma",
                    spec.name
                )));
            }
            if !scene.set_channel_equalized(index, spec.equalized) {
                return Err(ProtocolError::Invalid(format!(
                    "the channel {} cannot be equalized",
                    spec.name
                )));
            }
            scene.set_window(index, spec.window.low, spec.window.high);
            if let Some(tint) = spec.tint {
                scene.set_channel_tint(index, tint);
            }
            if let Some(transfer) = &spec.transfer {
                scene.set_transfer(index, transfer.transfer());
            }
        }
        Ok(())
    }
}

impl Builder<'_> {
    fn build(
        &mut self,
        source: &SourceSpec,
        name: &str,
        named: bool,
        track: Option<crate::TrackSpec>,
        mask: Option<ObjectSetId>,
    ) -> Result<ObjectSetId, ProtocolError> {
        match source {
            SourceSpec::Spots { .. }
            | SourceSpec::Surfaces { .. }
            | SourceSpec::Filaments { .. }
            | SourceSpec::Cells { .. }
            | SourceSpec::Segments { .. } => self.detect(source, name, named, track, mask),
            SourceSpec::Labels { label } => self.import(label, name, named, track),
            SourceSpec::Empty { object, channel } => {
                self.empty(object, channel, name, named, track)
            }
            SourceSpec::External { file } => self.external(file, name, named, track),
            SourceSpec::Localizations {
                channel,
                file,
                molecules,
            } => self.localizations(channel, file, molecules, name, named, track),
            SourceSpec::FrameLocalizations {
                channel,
                diameter,
                contrast,
                molecules,
            } => {
                let params = grana_object::LocalizationParams::new(*diameter, *contrast);
                self.frame_localizations(channel, params, molecules, name, named, track)
            }
            SourceSpec::Filtered {
                source: reference,
                group,
                filters,
                lasso,
            } => {
                let source = self.reference(reference)?;
                let criteria = criteria(group, filters, lasso.as_ref())?;
                let id = self
                    .scene
                    .filter_object(source, "filtered", criteria.clone())
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "{name} filters an object set that left the scene"
                        ))
                    })?;
                self.rename(id, name, named)?;
                self.apply_track(id, track);
                self.steps.push(Step::Filter {
                    set: id,
                    source,
                    criteria,
                });
                Ok(id)
            }
            SourceSpec::Copy { source: reference } => {
                let source = self.reference(reference)?;
                let id = self
                    .scene
                    .copy_object(source)
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "{name} copies an object set that left the scene"
                        ))
                    })?;
                self.rename(id, name, named)?;
                self.apply_track(id, track);
                self.steps.push(Step::Copy { set: id, source });
                Ok(id)
            }
            SourceSpec::Transformed {
                source: reference,
                plugin,
                sha256,
                params,
            } => {
                let source = self.reference(reference)?;
                let pinned = grana_plugin_api::Pinned::new(plugin.clone(), *sha256);
                let id = self
                    .scene
                    .transformed_object(source, "transformed", pinned.clone(), params.clone())
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "{name} transforms an object set that left the scene"
                        ))
                    })?;
                self.rename(id, name, named)?;
                self.apply_track(id, track);
                self.steps.push(Step::Transform {
                    set: id,
                    source,
                    pinned,
                    params: params.clone(),
                });
                Ok(id)
            }
            SourceSpec::Edited {
                source: reference,
                edits,
            } => {
                let source = self.reference(reference)?;
                let plan = edits
                    .iter()
                    .map(|edit| edit.clone().edit())
                    .collect::<Result<Vec<_>, grana_i18n::Fault>>()
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
                let id = self
                    .scene
                    .edited_object(source, "edited", plan)
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "{name} edits an object set that left the scene"
                        ))
                    })?;
                self.rename(id, name, named)?;
                self.apply_track(id, track);
                self.steps.push(Step::Edit { set: id, source });
                Ok(id)
            }
            SourceSpec::FilamentEdited {
                source: reference,
                edits,
            } => {
                let source = self.reference(reference)?;
                let plan = edits
                    .iter()
                    .map(|edit| edit.clone().edit())
                    .collect::<Result<Vec<_>, grana_i18n::Fault>>()
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
                let id = self
                    .scene
                    .edited_filament_object(source, "edited", plan)
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "{name} edits an object set that left the scene"
                        ))
                    })?;
                self.rename(id, name, named)?;
                self.apply_track(id, track);
                self.steps.push(Step::Edit { set: id, source });
                Ok(id)
            }
            SourceSpec::Spines {
                source: reference,
                edits,
            } => {
                let source = self.reference(reference)?;
                let plan = edits
                    .iter()
                    .map(|edit| edit.clone().edit())
                    .collect::<Result<Vec<_>, grana_i18n::Fault>>()
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
                let id = self
                    .scene
                    .spined_object(source, "spines", plan)
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "{name} detects spines from an object set that left the scene"
                        ))
                    })?;
                self.rename(id, name, named)?;
                self.apply_track(id, track);
                self.steps.push(Step::Edit { set: id, source });
                Ok(id)
            }
            SourceSpec::SpotEdited {
                source: reference,
                edits,
            } => {
                let source = self.reference(reference)?;
                let plan = edits
                    .iter()
                    .map(|edit| edit.clone().edit())
                    .collect::<Result<Vec<_>, grana_i18n::Fault>>()
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
                let id = self
                    .scene
                    .spot_edited_object(source, "edited", plan)
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "{name} edits an object set that left the scene"
                        ))
                    })?;
                self.rename(id, name, named)?;
                self.apply_track(id, track);
                self.steps.push(Step::Edit { set: id, source });
                Ok(id)
            }
            SourceSpec::Masked {
                source: reference,
                edits,
            } => {
                let source = self.reference(reference)?;
                let strokes = edits
                    .iter()
                    .map(|edit| edit.clone().edit())
                    .collect::<Result<Vec<_>, grana_i18n::Fault>>()
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
                let id = self
                    .scene
                    .masked_object(source, "masked", strokes)
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "{name} paints an object set that left the scene"
                        ))
                    })?;
                self.rename(id, name, named)?;
                self.apply_track(id, track);
                self.steps.push(Step::Edit { set: id, source });
                Ok(id)
            }
            SourceSpec::Boolean {
                operator,
                left: left_key,
                right: right_key,
            } => {
                let left = self.reference(left_key)?;
                let right = self.reference(right_key)?;
                let operator = operator.operator();
                let id = self
                    .scene
                    .boolean_object(left, right, operator)
                    .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "{name} combines an object set that left the scene"
                        ))
                    })?;
                self.rename(id, name, named)?;
                self.apply_track(id, track);
                self.steps.push(Step::Boolean {
                    set: id,
                    left,
                    right,
                    operator,
                });
                Ok(id)
            }
            SourceSpec::Merged { parts } => {
                let mut built = Vec::with_capacity(parts.len());
                for part in parts {
                    let id = self.build(&part.source, &part.name, false, None, mask)?;
                    self.apply_curation(id, part.curation.as_ref(), &part.name)?;
                    built.push(id);
                }
                let mut built = built.into_iter();
                let target = built
                    .next()
                    .expect("a merged object set holds at least one part");
                self.rename(target, name, named)?;
                self.apply_track(target, track);
                for part in built {
                    self.steps.push(Step::Merge { set: target, part });
                }
                Ok(target)
            }
        }
    }

    fn detect(
        &mut self,
        source: &SourceSpec,
        name: &str,
        named: bool,
        track: Option<crate::TrackSpec>,
        mask: Option<ObjectSetId>,
    ) -> Result<ObjectSetId, ProtocolError> {
        let channel = channel(
            self.names,
            source.channel().expect("a detection names its channel"),
        )?;
        let kind = source.kind().expect("a detection names its object kind");
        let id = match source.segment()? {
            Some(params) => self.scene.add_segment(channel, params),
            None => {
                let params = source.params().expect("a detection carries its parameters");
                let id = self.scene.add_object(kind, channel);
                self.scene
                    .objects
                    .get_mut(id)
                    .expect("the staged object set exists")
                    .set_params(params);
                id
            }
        };
        self.rename(id, name, named)?;
        if !source.seeds().is_empty() {
            self.scene.set_seed_frames(id, source.seeds().to_vec());
        }
        if let Some(seed_source) = source.seed_source() {
            let seeds = self.reference(seed_source)?;
            if !self.scene.set_seed_source(id, Some(seeds)) {
                return Err(ProtocolError::Invalid(format!(
                    "{seed_source} cannot seed the object set {name}"
                )));
            }
        }
        self.apply_track(id, track);
        self.steps.push(Step::Detect {
            set: id,
            mask,
            mask_radius: self.mask_radius,
            filter: None,
        });
        Ok(id)
    }

    fn reference(&self, key: &str) -> Result<ObjectSetId, ProtocolError> {
        self.ids.get(key).copied().ok_or_else(|| {
            ProtocolError::Invalid(format!("{key} is referenced before the protocol stages it"))
        })
    }

    fn empty(
        &mut self,
        object: &str,
        channel_name: &str,
        name: &str,
        named: bool,
        track: Option<crate::TrackSpec>,
    ) -> Result<ObjectSetId, ProtocolError> {
        let kind = ObjectKind::from_key(object).ok_or_else(|| {
            ProtocolError::Invalid(format!(
                "an empty object set names the unknown object kind {object}"
            ))
        })?;
        let channel = channel(self.names, channel_name)?;
        let id = self.scene.add_object(kind, channel);
        self.rename(id, name, named)?;
        self.apply_track(id, track);
        Ok(id)
    }

    fn import(
        &mut self,
        label: &str,
        name: &str,
        named: bool,
        track: Option<crate::TrackSpec>,
    ) -> Result<ObjectSetId, ProtocolError> {
        let id = self.scene.import_object(label);
        self.rename(id, name, named)?;
        self.apply_track(id, track);
        self.steps.push(Step::Import { set: id });
        Ok(id)
    }

    fn external(
        &mut self,
        file: &str,
        name: &str,
        named: bool,
        track: Option<crate::TrackSpec>,
    ) -> Result<ObjectSetId, ProtocolError> {
        let kind = match grana_interop::tracks::kind(Path::new(file))
            .map_err(|error| ProtocolError::Invalid(error.to_string()))?
        {
            grana_interop::Kind::Points => ObjectKind::Spots,
            grana_interop::Kind::Surfaces => ObjectKind::Surfaces,
            grana_interop::Kind::Filaments => ObjectKind::Filaments,
        };
        let related = grana_interop::tracks::related_paths(Path::new(file))
            .map_err(|error| ProtocolError::Invalid(error.to_string()))?;
        let id = self.scene.import_graph(file, related, kind);
        self.rename(id, name, named)?;
        self.apply_track(id, track);
        self.steps.push(Step::Import { set: id });
        Ok(id)
    }

    fn localizations(
        &mut self,
        name_of: &str,
        file: &str,
        molecules: &crate::MoleculesSpec,
        name: &str,
        named: bool,
        track: Option<crate::TrackSpec>,
    ) -> Result<ObjectSetId, ProtocolError> {
        let channel = channel(self.names, name_of)?;
        let previous = self.scene.selected;
        self.scene.select_channel(channel);
        let id = self.scene.import_localizations(file);
        self.scene.select_channel(previous);
        self.rename(id, name, named)?;
        self.apply_track(id, track);
        self.steps.push(Step::Import { set: id });
        self.steps.push(Step::Localize {
            set: id,
            molecules: *molecules,
        });
        Ok(id)
    }

    fn frame_localizations(
        &mut self,
        name_of: &str,
        params: grana_object::LocalizationParams,
        molecules: &crate::MoleculesSpec,
        name: &str,
        named: bool,
        track: Option<crate::TrackSpec>,
    ) -> Result<ObjectSetId, ProtocolError> {
        let channel = channel(self.names, name_of)?;
        let id = self.scene.localize_frames(channel, params);
        self.rename(id, name, named)?;
        self.apply_track(id, track);
        self.steps.push(Step::Import { set: id });
        self.steps.push(Step::Localize {
            set: id,
            molecules: *molecules,
        });
        Ok(id)
    }

    fn assign_key(&mut self, id: ObjectSetId, key: &str, name: &str) -> Result<(), ProtocolError> {
        let key =
            ObjectSetKey::parse(key).expect("a checked protocol carries a valid object set key");
        let conflict = self
            .scene
            .objects
            .iter()
            .find(|set| set.id() != id && set.key() == &key)
            .map(|set| set.id());
        if let Some(other) = conflict {
            if self.ids.values().any(|top| *top == other) {
                return Err(ProtocolError::Invalid(format!(
                    "the object set {name} collides with another object set key"
                )));
            }
            if !self.scene.rekey_object(other) {
                return Err(ProtocolError::Invalid(format!(
                    "the object set {name} cannot release a staged part key"
                )));
            }
        }
        let current = self.scene.objects.get(id).map(|set| set.key().clone());
        if current.as_ref() == Some(&key) || self.scene.set_object_key(id, key) {
            return Ok(());
        }
        Err(ProtocolError::Invalid(format!(
            "the object set {name} collides with another object set key"
        )))
    }

    fn rename(&mut self, id: ObjectSetId, name: &str, named: bool) -> Result<(), ProtocolError> {
        if !named {
            return Ok(());
        }
        let current = self
            .scene
            .objects
            .get(id)
            .map_or_else(String::new, |set| set.name().to_string());
        if self.scene.rename_object(id, name) || current == name {
            return Ok(());
        }
        Err(ProtocolError::Invalid(format!(
            "the object set {name} collides with another object set of the scene"
        )))
    }

    fn apply_curation(
        &mut self,
        id: ObjectSetId,
        curation: Option<&crate::CurationSpec>,
        name: &str,
    ) -> Result<(), ProtocolError> {
        let Some(curation) = curation else {
            return Ok(());
        };
        let Some(set) = self.scene.objects.get(id) else {
            return Err(ProtocolError::Invalid(format!(
                "the manual edits of {name} name an object set that left the scene"
            )));
        };
        let curation = curation.curation(set).map_err(|detail| {
            ProtocolError::Invalid(format!("the manual edits of {name} {detail}"))
        })?;
        self.scene.set_curation(id, curation);
        Ok(())
    }

    fn apply_track(&mut self, id: ObjectSetId, track: Option<crate::TrackSpec>) {
        let Some(track) = track else {
            return;
        };
        let Some(kind) = self.scene.objects.get(id).map(|set| set.kind()) else {
            return;
        };
        if !kind.trackable() {
            return;
        }
        let params = track.params();
        self.scene.set_track_style(id, params, track.thickness);
        if let Some(set) = self.scene.objects.get_mut(id) {
            set.set_track_visible(track.visible);
        }
    }
}

fn criteria(
    group: &str,
    filters: &[FilterSpec],
    lasso: Option<&LassoSpec>,
) -> Result<Criteria, ProtocolError> {
    let group = Group::parse(group).ok_or_else(|| {
        ProtocolError::Invalid("a derived object set filters an unknown grouping".to_string())
    })?;
    Ok(Criteria::new(
        group,
        filters
            .iter()
            .map(|filter| match &filter.categories {
                Some(codes) => FilterRange::categories(&filter.column, codes.iter().copied()),
                None => FilterRange::new(
                    &filter.column,
                    filter.minimum.expect("a checked filter names a minimum"),
                    filter.maximum.expect("a checked filter names a maximum"),
                ),
            })
            .collect(),
        lasso.and_then(|lasso| LassoPath::new(&lasso.x, &lasso.y, lasso.points.clone())),
    ))
}

fn channel(names: &[String], name: &str) -> Result<usize, ProtocolError> {
    let matches = names
        .iter()
        .enumerate()
        .filter(|(_, candidate)| candidate.as_str() == name)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [] => Err(ProtocolError::Invalid(format!(
            "the protocol names the channel {name}, which the dataset does not have"
        ))),
        [index] => Ok(*index),
        _ => Err(ProtocolError::Invalid(format!(
            "the dataset names more than one channel {name}"
        ))),
    }
}

fn object_coloring(
    spec: &ColorSpec,
    scene: &Scene,
    id: ObjectSetId,
    keys: &[String],
) -> Result<Coloring<ObjectColor>, ProtocolError> {
    let mut coloring = Coloring::new();
    coloring.set_palette(spec.palette());
    coloring.set_reversed(spec.reversed);
    if let Some([low, high]) = spec.range {
        coloring.set_manual(Some((low, high)));
    }
    if spec.external {
        let set = scene
            .objects
            .get(id)
            .ok_or_else(|| ProtocolError::Invalid("the staged object set exists".to_string()))?;
        let key = spec
            .key
            .as_deref()
            .expect("a checked color names an external column");
        let index = set
            .external_columns()
            .iter()
            .position(|column| column.key() == key && column.is_categorical())
            .ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "the set {} carries no categorical external column {key}",
                    set.name()
                ))
            })?;
        coloring.set_metric(Some(ObjectColor::External(index as u32)));
        return Ok(coloring);
    }
    if let Some(pair) = &spec.pair {
        let names = scene
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>();
        let metric = spec.coloc_metric().ok_or_else(|| {
            ProtocolError::Invalid("an object colocalization color names a measurement".to_string())
        })?;
        coloring.set_metric(Some(ObjectColor::Coloc {
            pair: ColocPair::new(channel(&names, &pair.a)?, channel(&names, &pair.b)?),
            metric,
        }));
        return Ok(coloring);
    }
    let metric = if spec.child {
        let target = spec
            .target
            .as_deref()
            .expect("a checked color names a child set");
        let child = scene
            .objects
            .iter()
            .find(|set| set.key().as_str() == target)
            .ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "the color names the child set {target}, which is not an object set of the scene"
                ))
            })?;
        let key = spec
            .key
            .as_deref()
            .expect("a checked color names a child measurement");
        let field = ChildField::parse(key, spec.aggregate.as_deref(), keys)
            .filter(|field| child.child_fields().contains(field))
            .ok_or_else(|| {
                ProtocolError::Invalid(format!(
                    "the set {} has no child measurement {key}",
                    child.name()
                ))
            })?;
        if child.relation(id, 0).is_none() {
            return Err(ProtocolError::Invalid(format!(
                "the child set {} does not relate to the colored set",
                child.name()
            )));
        }
        ObjectColor::Child {
            target: child.id(),
            field,
        }
    } else {
        match (&spec.key, &spec.target) {
            (Some(key), _) if key == crate::spec::IDENTITY_KEY => ObjectColor::Identity,
            (Some(key), _)
                if key == grana_measure::CLASS_KEY || key == grana_measure::PROBABILITY_KEY =>
            {
                let set = scene.objects.get(id).expect("the staged object set exists");
                if set.classifier().is_none() {
                    return Err(ProtocolError::Invalid(format!(
                        "the color names a classifier metric of {}, which does not classify",
                        set.name()
                    )));
                }
                if key == grana_measure::CLASS_KEY {
                    ObjectColor::ClassifierClass
                } else {
                    ObjectColor::ClassifierProbability
                }
            }
            (Some(key), _) => {
                let set = scene.objects.get(id).expect("the staged object set exists");
                if let Some(index) = set
                    .formula_columns()
                    .iter()
                    .position(|column| column.key() == key)
                {
                    ObjectColor::Formula(index as u32)
                } else {
                    let measurement = set
                        .colorable_measurements()
                        .into_iter()
                        .find(|measurement| measurement.key(keys) == *key)
                        .ok_or_else(|| {
                            ProtocolError::Invalid(format!(
                                "the set {} has no colorable measurement {key}",
                                set.name()
                            ))
                        })?;
                    ObjectColor::Measurement(measurement)
                }
            }
            (_, Some(target)) => {
                let target = scene
                    .objects
                    .iter()
                    .find(|set| set.key().as_str() == target)
                    .map(|set| set.id())
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "the color names the relation target {target}, which is not an object set of the scene"
                        ))
                    })?;
                ObjectColor::Relation {
                    target,
                    field: spec
                        .field()
                        .expect("a checked color names a relation field"),
                    shift: spec.shift,
                }
            }
            _ => unreachable!("a checked color names one measurement or relation"),
        }
    };
    coloring.set_metric(Some(metric));
    Ok(coloring)
}

fn track_coloring(spec: &ColorSpec, scene: &Scene) -> Result<Coloring<TrackColor>, ProtocolError> {
    if spec.external {
        return Err(ProtocolError::Invalid(
            "the tracks are colored by an external column".to_string(),
        ));
    }
    let mut coloring = Coloring::new();
    coloring.set_palette(spec.palette());
    coloring.set_reversed(spec.reversed);
    if let Some([low, high]) = spec.range {
        coloring.set_manual(Some((low, high)));
    }
    let metric = match (&spec.key, &spec.target) {
        (Some(key), None) => {
            let measurement = TrackMeasurement::ALL
                .into_iter()
                .filter(|measurement| measurement.colorable())
                .find(|measurement| measurement.column().key() == key.as_str())
                .ok_or_else(|| {
                    ProtocolError::Invalid(format!(
                        "the tracks have no colorable measurement {key}"
                    ))
                })?;
            TrackColor::Measurement(measurement)
        }
        (None, Some(target)) => {
            let target = scene
                .objects
                .iter()
                .find(|set| set.key().as_str() == target)
                .map(|set| set.id())
                .ok_or_else(|| {
                    ProtocolError::Invalid(format!(
                        "the color names the relation target {target}, which is not an object set of the scene"
                    ))
                })?;
            TrackColor::Relation {
                target,
                field: spec
                    .field()
                    .expect("a checked color names a relation field"),
                aggregate: spec.aggregate().unwrap_or(grana_measure::Aggregate::MEAN),
                shift: spec.shift,
            }
        }
        _ => unreachable!("a checked color names one measurement or relation"),
    };
    coloring.set_metric(Some(metric));
    Ok(coloring)
}

fn ordered_steps(steps: Vec<Step>, scene: &Scene) -> Result<Vec<Step>, ProtocolError> {
    let count = steps.len();
    let drifts = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| matches!(step, Step::Drift { .. }))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let registration = steps
        .iter()
        .position(|step| matches!(step, Step::Register { .. }));
    let mut ready = HashMap::<ObjectSetId, usize>::new();
    let mut base = HashMap::<ObjectSetId, usize>::new();
    for (index, step) in steps.iter().enumerate() {
        let Some(set) = step.installs() else {
            continue;
        };
        ready.insert(set, index);
        if !matches!(step, Step::Merge { .. }) {
            base.insert(set, index);
        }
    }
    let mut dependencies = vec![Vec::new(); count];
    let mut merges = HashMap::<ObjectSetId, usize>::new();
    for (index, step) in steps.iter().enumerate() {
        match step {
            Step::Drift { .. } | Step::Register { .. } => {}
            Step::Import { .. } => {
                dependencies[index].extend(drifts.iter().copied());
                dependencies[index].extend(registration);
            }
            Step::Detect {
                set, mask, filter, ..
            } => {
                dependencies[index].extend(drifts.iter().copied());
                dependencies[index].extend(registration);
                if let Some(mask) = mask {
                    dependencies[index].push(settled(&ready, *mask)?);
                }
                if let (Some(mask), Some(filter)) = (mask, filter) {
                    dependencies[index].push(filter_relation(&steps, *mask, *filter)?);
                }
                if let Some(seed) = scene.seed_source(*set) {
                    dependencies[index].push(settled(&ready, seed)?);
                }
            }
            Step::Filter {
                source, criteria, ..
            } => {
                dependencies[index].push(settled(&ready, *source)?);
                let keys = criteria_keys(criteria);
                for (relation, step) in steps.iter().enumerate() {
                    let Step::Relation {
                        source: related,
                        key,
                        ..
                    } = step
                    else {
                        continue;
                    };
                    if related != source {
                        continue;
                    }
                    if relation_keys(key)
                        .iter()
                        .any(|candidate| keys.contains(candidate))
                    {
                        dependencies[index].push(relation);
                    }
                }
            }
            Step::Copy { source, .. } | Step::Transform { source, .. } => {
                dependencies[index].push(settled(&ready, *source)?)
            }
            Step::Boolean { left, right, .. } => {
                dependencies[index].push(settled(&ready, *left)?);
                dependencies[index].push(settled(&ready, *right)?);
            }
            Step::Localize { set, .. } => dependencies[index].push(settled(&ready, *set)?),
            Step::Edit { source, .. } => {
                if let Some(produced) = ready.get(source) {
                    dependencies[index].push(*produced);
                } else if scene.objects.get(*source).is_none() {
                    return Err(unproduced(*source));
                }
            }
            Step::Merge { set, part } => {
                dependencies[index].push(settled(&ready, *part)?);
                match merges.insert(*set, index) {
                    Some(previous) => dependencies[index].push(previous),
                    None => {
                        dependencies[index].push(*base.get(set).ok_or_else(|| unproduced(*set))?)
                    }
                }
            }
            Step::Relation { source, target, .. } => {
                dependencies[index].push(settled(&ready, *source)?);
                dependencies[index].push(settled(&ready, *target)?);
            }
            Step::ObjectColoc { set, .. } => {
                dependencies[index].extend(drifts.iter().copied());
                dependencies[index].extend(registration);
                dependencies[index].push(settled(&ready, *set)?);
            }
            Step::Labels { set } => {
                dependencies[index].push(settled(&ready, *set)?);
            }
            Step::Coloc { mask, filter, .. } => {
                dependencies[index].extend(drifts.iter().copied());
                dependencies[index].extend(registration);
                if let Some(mask) = mask {
                    dependencies[index].push(settled(&ready, *mask)?);
                }
                if let (Some(mask), Some(filter)) = (mask, filter) {
                    dependencies[index].push(filter_relation(&steps, *mask, *filter)?);
                }
            }
            Step::Present => dependencies[index].extend(0..index),
        }
    }
    let mut emitted = vec![false; count];
    let mut ordered = Vec::with_capacity(count);
    while ordered.len() < count {
        let Some(next) = (0..count).find(|index| {
            !emitted[*index]
                && dependencies[*index]
                    .iter()
                    .all(|dependency| emitted[*dependency])
        }) else {
            return Err(ProtocolError::Invalid(
                "the protocol relates object sets that wait for the relation itself".to_string(),
            ));
        };
        emitted[next] = true;
        ordered.push(steps[next].clone());
    }
    Ok(ordered)
}

fn criteria_keys(criteria: &Criteria) -> Vec<String> {
    let mut keys = criteria
        .filters()
        .iter()
        .map(|filter| filter.key().to_string())
        .collect::<Vec<_>>();
    if let Some(lasso) = criteria.lasso() {
        keys.push(lasso.x().to_string());
        keys.push(lasso.y().to_string());
    }
    keys
}

fn settled(ready: &HashMap<ObjectSetId, usize>, set: ObjectSetId) -> Result<usize, ProtocolError> {
    ready.get(&set).copied().ok_or_else(|| unproduced(set))
}

fn filter_relation(
    steps: &[Step],
    mask: ObjectSetId,
    filter: MaskFilter,
) -> Result<usize, ProtocolError> {
    steps
        .iter()
        .position(|step| {
            matches!(
                step,
                Step::Relation { source, target, shift, .. }
                    if *source == mask && *target == filter.target() && *shift == filter.shift()
            )
        })
        .ok_or_else(|| {
            ProtocolError::Invalid(
                "the analysis mask filters its objects by a relation the protocol does not measure"
                    .to_string(),
            )
        })
}

fn unproduced(set: ObjectSetId) -> ProtocolError {
    ProtocolError::Invalid(format!(
        "the object set {} has no step that produces it",
        set.raw()
    ))
}
