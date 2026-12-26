mod capture;
mod check;
mod derived;
mod diff;
mod origin;
mod plugins;
mod present;
mod scale;
mod schema;
mod spec;
mod stage;
mod step;
mod template;
mod workflow;

use std::path::Path;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::Digest;
use thiserror::Error;

pub use diff::ProtocolChange;
pub use origin::{AlgorithmSpec, ExpectedSpec, OriginSpec};
pub use scale::estimate_diameter;
pub use template::ProtocolPreset;

pub use spec::{
    AnchorSpec, AnimationSpec, AnnotationSpec, BackgroundSpec, BleachSpec, BooleanOperator,
    BooleanSpec, CameraSpec, ChannelSpec, ClassifierCorrectionSpec, ClassifierSpec, ColocPairSpec,
    ColocSettingsSpec, ColocSpec, ColocThresholdSpec, ColorSpec, CompositionSpec, CurationSpec,
    DerivedSpec, DistanceBinSpec, DistanceProfileSpec, DistanceSpec, DistanceStatSpec, DriftSpec,
    EditSpec, EnhanceKind, EnhanceSpec, ExportSpec, ExternalColumnSpec, FilamentEditSpec,
    FilterSpec, FormulaSpec, GroupSpec, HiddenSpec, KeySpec, KymographFrameSpec, KymographSpec,
    LassoSpec, LatticeSpec, LinearSpec, MaskEditSpec, MaskFilterSpec, MaskSpec, MaterialSpec,
    MeasureSpec, MeasuredSpec, MedianSpec, MoleculesSpec, MorphAxisSpec, MorphProfileSpec,
    MorphSampleSpec, MorphologyKind, MorphologySpec, NamedViewSpec, NodeSpec, OverrideParts,
    OverrideSpec, PairSpec, PartSpec, PixelClassifierSpec, PixelModelSpec, PixelOutputSpec,
    PixelStrokeSpec, PluginSpec, PolaritySpec, PresentationSpec, ProfileSampleSpec, ProfileSpec,
    ProjectionSpec, RatioSpec, RegionSpec, RegistrationSpec, RelationSpec, RemovalSpec, RenderSpec,
    ResolvedMeasure, RestoreSpec, RuleSpec, SetOperator, SetSpec, ShadingSpec, SliceSpec,
    SmoothSpec, SnapshotSpec, SortSpec, SourceSpec, SpineEditSpec, SpotEditSpec, StainKind,
    StainSpec, StitchSpec, StopSpec, SurfaceEditSpec, TermSpec, ThresholdSpec, TimelineSpec,
    TrackExportSpec, TrackSpec, TransferSpec, ViewSpec, WarpSpec, WindowSpec,
};
pub use stage::Staged;
pub use step::Step;
pub use workflow::{WorkflowKind, WorkflowParameter, WorkflowStep};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Protocol {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<OriginSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stitch: Option<StitchSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    region: Option<RegionSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    render: Option<RenderSpec>,
    #[serde(default, skip_serializing_if = "spec::is_false")]
    time_pages: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    channels: Vec<ChannelSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    derived: Vec<DerivedSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    drifts: Vec<DriftSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registration: Option<RegistrationSpec>,
    #[serde(default, skip_serializing_if = "spec::is_f32_zero")]
    mask_radius: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mask_filter: Option<MaskFilterSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    annotations: Vec<AnnotationSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    profiles: Vec<MorphProfileSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    distance_profiles: Vec<DistanceProfileSpec>,
    sets: Vec<SetSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    relations: Vec<RelationSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    coloc: Option<ColocSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    composition: Option<CompositionSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    label_images: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    view: Option<ViewSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    animations: Vec<AnimationSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected_animation: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    views: Vec<NamedViewSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snapshot: Option<SnapshotSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "serde_json::Value")]
    figure: Option<grana_figure::Figure>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    overrides: Vec<OverrideSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    disabled: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProtocolDigest([u8; 32]);

impl std::fmt::Display for ProtocolDigest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for byte in &self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl std::fmt::LowerHex for ProtocolDigest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, formatter)
    }
}

impl Serialize for ProtocolDigest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for ProtocolDigest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Digests;

        impl serde::de::Visitor<'_> for Digests {
            type Value = ProtocolDigest;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a sha-256 hex digest")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
                let invalid = || E::custom("a protocol digest is 64 hex digits");
                if text.len() != 64 {
                    return Err(invalid());
                }
                let mut bytes = [0u8; 32];
                for (slot, pair) in text.as_bytes().as_chunks::<2>().0.iter().enumerate() {
                    let digits = std::str::from_utf8(pair).map_err(|_| invalid())?;
                    bytes[slot] = u8::from_str_radix(digits, 16).map_err(|_| invalid())?;
                }
                Ok(ProtocolDigest(bytes))
            }
        }

        deserializer.deserialize_str(Digests)
    }
}

fn collect_source_channels(source: &SourceSpec, names: &mut Vec<String>) {
    match source {
        SourceSpec::Spots { channel, .. }
        | SourceSpec::Surfaces { channel, .. }
        | SourceSpec::Filaments { channel, .. }
        | SourceSpec::Cells { channel, .. }
        | SourceSpec::Segments { channel, .. }
        | SourceSpec::Localizations { channel, .. }
        | SourceSpec::FrameLocalizations { channel, .. }
        | SourceSpec::Empty { channel, .. } => names.push(channel.clone()),
        SourceSpec::Merged { parts } => {
            for part in parts {
                collect_source_channels(&part.source, names);
            }
        }
        SourceSpec::Labels { .. }
        | SourceSpec::External { .. }
        | SourceSpec::Filtered { .. }
        | SourceSpec::Copy { .. }
        | SourceSpec::Edited { .. }
        | SourceSpec::FilamentEdited { .. }
        | SourceSpec::Spines { .. }
        | SourceSpec::SpotEdited { .. }
        | SourceSpec::Masked { .. }
        | SourceSpec::Transformed { .. }
        | SourceSpec::Boolean { .. } => {}
    }
}

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("the protocol is not valid toml: {0}")]
    Toml(String),
    #[error("the protocol is not valid: {0}")]
    Invalid(String),
    #[error("failed to read the protocol at {path}: {detail}")]
    Read { path: String, detail: String },
    #[error("failed to write the protocol at {path}: {detail}")]
    Write { path: String, detail: String },
}

impl Protocol {
    pub const FILE: &'static str = "protocol.toml";

    pub const EXTENSION: &'static str = "toml";

    pub const MEDIA_TYPE: &'static str = "application/toml";

    pub fn origin(&self) -> Option<&OriginSpec> {
        self.origin.as_ref()
    }

    pub fn stitch(&self) -> Option<&StitchSpec> {
        self.stitch.as_ref()
    }

    pub fn region(&self) -> Option<RegionSpec> {
        self.region
    }

    pub fn render(&self) -> Option<RenderSpec> {
        self.render
    }

    pub fn time_pages(&self) -> bool {
        self.time_pages
    }

    pub fn with_time_pages(mut self, time_pages: bool) -> Self {
        self.time_pages = time_pages;
        self
    }

    pub fn channels(&self) -> &[ChannelSpec] {
        &self.channels
    }

    pub fn derived(&self) -> &[DerivedSpec] {
        &self.derived
    }

    pub fn drifts(&self) -> &[DriftSpec] {
        &self.drifts
    }

    pub fn registration(&self) -> Option<&RegistrationSpec> {
        self.registration.as_ref()
    }

    pub fn mask_radius(&self) -> f32 {
        self.mask_radius
    }

    pub fn mask_filter(&self) -> Option<&MaskFilterSpec> {
        self.mask_filter.as_ref()
    }

    pub fn annotations(&self) -> &[AnnotationSpec] {
        &self.annotations
    }

    pub fn profiles(&self) -> &[MorphProfileSpec] {
        &self.profiles
    }

    pub fn distance_profiles(&self) -> &[DistanceProfileSpec] {
        &self.distance_profiles
    }

    pub fn sets(&self) -> &[SetSpec] {
        &self.sets
    }

    pub fn name_of(&self, key: &str) -> Option<&str> {
        self.sets
            .iter()
            .find(|set| set.key == key)
            .map(|set| set.name.as_str())
    }

    pub fn relations(&self) -> &[RelationSpec] {
        &self.relations
    }

    pub fn coloc(&self) -> Option<&ColocSpec> {
        self.coloc.as_ref()
    }

    pub fn composition(&self) -> Option<&CompositionSpec> {
        self.composition.as_ref()
    }

    pub fn label_images(&self) -> &[String] {
        &self.label_images
    }

    pub fn needed_channels(&self) -> Option<Vec<String>> {
        if self.channels.is_empty() || self.channels.iter().any(|spec| spec.equalized) {
            return None;
        }
        if !self.derived.is_empty()
            || !self.drifts.is_empty()
            || self.registration.is_some()
            || self.mask_filter.is_some()
            || !self.annotations.is_empty()
            || !self.profiles.is_empty()
            || !self.distance_profiles.is_empty()
            || !self.relations.is_empty()
            || self.coloc.is_some()
            || self.composition.is_some()
            || !self.views.is_empty()
            || !self.animations.is_empty()
            || self.snapshot.is_some()
            || self.figure.is_some()
            || !self.overrides.is_empty()
            || !self.disabled.is_empty()
            || self.stitch.is_some()
            || self.origin.is_some()
        {
            return None;
        }
        let mut names = Vec::new();
        for set in &self.sets {
            if set.object_coloc.is_some() {
                return None;
            }
            collect_source_channels(&set.source, &mut names);
        }
        if names.is_empty() {
            return None;
        }
        names.sort();
        names.dedup();
        Some(names)
    }

    pub fn view(&self) -> Option<&ViewSpec> {
        self.view.as_ref()
    }

    pub fn animations(&self) -> &[AnimationSpec] {
        &self.animations
    }

    pub fn selected_animation(&self) -> Option<&str> {
        self.selected_animation.as_deref()
    }

    pub fn for_animation(&self, name: &str) -> Result<Self, ProtocolError> {
        if !self.animations.iter().any(|entry| entry.name == name) {
            return Err(ProtocolError::Invalid(format!(
                "the protocol holds no animation named {name}"
            )));
        }
        let mut selected = self.clone();
        selected.selected_animation = Some(name.to_string());
        selected.checked()
    }

    pub fn animation_library(&self) -> Option<grana_scene::animation::Animations> {
        if self.animations.is_empty() {
            return None;
        }
        let entries = self
            .animations
            .iter()
            .map(|entry| (entry.name.clone(), entry.timeline()))
            .collect();
        let current = self
            .selected_animation
            .as_ref()
            .and_then(|name| self.animations.iter().position(|entry| entry.name == *name))
            .unwrap_or(0);
        Some(
            grana_scene::animation::Animations::from_parts(entries, current)
                .expect("a checked protocol holds a valid animation library"),
        )
    }

    pub fn selected_timeline(&self) -> Option<grana_scene::animation::Timeline> {
        if self.animations.is_empty() {
            return None;
        }
        let name = self.selected_animation.as_deref();
        name.and_then(|name| {
            self.animations
                .iter()
                .find(|entry| entry.name == name)
                .map(AnimationSpec::timeline)
        })
        .or_else(|| self.animations.first().map(AnimationSpec::timeline))
    }

    pub fn views(&self) -> &[NamedViewSpec] {
        &self.views
    }

    pub fn named_view(&self, name: &str) -> Option<&NamedViewSpec> {
        self.views.iter().find(|view| view.name == name)
    }

    pub fn snapshot(&self) -> Option<SnapshotSpec> {
        self.snapshot.clone()
    }

    pub fn figure(&self) -> Option<&grana_figure::Figure> {
        self.figure.as_ref()
    }

    pub fn with_figure(mut self, figure: grana_figure::Figure) -> Result<Self, ProtocolError> {
        self.figure = (!figure.is_empty()).then_some(figure);
        self.checked()
    }

    pub fn overrides(&self) -> &[OverrideSpec] {
        &self.overrides
    }

    pub fn without_overrides(mut self) -> Self {
        self.overrides.clear();
        self
    }

    pub fn without_batch(mut self) -> Self {
        self.stitch = None;
        self.composition = None;
        self.overrides.clear();
        self
    }

    pub fn variant(&self, set: &str, parameter: &str, value: f64) -> Result<Self, ProtocolError> {
        let mut variant = self.clone().without_overrides();
        let Some(found) = variant
            .sets
            .iter_mut()
            .find(|candidate| candidate.key == set)
        else {
            return Err(ProtocolError::Invalid(format!(
                "the protocol has no set named {set}"
            )));
        };
        found.source.set_sweep_parameter(parameter, value)?;
        variant.checked()
    }

    pub fn with_override(mut self, entry: OverrideSpec) -> Result<Self, ProtocolError> {
        self.overrides.push(entry);
        self.checked()
    }

    pub fn with_stitch(mut self, stitch: StitchSpec) -> Result<Self, ProtocolError> {
        self.stitch = Some(stitch);
        self.checked()
    }

    pub fn to_toml(&self) -> Result<String, ProtocolError> {
        self.clone().checked()?;
        toml::to_string_pretty(self).map_err(|error| ProtocolError::Toml(error.to_string()))
    }

    pub fn from_toml(text: &str) -> Result<Self, ProtocolError> {
        let protocol =
            toml::from_str::<Self>(text).map_err(|error| ProtocolError::Toml(error.to_string()))?;
        protocol.checked()
    }

    pub fn read(path: &Path) -> Result<Self, ProtocolError> {
        let text = std::fs::read_to_string(path).map_err(|error| ProtocolError::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        let protocol = Self::from_toml(&text)?;
        let base = path.parent().unwrap_or_else(|| Path::new(""));
        protocol.resolve_external_files(|file| {
            let candidate = Path::new(file);
            if candidate.is_absolute() {
                return Ok(file.to_string());
            }
            if candidate
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
            {
                return Err(ProtocolError::Invalid(format!(
                    "the protocol names the external file {file} outside its folder"
                )));
            }
            Ok(base.join(candidate).to_string_lossy().into_owned())
        })
    }

    pub fn external_files(&self) -> Vec<String> {
        let mut files = Vec::new();
        for set in &self.sets {
            collect_source_files(&set.source, &mut files);
        }
        for entry in &self.overrides {
            files.extend(entry.protocol().external_files());
        }
        files
    }

    pub fn with_external_files(
        self,
        mut rewrite: impl FnMut(&str) -> String,
    ) -> Result<Self, ProtocolError> {
        self.resolve_external_files_in(&mut |file| Ok(rewrite(file)))
    }

    fn resolve_external_files(
        self,
        rewrite: impl FnMut(&str) -> Result<String, ProtocolError>,
    ) -> Result<Self, ProtocolError> {
        let mut rewrite = rewrite;
        self.resolve_external_files_in(&mut rewrite)
    }

    fn resolve_external_files_in(
        mut self,
        rewrite: &mut dyn FnMut(&str) -> Result<String, ProtocolError>,
    ) -> Result<Self, ProtocolError> {
        for set in &mut self.sets {
            rewrite_source_files(&mut set.source, rewrite)?;
        }
        let mut overrides = std::mem::take(&mut self.overrides);
        for entry in &mut overrides {
            let inner = entry
                .protocol()
                .clone()
                .resolve_external_files_in(rewrite)?;
            entry.replace_protocol(inner);
        }
        self.overrides = overrides;
        self.checked()
    }

    pub fn with_snapshot_options(
        mut self,
        movies: bool,
        sequences: bool,
    ) -> Result<Self, ProtocolError> {
        let snapshot = self.snapshot.take().ok_or_else(|| {
            ProtocolError::Invalid("the protocol holds no snapshot to configure".to_string())
        })?;
        self.snapshot = Some(snapshot.with_movies(movies).with_sequences(sequences));
        self.checked()
    }

    pub fn write(&self, path: &Path) -> Result<(), ProtocolError> {
        grana_file::write(path, self.to_toml()?.as_bytes()).map_err(|error| ProtocolError::Write {
            path: path.display().to_string(),
            detail: error.to_string(),
        })
    }

    pub fn digest(&self) -> ProtocolDigest {
        let mut canonical = self
            .effective()
            .expect("a checked protocol has a valid effective form");
        for set in &mut canonical.sets {
            set.name = set.key.clone();
        }
        let text = toml::to_string(&canonical).expect("a protocol always serializes");
        ProtocolDigest(sha2::Sha256::digest(text.as_bytes()).into())
    }

    pub fn disabled(&self) -> &[String] {
        &self.disabled
    }

    pub fn summary(&self) -> String {
        let sets = self
            .sets
            .iter()
            .map(|set| {
                let mut text = match (&set.source, self.channel_of(&set.key)) {
                    (SourceSpec::Labels { label }, _) => {
                        format!("{} from the label image {label}", set.name)
                    }
                    (SourceSpec::External { file }, _) => {
                        format!("{} from the object file {file}", set.name)
                    }
                    (SourceSpec::Localizations {
                        file,
                        molecules,
                        channel,
                    }, _) => {
                        let clustered = if molecules.clustered {
                            " clustered"
                        } else {
                            ""
                        };
                        format!(
                            "{} from the localization table {file} on {channel}{clustered} at {:.0} nm/px",
                            set.name, molecules.pixel
                        )
                    }
                    (SourceSpec::FrameLocalizations {
                        molecules,
                        channel,
                        ..
                    }, _) => {
                        let clustered = if molecules.clustered {
                            " clustered"
                        } else {
                            ""
                        };
                        format!(
                            "{} from the image frames of {channel}{clustered} at {:.0} nm/px",
                            set.name, molecules.pixel
                        )
                    }
                    (_, Some(channel)) => format!("{} on {channel}", set.name),
                    (_, None) => format!("{} on an unknown channel", set.name),
                };
                match &set.source {
                    SourceSpec::Filtered { source, .. } => {
                        text = format!("{text} · filtered from {source}");
                    }
                    SourceSpec::Copy { source } => {
                        text = format!("{text} · copy of {source}");
                    }
                    SourceSpec::Edited { source, edits } => {
                        text = format!("{text} · {} surface edits of {source}", edits.len());
                    }
                    SourceSpec::FilamentEdited { source, edits } => {
                        text = format!("{text} · {} filament edits of {source}", edits.len());
                    }
                    SourceSpec::Spines { source, edits } => {
                        text = format!("{text} · spines from {source} · {} edits", edits.len());
                    }
                    SourceSpec::SpotEdited { source, edits } => {
                        text = format!("{text} · {} spot edits of {source}", edits.len());
                    }
                    SourceSpec::Masked { source, edits } => {
                        text = format!("{text} · {} mask strokes of {source}", edits.len());
                    }
                    SourceSpec::Transformed { source, plugin, .. } => {
                        text = format!("{text} · transformed by {plugin} from {source}");
                    }
                    SourceSpec::Merged { parts } => {
                        let names = parts
                            .iter()
                            .map(|part| part.name.as_str())
                            .collect::<Vec<_>>()
                            .join(" + ");
                        text = format!("{text} · merged from {names}");
                    }
                    SourceSpec::Boolean {
                        operator,
                        left,
                        right,
                    } => {
                        text = format!(
                            "{text} · {} {} and {right}",
                            operator.label(),
                            self.name_of(left).unwrap_or(left)
                        );
                    }
                    SourceSpec::Surfaces {
                        seed_source: Some(source),
                        ..
                    }
                    | SourceSpec::Segments {
                        seed_source: Some(source),
                        ..
                    }
                    | SourceSpec::Filaments {
                        seed_source: Some(source),
                        ..
                    } => {
                        text = format!("{text} · seeded from {source}");
                    }
                    SourceSpec::Cells { seed_source, .. } => {
                        text = format!("{text} · grown around {seed_source}");
                    }
                    SourceSpec::Spots { .. }
                    | SourceSpec::Surfaces { .. }
                    | SourceSpec::Segments { .. }
                    | SourceSpec::Filaments { .. }
                    | SourceSpec::Labels { .. }
                    | SourceSpec::External { .. }
                    | SourceSpec::Localizations { .. }
                    | SourceSpec::FrameLocalizations { .. }
                    | SourceSpec::Empty { .. } => {}
                }
                if let Some(measure) = &set.measure {
                    let group = measure.group();
                    if group != grana_measure::Group::Object {
                        text = format!("{text} ({})", group.key());
                    }
                    let filters = measure.filters.len();
                    if filters > 0 {
                        text = format!(
                            "{text} · {filters} filter{}",
                            if filters == 1 { "" } else { "s" }
                        );
                    }
                }
                if let Some(classifier) = &set.classifier {
                    text = format!(
                        "{text} · classifier on {} features",
                        classifier.features.len()
                    );
                }
                if let Some(pair) = &set.object_coloc {
                    text = format!("{text} · colocalizes {} with {}", pair.a, pair.b);
                }
                if let Some(mask) = &set.mask {
                    text = format!("{text} within {}", self.name_of(mask).unwrap_or(mask));
                }
                if let Some(curation) = &set.curation {
                    let removed = curation
                        .removed
                        .iter()
                        .map(|removal| removal.anchors.len())
                        .sum::<usize>();
                    if removed > 0 {
                        text = format!("{text} · {removed} removed by hand");
                    }
                    let hidden = curation
                        .hidden
                        .iter()
                        .map(|hidden| hidden.anchors.len())
                        .sum::<usize>();
                    if hidden > 0 {
                        text = format!("{text} · {hidden} hidden by hand");
                    }
                    if !curation.edits.is_empty() {
                        text = format!("{text} · {} track edits", curation.edits.len());
                    }
                }
                if !set.meshes.is_empty() {
                    let formats = set
                        .meshes
                        .iter()
                        .map(|format| format.extension())
                        .collect::<Vec<_>>()
                        .join(" and ");
                    text = format!("{text} · exports {formats}");
                }
                if set.spatial {
                    text = format!("{text} · exports SpatialData");
                }
                text
            })
            .collect::<Vec<_>>()
            .join(", ");
        let mut summary = match &self.region {
            Some(region) => {
                let size = region.size();
                format!("{sets} · region {:.1}×{:.1}×{:.1}", size.x, size.y, size.z)
            }
            None => sets,
        };
        for drift in &self.drifts {
            summary.push_str(&format!(
                " · aligned {} to frame {}",
                drift.channel, drift.reference
            ));
            if drift.lattice.is_some() {
                summary.push_str(" with deformation");
            }
        }
        if let Some(registration) = &self.registration {
            summary.push_str(&format!(
                " · registered {} channels on {}",
                registration.warps.len(),
                registration.reference
            ));
            if registration.lattice.is_some() {
                summary.push_str(" with deformation");
            }
        }
        if self.mask_radius > 0.0 {
            summary.push_str(&format!(" · mask grows {:.2}", self.mask_radius));
        }
        if let Some(filter) = &self.mask_filter {
            summary.push_str(&format!(
                " · mask keeps {} {}–{} of {}",
                filter.field,
                filter.minimum,
                filter.maximum,
                self.name_of(&filter.target).unwrap_or(&filter.target)
            ));
        }
        if !self.derived.is_empty() {
            summary.push_str(&format!(" · {} derived channels", self.derived.len()));
        }
        if !self.annotations.is_empty() {
            summary.push_str(&format!(" · {} annotations", self.annotations.len()));
        }
        for relation in &self.relations {
            summary.push_str(&format!(
                " · relates {} to {}",
                self.name_of(&relation.source).unwrap_or(&relation.source),
                match relation.shift {
                    0 => self
                        .name_of(&relation.target)
                        .unwrap_or(&relation.target)
                        .to_string(),
                    shift => format!(
                        "{} (t{shift:+})",
                        self.name_of(&relation.target).unwrap_or(&relation.target)
                    ),
                }
            ));
        }
        if let Some(coloc) = &self.coloc {
            let pairs = coloc
                .pairs
                .iter()
                .map(|pair| format!("{} with {}", pair.a, pair.b))
                .collect::<Vec<_>>()
                .join(", ");
            let mask = coloc.mask.as_ref().map_or_else(String::new, |mask| {
                format!(" within {}", self.name_of(mask).unwrap_or(mask))
            });
            summary.push_str(&format!(
                " · colocalizes {pairs}{mask} ({} permutations)",
                coloc.settings.permutations
            ));
        }
        if let Some(timeline) = self.view.as_ref().and_then(|view| view.timeline.as_ref()) {
            summary.push_str(&format!(
                " · {} fps over {:.1} s",
                timeline.fps, timeline.duration
            ));
        }
        if !self.animations.is_empty() {
            let names = self
                .animations
                .iter()
                .map(|animation| animation.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            summary.push_str(&format!(" · animations {names}"));
            if let Some(selected) = &self.selected_animation {
                summary.push_str(&format!(" on {selected}"));
            }
        }
        if !self.views.is_empty() {
            let names = self
                .views
                .iter()
                .map(|view| view.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            summary.push_str(&format!(" · views {names}"));
        }
        if let Some(figure) = self.figure.as_ref() {
            summary.push_str(&format!(" · figure with {} panels", figure.panels.len()));
        }
        if let Some(snapshot) = self.snapshot.as_ref() {
            summary.push_str(&format!(
                " · snapshot {}×{}",
                snapshot.width, snapshot.height
            ));
            if !snapshot.views.is_empty() {
                summary.push_str(&format!(" over {} views", snapshot.views.len()));
            }
            if snapshot.movies {
                summary.push_str(" and a movie");
            }
            if snapshot.sequences {
                summary.push_str(" and a sequence");
            }
        }
        if let Some(origin) = self.origin.as_ref() {
            summary.push_str(&format!(" · captured from {}", origin.software()));
        }
        if let Some(stitch) = self.stitch.as_ref() {
            let series = match stitch.series {
                0 => String::new(),
                series => format!(" series {series}"),
            };
            summary.push_str(&format!(
                " · stitches {}×{} tiles{} on {}",
                stitch.rows, stitch.columns, series, stitch.channel
            ));
        }
        if let Some(composition) = self.composition.as_ref() {
            let names = composition
                .sets()
                .iter()
                .map(|key| self.name_of(key).unwrap_or(key))
                .collect::<Vec<_>>()
                .join(" + ");
            summary.push_str(&format!(" · composes {names}"));
        }
        if !self.overrides.is_empty() {
            let selector = |entry: &OverrideSpec| {
                let mut parts = Vec::new();
                if let Some(group) = entry.group() {
                    parts.push(format!("group {group}"));
                }
                if let Some(name) = entry.scene_name() {
                    parts.push(format!("scene {name}"));
                }
                if let Some(scene) = entry.scene() {
                    parts.push(format!("scene {scene}"));
                }
                if let Some(row) = entry.well_row() {
                    parts.push(format!("row {row}"));
                }
                if let Some(column) = entry.well_column() {
                    parts.push(format!("column {column}"));
                }
                if let Some(field) = entry.well_field() {
                    parts.push(format!("field {field}"));
                }
                if let Some(plate) = entry.plate() {
                    parts.push(format!("plate {plate}"));
                }
                parts.join(" ")
            };
            let selectors = self
                .overrides
                .iter()
                .map(selector)
                .collect::<Vec<_>>()
                .join(", ");
            let held = self.overrides.len();
            summary.push_str(&format!(
                " · {held} dataset override{} for {selectors}",
                if held == 1 { "" } else { "s" }
            ));
        }
        summary
    }
}

fn collect_source_files(source: &SourceSpec, files: &mut Vec<String>) {
    match source {
        SourceSpec::External { file } | SourceSpec::Localizations { file, .. } => {
            files.push(file.clone())
        }
        SourceSpec::Merged { parts } => {
            for part in parts {
                collect_source_files(&part.source, files);
            }
        }
        SourceSpec::Spots { .. }
        | SourceSpec::Surfaces { .. }
        | SourceSpec::Filaments { .. }
        | SourceSpec::Cells { .. }
        | SourceSpec::Segments { .. }
        | SourceSpec::Labels { .. }
        | SourceSpec::FrameLocalizations { .. }
        | SourceSpec::Empty { .. }
        | SourceSpec::Filtered { .. }
        | SourceSpec::Copy { .. }
        | SourceSpec::Edited { .. }
        | SourceSpec::FilamentEdited { .. }
        | SourceSpec::SpotEdited { .. }
        | SourceSpec::Spines { .. }
        | SourceSpec::Masked { .. }
        | SourceSpec::Transformed { .. }
        | SourceSpec::Boolean { .. } => {}
    }
}

fn rewrite_source_files(
    source: &mut SourceSpec,
    rewrite: &mut dyn FnMut(&str) -> Result<String, ProtocolError>,
) -> Result<(), ProtocolError> {
    match source {
        SourceSpec::External { file } | SourceSpec::Localizations { file, .. } => {
            *file = rewrite(file)?;
        }
        SourceSpec::Merged { parts } => {
            for part in parts {
                rewrite_source_files(&mut part.source, rewrite)?;
            }
        }
        SourceSpec::Spots { .. }
        | SourceSpec::Surfaces { .. }
        | SourceSpec::Filaments { .. }
        | SourceSpec::Cells { .. }
        | SourceSpec::Segments { .. }
        | SourceSpec::Labels { .. }
        | SourceSpec::FrameLocalizations { .. }
        | SourceSpec::Empty { .. }
        | SourceSpec::Filtered { .. }
        | SourceSpec::Copy { .. }
        | SourceSpec::Edited { .. }
        | SourceSpec::FilamentEdited { .. }
        | SourceSpec::SpotEdited { .. }
        | SourceSpec::Spines { .. }
        | SourceSpec::Masked { .. }
        | SourceSpec::Transformed { .. }
        | SourceSpec::Boolean { .. } => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_core::{
        Calibration, ChannelInfo, Extent, Intensity, Level, Pyramid, Spacing, Statistics,
        VoxelFormat,
    };
    use grana_geometry::export::Format as MeshFormat;
    use grana_object::FilamentEdit;
    use grana_object::SurfaceSet;
    use grana_scene::animation::Animations;
    use grana_scene::{
        Dataset, MaskFilter, Measure, ObjectFrame, ObjectKind, RelationField, Scene,
    };

    #[test]
    fn cell_tracking_preset_seeds_surface_tracking() {
        let channel = ChannelInfo::new(
            "DAPI",
            [0.0, 0.0, 1.0],
            Statistics::of(Intensity::new(0.0, 255.0), 2),
            VoxelFormat::U8,
        );
        let protocol = Protocol::starter(
            &[channel],
            Level::new(Extent::new(16, 16, 1), Spacing::new(0.65, 0.65, 0.65)),
            1,
            ProtocolPreset::CellTracking,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(protocol.sets().len(), 2);
        assert_eq!(protocol.sets()[0].key, "seeds");
        assert_eq!(protocol.sets()[1].key, "cells");
        assert!(matches!(
            protocol.sets()[1].source,
            SourceSpec::Surfaces {
                seed_source: Some(ref source),
                ..
            } if source == "seeds"
        ));
        assert!(protocol.sets()[1].track.is_some());
        assert_eq!(protocol.sets()[1].track_exports, vec![TrackExportSpec::Ctc]);
    }

    #[test]
    fn cell_tracking_model_preset_segments_and_tracks_with_the_model() {
        let channel = ChannelInfo::new(
            "DAPI",
            [0.0, 0.0, 1.0],
            Statistics::of(Intensity::new(0.0, 255.0), 2),
            VoxelFormat::U8,
        );
        let protocol = Protocol::starter(
            &[channel],
            Level::new(Extent::new(16, 16, 1), Spacing::new(0.65, 0.65, 0.65)),
            1,
            ProtocolPreset::CellTrackingModel,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(protocol.sets().len(), 1);
        assert_eq!(protocol.sets()[0].key, "cells");
        assert!(matches!(
            protocol.sets()[0].source,
            SourceSpec::Segments { .. }
        ));
        assert!(protocol.sets()[0].track.is_some());
        assert_eq!(protocol.sets()[0].track_exports, vec![TrackExportSpec::Ctc]);
    }

    #[test]
    fn histology_preset_deconvolves_hematoxylin_and_rules_round_trip() {
        let channels = ["Red", "Green", "Blue"].map(|name| {
            ChannelInfo::new(
                name,
                [1.0, 1.0, 1.0],
                Statistics::of(Intensity::new(0.0, 255.0), 2),
                VoxelFormat::U8,
            )
        });
        let level = Level::new(Extent::new(16, 16, 1), Spacing::new(0.275, 0.275, 0.275));
        let mut protocol = Protocol::starter(
            &channels,
            level,
            1,
            ProtocolPreset::Histology,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(matches!(
            &protocol.derived()[0],
            DerivedSpec::Stain(stain)
                if stain.channels == ["Red", "Green", "Blue"]
                    && stain.stain == StainKind::Hematoxylin
        ));
        assert_eq!(protocol.channels().len(), 4);
        assert!(matches!(
            &protocol.sets()[0].source,
            SourceSpec::Surfaces { channel, polarity, .. }
                if channel == "Hematoxylin" && *polarity == PolaritySpec::Bright
        ));
        protocol.sets[0].formulas = vec![FormulaSpec {
            label: "Circularity".to_string(),
            key: "circularity".to_string(),
            expression: "4 * 3.14159 * area_um2 / max(perimeter_um * perimeter_um, 0.001)"
                .to_string(),
        }];
        protocol.sets[0].grouping = Some(GroupSpec::Rules {
            classes: vec![RuleSpec::new(
                "round",
                "and(circularity >= 0.85, area_um2 > 0)",
            )],
            fallback: Some("other".to_string()),
        });
        let text = protocol.to_toml().unwrap();
        let parsed = Protocol::from_toml(&text).unwrap();
        assert_eq!(parsed, protocol);
    }

    #[test]
    fn cells_preset_segments_with_the_model() {
        let channel = ChannelInfo::new(
            "DAPI",
            [0.0, 0.0, 1.0],
            Statistics::of(Intensity::new(0.0, 255.0), 2),
            VoxelFormat::U8,
        );
        let protocol = Protocol::starter(
            &[channel],
            Level::new(Extent::new(16, 16, 1), Spacing::new(0.65, 0.65, 0.65)),
            1,
            ProtocolPreset::Cells,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(protocol.sets().len(), 1);
        assert_eq!(protocol.sets()[0].key, "cells");
        assert!(matches!(
            protocol.sets()[0].source,
            SourceSpec::Segments {
                foreground: 0.5,
                density: 10.0,
                min_volume,
                ..
            } if min_volume > 0.0
        ));
    }

    #[test]
    fn drawn_filament_protocol_round_trips_and_stages() {
        let level = Level::new(Extent::new(16, 16, 4), Spacing::new(1.0, 1.0, 1.0));
        let channel = ChannelInfo::new(
            "Channel 1",
            [1.0, 0.0, 0.0],
            Statistics::of(Intensity::new(0.0, 1.0), 2),
            VoxelFormat::U8,
        );
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![channel],
            1,
            1.0,
            Calibration::Uncalibrated,
        );
        let dataset = Dataset::synthetic("synthetic", pyramid);
        let mut scene = Scene::new(dataset.clone());
        let source = scene.add_object(ObjectKind::Filaments, 0);
        let edit = FilamentEdit::draw(0, vec![[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]], 0.5).unwrap();
        scene
            .edited_filament_object(source, "edited", vec![edit])
            .unwrap()
            .unwrap();
        let animations = Animations::default();
        let protocol = Protocol::capture(
            &scene,
            &Measure::default(),
            None,
            &animations,
            Vec::new(),
            None,
            None,
        )
        .unwrap()
        .with_figure(grana_figure::Figure {
            title: "Plate".to_string(),
            columns: 1,
            panels: vec![
                grana_figure::Panel {
                    title: "Note".to_string(),
                    kind: grana_figure::PanelKind::Note {
                        text: "Measured at 10 um".to_string(),
                    },
                },
                grana_figure::Panel {
                    title: "Chart".to_string(),
                    kind: grana_figure::PanelKind::Comparison {
                        metric: Some("area".to_string()),
                        axis: grana_figure::Axis::Frames,
                        group: Some("control".to_string()),
                        key: None,
                    },
                },
            ],
            scale: grana_figure::Scale {
                enabled: true,
                length: Some(5.0),
            },
            legend: grana_figure::Legend { enabled: false },
        })
        .unwrap();
        let text = protocol.to_toml().unwrap();
        let parsed = Protocol::from_toml(&text).unwrap();
        assert_eq!(parsed, protocol);
        assert_eq!(parsed.figure().map(|figure| figure.panels.len()), Some(2));
        assert!(matches!(
            parsed.sets()[0].source(),
            SourceSpec::Empty { .. }
        ));
        assert!(matches!(
            parsed.sets()[1].source(),
            SourceSpec::FilamentEdited { .. }
        ));
        assert_eq!(
            parsed.kind_of(&parsed.sets()[0].key),
            Some(ObjectKind::Filaments)
        );
        let mut staged = Scene::new(dataset);
        let sets = parsed.stage(&mut staged).unwrap();
        assert_eq!(sets.len(), 2);
        let derived = staged.objects.get(sets.set(1)).unwrap();
        assert_eq!(derived.kind(), ObjectKind::Filaments);
        assert_eq!(derived.provenance().filament_editing().unwrap().1.len(), 1);
    }

    #[test]
    fn detection_mask_meshes_and_filter_round_trip() {
        let level = Level::new(Extent::new(16, 16, 4), Spacing::new(1.0, 1.0, 1.0));
        let channel = ChannelInfo::new(
            "Channel 1",
            [1.0, 0.0, 0.0],
            Statistics::of(Intensity::new(0.0, 1.0), 2),
            VoxelFormat::U8,
        );
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![channel],
            1,
            1.0,
            Calibration::Uncalibrated,
        );
        let dataset = Dataset::synthetic("synthetic", pyramid);
        let mut scene = Scene::new(dataset.clone());
        let mask = scene.add_object(ObjectKind::Surfaces, 0);
        let target = scene.add_object(ObjectKind::Surfaces, 0);
        let detected = scene.add_object(ObjectKind::Surfaces, 0);
        for set in [mask, target, detected] {
            scene
                .install(set, 0, ObjectFrame::Surfaces(SurfaceSet::empty(0, 1)))
                .unwrap();
        }
        assert!(scene.add_relation(mask, target, 0));
        scene.set_mask(Some(mask));
        assert!(scene.set_mask_filter(Some(MaskFilter::new(
            target,
            0,
            RelationField::Inside,
            0.0,
            1.0,
        ))));
        scene.set_detection_mask(detected, Some(mask));
        assert!(scene.set_object_spatialdata(detected, true));
        assert!(scene.set_object_meshes(detected, vec![MeshFormat::Obj, MeshFormat::Stl]));
        assert!(scene.set_object_track_exports(
            detected,
            vec![
                grana_scene::TrackExport::Geff,
                grana_scene::TrackExport::Ctc
            ]
        ));
        let key = |id| scene.objects.get(id).unwrap().key().as_str().to_string();
        let keys = [key(mask), key(target), key(detected)];
        let protocol = Protocol::capture(
            &scene,
            &Measure::default(),
            None,
            &Animations::default(),
            Vec::new(),
            None,
            None,
        )
        .unwrap();
        let parsed = Protocol::from_toml(&protocol.to_toml().unwrap()).unwrap();
        assert_eq!(parsed, protocol);
        let set = |key: &str| parsed.sets().iter().find(|set| set.key == key).unwrap();
        assert_eq!(set(&keys[0]).mask, None);
        assert_eq!(set(&keys[1]).mask, None);
        assert_eq!(set(&keys[2]).mask.as_deref(), Some(keys[0].as_str()));
        assert_eq!(set(&keys[2]).meshes, vec![MeshFormat::Obj, MeshFormat::Stl]);
        assert!(set(&keys[2]).spatial);
        assert!(!set(&keys[0]).spatial);
        assert_eq!(
            set(&keys[2]).track_exports,
            vec![TrackExportSpec::Geff, TrackExportSpec::Ctc]
        );
        let mut staged = Scene::new(dataset);
        let steps = parsed.stage(&mut staged).unwrap();
        let staged_set = staged.objects.get(target_of(&staged, &keys[2])).unwrap();
        assert!(staged_set.spatialdata());
        assert!(
            !staged
                .objects
                .get(target_of(&staged, &keys[0]))
                .unwrap()
                .spatialdata()
        );
        assert_eq!(staged_set.meshes(), &[MeshFormat::Obj, MeshFormat::Stl]);
        assert_eq!(
            staged_set.track_exports(),
            &[
                grana_scene::TrackExport::Geff,
                grana_scene::TrackExport::Ctc
            ]
        );
        assert!(steps.steps().iter().any(|step| matches!(
            step,
            Step::Detect {
                mask: Some(_),
                filter: Some(_),
                ..
            }
        )));
        let filtered = staged
            .mask_filter
            .expect("the staged scene keeps its filter");
        assert_eq!(filtered.target(), target_of(&staged, &keys[1]));
        let mut invalid = parsed.clone();
        let index = invalid
            .sets
            .iter()
            .position(|set| set.key == keys[2])
            .unwrap();
        invalid.sets[index].track_exports = vec![TrackExportSpec::TrackMate];
        assert!(invalid.to_toml().is_err());
    }

    #[test]
    fn kymograph_round_trips_through_protocol_and_staging() {
        let level = Level::new(Extent::new(16, 16, 4), Spacing::new(1.0, 1.0, 1.0));
        let channel = ChannelInfo::new(
            "Channel 1",
            [1.0, 0.0, 0.0],
            Statistics::of(Intensity::new(0.0, 1.0), 2),
            VoxelFormat::U8,
        );
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![channel],
            2,
            1.0,
            Calibration::Uncalibrated,
        );
        let dataset = Dataset::synthetic("synthetic", pyramid);
        let mut scene = Scene::new(dataset.clone());
        scene.add_object(ObjectKind::Spots, 0);
        let from = [-1.0, 0.0, 0.0];
        let to = [1.0, 0.0, 0.0];
        let id = scene.annotations.add_distance(from, to, None);
        let contexts = (0..2)
            .map(|time| grana_measure::profile::SampleContext::new(time, 0x1234 + u64::from(time)))
            .collect::<Vec<_>>();
        let frames = (0..2)
            .map(|time| {
                (0..2)
                    .map(|index| {
                        grana_measure::profile::Sample::new(
                            index as f32,
                            vec![time as f32 * 2.0 + index as f32 + 1.0],
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let kymograph = grana_measure::profile::Kymograph::try_new(
            grana_measure::profile::Line::new(from, to),
            1.0,
            vec!["Channel 1".to_string()],
            contexts,
            frames,
        )
        .unwrap();
        assert!(scene.annotations.set_kymograph(id, Some(kymograph.clone())));
        let protocol = Protocol::capture(
            &scene,
            &Measure::default(),
            None,
            &Animations::default(),
            Vec::new(),
            None,
            None,
        )
        .unwrap();
        let text = protocol.to_toml().unwrap();
        let parsed = Protocol::from_toml(&text).unwrap();
        assert_eq!(parsed, protocol);
        let mut staged = Scene::new(dataset);
        parsed.stage(&mut staged).unwrap();
        assert_eq!(
            staged.annotations.iter().next().unwrap().kymograph(),
            Some(&kymograph)
        );
    }

    #[test]
    fn distance_profile_round_trips_through_protocol_and_staging() {
        let level = Level::new(Extent::new(16, 16, 4), Spacing::new(1.0, 1.0, 1.0));
        let channel = ChannelInfo::new(
            "Channel 1",
            [1.0, 0.0, 0.0],
            Statistics::of(Intensity::new(0.0, 1.0), 2),
            VoxelFormat::U8,
        );
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![channel],
            1,
            1.0,
            Calibration::Uncalibrated,
        );
        let dataset = Dataset::synthetic("synthetic", pyramid);
        let mut scene = Scene::new(dataset.clone());
        let set = scene.add_object(ObjectKind::Spots, 0);
        let profile = grana_measure::profile::DistanceProfile::new(
            0.5,
            vec!["Channel 1".to_string()],
            vec![
                grana_measure::profile::DistanceBin::new(vec![
                    grana_measure::profile::DistanceStat::new(4, 0.75, 0.25),
                ]),
                grana_measure::profile::DistanceBin::new(vec![
                    grana_measure::profile::DistanceStat::new(2, 0.5, 0.1),
                ]),
            ],
            vec![grana_measure::profile::DistanceBin::new(vec![
                grana_measure::profile::DistanceStat::new(3, 0.2, 0.05),
            ])],
        );
        assert!(scene.install_distance_profile(set, profile.clone()));
        let protocol = Protocol::capture(
            &scene,
            &Measure::default(),
            None,
            &Animations::default(),
            Vec::new(),
            None,
            None,
        )
        .unwrap();
        let text = protocol.to_toml().unwrap();
        let parsed = Protocol::from_toml(&text).unwrap();
        assert_eq!(parsed, protocol);
        assert_eq!(parsed.distance_profiles().len(), 1);
        let mut staged = Scene::new(dataset);
        parsed.stage(&mut staged).unwrap();
        let staged_set = staged.objects.iter().next().unwrap().id();
        assert_eq!(staged.distance_profile(staged_set), Some(&profile));
    }

    #[test]
    fn classifier_corrections_and_pixel_output_round_trip_through_protocol_and_staging() {
        use std::sync::Arc;

        use grana_object::{IntensityTable, Spot, SpotSet};
        let level = Level::new(Extent::new(16, 16, 4), Spacing::new(1.0, 1.0, 1.0));
        let channel = ChannelInfo::new(
            "Channel 1",
            [1.0, 0.0, 0.0],
            Statistics::of(Intensity::new(0.0, 1.0), 2),
            VoxelFormat::U8,
        );
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![channel],
            1,
            1.0,
            Calibration::Uncalibrated,
        );
        let dataset = Dataset::synthetic("synthetic", pyramid);
        let mut scene = Scene::new(dataset.clone());
        let set = scene.add_object(ObjectKind::Spots, 0);
        let ids = scene.objects.get(set).unwrap().id_source().commit(2);
        let frame = ObjectFrame::Spots(Arc::new(SpotSet::new(
            0,
            ids.clone(),
            vec![
                Spot::new([0.0, 0.0, 0.0], 0.5, 10.0),
                Spot::new([1.0, 0.0, 0.0], 0.5, 11.0),
            ],
            IntensityTable::new(1, vec![None; 2]),
        )));
        scene.install(set, 0, frame).unwrap();
        let object_correction = ids.get(0).unwrap();
        let classifier = grana_measure::Classifier::restore(grana_measure::ClassifierState {
            features: vec!["csv_score".to_string()],
            classes: vec!["A".to_string(), "B".to_string()],
            mean: vec![0.0],
            scale: vec![1.0],
            weights: vec![vec![1.0], vec![0.0]],
            bias: vec![0.0, 0.0],
            counts: vec![2, 2],
            accuracy: 1.0,
            corrections: vec![(object_correction, 1)],
        })
        .unwrap();
        scene.install_classifier(set, classifier);
        let stroke = grana_scene::PixelStroke::new(
            0,
            grana_scene::PixelStrokeClass::FOREGROUND,
            0.5,
            vec![[0.0, 0.0, 0.0]],
        )
        .unwrap();
        let correction = grana_scene::PixelStroke::corrected(
            0,
            grana_scene::PixelStrokeClass::BACKGROUND,
            0.5,
            vec![[1.0, 1.0, 0.0]],
        )
        .unwrap();
        let model = grana_scene::PixelModel::restore(
            1,
            2,
            grana_scene::PixelModelState {
                mean: vec![0.5],
                scale: vec![1.0],
                weights: vec![vec![1.0], vec![0.0]],
                bias: vec![0.0, 0.0],
                counts: vec![2, 2],
                accuracy: 1.0,
            },
        )
        .unwrap();
        let spec = grana_scene::PixelClassifierSpec::new(
            vec![0],
            None,
            vec!["Foreground".to_string(), "Background".to_string()],
            0,
            vec![stroke, correction],
            Some(model),
        )
        .unwrap()
        .with_output(grana_scene::PixelOutput::Uncertainty)
        .unwrap();
        scene
            .add_derived(grana_scene::DerivedSpec::pixel_classified(
                spec,
                "classifier",
                [1.0, 0.0, 0.0],
            ))
            .unwrap();
        let protocol = Protocol::capture(
            &scene,
            &Measure::default(),
            None,
            &Animations::default(),
            Vec::new(),
            None,
            None,
        )
        .unwrap();
        let parsed = Protocol::from_toml(&protocol.to_toml().unwrap()).unwrap();
        assert_eq!(parsed, protocol);
        let mut staged = Scene::new(dataset);
        let infos = parsed.derived_infos(staged.dataset.channels()).unwrap();
        staged.set_derived_layout(infos).unwrap();
        let staged_sets = parsed.stage(&mut staged).unwrap();
        let derived = parsed.derived_specs(&staged, &staged_sets).unwrap();
        staged.bind_derived(derived).unwrap();
        let staged_set = staged.objects.iter().next().unwrap();
        let classifier = staged_set.classifier().unwrap();
        assert_eq!(classifier.correction(object_correction), Some(1));
        let derived = staged.derived().iter().next().unwrap().spec();
        let pixel = derived.operation().pixel_classifier().unwrap();
        assert_eq!(pixel.output(), grana_scene::PixelOutput::Uncertainty);
        assert_eq!(pixel.strokes().len(), 2);
        assert!(!pixel.strokes()[0].is_correction());
        assert!(pixel.strokes()[1].is_correction());
    }

    #[test]
    fn spine_protocol_keeps_tracking_and_stages() {
        let level = Level::new(Extent::new(16, 16, 4), Spacing::new(1.0, 1.0, 1.0));
        let channel = ChannelInfo::new(
            "Channel 1",
            [1.0, 0.0, 0.0],
            Statistics::of(Intensity::new(0.0, 1.0), 2),
            VoxelFormat::U8,
        );
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![channel],
            2,
            1.0,
            Calibration::Uncalibrated,
        );
        let dataset = Dataset::synthetic("synthetic", pyramid);
        let mut scene = Scene::new(dataset.clone());
        let filaments = scene.add_object(ObjectKind::Filaments, 0);
        let spines = scene
            .spined_object(filaments, "spines", Vec::new())
            .unwrap()
            .expect("a spine set derives from filaments");
        let style = scene.objects.get(spines).unwrap().track_style();
        assert!(!style.params().division());
        assert!(!style.params().merge());
        assert!(style.thickness() > 0.0);
        let protocol = Protocol::capture(
            &scene,
            &Measure::default(),
            None,
            &Animations::default(),
            Vec::new(),
            None,
            None,
        )
        .unwrap();
        let parsed = Protocol::from_toml(&protocol.to_toml().unwrap()).unwrap();
        assert_eq!(parsed, protocol);
        let spine_key = scene
            .objects
            .get(spines)
            .unwrap()
            .key()
            .as_str()
            .to_string();
        let (index, set) = parsed
            .sets()
            .iter()
            .enumerate()
            .find(|(_, set)| set.key() == spine_key)
            .unwrap();
        assert_eq!(set.thickness(), Some(style.thickness()));
        let mut staged = Scene::new(dataset);
        let sets = parsed.stage(&mut staged).unwrap();
        let staged_spines = sets.set(index);
        let staged_style = staged.objects.get(staged_spines).unwrap().track_style();
        assert_eq!(staged_style.thickness(), style.thickness());
        assert!(!staged_style.params().division());
    }

    #[test]
    fn column_key_coloring_round_trips_through_protocol_and_staging() {
        let level = Level::new(Extent::new(8, 8, 2), Spacing::new(1.0, 1.0, 1.0));
        let channel = ChannelInfo::new(
            "Channel 1",
            [1.0, 0.0, 0.0],
            Statistics::of(Intensity::new(0.0, 1.0), 2),
            VoxelFormat::U8,
        );
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![channel],
            1,
            1.0,
            Calibration::Uncalibrated,
        );
        let dataset = Dataset::synthetic("synthetic", pyramid);
        let mut scene = Scene::new(dataset.clone());
        let set = scene.add_object(ObjectKind::Spots, 0);
        let ids = scene.objects.get(set).unwrap().id_source().commit(2);
        scene.set_external_columns(
            set,
            vec![grana_scene::ExternalColumn::new(
                "score",
                "csv_score",
                grana_measure::Unit::Count,
                vec![(ids.get(0).unwrap(), 1.0), (ids.get(1).unwrap(), 2.0)],
            )],
        );
        let formula =
            grana_scene::FormulaColumn::new("double", "double_score", "csv_score * 2").unwrap();
        scene.set_formula_columns(set, vec![formula]).unwrap();
        let mut coloring = grana_scene::Coloring::new();
        coloring.set_metric(Some(grana_scene::ColumnKey::new("csv_score")));
        assert!(scene.set_object_coloring(set, coloring));
        assert!(scene.set_label_metric(set, Some(grana_scene::ColumnKey::new("double_score"))));
        let mut track_coloring = grana_scene::Coloring::new();
        track_coloring.set_metric(Some(grana_scene::ColumnKey::new("length_um")));
        assert!(scene.set_track_coloring(set, track_coloring));
        let protocol = Protocol::capture(
            &scene,
            &Measure::default(),
            None,
            &Animations::default(),
            Vec::new(),
            None,
            None,
        )
        .unwrap();
        let parsed = Protocol::from_toml(&protocol.to_toml().unwrap()).unwrap();
        assert_eq!(parsed, protocol);
        let mut staged = Scene::new(dataset);
        let sets = parsed.stage(&mut staged).unwrap();
        let id = sets.set(0);
        let object = staged.objects.get(id).unwrap();
        assert_eq!(
            object.object_coloring().metric().unwrap().key(),
            "csv_score"
        );
        assert_eq!(object.label_metric().unwrap().key(), "double_score");
        assert_eq!(object.track_coloring().metric().unwrap().key(), "length_um");
    }

    fn target_of(scene: &Scene, key: &str) -> grana_scene::ObjectSetId {
        scene
            .objects
            .iter()
            .find(|set| set.key().as_str() == key)
            .map(|set| set.id())
            .expect("the staged set exists")
    }
}
