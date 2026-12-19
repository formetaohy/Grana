use glam::Vec3;
use grana_animation::{ChannelLook, Keyframe, Look, SetLook, Timeline};
use grana_display::{CameraState, Material, OutputSize, Palette, Shading};
use grana_measure::{
    Aggregate, CLASS_MAXIMUM, CLASS_MINIMUM, ChildField, ColocMetric, Filter, Group, Grouping,
    Lasso, MeasureView, Quantile, RelationField, Scope, Statistic, Table, Threshold,
};
use grana_mesh::Format as MeshFormat;
use grana_object::{
    CellParams, FilamentParams, SpotParams, SurfaceFilter, SurfaceParams,
    Threshold as ObjectThreshold, TrackParams,
};
use grana_optics::PsfParams;
use grana_project::{Export, ViewState};
use grana_scene::{
    Annotation, ChannelState, ChannelStateParts, ObjectColor, ObjectKind, ObjectParams, ObjectSet,
    Presentation, Scene, SegmentParams,
};
use grana_volume::{Clip, Intensity, Projection, Reach, Stop, TransferFunction};
use grana_warp::{Grid, Interpolation, Warp};
use serde::{Deserialize, Serialize};

use crate::Protocol;
use crate::ProtocolError;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelSpec {
    pub(crate) name: String,
    pub(crate) enabled: bool,
    pub(crate) opacity: f32,
    pub(crate) window: WindowSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) projection: Option<ProjectionSpec>,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub(crate) gamma: f32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) equalized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) transfer: Option<TransferSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tint: Option<[f32; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectionSpec {
    Mip,
    Blend,
    Shading,
}

impl ProjectionSpec {
    pub fn of(projection: Projection) -> Self {
        match projection {
            Projection::Maximum => Self::Mip,
            Projection::Blend => Self::Blend,
            Projection::Shading => Self::Shading,
        }
    }

    pub fn projection(self) -> Projection {
        match self {
            Self::Mip => Projection::Maximum,
            Self::Blend => Projection::Blend,
            Self::Shading => Projection::Shading,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowSpec {
    pub(crate) low: f32,
    pub(crate) high: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferSpec {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) stops: Vec<StopSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) table: Option<Vec<[f32; 3]>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) identity: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopSpec {
    pub(crate) position: f32,
    pub(crate) color: [f32; 3],
    pub(crate) opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderSpec {
    pub(crate) exposure: f32,
    pub(crate) shading: ShadingSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) clip: Option<ClipSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresentationSpec {
    pub(crate) channels: Vec<ChannelSpec>,
    pub(crate) selected: usize,
    pub(crate) render: RenderSpec,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClipSpec {
    pub(crate) normal: [f32; 3],
    pub(crate) offset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialSpec {
    pub(crate) roughness: f32,
    pub(crate) metallic: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShadingSpec {
    pub(crate) ambient: f32,
    pub(crate) diffuse: f32,
    pub(crate) shadows: f32,
    #[serde(default = "default_azimuth")]
    pub(crate) azimuth: f32,
    #[serde(default = "default_elevation")]
    pub(crate) elevation: f32,
}

fn default_azimuth() -> f32 {
    grana_display::DEFAULT_AZIMUTH
}

fn default_elevation() -> f32 {
    grana_display::DEFAULT_ELEVATION
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairSpec {
    pub(crate) a: String,
    pub(crate) b: String,
}

pub(crate) const IDENTITY_KEY: &str = "identity";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) aggregate: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) child: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) shift: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pair: Option<PairSpec>,
    pub(crate) palette: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) reversed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) range: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) external: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormulaSpec {
    pub(crate) label: String,
    pub(crate) key: String,
    pub(crate) expression: String,
}

impl FormulaSpec {
    pub fn of(column: &grana_scene::FormulaColumn) -> Self {
        Self {
            label: column.label().to_string(),
            key: column.key().to_string(),
            expression: column.expression().to_string(),
        }
    }

    pub fn column(&self) -> Result<grana_scene::FormulaColumn, ProtocolError> {
        grana_scene::FormulaColumn::new(&self.label, &self.key, &self.expression).map_err(|fault| {
            ProtocolError::Invalid(format!(
                "the formula column {} is malformed: {fault}",
                self.key
            ))
        })
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub(super) fn checked(&self, what: &str) -> Result<(), ProtocolError> {
        grana_scene::FormulaColumn::new(&self.label, &self.key, &self.expression).map_err(
            |fault| {
                ProtocolError::Invalid(format!(
                    "the formula column of {what} is malformed: {fault}"
                ))
            },
        )?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum ExternalColumnSpec {
    Number {
        label: String,
        key: String,
        unit: grana_measure::Unit,
        values: Vec<(u32, f64)>,
    },
    Category {
        label: String,
        key: String,
        categories: Vec<String>,
        codes: Vec<(u32, u32)>,
    },
}

impl ExternalColumnSpec {
    pub fn of(column: &grana_scene::ExternalColumn) -> Self {
        if let Some(categories) = column.categories() {
            Self::Category {
                label: column.label().to_string(),
                key: column.key().to_string(),
                categories: categories.to_vec(),
                codes: column
                    .code_values()
                    .expect("a categorical column lists its codes")
                    .iter()
                    .map(|(id, code)| (id.raw(), *code))
                    .collect(),
            }
        } else {
            Self::Number {
                label: column.label().to_string(),
                key: column.key().to_string(),
                unit: column.unit(),
                values: column
                    .numbers()
                    .expect("a numeric column lists its values")
                    .iter()
                    .map(|(id, value)| (id.raw(), *value))
                    .collect(),
            }
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Number { label, .. } | Self::Category { label, .. } => label,
        }
    }

    pub fn key(&self) -> &str {
        match self {
            Self::Number { key, .. } | Self::Category { key, .. } => key,
        }
    }

    pub fn column(&self) -> grana_scene::ExternalColumn {
        match self {
            Self::Number {
                label,
                key,
                unit,
                values,
            } => grana_scene::ExternalColumn::new(
                label.clone(),
                key.clone(),
                *unit,
                values
                    .iter()
                    .map(|(id, value)| (grana_object::ObjectId::new(*id), *value))
                    .collect(),
            ),
            Self::Category {
                label,
                key,
                categories,
                codes,
            } => grana_scene::ExternalColumn::categorical(
                label.clone(),
                key.clone(),
                categories.clone(),
                codes
                    .iter()
                    .map(|(id, code)| (grana_object::ObjectId::new(*id), *code))
                    .collect(),
            ),
        }
    }

    pub(super) fn checked(&self, what: &str) -> Result<(), ProtocolError> {
        let invalid = |detail: String| {
            Err(ProtocolError::Invalid(format!(
                "the external column of {what} {detail}"
            )))
        };
        if self.label().trim().is_empty() {
            return invalid("names no label".to_string());
        }
        if self.key().trim().is_empty() {
            return invalid("names no key".to_string());
        }
        match self {
            Self::Number { values, .. } => {
                let mut ids = Vec::with_capacity(values.len());
                for (id, value) in values {
                    if *id == 0 {
                        return invalid("names the absent object".to_string());
                    }
                    if !value.is_finite() {
                        return invalid("holds a non-finite value".to_string());
                    }
                    if ids.contains(id) {
                        return invalid(format!("names the object {id} twice"));
                    }
                    ids.push(*id);
                }
            }
            Self::Category {
                categories, codes, ..
            } => {
                if categories.is_empty() {
                    return invalid("names no category".to_string());
                }
                if categories.iter().any(|category| category.is_empty()) {
                    return invalid("names an empty category".to_string());
                }
                for (index, category) in categories.iter().enumerate() {
                    if categories[..index].contains(category) {
                        return invalid(format!("names the category `{category}` twice"));
                    }
                }
                let mut ids = Vec::with_capacity(codes.len());
                for (id, code) in codes {
                    if *id == 0 {
                        return invalid("names the absent object".to_string());
                    }
                    if *code as usize >= categories.len() {
                        return invalid(format!("names the category code {code} outside its list"));
                    }
                    if ids.contains(id) {
                        return invalid(format!("names the object {id} twice"));
                    }
                    ids.push(*id);
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedViewSpec {
    pub(crate) name: String,
    pub(crate) view: ViewSpec,
    pub(crate) presentation: PresentationSpec,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewSpec {
    pub(crate) camera: CameraSpec,
    #[serde(default)]
    pub(crate) time: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timeline: Option<TimelineSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) export: Option<ExportSpec>,
}

impl ViewSpec {
    pub fn time(&self) -> u32 {
        self.time
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportSpec {
    pub(crate) image: u32,
    pub(crate) movie: u32,
    pub(crate) transparent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotSpec {
    pub(crate) width: u32,
    pub(crate) height: u32,
    #[serde(default)]
    pub(crate) transparent: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) views: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) movies: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) sequences: bool,
}

impl SnapshotSpec {
    pub fn transparent(&self) -> bool {
        self.transparent
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationSpec {
    pub(crate) name: String,
    pub(crate) timeline: TimelineSpec,
}

impl AnimationSpec {
    pub fn of(name: &str, timeline: &Timeline) -> Self {
        Self {
            name: name.to_string(),
            timeline: TimelineSpec::of(timeline),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn timeline(&self) -> Timeline {
        self.timeline
            .timeline()
            .expect("a checked animation timeline is plausible")
    }

    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        if self.name.trim().is_empty() {
            return Err(ProtocolError::Invalid(
                "an animation names no label".to_string(),
            ));
        }
        self.timeline.checked("an animation")?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineSpec {
    pub(crate) fps: u32,
    pub(crate) duration: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) keys: Vec<KeySpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeySpec {
    pub(crate) at: f32,
    pub(crate) time: u32,
    pub(crate) camera: CameraSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) look: Option<LookSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LookSpec {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) channels: Vec<ChannelLookSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) sets: Vec<SetLookSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) exposure: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) clip: Option<ClipSpec>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChannelLookSpec {
    pub(crate) enabled: bool,
    pub(crate) opacity: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) gamma: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) window: Option<WindowSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetLookSpec {
    pub(crate) key: String,
    pub(crate) visible: bool,
    pub(crate) opacity: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraSpec {
    pub(crate) pivot: [f32; 3],
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    pub(crate) distance: f32,
    pub(crate) fov_y: f32,
    pub(crate) projection: String,
    pub(crate) aperture: f32,
    pub(crate) focus: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) slice: Option<SliceSpec>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SliceSpec {
    pub(crate) axis: u8,
    pub(crate) right: [f32; 3],
    pub(crate) up: [f32; 3],
    pub(crate) step: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelationSpec {
    pub(crate) source: String,
    pub(crate) target: String,
    pub(crate) key: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) shift: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaskFilterSpec {
    pub(crate) source: String,
    pub(crate) target: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) shift: i32,
    pub(crate) field: String,
    pub(crate) minimum: f64,
    pub(crate) maximum: f64,
}

impl MaskFilterSpec {
    pub fn field(&self) -> Option<grana_measure::RelationField> {
        grana_measure::RelationField::CONTINUOUS
            .into_iter()
            .find(|field| field.key() == self.field)
    }

    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        for (name, value) in [("source", &self.source), ("target", &self.target)] {
            if value.trim().is_empty() {
                return Err(ProtocolError::Invalid(format!(
                    "an analysis mask filter names a {name}"
                )));
            }
        }
        let Some(field) = self.field() else {
            return Err(ProtocolError::Invalid(
                "an analysis mask filter keeps a continuous relation field".to_string(),
            ));
        };
        if !self.minimum.is_finite() || !self.maximum.is_finite() || self.minimum > self.maximum {
            return Err(ProtocolError::Invalid(format!(
                "the analysis mask filter on {} keeps a finite range of relation values",
                field.label()
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum AnnotationSpec {
    Point {
        name: String,
        #[serde(default = "truth", skip_serializing_if = "is_true")]
        visible: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame: Option<u32>,
        at: [f32; 3],
    },
    Distance {
        name: String,
        #[serde(default = "truth", skip_serializing_if = "is_true")]
        visible: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame: Option<u32>,
        from: [f32; 3],
        to: [f32; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<ProfileSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kymograph: Option<KymographSpec>,
    },
    Angle {
        name: String,
        #[serde(default = "truth", skip_serializing_if = "is_true")]
        visible: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame: Option<u32>,
        vertex: [f32; 3],
        first: [f32; 3],
        second: [f32; 3],
    },
    Polyline {
        name: String,
        #[serde(default = "truth", skip_serializing_if = "is_true")]
        visible: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame: Option<u32>,
        vertices: Vec<[f32; 3]>,
    },
    Contour {
        name: String,
        #[serde(default = "truth", skip_serializing_if = "is_true")]
        visible: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame: Option<u32>,
        vertices: Vec<[f32; 3]>,
    },
    Text {
        name: String,
        #[serde(default = "truth", skip_serializing_if = "is_true")]
        visible: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame: Option<u32>,
        at: [f32; 3],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MorphAxisSpec {
    Principal,
    X,
    Y,
    Z,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MorphSampleSpec {
    pub(crate) offset: f32,
    pub(crate) width: f32,
    pub(crate) area: f32,
    pub(crate) perimeter: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MorphProfileSpec {
    pub(crate) set: String,
    pub(crate) object: u32,
    pub(crate) frame: u32,
    pub(crate) axis: MorphAxisSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) custom: Option<[f32; 3]>,
    pub(crate) direction: [f32; 3],
    pub(crate) start: [f32; 3],
    pub(crate) length: f32,
    pub(crate) samples: Vec<MorphSampleSpec>,
    pub(crate) station: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) contours: Vec<Vec<[f32; 2]>>,
}

impl MorphProfileSpec {
    pub fn of(profile: &grana_scene::MorphProfile, set: &str) -> Self {
        let axis = match profile.axis() {
            grana_object::MorphAxis::Principal => MorphAxisSpec::Principal,
            grana_object::MorphAxis::X => MorphAxisSpec::X,
            grana_object::MorphAxis::Y => MorphAxisSpec::Y,
            grana_object::MorphAxis::Z => MorphAxisSpec::Z,
            grana_object::MorphAxis::Custom(_) => MorphAxisSpec::Custom,
        };
        let custom = match profile.axis() {
            grana_object::MorphAxis::Custom(direction) => Some(direction),
            _ => None,
        };
        Self {
            set: set.to_string(),
            object: profile.object().raw(),
            frame: profile.frame(),
            axis,
            custom,
            direction: profile.direction(),
            start: profile.start(),
            length: profile.length(),
            samples: profile
                .samples()
                .iter()
                .map(|sample| MorphSampleSpec {
                    offset: sample.offset(),
                    width: sample.width(),
                    area: sample.area(),
                    perimeter: sample.perimeter(),
                })
                .collect(),
            station: profile.station() as u32,
            contours: profile.contours().to_vec(),
        }
    }

    pub fn axis(&self) -> grana_object::MorphAxis {
        match (self.axis, self.custom) {
            (MorphAxisSpec::Principal, _) => grana_object::MorphAxis::Principal,
            (MorphAxisSpec::X, _) => grana_object::MorphAxis::X,
            (MorphAxisSpec::Y, _) => grana_object::MorphAxis::Y,
            (MorphAxisSpec::Z, _) => grana_object::MorphAxis::Z,
            (MorphAxisSpec::Custom, Some(direction)) => grana_object::MorphAxis::Custom(direction),
            (MorphAxisSpec::Custom, None) => {
                panic!("a checked custom profile direction names its vector")
            }
        }
    }

    pub fn shape(&self) -> grana_object::MorphProfile {
        grana_object::MorphProfile::new(
            self.axis(),
            self.direction,
            self.start,
            self.length,
            self.samples
                .iter()
                .map(|sample| {
                    grana_object::MorphSample::new(
                        sample.offset,
                        sample.width,
                        sample.area,
                        sample.perimeter,
                    )
                })
                .collect(),
            self.station as usize,
            self.contours.clone(),
        )
    }

    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        let invalid = |detail: String| Err(ProtocolError::Invalid(format!("the profile {detail}")));
        if self.set.trim().is_empty() {
            return invalid("names an object set".to_string());
        }
        if self.object == 0 {
            return invalid("names a positive object".to_string());
        }
        match (self.axis, self.custom) {
            (MorphAxisSpec::Custom, Some(direction)) => {
                if direction.iter().any(|value| !value.is_finite())
                    || direction.iter().map(|value| value * value).sum::<f32>() <= 1.0e-12
                {
                    return invalid("names a finite non zero custom direction".to_string());
                }
            }
            (MorphAxisSpec::Custom, None) => {
                return invalid("names its custom direction".to_string());
            }
            (_, Some(_)) => {
                return invalid("names a custom direction only for a custom axis".to_string());
            }
            _ => {}
        }
        let squared = self
            .direction
            .iter()
            .map(|value| value * value)
            .sum::<f32>();
        if self.direction.iter().any(|value| !value.is_finite()) || (squared - 1.0).abs() > 1.0e-4 {
            return invalid("runs along a finite unit direction".to_string());
        }
        if self.start.iter().any(|value| !value.is_finite()) {
            return invalid("starts at a finite point".to_string());
        }
        if !(self.length.is_finite() && self.length > 0.0) {
            return invalid("spans a positive length".to_string());
        }
        if self.samples.is_empty() {
            return invalid("carries at least one sample".to_string());
        }
        let mut previous = 0.0f32;
        for sample in &self.samples {
            if !(sample.offset.is_finite()
                && sample.offset >= previous
                && sample.offset <= self.length + 1.0e-4 * self.length.max(1.0))
            {
                return invalid("stands its samples in order inside the span".to_string());
            }
            previous = sample.offset;
            for value in [sample.width, sample.area, sample.perimeter] {
                if !(value.is_finite() && value >= 0.0) {
                    return invalid("records finite non negative sample measures".to_string());
                }
            }
        }
        if self.station as usize >= self.samples.len() {
            return invalid("selects one of its samples".to_string());
        }
        if self.contours.iter().any(|contour| {
            contour.len() < 3 || contour.iter().flatten().any(|value| !value.is_finite())
        }) {
            return invalid("draws closed finite contours".to_string());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistanceStatSpec {
    pub(crate) voxels: u64,
    pub(crate) mean: f64,
    pub(crate) deviation: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistanceBinSpec {
    pub(crate) stats: Vec<DistanceStatSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistanceProfileSpec {
    pub(crate) set: String,
    pub(crate) bin_width: f32,
    pub(crate) channels: Vec<String>,
    pub(crate) inside: Vec<DistanceBinSpec>,
    pub(crate) outside: Vec<DistanceBinSpec>,
}

impl DistanceProfileSpec {
    pub fn of(profile: &grana_profile::DistanceProfile, set: &str) -> Self {
        let bins = |bins: &[grana_profile::DistanceBin]| {
            bins.iter()
                .map(|bin| DistanceBinSpec {
                    stats: bin
                        .stats()
                        .iter()
                        .map(|stat| DistanceStatSpec {
                            voxels: stat.voxels(),
                            mean: stat.mean(),
                            deviation: stat.deviation(),
                        })
                        .collect(),
                })
                .collect()
        };
        Self {
            set: set.to_string(),
            bin_width: profile.bin_width(),
            channels: profile.names().to_vec(),
            inside: bins(profile.inside()),
            outside: bins(profile.outside()),
        }
    }

    fn build(&self) -> Option<grana_profile::DistanceProfile> {
        let bins = |specs: &[DistanceBinSpec]| -> Option<Vec<grana_profile::DistanceBin>> {
            specs
                .iter()
                .map(|bin| {
                    if bin.stats.len() != self.channels.len() {
                        return None;
                    }
                    let mut stats = Vec::with_capacity(bin.stats.len());
                    for stat in &bin.stats {
                        if !stat.mean.is_finite()
                            || !stat.deviation.is_finite()
                            || stat.deviation < 0.0
                            || (stat.voxels == 0 && (stat.mean != 0.0 || stat.deviation != 0.0))
                        {
                            return None;
                        }
                        stats.push(grana_profile::DistanceStat::new(
                            stat.voxels,
                            stat.mean,
                            stat.deviation,
                        ));
                    }
                    Some(grana_profile::DistanceBin::new(stats))
                })
                .collect()
        };
        grana_profile::DistanceProfile::try_new(
            self.bin_width,
            self.channels.clone(),
            bins(&self.inside)?,
            bins(&self.outside)?,
        )
    }

    pub fn profile(&self) -> grana_profile::DistanceProfile {
        self.build()
            .expect("a checked distance profile carries finite bins")
    }

    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        let invalid = |detail: String| {
            Err(ProtocolError::Invalid(format!(
                "the distance profile {detail}"
            )))
        };
        if self.set.trim().is_empty() {
            return invalid("names an object set".to_string());
        }
        if self.build().is_none() {
            return invalid("carries ordered bins with finite channel statistics".to_string());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileSpec {
    #[serde(default)]
    pub(crate) frame: u32,
    #[serde(default)]
    pub(crate) digest: u64,
    pub(crate) spacing: f32,
    pub(crate) channels: Vec<String>,
    pub(crate) samples: Vec<ProfileSampleSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileSampleSpec {
    pub(crate) offset: f32,
    pub(crate) values: Vec<f32>,
}

impl ProfileSpec {
    pub fn of(profile: &grana_profile::Profile) -> Self {
        Self {
            frame: profile.context().frame(),
            digest: profile.context().digest(),
            spacing: profile.spacing(),
            channels: profile.names().to_vec(),
            samples: profile
                .samples()
                .iter()
                .map(|sample| ProfileSampleSpec {
                    offset: sample.offset(),
                    values: sample.values().to_vec(),
                })
                .collect(),
        }
    }

    pub fn profile(&self, line: grana_profile::Line) -> grana_profile::Profile {
        grana_profile::Profile::new(
            line,
            self.spacing,
            self.channels.clone(),
            self.samples
                .iter()
                .map(|sample| grana_profile::Sample::new(sample.offset, sample.values.clone()))
                .collect(),
            grana_profile::SampleContext::new(self.frame, self.digest),
        )
    }

    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        let invalid = |detail: String| Err(ProtocolError::Invalid(format!("the profile {detail}")));
        if !self.spacing.is_finite() || self.spacing <= 0.0 {
            return invalid("samples at a positive spacing".to_string());
        }
        if self.channels.is_empty() || self.channels.iter().any(|name| name.trim().is_empty()) {
            return invalid("names at least one channel".to_string());
        }
        if self.samples.is_empty() {
            return invalid("carries at least one sample".to_string());
        }
        let mut previous = 0.0f32;
        for sample in &self.samples {
            if !sample.offset.is_finite() || sample.offset < 0.0 || sample.offset < previous {
                return invalid("stands its samples in order along the line".to_string());
            }
            previous = sample.offset;
            if sample.values.len() != self.channels.len() {
                return invalid("measures every channel at every sample".to_string());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KymographSpec {
    pub(crate) spacing: f32,
    pub(crate) channels: Vec<String>,
    pub(crate) frames: Vec<KymographFrameSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KymographFrameSpec {
    pub(crate) frame: u32,
    pub(crate) digest: u64,
    pub(crate) samples: Vec<ProfileSampleSpec>,
}

impl KymographSpec {
    pub fn of(kymograph: &grana_profile::Kymograph) -> Self {
        Self {
            spacing: kymograph.spacing(),
            channels: kymograph.names().to_vec(),
            frames: (0..kymograph.frame_count())
                .map(|time| {
                    let context = kymograph
                        .context(time)
                        .expect("a kymograph frame names its context");
                    let samples = kymograph
                        .samples(time)
                        .expect("a kymograph frame holds its samples");
                    KymographFrameSpec {
                        frame: context.frame(),
                        digest: context.digest(),
                        samples: samples
                            .iter()
                            .map(|sample| ProfileSampleSpec {
                                offset: sample.offset(),
                                values: sample.values().to_vec(),
                            })
                            .collect(),
                    }
                })
                .collect(),
        }
    }

    pub fn kymograph(&self, line: grana_profile::Line) -> grana_profile::Kymograph {
        let contexts = self
            .frames
            .iter()
            .map(|frame| grana_profile::SampleContext::new(frame.frame, frame.digest))
            .collect::<Vec<_>>();
        let frames = self
            .frames
            .iter()
            .map(|frame| {
                frame
                    .samples
                    .iter()
                    .map(|sample| grana_profile::Sample::new(sample.offset, sample.values.clone()))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        grana_profile::Kymograph::try_new(
            line,
            self.spacing,
            self.channels.clone(),
            contexts,
            frames,
        )
        .expect("a checked kymograph carries contiguous frames along its line")
    }

    pub fn checked(&self) -> Result<(), ProtocolError> {
        let invalid =
            |detail: String| Err(ProtocolError::Invalid(format!("the kymograph {detail}")));
        if !self.spacing.is_finite() || self.spacing <= 0.0 {
            return invalid("samples at a positive spacing".to_string());
        }
        if self.channels.is_empty() || self.channels.iter().any(|name| name.trim().is_empty()) {
            return invalid("names at least one channel".to_string());
        }
        if self.frames.is_empty() {
            return invalid("carries at least one frame".to_string());
        }
        let offsets = self
            .frames
            .first()
            .map(|frame| {
                frame
                    .samples
                    .iter()
                    .map(|sample| sample.offset)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if offsets.is_empty() {
            return invalid("carries at least one sample".to_string());
        }
        let mut previous = 0.0f32;
        for offset in &offsets {
            if !offset.is_finite() || *offset < 0.0 || *offset < previous {
                return invalid("stands its samples in order along the line".to_string());
            }
            previous = *offset;
        }
        for (index, frame) in self.frames.iter().enumerate() {
            if frame.frame as usize != index {
                return invalid("numbers its frames in order from zero".to_string());
            }
            if frame.samples.len() != offsets.len() {
                return invalid("measures every frame at the same samples".to_string());
            }
            for (sample, offset) in frame.samples.iter().zip(&offsets) {
                if sample.offset != *offset {
                    return invalid("measures every frame at the same samples".to_string());
                }
                if sample.values.len() != self.channels.len() {
                    return invalid("measures every channel at every sample".to_string());
                }
            }
        }
        Ok(())
    }
}

impl AnnotationSpec {
    pub fn of(annotation: &Annotation) -> Self {
        let name = annotation.name().to_string();
        let visible = annotation.visible();
        let frame = annotation.frame();
        let kind = annotation.kind();
        match kind.tag() {
            grana_scene::AnnotationTag::Point => Self::Point {
                name,
                visible,
                frame,
                at: kind
                    .as_point()
                    .expect("a point annotation names its position"),
            },
            grana_scene::AnnotationTag::Distance => Self::Distance {
                name,
                visible,
                frame,
                from: kind.anchor(),
                to: kind.end().expect("a distance annotation names its end"),
                profile: annotation.profile().map(ProfileSpec::of),
                kymograph: annotation.kymograph().map(KymographSpec::of),
            },
            grana_scene::AnnotationTag::Angle => Self::Angle {
                name,
                visible,
                frame,
                vertex: kind.anchor(),
                first: kind
                    .first()
                    .expect("an angle annotation names its first arm"),
                second: kind
                    .end()
                    .expect("an angle annotation names its second arm"),
            },
            grana_scene::AnnotationTag::Polyline => Self::Polyline {
                name,
                visible,
                frame,
                vertices: kind
                    .vertices()
                    .expect("a polyline annotation names its vertices")
                    .to_vec(),
            },
            grana_scene::AnnotationTag::Contour => Self::Contour {
                name,
                visible,
                frame,
                vertices: kind
                    .vertices()
                    .expect("a contour annotation names its vertices")
                    .to_vec(),
            },
            grana_scene::AnnotationTag::Text => Self::Text {
                name,
                visible,
                frame,
                at: kind.anchor(),
            },
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Point { name, .. }
            | Self::Distance { name, .. }
            | Self::Angle { name, .. }
            | Self::Polyline { name, .. }
            | Self::Contour { name, .. }
            | Self::Text { name, .. } => name,
        }
    }

    pub fn visible(&self) -> bool {
        match self {
            Self::Point { visible, .. }
            | Self::Distance { visible, .. }
            | Self::Angle { visible, .. }
            | Self::Polyline { visible, .. }
            | Self::Contour { visible, .. }
            | Self::Text { visible, .. } => *visible,
        }
    }

    pub fn frame(&self) -> Option<u32> {
        match self {
            Self::Point { frame, .. }
            | Self::Distance { frame, .. }
            | Self::Angle { frame, .. }
            | Self::Polyline { frame, .. }
            | Self::Contour { frame, .. }
            | Self::Text { frame, .. } => *frame,
        }
    }

    pub fn profile(&self) -> Option<&ProfileSpec> {
        match self {
            Self::Point { .. }
            | Self::Angle { .. }
            | Self::Polyline { .. }
            | Self::Contour { .. }
            | Self::Text { .. } => None,
            Self::Distance { profile, .. } => profile.as_ref(),
        }
    }

    pub fn kymograph(&self) -> Option<&KymographSpec> {
        match self {
            Self::Point { .. }
            | Self::Angle { .. }
            | Self::Polyline { .. }
            | Self::Contour { .. }
            | Self::Text { .. } => None,
            Self::Distance { kymograph, .. } => kymograph.as_ref(),
        }
    }

    pub fn kind(&self) -> grana_scene::AnnotationKind {
        match self {
            Self::Point { at, .. } => grana_scene::AnnotationKind::point(*at),
            Self::Distance { from, to, .. } => grana_scene::AnnotationKind::distance(*from, *to),
            Self::Angle {
                vertex,
                first,
                second,
                ..
            } => grana_scene::AnnotationKind::angle(*vertex, *first, *second),
            Self::Polyline { vertices, .. } => {
                grana_scene::AnnotationKind::try_polyline(vertices.clone())
                    .expect("a validated polyline annotation names ordered distinct finite points")
            }
            Self::Contour { vertices, .. } => {
                grana_scene::AnnotationKind::try_contour(vertices.clone())
                    .expect("a validated contour annotation encloses an area")
            }
            Self::Text { at, .. } => grana_scene::AnnotationKind::text(*at),
        }
    }

    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        if self.name().trim().is_empty() {
            return Err(ProtocolError::Invalid(
                "an annotation names itself".to_string(),
            ));
        }
        let finite = |point: [f32; 3]| point.iter().all(|value| value.is_finite());
        match self {
            Self::Point { at, .. } | Self::Text { at, .. } => {
                if !finite(*at) {
                    return Err(ProtocolError::Invalid(
                        "an annotation point lies in the volume".to_string(),
                    ));
                }
            }
            Self::Distance { from, to, .. } => {
                if !finite(*from) || !finite(*to) || from == to {
                    return Err(ProtocolError::Invalid(
                        "an annotation distance spans two distinct points".to_string(),
                    ));
                }
            }
            Self::Angle {
                vertex,
                first,
                second,
                ..
            } => {
                if !finite(*vertex)
                    || !finite(*first)
                    || !finite(*second)
                    || vertex == first
                    || vertex == second
                {
                    return Err(ProtocolError::Invalid(
                        "an annotation angle spans two distinct arms".to_string(),
                    ));
                }
            }
            Self::Polyline { vertices, .. } => {
                if grana_scene::AnnotationKind::try_polyline(vertices.clone()).is_none() {
                    return Err(ProtocolError::Invalid(
                        "an annotation polyline names ordered distinct finite points".to_string(),
                    ));
                }
            }
            Self::Contour { vertices, .. } => {
                if grana_scene::AnnotationKind::try_contour(vertices.clone()).is_none() {
                    return Err(ProtocolError::Invalid(
                        "an annotation contour encloses an area with distinct finite corners"
                            .to_string(),
                    ));
                }
            }
        }
        if let Self::Distance {
            profile: Some(profile),
            ..
        } = self
        {
            profile.checked()?;
        }
        if let Self::Distance {
            kymograph: Some(kymograph),
            ..
        } = self
        {
            kymograph.checked()?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionSpec {
    pub(crate) center: [f32; 3],
    pub(crate) axes: [[f32; 3]; 3],
    pub(crate) half: [f32; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StitchSpec {
    pub(crate) rows: usize,
    pub(crate) columns: usize,
    pub(crate) channel: String,
    #[serde(default, skip_serializing_if = "is_usize_zero")]
    pub(crate) series: usize,
}

impl StitchSpec {
    pub fn new(rows: usize, columns: usize, channel: impl Into<String>, series: usize) -> Self {
        Self {
            rows,
            columns,
            channel: channel.into(),
            series,
        }
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn channel(&self) -> &str {
        &self.channel
    }

    pub fn series(&self) -> usize {
        self.series
    }
}

impl StitchSpec {
    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        if self.rows == 0 || self.columns == 0 {
            return Err(ProtocolError::Invalid(
                "a tile grid holds at least one row and one column".to_string(),
            ));
        }
        if self
            .rows
            .checked_mul(self.columns)
            .is_none_or(|tiles| tiles < 2)
        {
            return Err(ProtocolError::Invalid(
                "a tile grid spans at least two tiles".to_string(),
            ));
        }
        if self.channel.trim().is_empty() {
            return Err(ProtocolError::Invalid(
                "a tile registration names a channel".to_string(),
            ));
        }
        Ok(())
    }

    pub fn tiles(&self) -> usize {
        self.rows * self.columns
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaskSpec {
    pub(crate) set: String,
    pub(crate) channel: String,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
}

impl MaskSpec {
    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        for (label, value) in [
            ("set", &self.set),
            ("channel", &self.channel),
            ("name", &self.name),
        ] {
            if value.trim().is_empty() {
                return Err(ProtocolError::Invalid(format!(
                    "a mask channel names a {label}"
                )));
            }
        }
        if self.tint.iter().any(|value| !(0.0..=1.0).contains(value)) {
            return Err(ProtocolError::Invalid(format!(
                "the tint of the mask channel {} is not an srgb triple",
                self.name
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DerivedSpec {
    Mask(MaskSpec),
    Restore(RestoreSpec),
    Smooth(SmoothSpec),
    Threshold(ThresholdSpec),
    Median(MedianSpec),
    Morphology(MorphologySpec),
    Enhance(EnhanceSpec),
    Background(BackgroundSpec),
    Ratio(RatioSpec),
    Bleach(BleachSpec),
    Linear(LinearSpec),
    Boolean(BooleanSpec),
    Plugin(PluginSpec),
    PixelClassifier(PixelClassifierSpec),
    Distance(DistanceSpec),
}

impl DerivedSpec {
    pub fn name(&self) -> &str {
        match self {
            Self::Mask(spec) => &spec.name,
            Self::Restore(spec) => &spec.name,
            Self::Smooth(spec) => &spec.name,
            Self::Threshold(spec) => &spec.name,
            Self::Median(spec) => &spec.name,
            Self::Morphology(spec) => &spec.name,
            Self::Enhance(spec) => &spec.name,
            Self::Background(spec) => &spec.name,
            Self::Ratio(spec) => &spec.name,
            Self::Bleach(spec) => &spec.name,
            Self::Linear(spec) => &spec.name,
            Self::Boolean(spec) => &spec.name,
            Self::Plugin(spec) => &spec.name,
            Self::PixelClassifier(spec) => &spec.name,
            Self::Distance(spec) => &spec.name,
        }
    }

    pub fn channel(&self) -> &str {
        match self {
            Self::Mask(spec) => &spec.channel,
            Self::Restore(spec) => &spec.channel,
            Self::Smooth(spec) => &spec.channel,
            Self::Threshold(spec) => &spec.channel,
            Self::Median(spec) => &spec.channel,
            Self::Morphology(spec) => &spec.channel,
            Self::Enhance(spec) => &spec.channel,
            Self::Background(spec) => &spec.channel,
            Self::Ratio(spec) => &spec.channel,
            Self::Bleach(spec) => &spec.channel,
            Self::Linear(spec) => spec.terms.first().map_or("", |term| term.channel.as_str()),
            Self::Boolean(spec) => spec.channels.first().map_or("", String::as_str),
            Self::Plugin(spec) => &spec.channel,
            Self::PixelClassifier(spec) => spec.channels.first().map_or("", String::as_str),
            Self::Distance(spec) => &spec.channel,
        }
    }

    pub fn operands(&self) -> Vec<&str> {
        match self {
            Self::Ratio(spec) => vec![spec.denominator.as_str()],
            Self::Linear(spec) => spec
                .terms
                .iter()
                .map(|term| term.channel.as_str())
                .collect(),
            Self::Boolean(spec) => spec.channels.iter().map(String::as_str).collect(),
            Self::PixelClassifier(spec) => spec.channels.iter().map(String::as_str).collect(),
            Self::Mask(_)
            | Self::Restore(_)
            | Self::Smooth(_)
            | Self::Threshold(_)
            | Self::Median(_)
            | Self::Morphology(_)
            | Self::Enhance(_)
            | Self::Background(_)
            | Self::Bleach(_)
            | Self::Plugin(_)
            | Self::Distance(_) => Vec::new(),
        }
    }

    pub fn checked(&self) -> Result<(), ProtocolError> {
        match self {
            Self::Mask(spec) => spec.checked(),
            Self::Restore(spec) => spec.checked(),
            Self::Smooth(spec) => spec.checked(),
            Self::Threshold(spec) => spec.checked(),
            Self::Median(spec) => spec.checked(),
            Self::Morphology(spec) => spec.checked(),
            Self::Enhance(spec) => spec.checked(),
            Self::Background(spec) => spec.checked(),
            Self::Ratio(spec) => spec.checked(),
            Self::Bleach(spec) => spec.checked(),
            Self::Linear(spec) => spec.checked(),
            Self::Boolean(spec) => spec.checked(),
            Self::Plugin(spec) => spec.checked(),
            Self::PixelClassifier(spec) => spec.checked(),
            Self::Distance(spec) => spec.checked(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreSpec {
    pub(crate) channel: String,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) intensity: [f32; 2],
    pub(crate) numerical_aperture: f32,
    pub(crate) wavelength: f32,
    pub(crate) immersion: f32,
    pub(crate) sample: f32,
    pub(crate) depth: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) measured: Option<MeasuredSpec>,
    pub(crate) iterations: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasuredSpec {
    pub(crate) spacing: [f32; 3],
    pub(crate) dims: [u32; 3],
    pub(crate) values: Vec<f32>,
}

impl RestoreSpec {
    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        for (label, value) in [("channel", &self.channel), ("name", &self.name)] {
            if value.trim().is_empty() {
                return Err(ProtocolError::Invalid(format!(
                    "a restored channel names a {label}"
                )));
            }
        }
        if self.tint.iter().any(|value| !(0.0..=1.0).contains(value)) {
            return Err(ProtocolError::Invalid(format!(
                "the tint of the restored channel {} is not an srgb triple",
                self.name
            )));
        }
        if !(self.intensity[0].is_finite() && self.intensity[1].is_finite())
            || self.intensity[0] >= self.intensity[1]
        {
            return Err(ProtocolError::Invalid(format!(
                "the intensity range of the restored channel {} is unordered",
                self.name
            )));
        }
        if self.measured.is_none()
            && PsfParams::checked(
                self.numerical_aperture,
                self.wavelength,
                self.immersion,
                self.sample,
                self.depth,
            )
            .is_none()
        {
            return Err(ProtocolError::Invalid(format!(
                "the optics of the restored channel {} lie outside the physical range",
                self.name
            )));
        }
        if let Some(measured) = &self.measured {
            let finite = measured.spacing.iter().all(|value| value.is_finite());
            let dims = measured
                .dims
                .iter()
                .all(|extent| *extent % 2 == 1 && (1..=63).contains(extent));
            let voxels =
                measured.dims[0] as u64 * measured.dims[1] as u64 * measured.dims[2] as u64;
            let layers = (measured.values.len() as u64)
                .checked_div(voxels)
                .unwrap_or(0);
            let holds = voxels > 0
                && measured.values.len() as u64 == voxels * layers
                && (1..=16).contains(&layers)
                && measured
                    .values
                    .iter()
                    .all(|value| value.is_finite() && *value >= 0.0)
                && (0..layers).all(|layer| {
                    let start = (layer * voxels) as usize;
                    let total: f32 = measured.values[start..start + voxels as usize].iter().sum();
                    total > 0.0
                });
            if !(finite && dims && holds) {
                return Err(ProtocolError::Invalid(format!(
                    "the measured point spread function of the restored channel {} is malformed",
                    self.name
                )));
            }
        }
        if !(1..=1000).contains(&self.iterations) {
            return Err(ProtocolError::Invalid(format!(
                "the restored channel {} runs an unbounded number of iterations",
                self.name
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmoothSpec {
    pub(crate) channel: String,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) intensity: [f32; 2],
    pub(crate) sigma: f32,
}

impl SmoothSpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_common(
            &self.channel,
            &self.name,
            self.tint,
            self.intensity,
            "smoothed",
        )?;
        if !(self.sigma.is_finite() && self.sigma > 0.0) {
            return Err(ProtocolError::Invalid(format!(
                "the smoothed channel {} blurs by a positive distance",
                self.name
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThresholdSpec {
    pub(crate) channel: String,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) threshold: f32,
}

impl ThresholdSpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_named(&self.channel, &self.name, self.tint, "threshold")?;
        if !self.threshold.is_finite() {
            return Err(ProtocolError::Invalid(format!(
                "the threshold channel {} keeps a finite threshold",
                self.name
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MedianSpec {
    pub(crate) channel: String,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) intensity: [f32; 2],
    pub(crate) radius: f32,
}

impl MedianSpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_common(
            &self.channel,
            &self.name,
            self.tint,
            self.intensity,
            "median",
        )?;
        if !(self.radius.is_finite() && self.radius > 0.0) {
            return Err(ProtocolError::Invalid(format!(
                "the median channel {} filters by a positive radius",
                self.name
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MorphologyKind {
    Dilate,
    Erode,
    Open,
    Close,
    TopHat,
    BlackHat,
}

impl MorphologyKind {
    pub fn of(kind: grana_scene::MorphologyKind) -> Self {
        match kind {
            grana_scene::MorphologyKind::Dilate => Self::Dilate,
            grana_scene::MorphologyKind::Erode => Self::Erode,
            grana_scene::MorphologyKind::Open => Self::Open,
            grana_scene::MorphologyKind::Close => Self::Close,
            grana_scene::MorphologyKind::TopHat => Self::TopHat,
            grana_scene::MorphologyKind::BlackHat => Self::BlackHat,
        }
    }

    pub fn kind(self) -> grana_scene::MorphologyKind {
        match self {
            Self::Dilate => grana_scene::MorphologyKind::Dilate,
            Self::Erode => grana_scene::MorphologyKind::Erode,
            Self::Open => grana_scene::MorphologyKind::Open,
            Self::Close => grana_scene::MorphologyKind::Close,
            Self::TopHat => grana_scene::MorphologyKind::TopHat,
            Self::BlackHat => grana_scene::MorphologyKind::BlackHat,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MorphologySpec {
    pub(crate) channel: String,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) intensity: [f32; 2],
    pub(crate) operator: MorphologyKind,
    pub(crate) radius: f32,
}

impl MorphologySpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_common(
            &self.channel,
            &self.name,
            self.tint,
            self.intensity,
            "morphology",
        )?;
        if !(self.radius.is_finite() && self.radius > 0.0) {
            return Err(ProtocolError::Invalid(format!(
                "the morphology channel {} shapes by a positive radius",
                self.name
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnhanceKind {
    Gradient,
    Tubeness,
    Dog,
}

impl EnhanceKind {
    pub fn of(kind: grana_scene::EnhanceKind) -> Self {
        match kind {
            grana_scene::EnhanceKind::Gradient => Self::Gradient,
            grana_scene::EnhanceKind::Tubeness => Self::Tubeness,
            grana_scene::EnhanceKind::Dog => Self::Dog,
        }
    }

    pub fn kind(self) -> grana_scene::EnhanceKind {
        match self {
            Self::Gradient => grana_scene::EnhanceKind::Gradient,
            Self::Tubeness => grana_scene::EnhanceKind::Tubeness,
            Self::Dog => grana_scene::EnhanceKind::Dog,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnhanceSpec {
    pub(crate) channel: String,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) intensity: [f32; 2],
    pub(crate) operator: EnhanceKind,
    pub(crate) sigma: f32,
}

impl EnhanceSpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_common(
            &self.channel,
            &self.name,
            self.tint,
            self.intensity,
            "enhancement",
        )?;
        if !(self.sigma.is_finite() && self.sigma > 0.0) {
            return Err(ProtocolError::Invalid(format!(
                "the enhancement channel {} measures a positive sigma",
                self.name
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackgroundSpec {
    pub(crate) channel: String,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) intensity: [f32; 2],
    pub(crate) radius: f32,
}

impl BackgroundSpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_common(
            &self.channel,
            &self.name,
            self.tint,
            self.intensity,
            "background",
        )?;
        if !(self.radius.is_finite() && self.radius > 0.0) {
            return Err(ProtocolError::Invalid(format!(
                "the background channel {} measures a positive radius",
                self.name
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RatioSpec {
    pub(crate) channel: String,
    pub(crate) denominator: String,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) intensity: [f32; 2],
}

impl RatioSpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_common(
            &self.channel,
            &self.name,
            self.tint,
            self.intensity,
            "ratio",
        )?;
        if self.denominator.trim().is_empty() {
            return Err(ProtocolError::Invalid(format!(
                "the ratio channel {} names a denominator channel",
                self.name
            )));
        }
        if self.denominator == self.channel {
            return Err(ProtocolError::Invalid(format!(
                "the ratio channel {} divides two distinct channels",
                self.name
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginSpec {
    pub(crate) channel: String,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) intensity: [f32; 2],
    pub(crate) plugin: String,
    pub(crate) sha256: grana_plugin_api::Digest,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) params: Vec<f32>,
}

impl PluginSpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_common(
            &self.channel,
            &self.name,
            self.tint,
            self.intensity,
            "plugin-processed",
        )?;
        if self.plugin.trim().is_empty() {
            return Err(ProtocolError::Invalid(format!(
                "the plugin-processed channel {} names no plugin",
                self.name
            )));
        }
        if self.params.iter().any(|value| !value.is_finite()) {
            return Err(ProtocolError::Invalid(format!(
                "the plugin-processed channel {} carries a non-finite parameter",
                self.name
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PixelOutputSpec {
    #[default]
    Target,
    Uncertainty,
}

impl PixelOutputSpec {
    fn is_target(&self) -> bool {
        *self == Self::Target
    }

    pub(crate) fn of(output: grana_scene::PixelOutput) -> Self {
        match output {
            grana_scene::PixelOutput::Target => Self::Target,
            grana_scene::PixelOutput::Uncertainty => Self::Uncertainty,
        }
    }

    pub(crate) fn output(self) -> grana_scene::PixelOutput {
        match self {
            Self::Target => grana_scene::PixelOutput::Target,
            Self::Uncertainty => grana_scene::PixelOutput::Uncertainty,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelStrokeSpec {
    pub(crate) frame: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) class: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) correction: bool,
    pub(crate) radius: f32,
    pub(crate) points: Vec<[f32; 3]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelModelSpec {
    pub(crate) mean: Vec<f64>,
    pub(crate) scale: Vec<f64>,
    pub(crate) weights: Vec<Vec<f64>>,
    pub(crate) bias: Vec<f64>,
    pub(crate) counts: Vec<u32>,
    pub(crate) accuracy: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelClassifierSpec {
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) channels: Vec<String>,
    pub(crate) classes: Vec<String>,
    #[serde(default, skip_serializing_if = "is_usize_zero")]
    pub(crate) target: usize,
    #[serde(default, skip_serializing_if = "PixelOutputSpec::is_target")]
    pub(crate) output: PixelOutputSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sigma: Option<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) strokes: Vec<PixelStrokeSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<PixelModelSpec>,
}

impl PixelClassifierSpec {
    fn feature_count(&self) -> usize {
        self.channels.len() * if self.sigma.is_some() { 2 } else { 1 }
    }

    fn checked(&self) -> Result<(), ProtocolError> {
        derived_named(
            self.channels.first().map_or("", String::as_str),
            &self.name,
            self.tint,
            "pixel classifier",
        )?;
        if self.channels.is_empty() {
            return Err(ProtocolError::Invalid(format!(
                "the pixel classifier {} reads at least one channel",
                self.name
            )));
        }
        for (index, channel) in self.channels.iter().enumerate() {
            if self.channels[..index].contains(channel) {
                return Err(ProtocolError::Invalid(format!(
                    "the pixel classifier {} lists the channel {channel} twice",
                    self.name
                )));
            }
        }
        if self.classes.len() < 2
            || self.classes.len() > grana_scene::PIXEL_CLASS_LIMIT
            || self.classes.iter().any(|name| name.trim().is_empty())
            || self
                .classes
                .iter()
                .enumerate()
                .any(|(index, name)| self.classes[..index].contains(name))
        {
            return Err(ProtocolError::Invalid(format!(
                "the pixel classifier {} names at least two distinct non-empty classes",
                self.name
            )));
        }
        if self.target >= self.classes.len() {
            return Err(ProtocolError::Invalid(format!(
                "the pixel classifier {} maps a class outside its class list",
                self.name
            )));
        }
        if let Some(sigma) = self.sigma
            && !(sigma.is_finite() && sigma > 0.0)
        {
            return Err(ProtocolError::Invalid(format!(
                "the pixel classifier {} blurs by a positive distance",
                self.name
            )));
        }
        for stroke in &self.strokes {
            if !(stroke.radius.is_finite() && stroke.radius > 0.0) {
                return Err(ProtocolError::Invalid(format!(
                    "the pixel classifier {} carries a stroke without a positive radius",
                    self.name
                )));
            }
            if stroke
                .class
                .is_some_and(|class| class as usize >= self.classes.len())
            {
                return Err(ProtocolError::Invalid(format!(
                    "the pixel classifier {} carries a stroke of an unknown class",
                    self.name
                )));
            }
            if stroke.points.is_empty()
                || stroke.points.len() > grana_scene::PIXEL_STROKE_LIMIT
                || stroke
                    .points
                    .iter()
                    .flatten()
                    .any(|value| !value.is_finite())
            {
                return Err(ProtocolError::Invalid(format!(
                    "the pixel classifier {} carries a malformed stroke",
                    self.name
                )));
            }
        }
        if let Some(model) = &self.model {
            let features = self.feature_count();
            if model.mean.len() != features
                || model.scale.len() != features
                || model.weights.len() != self.classes.len()
                || model.weights.iter().any(|row| row.len() != features)
                || model.bias.len() != self.classes.len()
                || model.counts.len() != self.classes.len()
            {
                return Err(ProtocolError::Invalid(format!(
                    "the pixel classifier {} keeps one coefficient per feature and class",
                    self.name
                )));
            }
            if !model
                .mean
                .iter()
                .chain(&model.scale)
                .chain(model.weights.iter().flatten())
                .chain(&model.bias)
                .all(|value| value.is_finite())
            {
                return Err(ProtocolError::Invalid(format!(
                    "the pixel classifier {} keeps finite coefficients",
                    self.name
                )));
            }
            if model.scale.iter().any(|value| *value <= 0.0) {
                return Err(ProtocolError::Invalid(format!(
                    "the pixel classifier {} scales its features by positive factors",
                    self.name
                )));
            }
            if !model.accuracy.is_finite() {
                return Err(ProtocolError::Invalid(format!(
                    "the pixel classifier {} records a finite accuracy",
                    self.name
                )));
            }
        }
        Ok(())
    }
}

fn derived_common(
    channel: &str,
    name: &str,
    tint: [f32; 3],
    intensity: [f32; 2],
    label: &str,
) -> Result<(), ProtocolError> {
    derived_named(channel, name, tint, label)?;
    if !(intensity[0].is_finite() && intensity[1].is_finite()) || intensity[0] >= intensity[1] {
        return Err(ProtocolError::Invalid(format!(
            "the intensity range of the {label} channel {name} is unordered"
        )));
    }
    Ok(())
}

fn derived_named(
    channel: &str,
    name: &str,
    tint: [f32; 3],
    label: &str,
) -> Result<(), ProtocolError> {
    for (field, value) in [("channel", channel), ("name", name)] {
        if value.trim().is_empty() {
            return Err(ProtocolError::Invalid(format!(
                "a {label} channel names a {field}"
            )));
        }
    }
    if tint.iter().any(|value| !(0.0..=1.0).contains(value)) {
        return Err(ProtocolError::Invalid(format!(
            "the tint of the {label} channel {name} is not an srgb triple"
        )));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermSpec {
    pub(crate) channel: String,
    pub(crate) coefficient: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinearSpec {
    pub(crate) terms: Vec<TermSpec>,
    #[serde(default, skip_serializing_if = "is_f32_zero")]
    pub(crate) offset: f32,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) intensity: [f32; 2],
}

impl LinearSpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_common(
            self.terms.first().map_or("", |term| term.channel.as_str()),
            &self.name,
            self.tint,
            self.intensity,
            "linear",
        )?;
        if self.terms.is_empty()
            || (self.terms.len() == 1 && self.offset == 0.0 && self.terms[0].coefficient == 1.0)
        {
            return Err(ProtocolError::Invalid(format!(
                "the linear channel {} is not the identity of one channel",
                self.name
            )));
        }
        for term in &self.terms {
            if term.channel.trim().is_empty() {
                return Err(ProtocolError::Invalid(
                    "a linear channel names a channel".to_string(),
                ));
            }
            if !term.coefficient.is_finite() {
                return Err(ProtocolError::Invalid(format!(
                    "the linear channel {} weights a channel by a finite coefficient",
                    self.name
                )));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BooleanOperator {
    And,
    Or,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetOperator {
    Intersect,
    Difference,
    Union,
}

impl SetOperator {
    pub fn operator(self) -> grana_scene::SetOperator {
        match self {
            Self::Intersect => grana_scene::SetOperator::Intersect,
            Self::Difference => grana_scene::SetOperator::Difference,
            Self::Union => grana_scene::SetOperator::Union,
        }
    }

    pub fn of(operator: grana_scene::SetOperator) -> Self {
        match operator {
            grana_scene::SetOperator::Intersect => Self::Intersect,
            grana_scene::SetOperator::Difference => Self::Difference,
            grana_scene::SetOperator::Union => Self::Union,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Intersect => "intersect",
            Self::Difference => "difference",
            Self::Union => "union",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BooleanSpec {
    pub(crate) operator: BooleanOperator,
    pub(crate) channels: Vec<String>,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
}

impl BooleanSpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_named(
            self.channels.first().map_or("", String::as_str),
            &self.name,
            self.tint,
            "boolean",
        )?;
        if self.channels.len() < 2 {
            return Err(ProtocolError::Invalid(format!(
                "the boolean channel {} combines two channels",
                self.name
            )));
        }
        for (index, channel) in self.channels.iter().enumerate() {
            if channel.trim().is_empty() {
                return Err(ProtocolError::Invalid(
                    "a boolean channel names a channel".to_string(),
                ));
            }
            if self.channels[..index].contains(channel) {
                return Err(ProtocolError::Invalid(format!(
                    "the boolean channel {} combines the channel {channel} twice",
                    self.name
                )));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistanceSpec {
    pub(crate) channel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) set: Option<String>,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) intensity: [f32; 2],
    pub(crate) max_distance: f32,
}

impl DistanceSpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_common(
            &self.channel,
            &self.name,
            self.tint,
            self.intensity,
            "distance",
        )?;
        if !(self.max_distance.is_finite() && self.max_distance > 0.0) {
            return Err(ProtocolError::Invalid(format!(
                "the distance channel {} caps its range at a positive distance",
                self.name
            )));
        }
        if self.intensity[0] != 0.0 || self.intensity[1] != self.max_distance {
            return Err(ProtocolError::Invalid(format!(
                "the distance channel {} spans zero to its range",
                self.name
            )));
        }
        if self.set.as_ref().is_some_and(|set| set.trim().is_empty()) {
            return Err(ProtocolError::Invalid(format!(
                "the distance channel {} names an object set",
                self.name
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriftSpec {
    pub(crate) channel: String,
    #[serde(default, skip_serializing_if = "is_u32_zero")]
    pub(crate) reference: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lattice: Option<LatticeSpec>,
    pub(crate) warps: Vec<WarpSpec>,
}

impl DriftSpec {
    pub fn channel(&self) -> &str {
        &self.channel
    }

    pub fn reference(&self) -> u32 {
        self.reference
    }

    pub fn lattice(&self) -> Option<&LatticeSpec> {
        self.lattice.as_ref()
    }

    pub fn warps(&self) -> &[WarpSpec] {
        &self.warps
    }

    pub fn checked(&self) -> Result<(), ProtocolError> {
        if self.warps.is_empty() {
            return Err(ProtocolError::Invalid(
                "the drift correction carries no frame warps".to_string(),
            ));
        }
        if self.reference as usize >= self.warps.len() {
            return Err(ProtocolError::Invalid(format!(
                "the drift reference frame {} is not one of the aligned frames",
                self.reference
            )));
        }
        let limit = grana_scene::Drift::LIMIT;
        let mut deformed = false;
        for (index, warp) in self.warps.iter().enumerate() {
            match warp {
                WarpSpec::Shift { offset } => {
                    if offset
                        .iter()
                        .any(|value| !value.is_finite() || value.abs() > limit)
                    {
                        return Err(ProtocolError::Invalid(format!(
                            "the drift offset of frame {} stays inside the volume",
                            index + 1
                        )));
                    }
                }
                WarpSpec::Field { values } => {
                    deformed = true;
                    let lattice = self.lattice.as_ref().ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "the deformation of frame {} names no displacement lattice",
                            index + 1
                        ))
                    })?;
                    let count =
                        lattice.dims[0] as u64 * lattice.dims[1] as u64 * lattice.dims[2] as u64;
                    if count != values.len() as u64 {
                        return Err(ProtocolError::Invalid(format!(
                            "frame {} holds {} displacement nodes and its lattice holds {count}",
                            index + 1,
                            values.len()
                        )));
                    }
                    if values
                        .iter()
                        .flatten()
                        .any(|value| !value.is_finite() || value.abs() > limit)
                    {
                        return Err(ProtocolError::Invalid(format!(
                            "the deformation of frame {} stays inside the volume",
                            index + 1
                        )));
                    }
                }
                WarpSpec::Affine { matrix, offset } => {
                    if matrix
                        .iter()
                        .flatten()
                        .chain(offset.iter())
                        .any(|value| !value.is_finite() || value.abs() > limit)
                    {
                        return Err(ProtocolError::Invalid(format!(
                            "the affine warp of frame {} stays inside the volume",
                            index + 1
                        )));
                    }
                }
            }
        }
        if let Some(lattice) = &self.lattice {
            lattice.checked(deformed)?;
        }
        let built = self
            .built()
            .map_err(|fault| ProtocolError::Invalid(fault.to_string()))?;
        if !built[self.reference as usize].identity() {
            return Err(ProtocolError::Invalid(
                "the drift reference frame holds still".to_string(),
            ));
        }
        Ok(())
    }

    pub fn built(&self) -> Result<Vec<Warp>, grana_i18n::Fault> {
        let mut warps = Vec::with_capacity(self.warps.len());
        for (index, warp) in self.warps.iter().enumerate() {
            warps.push(match warp {
                WarpSpec::Shift { offset } => Warp::shift(*offset),
                WarpSpec::Affine { matrix, offset } => Warp::affine(*matrix, *offset),
                WarpSpec::Field { values } => {
                    let lattice = self
                        .lattice
                        .as_ref()
                        .ok_or(grana_i18n::Fault::DeformLatticeMissing { frame: index + 1 })?;
                    let count =
                        lattice.dims[0] as u64 * lattice.dims[1] as u64 * lattice.dims[2] as u64;
                    if count != values.len() as u64 {
                        return Err(grana_i18n::Fault::DeformLatticeCount {
                            frame: index + 1,
                            nodes: values.len() as u64,
                            lattice: count,
                        });
                    }
                    Warp::field(
                        Grid::new(lattice.dims, lattice.origin, lattice.step, values.clone())
                            .interpolated(lattice.interpolation),
                    )
                }
            });
        }
        Ok(warps)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistrationSpec {
    pub(crate) reference: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lattice: Option<LatticeSpec>,
    pub(crate) warps: Vec<WarpSpec>,
}

impl RegistrationSpec {
    pub fn reference(&self) -> &str {
        &self.reference
    }

    pub fn lattice(&self) -> Option<&LatticeSpec> {
        self.lattice.as_ref()
    }

    pub fn warps(&self) -> &[WarpSpec] {
        &self.warps
    }

    pub fn checked(&self) -> Result<(), ProtocolError> {
        if self.warps.is_empty() {
            return Err(ProtocolError::Invalid(
                "the channel registration carries no channel warps".to_string(),
            ));
        }
        let mut deformed = false;
        for (index, warp) in self.warps.iter().enumerate() {
            match warp {
                WarpSpec::Shift { offset: shift } => {
                    if shift.iter().any(|value| {
                        !value.is_finite() || value.abs() > grana_scene::Registration::LIMIT
                    }) {
                        return Err(ProtocolError::Invalid(format!(
                            "the registration offset of channel {} stays inside the volume",
                            index + 1
                        )));
                    }
                }
                WarpSpec::Field { values } => {
                    deformed = true;
                    let lattice = self.lattice.as_ref().ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "the deformation of channel {} names no displacement lattice",
                            index + 1
                        ))
                    })?;
                    if lattice.nodes() != values.len() as u64 {
                        return Err(ProtocolError::Invalid(format!(
                            "channel {} holds {} displacement nodes and its lattice holds {}",
                            index + 1,
                            values.len(),
                            lattice.nodes()
                        )));
                    }
                    if values.iter().flatten().any(|value| {
                        !value.is_finite() || value.abs() > grana_scene::Registration::LIMIT
                    }) {
                        return Err(ProtocolError::Invalid(format!(
                            "the deformation of channel {} stays inside the volume",
                            index + 1
                        )));
                    }
                }
                WarpSpec::Affine { matrix, offset } => {
                    if matrix.iter().flatten().chain(offset.iter()).any(|value| {
                        !value.is_finite() || value.abs() > grana_scene::Registration::LIMIT
                    }) {
                        return Err(ProtocolError::Invalid(format!(
                            "the affine warp of channel {} stays inside the volume",
                            index + 1
                        )));
                    }
                }
            }
        }
        if let Some(lattice) = &self.lattice {
            lattice.checked(deformed)?;
        }
        Ok(())
    }

    pub fn built(&self) -> Result<Vec<Warp>, grana_i18n::Fault> {
        let mut warps = Vec::with_capacity(self.warps.len());
        for (index, warp) in self.warps.iter().enumerate() {
            warps.push(match warp {
                WarpSpec::Shift { offset } => Warp::shift(*offset),
                WarpSpec::Affine { matrix, offset } => Warp::affine(*matrix, *offset),
                WarpSpec::Field { values } => {
                    let lattice = self.lattice.as_ref().ok_or(
                        grana_i18n::Fault::RegistrationLatticeMissing { channel: index + 1 },
                    )?;
                    if lattice.nodes() != values.len() as u64 {
                        return Err(grana_i18n::Fault::RegistrationLatticeCount {
                            channel: index + 1,
                            nodes: values.len() as u64,
                            lattice: lattice.nodes(),
                        });
                    }
                    Warp::field(
                        Grid::new(lattice.dims, lattice.origin, lattice.step, values.clone())
                            .interpolated(lattice.interpolation),
                    )
                }
            });
        }
        Ok(warps)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LatticeSpec {
    pub(crate) dims: [u32; 3],
    pub(crate) origin: [f32; 3],
    pub(crate) step: [f32; 3],
    #[serde(default, skip_serializing_if = "grana_warp::Interpolation::is_linear")]
    pub(crate) interpolation: Interpolation,
}

impl LatticeSpec {
    fn nodes(&self) -> u64 {
        self.dims[0] as u64 * self.dims[1] as u64 * self.dims[2] as u64
    }

    fn checked(&self, deformed: bool) -> Result<(), ProtocolError> {
        if self.dims.contains(&0) {
            return Err(ProtocolError::Invalid(
                "the displacement lattice spans at least one node per axis".to_string(),
            ));
        }
        if self.origin.iter().any(|value| !value.is_finite()) {
            return Err(ProtocolError::Invalid(
                "the displacement lattice starts at a finite world point".to_string(),
            ));
        }
        if self
            .step
            .iter()
            .any(|value| !value.is_finite() || *value == 0.0)
        {
            return Err(ProtocolError::Invalid(
                "the displacement lattice steps by a nonzero world distance".to_string(),
            ));
        }
        if !deformed {
            return Err(ProtocolError::Invalid(
                "the displacement lattice carries no deformation".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum WarpSpec {
    Shift {
        offset: [f32; 3],
    },
    Field {
        values: Vec<[f32; 3]>,
    },
    Affine {
        matrix: [[f32; 3]; 3],
        offset: [f32; 3],
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BleachSpec {
    pub(crate) channel: String,
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) intensity: [f32; 2],
}

impl BleachSpec {
    fn checked(&self) -> Result<(), ProtocolError> {
        derived_common(
            &self.channel,
            &self.name,
            self.tint,
            self.intensity,
            "bleach corrected",
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) statistic: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) child: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) external: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) shift: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetSpec {
    pub(crate) key: String,
    pub(crate) name: String,
    pub(crate) color: [f32; 3],
    #[serde(default = "truth", skip_serializing_if = "is_true")]
    pub(crate) visible: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) labels: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) label: Option<MetricSpec>,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub(crate) opacity: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) material: Option<MaterialSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) color_by: Option<ColorSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) track_by: Option<ColorSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) classifier: Option<ClassifierSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) grouping: Option<GroupSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) external: Vec<ExternalColumnSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) formulas: Vec<FormulaSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) object_coloc: Option<PairSpec>,
    pub(crate) source: SourceSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mask: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) track: Option<TrackSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) curation: Option<CurationSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) measure: Option<MeasureSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) meshes: Vec<MeshFormat>,
}

impl SetSpec {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn source(&self) -> &SourceSpec {
        &self.source
    }

    pub fn meshes(&self) -> &[MeshFormat] {
        &self.meshes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoleculesSpec {
    pub(crate) frames: [u32; 2],
    pub(crate) pixel: f32,
    pub(crate) blur: f32,
    #[serde(default, skip_serializing_if = "is_f32_zero")]
    pub(crate) depth: f32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) projected: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) clustered: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) group_colored: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) min_photons: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max_precision: Option<f32>,
    pub(crate) radius: f32,
    pub(crate) dark: u32,
    pub(crate) minimum: u32,
}

impl MoleculesSpec {
    pub fn clustered(&self) -> bool {
        self.clustered
    }

    pub fn projected(&self) -> bool {
        self.projected
    }

    pub fn group_colored(&self) -> bool {
        self.group_colored
    }
}

impl MoleculesSpec {
    pub fn of(source: &grana_scene::LocalizationSource) -> Self {
        let spec = source.spec();
        let clusters = source.clusters();
        let filter = spec.filter();
        Self {
            frames: spec.frames(),
            pixel: spec.pixel(),
            blur: spec.blur(),
            depth: spec.depth(),
            projected: source.projected(),
            clustered: source.clustered(),
            group_colored: source.group_colored(),
            min_photons: (filter.photons() > 0.0).then_some(filter.photons()),
            max_precision: (filter.precision() > 0.0).then_some(filter.precision()),
            radius: clusters.radius(),
            dark: clusters.dark(),
            minimum: clusters.minimum(),
        }
    }

    pub fn localization(&self) -> grana_object::LocalizationSpec {
        grana_object::LocalizationSpec::new(self.frames, self.pixel, self.blur)
            .at_depth(self.depth)
            .at_filter(self.filter())
    }

    pub fn clusters(&self) -> grana_object::ClusterSpec {
        grana_object::ClusterSpec::new(self.radius, self.dark, self.minimum)
    }

    pub fn filter(&self) -> grana_object::LocalizationFilter {
        grana_object::LocalizationFilter::new(
            self.min_photons.unwrap_or(0.0),
            self.max_precision.unwrap_or(0.0),
        )
    }

    fn checked(&self, set: &str) -> Result<(), ProtocolError> {
        let invalid =
            |detail: String| Err(ProtocolError::Invalid(format!("the set {set} {detail}")));
        if self.frames[0] > self.frames[1] {
            return invalid("renders a frame range that ends before it starts".to_string());
        }
        if !(grana_object::LocalizationSpec::PIXEL_MINIMUM
            ..=grana_object::LocalizationSpec::PIXEL_MAXIMUM)
            .contains(&self.pixel)
        {
            return invalid("renders at an unsupported pixel size".to_string());
        }
        if !(0.0..=grana_object::LocalizationSpec::BLUR_MAXIMUM).contains(&self.blur) {
            return invalid("blurs by an unsupported width".to_string());
        }
        if !(0.0..=grana_object::LocalizationSpec::DEPTH_MAXIMUM).contains(&self.depth) {
            return invalid("slices an unsupported depth".to_string());
        }
        if self.min_photons.is_some_and(|photons| {
            !(0.0..=grana_object::LocalizationFilter::PHOTONS_MAXIMUM).contains(&photons)
        }) {
            return invalid("filters localizations by an unsupported photon count".to_string());
        }
        if self.max_precision.is_some_and(|precision| {
            !(0.0..=grana_object::LocalizationFilter::PRECISION_MAXIMUM).contains(&precision)
        }) {
            return invalid("filters localizations by an unsupported precision".to_string());
        }
        if !(grana_object::ClusterSpec::RADIUS_MINIMUM..=grana_object::ClusterSpec::RADIUS_MAXIMUM)
            .contains(&self.radius)
        {
            return invalid("clusters within an unsupported radius".to_string());
        }
        if self.dark > grana_object::ClusterSpec::DARK_MAXIMUM {
            return invalid("clusters over an unsupported count of dark frames".to_string());
        }
        if self.minimum == 0 || self.minimum > grana_object::ClusterSpec::MINIMUM_MAXIMUM {
            return invalid("clusters with an unsupported minimum of localizations".to_string());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositionSpec {
    pub(crate) sets: Vec<String>,
}

impl CompositionSpec {
    pub fn sets(&self) -> &[String] {
        &self.sets
    }
}

impl CompositionSpec {
    pub const FILE: &'static str = "composite-superres.ome.tif";

    pub fn checked(&self) -> Result<(), ProtocolError> {
        if self.sets.len() < 2 {
            return Err(ProtocolError::Invalid(
                "a super-resolution composition layers at least two object sets".to_string(),
            ));
        }
        if self
            .sets
            .iter()
            .enumerate()
            .any(|(index, set)| self.sets[..index].contains(set))
        {
            return Err(ProtocolError::Invalid(
                "a super-resolution composition layers each object set once".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum SourceSpec {
    Spots {
        channel: String,
        diameter: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diameter_y: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diameter_z: Option<f32>,
        contrast: f32,
    },
    Surfaces {
        channel: String,
        threshold: f32,
        #[serde(default, skip_serializing_if = "is_false")]
        threshold_absolute: bool,
        grain: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grain_y: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grain_z: Option<f32>,
        split: f32,
        min_volume: f32,
        opening: f32,
        closing: f32,
        min_sphericity: f32,
        min_mean_intensity: f32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        seeds: Vec<Vec<[f32; 3]>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed_source: Option<String>,
    },
    Filaments {
        channel: String,
        threshold: f32,
        #[serde(default, skip_serializing_if = "is_false")]
        threshold_absolute: bool,
        min_length: f32,
        #[serde(default, skip_serializing_if = "is_f32_zero")]
        min_diameter: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_diameter: Option<f32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        seeds: Vec<Vec<[f32; 3]>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed_source: Option<String>,
    },
    Cells {
        channel: String,
        reach: f32,
        grain: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grain_y: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grain_z: Option<f32>,
        seed_source: String,
    },
    Segments {
        channel: String,
        foreground: f32,
        density: f32,
        min_volume: f32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        seeds: Vec<Vec<[f32; 3]>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed_source: Option<String>,
    },
    Labels {
        label: String,
    },
    External {
        file: String,
    },
    Localizations {
        channel: String,
        file: String,
        molecules: MoleculesSpec,
    },
    FrameLocalizations {
        channel: String,
        diameter: f32,
        contrast: f32,
        molecules: MoleculesSpec,
    },
    Empty {
        object: String,
        channel: String,
    },
    Filtered {
        source: String,
        #[serde(default = "objects", skip_serializing_if = "is_objects")]
        group: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        filters: Vec<FilterSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lasso: Option<LassoSpec>,
    },
    Copy {
        source: String,
    },
    Edited {
        source: String,
        edits: Vec<SurfaceEditSpec>,
    },
    FilamentEdited {
        source: String,
        edits: Vec<FilamentEditSpec>,
    },
    Spines {
        source: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        edits: Vec<SpineEditSpec>,
    },
    SpotEdited {
        source: String,
        edits: Vec<SpotEditSpec>,
    },
    Masked {
        source: String,
        edits: Vec<MaskEditSpec>,
    },
    Transformed {
        source: String,
        plugin: String,
        sha256: grana_plugin_api::Digest,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        params: Vec<f32>,
    },
    Merged {
        parts: Vec<PartSpec>,
    },
    Boolean {
        operator: SetOperator,
        left: String,
        right: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartSpec {
    pub(crate) name: String,
    pub(crate) source: SourceSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) curation: Option<CurationSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassifierSpec {
    pub(crate) features: Vec<String>,
    pub(crate) classes: Vec<String>,
    pub(crate) mean: Vec<f64>,
    pub(crate) scale: Vec<f64>,
    pub(crate) weights: Vec<Vec<f64>>,
    pub(crate) bias: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) counts: Vec<u32>,
    #[serde(default, skip_serializing_if = "is_f32_zero")]
    pub(crate) accuracy: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) corrections: Vec<ClassifierCorrectionSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassifierCorrectionSpec {
    pub(crate) object: u32,
    pub(crate) class: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum GroupSpec {
    Threshold { threshold: f32 },
    Quantile { column: String, classes: u32 },
    Category { column: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasureSpec {
    pub(crate) group: String,
    pub(crate) aggregate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
    #[serde(default = "truth", skip_serializing_if = "is_true")]
    pub(crate) visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) view: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) axes: Option<[String; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lasso: Option<LassoSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) filters: Vec<FilterSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) compare: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sort: Option<SortSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) plugin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sha256: Option<grana_plugin_api::Digest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) plugin_params: Vec<f32>,
}

impl MeasureSpec {
    pub fn sort(&self) -> Option<&SortSpec> {
        self.sort.as_ref()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LassoSpec {
    pub(crate) x: String,
    pub(crate) y: String,
    pub(crate) points: Vec<[f32; 2]>,
}

impl LassoSpec {
    pub fn x(&self) -> &str {
        &self.x
    }

    pub fn y(&self) -> &str {
        &self.y
    }

    pub fn points(&self) -> &[[f32; 2]] {
        &self.points
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SortSpec {
    pub(crate) column: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) descending: bool,
}

impl SortSpec {
    pub fn column(&self) -> &str {
        &self.column
    }

    pub fn descending(&self) -> bool {
        self.descending
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterSpec {
    pub(crate) column: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) minimum: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) maximum: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) categories: Option<Vec<u32>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurationSpec {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) removed: Vec<RemovalSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) hidden: Vec<HiddenSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) edits: Vec<EditSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemovalSpec {
    pub(crate) frame: u32,
    pub(crate) anchors: Vec<AnchorSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiddenSpec {
    pub(crate) frame: u32,
    pub(crate) anchors: Vec<AnchorSpec>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnchorSpec {
    pub(crate) position: [f32; 3],
    pub(crate) low: [f32; 3],
    pub(crate) high: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeSpec {
    pub(crate) frame: u32,
    pub(crate) position: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum EditSpec {
    Cut {
        node: NodeSpec,
    },
    Join {
        source: NodeSpec,
        target: NodeSpec,
    },
    Divide {
        parent: NodeSpec,
        first: NodeSpec,
        second: NodeSpec,
    },
    Merge {
        first: NodeSpec,
        second: NodeSpec,
        child: NodeSpec,
    },
    Reparent {
        child: NodeSpec,
        parent: NodeSpec,
    },
    Detach {
        child: NodeSpec,
    },
}

impl CurationSpec {
    pub fn of(curation: &grana_scene::Curation) -> Option<Self> {
        if curation.is_empty() {
            return None;
        }
        let removed = curation
            .removed()
            .iter()
            .enumerate()
            .filter(|(_, anchors)| !anchors.is_empty())
            .map(|(frame, anchors)| RemovalSpec {
                frame: frame as u32,
                anchors: anchors
                    .iter()
                    .map(|anchor| AnchorSpec::of(*anchor))
                    .collect(),
            })
            .collect();
        let hidden = curation
            .hidden()
            .iter()
            .enumerate()
            .filter(|(_, anchors)| !anchors.is_empty())
            .map(|(frame, anchors)| HiddenSpec {
                frame: frame as u32,
                anchors: anchors
                    .iter()
                    .map(|anchor| AnchorSpec::of(*anchor))
                    .collect(),
            })
            .collect();
        let edits = curation.edits().iter().map(EditSpec::of).collect();
        Some(Self {
            removed,
            hidden,
            edits,
        })
    }

    pub fn curation(
        &self,
        set: &grana_scene::ObjectSet,
    ) -> Result<grana_scene::Curation, grana_i18n::Fault> {
        let frames = set.frame_count() as usize;
        let mut removed = vec![Vec::new(); frames];
        for spec in &self.removed {
            let Some(slot) = removed.get_mut(spec.frame as usize) else {
                return Err(grana_i18n::Fault::ProtocolRemovedFrame {
                    frame: spec.frame,
                    frames,
                });
            };
            *slot = spec.anchors.iter().map(|anchor| anchor.anchor()).collect();
        }
        let mut hidden = vec![Vec::new(); frames];
        for spec in &self.hidden {
            let Some(slot) = hidden.get_mut(spec.frame as usize) else {
                return Err(grana_i18n::Fault::ProtocolHiddenFrame {
                    frame: spec.frame,
                    frames,
                });
            };
            *slot = spec.anchors.iter().map(|anchor| anchor.anchor()).collect();
        }
        let mut edits = Vec::with_capacity(self.edits.len());
        for edit in &self.edits {
            edits.push(edit.edit(|time, position| {
                let Some(frame) = set.frame_shared(time)? else {
                    return Ok(None);
                };
                let Some(object) =
                    grana_object::match_anchor(&frame.anchors(), position, set.voxel())
                else {
                    return Ok(None);
                };
                Ok(frame.id_of(object))
            })?);
        }
        grana_scene::Curation::restored(frames, &removed, &hidden, &edits)
    }
}

impl AnchorSpec {
    fn of(anchor: grana_scene::ObjectAnchor) -> Self {
        let bounds = anchor.bounds();
        Self {
            position: anchor.position(),
            low: bounds.min(),
            high: bounds.max(),
        }
    }

    fn anchor(self) -> grana_scene::ObjectAnchor {
        grana_scene::ObjectAnchor::new(
            self.position,
            grana_geometry::Bounds::new(self.low, self.high),
        )
    }
}

impl EditSpec {
    fn of(edit: &grana_scene::TrackEdit) -> Self {
        let node = |node: grana_scene::TrackAnchor| NodeSpec {
            frame: node.time(),
            position: node.position(),
        };
        match edit {
            grana_scene::TrackEdit::Cut(anchor) => Self::Cut {
                node: node(*anchor),
            },
            grana_scene::TrackEdit::Join { source, target } => Self::Join {
                source: node(*source),
                target: node(*target),
            },
            grana_scene::TrackEdit::Divide {
                parent,
                first,
                second,
            } => Self::Divide {
                parent: node(*parent),
                first: node(*first),
                second: node(*second),
            },
            grana_scene::TrackEdit::Merge {
                first,
                second,
                child,
            } => Self::Merge {
                first: node(*first),
                second: node(*second),
                child: node(*child),
            },
            grana_scene::TrackEdit::Reparent { child, parent } => Self::Reparent {
                child: node(*child),
                parent: node(*parent),
            },
            grana_scene::TrackEdit::Detach { child } => Self::Detach {
                child: node(*child),
            },
        }
    }

    pub fn edit(
        self,
        mut resolve: impl FnMut(
            u32,
            [f32; 3],
        ) -> Result<Option<grana_object::ObjectId>, grana_i18n::Fault>,
    ) -> Result<grana_scene::TrackEdit, grana_i18n::Fault> {
        let mut node = |spec: NodeSpec| -> Result<grana_scene::TrackAnchor, grana_i18n::Fault> {
            let id =
                resolve(spec.frame, spec.position)?.ok_or(grana_i18n::Fault::TrackEditObject {
                    frame: spec.frame,
                    position: spec.position,
                })?;
            Ok(grana_scene::TrackAnchor::new(spec.frame, id, spec.position))
        };
        match self {
            Self::Cut { node: spec } => Ok(grana_scene::TrackEdit::Cut(node(spec)?)),
            Self::Join { source, target } => Ok(grana_scene::TrackEdit::Join {
                source: node(source)?,
                target: node(target)?,
            }),
            Self::Divide {
                parent,
                first,
                second,
            } => Ok(grana_scene::TrackEdit::Divide {
                parent: node(parent)?,
                first: node(first)?,
                second: node(second)?,
            }),
            Self::Merge {
                first,
                second,
                child,
            } => Ok(grana_scene::TrackEdit::Merge {
                first: node(first)?,
                second: node(second)?,
                child: node(child)?,
            }),
            Self::Reparent { child, parent } => Ok(grana_scene::TrackEdit::Reparent {
                child: node(child)?,
                parent: node(parent)?,
            }),
            Self::Detach { child } => Ok(grana_scene::TrackEdit::Detach {
                child: node(child)?,
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum SurfaceEditSpec {
    Merge {
        frame: u32,
        anchors: Vec<AnchorSpec>,
    },
    Split {
        frame: u32,
        anchor: AnchorSpec,
    },
}

impl SurfaceEditSpec {
    pub fn frame(&self) -> u32 {
        match self {
            Self::Merge { frame, .. } | Self::Split { frame, .. } => *frame,
        }
    }

    pub(super) fn of(edit: &grana_scene::SurfaceEdit) -> Self {
        let anchors = || {
            edit.anchors()
                .iter()
                .map(|anchor| AnchorSpec::of(*anchor))
                .collect::<Vec<_>>()
        };
        match edit.kind() {
            grana_scene::SurfaceEditKind::Merge => Self::Merge {
                frame: edit.frame(),
                anchors: anchors(),
            },
            grana_scene::SurfaceEditKind::Split => Self::Split {
                frame: edit.frame(),
                anchor: AnchorSpec::of(edit.anchors()[0]),
            },
        }
    }

    pub(super) fn edit(self) -> Result<grana_scene::SurfaceEdit, grana_i18n::Fault> {
        match self {
            Self::Merge { frame, anchors } => grana_scene::SurfaceEdit::restored(
                frame,
                grana_scene::SurfaceEditKind::Merge,
                anchors.iter().map(|anchor| anchor.anchor()).collect(),
            ),
            Self::Split { frame, anchor } => grana_scene::SurfaceEdit::restored(
                frame,
                grana_scene::SurfaceEditKind::Split,
                vec![anchor.anchor()],
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FilamentEditSpec {
    TrimRoot {
        frame: u32,
        anchor: AnchorSpec,
        at: [f32; 3],
    },
    TrimBranch {
        frame: u32,
        anchor: AnchorSpec,
        at: [f32; 3],
    },
    Extend {
        frame: u32,
        anchor: AnchorSpec,
        at: [f32; 3],
        to: [f32; 3],
    },
    AddBranch {
        frame: u32,
        anchor: AnchorSpec,
        at: [f32; 3],
        to: [f32; 3],
        radius: f32,
    },
    RemoveBranch {
        frame: u32,
        anchor: AnchorSpec,
        at: [f32; 3],
    },
    Draw {
        frame: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor: Option<AnchorSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<[f32; 3]>,
        points: Vec<[f32; 3]>,
        radius: f32,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum SpineEditSpec {
    Add {
        frame: u32,
        base: [f32; 3],
        tip: [f32; 3],
        neck: f32,
        head: f32,
    },
    Remove {
        frame: u32,
        anchor: AnchorSpec,
    },
    Classify {
        frame: u32,
        anchor: AnchorSpec,
        class: String,
    },
}

impl SpineEditSpec {
    pub fn frame(&self) -> u32 {
        match self {
            Self::Add { frame, .. } | Self::Remove { frame, .. } | Self::Classify { frame, .. } => {
                *frame
            }
        }
    }

    pub(super) fn of(edit: &grana_scene::SpineEdit) -> Self {
        let frame = edit.frame();
        match edit.kind() {
            grana_scene::SpineEditKind::Add => Self::Add {
                frame,
                base: edit.base().expect("a spine addition carries a base"),
                tip: edit.tip().expect("a spine addition carries a tip"),
                neck: edit
                    .neck_diameter()
                    .expect("a spine addition carries a neck diameter"),
                head: edit
                    .head_diameter()
                    .expect("a spine addition carries a head diameter"),
            },
            grana_scene::SpineEditKind::Remove => Self::Remove {
                frame,
                anchor: AnchorSpec::of(edit.anchor().expect("a spine removal carries an anchor")),
            },
            grana_scene::SpineEditKind::Classify => Self::Classify {
                frame,
                anchor: AnchorSpec::of(
                    edit.anchor()
                        .expect("a spine classification carries an anchor"),
                ),
                class: edit
                    .class()
                    .expect("a spine classification carries a class")
                    .label()
                    .to_string(),
            },
        }
    }

    pub(super) fn edit(self) -> Result<grana_scene::SpineEdit, grana_i18n::Fault> {
        match self {
            Self::Add {
                frame,
                base,
                tip,
                neck,
                head,
            } => Ok(grana_scene::SpineEdit::add(frame, base, tip, neck, head)),
            Self::Remove { frame, anchor } => {
                Ok(grana_scene::SpineEdit::remove(frame, anchor.anchor()))
            }
            Self::Classify {
                frame,
                anchor,
                class,
            } => {
                let parsed = grana_scene::SpineKind::ALL
                    .into_iter()
                    .find(|kind| kind.label().eq_ignore_ascii_case(&class))
                    .ok_or_else(|| grana_i18n::Fault::SpineEditValue {
                        verb: "classification".to_string(),
                    })?;
                Ok(grana_scene::SpineEdit::classify(
                    frame,
                    anchor.anchor(),
                    parsed,
                ))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum SpotEditSpec {
    Add {
        frame: u32,
        center: [f32; 3],
        radius: f32,
    },
    Move {
        frame: u32,
        anchor: AnchorSpec,
        center: [f32; 3],
    },
    Resize {
        frame: u32,
        anchor: AnchorSpec,
        radius: f32,
    },
}

impl SpotEditSpec {
    pub fn frame(&self) -> u32 {
        match self {
            Self::Add { frame, .. } | Self::Move { frame, .. } | Self::Resize { frame, .. } => {
                *frame
            }
        }
    }

    pub(super) fn of(edit: &grana_scene::SpotEdit) -> Self {
        let frame = edit.frame();
        match edit.kind() {
            grana_scene::SpotEditKind::Add => Self::Add {
                frame,
                center: edit.center().expect("a spot addition carries a center"),
                radius: edit.radius().expect("a spot addition carries a radius"),
            },
            grana_scene::SpotEditKind::Move => Self::Move {
                frame,
                anchor: AnchorSpec::of(edit.object().expect("a spot move carries an anchor")),
                center: edit.center().expect("a spot move carries a center"),
            },
            grana_scene::SpotEditKind::Resize => Self::Resize {
                frame,
                anchor: AnchorSpec::of(edit.object().expect("a spot resize carries an anchor")),
                radius: edit.radius().expect("a spot resize carries a radius"),
            },
        }
    }

    pub(super) fn edit(self) -> Result<grana_scene::SpotEdit, grana_i18n::Fault> {
        match self {
            Self::Add {
                frame,
                center,
                radius,
            } => grana_scene::SpotEdit::restored(
                frame,
                grana_scene::SpotEditKind::Add,
                None,
                Some(center),
                Some(radius),
            ),
            Self::Move {
                frame,
                anchor,
                center,
            } => grana_scene::SpotEdit::restored(
                frame,
                grana_scene::SpotEditKind::Move,
                Some(anchor.anchor()),
                Some(center),
                None,
            ),
            Self::Resize {
                frame,
                anchor,
                radius,
            } => grana_scene::SpotEdit::restored(
                frame,
                grana_scene::SpotEditKind::Resize,
                Some(anchor.anchor()),
                None,
                Some(radius),
            ),
        }
    }
}

impl FilamentEditSpec {
    pub fn frame(&self) -> u32 {
        match self {
            Self::TrimRoot { frame, .. }
            | Self::TrimBranch { frame, .. }
            | Self::Extend { frame, .. }
            | Self::AddBranch { frame, .. }
            | Self::RemoveBranch { frame, .. }
            | Self::Draw { frame, .. } => *frame,
        }
    }

    pub(super) fn of(edit: &grana_scene::FilamentEdit) -> Self {
        let frame = edit.frame();
        match edit.kind() {
            grana_scene::FilamentEditKind::TrimRoot => Self::TrimRoot {
                frame,
                anchor: AnchorSpec::of(edit.object().expect("a root trim names its filament")),
                at: edit.at().expect("a root trim carries a point"),
            },
            grana_scene::FilamentEditKind::TrimBranch => Self::TrimBranch {
                frame,
                anchor: AnchorSpec::of(edit.object().expect("a branch trim names its filament")),
                at: edit.at().expect("a branch trim carries a point"),
            },
            grana_scene::FilamentEditKind::Extend => Self::Extend {
                frame,
                anchor: AnchorSpec::of(edit.object().expect("an extension names its filament")),
                at: edit.at().expect("an extension carries a point"),
                to: edit.target().expect("an extension carries a target"),
            },
            grana_scene::FilamentEditKind::AddBranch => Self::AddBranch {
                frame,
                anchor: AnchorSpec::of(
                    edit.object().expect("a branch addition names its filament"),
                ),
                at: edit.at().expect("a branch addition carries a point"),
                to: edit.target().expect("a branch addition carries a target"),
                radius: edit.radius().expect("a branch addition carries a radius"),
            },
            grana_scene::FilamentEditKind::RemoveBranch => Self::RemoveBranch {
                frame,
                anchor: AnchorSpec::of(edit.object().expect("a branch removal names its filament")),
                at: edit.at().expect("a branch removal carries a point"),
            },
            grana_scene::FilamentEditKind::Draw => Self::Draw {
                frame,
                anchor: edit.object().map(AnchorSpec::of),
                at: edit.at(),
                points: edit.path().to_vec(),
                radius: edit.radius().expect("a drawing carries a radius"),
            },
        }
    }

    pub(super) fn edit(self) -> Result<grana_scene::FilamentEdit, grana_i18n::Fault> {
        let restored = |kind, frame, anchor: AnchorSpec, at, target, radius| {
            grana_scene::FilamentEdit::restored(
                frame,
                kind,
                Some(anchor.anchor()),
                Some(at),
                target,
                radius,
                Vec::new(),
            )
        };
        match self {
            Self::TrimRoot { frame, anchor, at } => restored(
                grana_scene::FilamentEditKind::TrimRoot,
                frame,
                anchor,
                at,
                None,
                None,
            ),
            Self::TrimBranch { frame, anchor, at } => restored(
                grana_scene::FilamentEditKind::TrimBranch,
                frame,
                anchor,
                at,
                None,
                None,
            ),
            Self::Extend {
                frame,
                anchor,
                at,
                to,
            } => restored(
                grana_scene::FilamentEditKind::Extend,
                frame,
                anchor,
                at,
                Some(to),
                None,
            ),
            Self::AddBranch {
                frame,
                anchor,
                at,
                to,
                radius,
            } => restored(
                grana_scene::FilamentEditKind::AddBranch,
                frame,
                anchor,
                at,
                Some(to),
                Some(radius),
            ),
            Self::RemoveBranch { frame, anchor, at } => restored(
                grana_scene::FilamentEditKind::RemoveBranch,
                frame,
                anchor,
                at,
                None,
                None,
            ),
            Self::Draw {
                frame,
                anchor,
                at,
                points,
                radius,
            } => grana_scene::FilamentEdit::restored(
                frame,
                grana_scene::FilamentEditKind::Draw,
                anchor.map(AnchorSpec::anchor),
                at,
                None,
                Some(radius),
                points,
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum MaskEditSpec {
    Brush {
        frame: u32,
        anchor: AnchorSpec,
        mode: String,
        radius: f32,
        points: Vec<[f32; 3]>,
    },
    Wand {
        frame: u32,
        anchor: AnchorSpec,
        mode: String,
        tolerance: f32,
        at: [f32; 3],
    },
}

impl MaskEditSpec {
    pub fn frame(&self) -> u32 {
        match self {
            Self::Brush { frame, .. } | Self::Wand { frame, .. } => *frame,
        }
    }

    pub(super) fn of(edit: &grana_object::MaskEdit) -> Self {
        let anchor = AnchorSpec::of(edit.anchor());
        let mode = mask_mode(edit.mode()).to_string();
        match edit.tool() {
            grana_object::MaskTool::Brush => Self::Brush {
                frame: edit.frame(),
                anchor,
                mode,
                radius: edit.radius(),
                points: edit.points().to_vec(),
            },
            grana_object::MaskTool::Wand => Self::Wand {
                frame: edit.frame(),
                anchor,
                mode,
                tolerance: edit.tolerance(),
                at: edit.points()[0],
            },
        }
    }

    pub(super) fn edit(self) -> Result<grana_object::MaskEdit, grana_i18n::Fault> {
        match self {
            Self::Brush {
                frame,
                anchor,
                mode,
                radius,
                points,
            } => grana_object::MaskEdit::brush(
                frame,
                anchor.anchor(),
                mask_mode_of(&mode)?,
                radius,
                points,
            ),
            Self::Wand {
                frame,
                anchor,
                mode,
                tolerance,
                at,
            } => grana_object::MaskEdit::wand(
                frame,
                anchor.anchor(),
                mask_mode_of(&mode)?,
                tolerance,
                at,
            ),
        }
    }
}

fn mask_mode(mode: grana_object::MaskMode) -> &'static str {
    match mode {
        grana_object::MaskMode::Add => "add",
        grana_object::MaskMode::Remove => "remove",
    }
}

fn mask_mode_of(mode: &str) -> Result<grana_object::MaskMode, grana_i18n::Fault> {
    match mode {
        "add" => Ok(grana_object::MaskMode::Add),
        "remove" => Ok(grana_object::MaskMode::Remove),
        _ => Err(grana_i18n::Fault::MaskEditMode {
            mode: mode.to_string(),
        }),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackSpec {
    pub(crate) max_step: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max_step_y: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max_step_z: Option<f32>,
    pub(crate) max_gap: u32,
    pub(crate) division: bool,
    pub(crate) division_range: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) division_range_y: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) division_range_z: Option<f32>,
    pub(crate) merge: bool,
    pub(crate) merge_range: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) merge_range_y: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) merge_range_z: Option<f32>,
    #[serde(default, skip_serializing_if = "is_f32_zero")]
    pub(crate) merge_overlap: f32,
    pub(crate) thickness: f32,
    #[serde(default = "truth", skip_serializing_if = "is_true")]
    pub(crate) visible: bool,
}

impl TrackSpec {
    pub fn params(&self) -> TrackParams {
        TrackParams::new(
            reach_of(self.max_step, self.max_step_y, self.max_step_z),
            self.max_gap,
            grana_object::TrackEvents::new(
                self.division,
                reach_of(
                    self.division_range,
                    self.division_range_y,
                    self.division_range_z,
                ),
                self.merge,
                reach_of(self.merge_range, self.merge_range_y, self.merge_range_z),
                self.merge_overlap,
            ),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColocSpec {
    pub(crate) settings: ColocSettingsSpec,
    pub(crate) pairs: Vec<ColocPairSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mask: Option<String>,
}

impl ColocSpec {
    pub fn pairs(&self) -> &[ColocPairSpec] {
        &self.pairs
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColocSettingsSpec {
    pub(crate) permutations: u32,
    pub(crate) block: u32,
    #[serde(default = "default_coloc_precision")]
    pub(crate) precision: String,
}

fn default_coloc_precision() -> String {
    grana_measure::ColocPrecision::default().name().to_string()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColocPairSpec {
    pub(crate) a: String,
    pub(crate) b: String,
    pub(crate) thresholds: [f32; 2],
}

impl ColocPairSpec {
    pub fn a(&self) -> &str {
        &self.a
    }

    pub fn b(&self) -> &str {
        &self.b
    }

    pub fn thresholds(&self) -> [f32; 2] {
        self.thresholds
    }
}

impl ColocSpec {
    pub fn settings(&self) -> grana_measure::ColocSettings {
        let precision = grana_measure::ColocPrecision::parse(&self.settings.precision)
            .expect("a checked colocalization names a supported precision");
        grana_measure::ColocSettings::new(self.settings.permutations, self.settings.block)
            .with_precision(precision)
    }
}

impl ColorSpec {
    pub fn palette(&self) -> Palette {
        palette(&self.palette).expect("a checked color names a palette")
    }

    pub fn field(&self) -> Option<RelationField> {
        let field = self.field.as_deref()?;
        RelationField::ALL
            .into_iter()
            .find(|candidate| candidate.key() == field)
    }

    pub fn aggregate(&self) -> Option<Aggregate> {
        let aggregate = self.aggregate.as_deref()?;
        Aggregate::parse(aggregate)
    }

    pub(crate) fn coloc_metric(&self) -> Option<ColocMetric> {
        let key = self.key.as_deref()?;
        ColocMetric::ALL
            .into_iter()
            .find(|metric| metric.name() == key)
    }

    pub(super) fn checked(&self, what: &str) -> Result<(), ProtocolError> {
        let invalid = |detail: String| {
            Err(ProtocolError::Invalid(format!(
                "the color of {what} {detail}"
            )))
        };
        if !Palette::ALL
            .iter()
            .any(|palette| palette.name().eq_ignore_ascii_case(&self.palette))
        {
            return invalid(format!("names an unknown palette {}", self.palette));
        }
        if self.external {
            if self.key.as_deref().is_none_or(|key| key.trim().is_empty()) {
                return invalid("names no external column".to_string());
            }
            if self.target.is_some()
                || self.field.is_some()
                || self.aggregate.is_some()
                || self.child
                || self.shift != 0
                || self.pair.is_some()
            {
                return invalid("combines an external column with another metric".to_string());
            }
            return Ok(());
        }
        if self.child {
            let Some(target) = &self.target else {
                return invalid("names no child set".to_string());
            };
            if target.trim().is_empty() {
                return invalid("names an empty child set".to_string());
            }
            let Some(key) = &self.key else {
                return invalid("names no child measurement".to_string());
            };
            if key.trim().is_empty() {
                return invalid("names an empty child measurement".to_string());
            }
            if self.field.is_some() {
                return invalid("names a relation field of a child".to_string());
            }
            if self.shift != 0 {
                return invalid("shifts the children of an object".to_string());
            }
            if key == "count" {
                if self.aggregate.is_some() {
                    return invalid("reduces a child count".to_string());
                }
            } else if let Some(statistic) = &self.aggregate
                && !Statistic::ALL
                    .into_iter()
                    .any(|candidate| candidate.key() == statistic)
            {
                return invalid("names an unknown child reduction".to_string());
            } else if self.aggregate.is_none() {
                return invalid("names a child measurement without a reduction".to_string());
            }
        } else if let Some(pair) = &self.pair {
            if self.target.is_some() || self.field.is_some() || self.aggregate.is_some() {
                return invalid(
                    "combines an object colocalization with another metric".to_string(),
                );
            }
            if self.shift != 0 {
                return invalid("shifts an object colocalization".to_string());
            }
            if pair.a.trim().is_empty() || pair.b.trim().is_empty() {
                return invalid("names an empty object colocalization channel".to_string());
            }
            if pair.a == pair.b {
                return invalid("colocalizes one channel with itself".to_string());
            }
            if self.coloc_metric().is_none() {
                return invalid("names no object colocalization metric".to_string());
            }
        } else {
            match (&self.key, &self.target) {
                (Some(key), None) => {
                    if key.trim().is_empty() {
                        return invalid("names an empty measurement".to_string());
                    }
                    if self.field.is_some() {
                        return invalid("names a relation field without a target".to_string());
                    }
                    if self.aggregate.is_some() {
                        return invalid("names a reduction without a relation".to_string());
                    }
                    if self.shift != 0 {
                        return invalid("shifts a measurement that names no relation".to_string());
                    }
                }
                (None, Some(target)) => {
                    if target.trim().is_empty() {
                        return invalid("names an empty relation target".to_string());
                    }
                    if self.field().is_none() {
                        return invalid("names an unknown relation field".to_string());
                    }
                    if let Some(aggregate) = &self.aggregate
                        && Aggregate::parse(aggregate).is_none()
                    {
                        return invalid("names an unknown reduction".to_string());
                    }
                }
                _ => return invalid("names exactly one measurement or relation".to_string()),
            }
        }
        if let Some([low, high]) = self.range {
            if !(low.is_finite() && high.is_finite()) {
                return invalid("names a range that is not finite".to_string());
            }
            if low > high {
                return invalid("names a range that is not ordered".to_string());
            }
        }
        Ok(())
    }
}

impl ClassifierSpec {
    pub fn of(classifier: &grana_measure::Classifier) -> Self {
        let state = classifier.state();
        Self {
            features: state.features,
            classes: state.classes,
            mean: state.mean,
            scale: state.scale,
            weights: state.weights,
            bias: state.bias,
            counts: state.counts.into_iter().map(|count| count as u32).collect(),
            accuracy: state.accuracy,
            corrections: state
                .corrections
                .into_iter()
                .map(|(object, class)| ClassifierCorrectionSpec {
                    object: object.raw(),
                    class,
                })
                .collect(),
        }
    }

    pub fn classifier(&self) -> Result<grana_measure::Classifier, ProtocolError> {
        let corrections = self
            .corrections
            .iter()
            .map(|correction| {
                grana_object::ObjectId::from_raw(correction.object)
                    .map(|object| (object, correction.class))
                    .ok_or_else(|| {
                        ProtocolError::Invalid(
                            "a classifier correction names no object".to_string(),
                        )
                    })
            })
            .collect::<Result<Vec<_>, ProtocolError>>()?;
        grana_measure::Classifier::restore(grana_measure::ClassifierState {
            features: self.features.clone(),
            classes: self.classes.clone(),
            mean: self.mean.clone(),
            scale: self.scale.clone(),
            weights: self.weights.clone(),
            bias: self.bias.clone(),
            counts: self.counts.iter().map(|count| *count as usize).collect(),
            accuracy: self.accuracy,
            corrections,
        })
        .map_err(|fault| ProtocolError::Invalid(fault.to_string()))
    }

    pub(super) fn checked(&self, what: &str) -> Result<(), ProtocolError> {
        let invalid = |detail: String| {
            Err(ProtocolError::Invalid(format!(
                "the classifier of {what} {detail}"
            )))
        };
        if self.features.is_empty() {
            return invalid("trains on no column".to_string());
        }
        if self.classes.len() < 2
            || self.classes.iter().any(|name| name.trim().is_empty())
            || self
                .classes
                .iter()
                .enumerate()
                .any(|(index, name)| self.classes[..index].contains(name))
        {
            return invalid("names fewer than two distinct non-empty classes".to_string());
        }
        if self.mean.len() != self.features.len()
            || self.scale.len() != self.features.len()
            || self.weights.len() != self.classes.len()
            || self
                .weights
                .iter()
                .any(|row| row.len() != self.features.len())
            || self.bias.len() != self.classes.len()
            || self.counts.len() != self.classes.len()
        {
            return invalid("carries coefficients of another length".to_string());
        }
        if !self
            .mean
            .iter()
            .chain(&self.scale)
            .chain(self.weights.iter().flatten())
            .chain(&self.bias)
            .all(|value| value.is_finite())
        {
            return invalid("carries a non-finite coefficient".to_string());
        }
        if self.scale.iter().any(|value| *value <= 0.0) {
            return invalid("scales a feature by a non-positive factor".to_string());
        }
        if !self.accuracy.is_finite() {
            return invalid("records a non-finite accuracy".to_string());
        }
        if self.corrections.iter().any(|correction| {
            correction.class as usize >= self.classes.len() || correction.object == 0
        }) || self
            .corrections
            .iter()
            .enumerate()
            .any(|(index, correction)| {
                self.corrections[..index]
                    .iter()
                    .any(|other| other.object == correction.object)
            })
        {
            return invalid("carries a malformed correction".to_string());
        }
        if self.features.iter().any(|feature| {
            feature.trim().is_empty()
                || feature == grana_measure::CLASS_KEY
                || feature == grana_measure::PROBABILITY_KEY
        }) || self
            .features
            .iter()
            .enumerate()
            .any(|(index, feature)| self.features[..index].contains(feature))
        {
            return invalid("trains on a missing or repeated column".to_string());
        }
        Ok(())
    }
}

impl GroupSpec {
    pub fn of(grouping: &Grouping, keys: &[String]) -> Option<Self> {
        Some(match grouping {
            Grouping::Threshold(threshold) if *threshold == Threshold::DEFAULT => return None,
            Grouping::Threshold(threshold) => Self::Threshold {
                threshold: threshold.value() as f32,
            },
            Grouping::Quantile(quantile) => Self::Quantile {
                column: quantile.measurement().key(keys),
                classes: quantile.classes(),
            },
            Grouping::Category { column } => Self::Category {
                column: column.clone(),
            },
        })
    }

    pub fn grouping(&self, set: &ObjectSet, keys: &[String]) -> Result<Grouping, ProtocolError> {
        let invalid = |detail: String| {
            ProtocolError::Invalid(format!("the grouping of {} {detail}", set.name()))
        };
        Ok(match self {
            Self::Threshold { threshold } => Grouping::Threshold(
                Threshold::new(f64::from(*threshold))
                    .ok_or_else(|| invalid("thresholds outside the unit interval".to_string()))?,
            ),
            Self::Quantile { column, classes } => Grouping::Quantile(
                Quantile::new(
                    set.measurements()
                        .into_iter()
                        .find(|measurement| measurement.key(keys) == *column)
                        .ok_or_else(|| {
                            invalid(format!("bins {column}, which the set does not measure"))
                        })?,
                    *classes,
                )
                .ok_or_else(|| invalid(format!("bins into {classes} classes")))?,
            ),
            Self::Category { column } => {
                let held = set
                    .external_columns()
                    .iter()
                    .find(|held| held.key() == column && held.is_categorical())
                    .ok_or_else(|| {
                        invalid(format!(
                            "groups by the categorical column {column}, which the set does not carry"
                        ))
                    })?;
                Grouping::Category {
                    column: held.key().to_string(),
                }
            }
        })
    }

    pub(super) fn checked(&self, what: &str) -> Result<(), ProtocolError> {
        let invalid = |detail: String| {
            Err(ProtocolError::Invalid(format!(
                "the grouping of {what} {detail}"
            )))
        };
        match self {
            Self::Threshold { threshold } => {
                if Threshold::new(f64::from(*threshold)).is_none() {
                    return invalid("thresholds outside the unit interval".to_string());
                }
            }
            Self::Quantile { column, classes } => {
                if column.trim().is_empty() {
                    return invalid("bins an unnamed column".to_string());
                }
                if !(CLASS_MINIMUM..=CLASS_MAXIMUM).contains(classes) {
                    return invalid(format!("bins into {classes} classes"));
                }
            }
            Self::Category { column } => {
                if column.trim().is_empty() {
                    return invalid("groups by an unnamed column".to_string());
                }
            }
        }
        Ok(())
    }
}

impl MetricSpec {
    pub fn of(
        metric: ObjectColor,
        scene: &Scene,
        set: &grana_scene::ObjectSet,
        keys: &[String],
    ) -> Option<Self> {
        Some(match metric {
            ObjectColor::Identity | ObjectColor::Coloc { .. } => return None,
            ObjectColor::External(index) => {
                let column = set.external_columns().get(index as usize)?;
                if !column.is_categorical() {
                    return None;
                }
                Self {
                    key: Some(column.key().to_string()),
                    target: None,
                    field: None,
                    statistic: None,
                    child: false,
                    external: true,
                    shift: 0,
                }
            }
            ObjectColor::ClassifierClass => Self {
                key: Some(grana_measure::CLASS_KEY.to_string()),
                target: None,
                field: None,
                statistic: None,
                child: false,
                external: false,
                shift: 0,
            },
            ObjectColor::ClassifierProbability => Self {
                key: Some(grana_measure::PROBABILITY_KEY.to_string()),
                target: None,
                field: None,
                statistic: None,
                child: false,
                external: false,
                shift: 0,
            },
            ObjectColor::Formula(index) => Self {
                key: Some(set.formula_columns().get(index as usize)?.key().to_string()),
                target: None,
                field: None,
                statistic: None,
                child: false,
                external: false,
                shift: 0,
            },
            ObjectColor::Measurement(measurement) => Self {
                key: Some(measurement.key(keys)),
                target: None,
                field: None,
                statistic: None,
                child: false,
                external: false,
                shift: 0,
            },
            ObjectColor::Relation {
                target,
                field,
                shift,
            } => Self {
                key: None,
                target: Some(scene.objects.get(target)?.key().as_str().to_string()),
                field: Some(field.key()),
                statistic: None,
                child: false,
                external: false,
                shift,
            },
            ObjectColor::Child { target, field } => Self {
                key: Some(
                    field
                        .metric()
                        .map_or_else(|| "count".to_string(), |metric| metric.key(keys)),
                ),
                target: Some(scene.objects.get(target)?.key().as_str().to_string()),
                field: None,
                statistic: field
                    .statistic()
                    .map(|statistic| statistic.key().to_string()),
                child: true,
                external: false,
                shift: 0,
            },
        })
    }

    pub fn metric(
        &self,
        set: &ObjectSet,
        scene: &Scene,
        keys: &[String],
    ) -> Result<ObjectColor, ProtocolError> {
        if self.external {
            let key = self
                .key
                .as_deref()
                .expect("a checked external label names a column");
            let index = set
                .external_columns()
                .iter()
                .position(|column| column.key() == key && column.is_categorical())
                .ok_or_else(|| {
                    ProtocolError::Invalid(format!(
                        "the set {} labels its objects by the external column {key}, which the set does not carry as categorical",
                        set.name()
                    ))
                })?;
            return Ok(ObjectColor::External(index as u32));
        }
        if self.child {
            let target = self
                .target
                .as_deref()
                .expect("a checked label names a child set");
            let key = self
                .key
                .as_deref()
                .expect("a checked label names a child measurement");
            let child = scene
                .objects
                .iter()
                .find(|candidate| candidate.key().as_str() == target)
                .ok_or_else(|| {
                    ProtocolError::Invalid(format!(
                        "the label names the child set {target}, which is not an object set of the scene"
                    ))
                })?;
            let field = ChildField::parse(key, self.statistic.as_deref(), keys)
                .filter(|field| child.child_fields().contains(field))
                .ok_or_else(|| {
                    ProtocolError::Invalid(format!(
                        "the child set {} of {} measures no {key}",
                        child.name(),
                        set.name()
                    ))
                })?;
            if child.relation(set.id(), 0).is_none() {
                return Err(ProtocolError::Invalid(format!(
                    "the child set {} does not relate to {}",
                    child.name(),
                    set.name()
                )));
            }
            return Ok(ObjectColor::Child {
                target: child.id(),
                field,
            });
        }
        match (&self.key, &self.target) {
            (Some(key), None) if key == grana_measure::CLASS_KEY => {
                if set.classifier().is_none() {
                    return Err(ProtocolError::Invalid(format!(
                        "the set {} names a classifier class before it classifies",
                        set.name()
                    )));
                }
                Ok(ObjectColor::ClassifierClass)
            }
            (Some(key), None) if key == grana_measure::PROBABILITY_KEY => {
                if set.classifier().is_none() {
                    return Err(ProtocolError::Invalid(format!(
                        "the set {} names a classifier probability before it classifies",
                        set.name()
                    )));
                }
                Ok(ObjectColor::ClassifierProbability)
            }
            (Some(key), None) if key == IDENTITY_KEY => Ok(ObjectColor::Identity),
            (Some(key), None)
                if set
                    .formula_columns()
                    .iter()
                    .position(|column| column.key() == key)
                    .is_some() =>
            {
                let index = set
                    .formula_columns()
                    .iter()
                    .position(|column| column.key() == key)
                    .expect("the formula column exists");
                Ok(ObjectColor::Formula(index as u32))
            }
            (Some(key), None) => {
                let measurement = set
                    .colorable_measurements()
                    .into_iter()
                    .find(|measurement| measurement.key(keys) == *key)
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "the set {} labels an object without a colorable measurement {key}",
                            set.name()
                        ))
                    })?;
                Ok(ObjectColor::Measurement(measurement))
            }
            (None, Some(target)) => {
                let target = scene
                    .objects
                    .iter()
                    .find(|set| set.key().as_str() == target)
                    .map(ObjectSet::id)
                    .ok_or_else(|| {
                        ProtocolError::Invalid(format!(
                            "the label names the relation target {target}, which is not an object set of the scene"
                        ))
                    })?;
                Ok(ObjectColor::Relation {
                    target,
                    field: self
                        .field()
                        .expect("a checked label names a relation field"),
                    shift: self.shift,
                })
            }
            _ => unreachable!("a checked label names one measurement or relation"),
        }
    }

    pub fn field(&self) -> Option<RelationField> {
        let field = self.field.as_deref()?;
        RelationField::ALL
            .into_iter()
            .find(|candidate| candidate.key() == field)
    }

    pub(super) fn checked(&self, what: &str) -> Result<(), ProtocolError> {
        let invalid = |detail: String| {
            Err(ProtocolError::Invalid(format!(
                "the label of {what} {detail}"
            )))
        };
        if self.external {
            if self.key.as_deref().is_none_or(|key| key.trim().is_empty()) {
                return invalid("names no external column".to_string());
            }
            if self.child
                || self.target.is_some()
                || self.field.is_some()
                || self.statistic.is_some()
                || self.shift != 0
            {
                return invalid("combines an external column with another metric".to_string());
            }
            return Ok(());
        }
        if self.child {
            let Some(target) = &self.target else {
                return invalid("names no child set".to_string());
            };
            if target.trim().is_empty() {
                return invalid("names an empty child set".to_string());
            }
            let Some(key) = &self.key else {
                return invalid("names no child measurement".to_string());
            };
            if key.trim().is_empty() {
                return invalid("names an empty child measurement".to_string());
            }
            if self.field.is_some() || self.shift != 0 {
                return invalid("names a relation of a child".to_string());
            }
            if key == "count" {
                if self.statistic.is_some() {
                    return invalid("reduces a child count".to_string());
                }
            } else if let Some(statistic) = &self.statistic
                && !Statistic::ALL
                    .into_iter()
                    .any(|candidate| candidate.key() == statistic)
            {
                return invalid("names an unknown child reduction".to_string());
            } else if self.statistic.is_none() {
                return invalid("names a child measurement without a reduction".to_string());
            }
            return Ok(());
        }
        match (&self.key, &self.target) {
            (Some(key), None) => {
                if key.trim().is_empty() {
                    return invalid("names an empty measurement".to_string());
                }
                if self.field.is_some() || self.shift != 0 {
                    return invalid("shifts a measurement that names no relation".to_string());
                }
                if self.statistic.is_some() {
                    return invalid("reduces a measurement without a child".to_string());
                }
            }
            (None, Some(target)) => {
                if target.trim().is_empty() {
                    return invalid("names an empty relation target".to_string());
                }
                if self.field().is_none() {
                    return invalid("names an unknown relation field".to_string());
                }
                if self.statistic.is_some() {
                    return invalid("reduces a relation without a child".to_string());
                }
            }
            _ => return invalid("names exactly one measurement or relation".to_string()),
        }
        Ok(())
    }
}

impl ViewSpec {
    pub fn of(view: &ViewState, time: u32) -> Self {
        Self {
            camera: CameraSpec::of(view.camera),
            time,
            timeline: Some(TimelineSpec::of(&view.timeline)),
            export: Some(ExportSpec::of(view.export)),
        }
    }

    pub fn camera(&self) -> CameraState {
        self.camera.camera()
    }

    pub fn timeline(&self) -> Option<Timeline> {
        self.timeline.as_ref().map(|timeline| {
            timeline
                .timeline()
                .expect("a checked timeline is plausible")
        })
    }

    pub fn export(&self) -> Option<Export> {
        self.export.map(ExportSpec::export)
    }

    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        self.camera.checked()?;
        if let Some(timeline) = &self.timeline {
            timeline.checked("a view")?;
        }
        if let Some(export) = &self.export
            && !export.export().matches()
        {
            return Err(ProtocolError::Invalid(
                "a view exports at a plausible width".to_string(),
            ));
        }
        Ok(())
    }
}

impl NamedViewSpec {
    pub fn of(name: impl Into<String>, view: ViewSpec, presentation: PresentationSpec) -> Self {
        let name = name.into();
        Self {
            name: name.trim().to_string(),
            view,
            presentation,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn view(&self) -> &ViewSpec {
        &self.view
    }

    pub fn presentation(&self) -> &PresentationSpec {
        &self.presentation
    }

    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        if self.name.trim().is_empty() {
            return Err(ProtocolError::Invalid(
                "a named view carries a name".to_string(),
            ));
        }
        self.view.checked()?;
        self.presentation.checked()
    }
}

impl PresentationSpec {
    pub fn of(presentation: &Presentation, scene: &Scene) -> Result<Self, ProtocolError> {
        let names = scene
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>();
        if names.len() != presentation.channels().len() {
            return Err(ProtocolError::Invalid(
                "a presentation carries another channel layout than its scene".to_string(),
            ));
        }
        let channels = presentation
            .channels()
            .iter()
            .zip(&names)
            .map(|(channel, name)| ChannelSpec::of(name, channel))
            .collect();
        Ok(Self {
            channels,
            selected: presentation.selected(),
            render: RenderSpec::of(
                presentation.shading(),
                presentation.exposure(),
                presentation.clip(),
            ),
        })
    }

    pub fn presentation(&self, scene: &Scene) -> Result<Presentation, ProtocolError> {
        self.checked()?;
        let names = scene
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>();
        self.layout(&names)?;
        let render = self.render;
        let mut channels = Vec::with_capacity(self.channels.len());
        for (index, spec) in self.channels.iter().enumerate() {
            let info = &scene.dataset.channels()[index];
            let transfer = match (&spec.transfer, info.indexed()) {
                (Some(transfer), _) => Some(transfer.transfer()),
                (None, true) => None,
                (None, false) => {
                    return Err(ProtocolError::Invalid(format!(
                        "the view presentation of the channel {} carries no transfer",
                        spec.name
                    )));
                }
            };
            channels.push(ChannelState::new(ChannelStateParts {
                enabled: spec.enabled,
                opacity: spec.opacity,
                window: Intensity::new(spec.window.low, spec.window.high),
                projection: spec
                    .projection
                    .map(ProjectionSpec::projection)
                    .unwrap_or_else(|| scene.channels[index].projection()),
                gamma: spec.gamma,
                equalized: spec.equalized,
                tint: spec.tint,
                transfer,
            }));
        }
        Presentation::new(
            channels,
            self.selected,
            render.shading(),
            render.exposure,
            render.clip(),
        )
        .map_err(|fault| ProtocolError::Invalid(fault.detail().to_string()))
    }

    pub(super) fn layout(&self, names: &[String]) -> Result<(), ProtocolError> {
        if self.channels.len() != names.len() {
            return Err(ProtocolError::Invalid(format!(
                "the view presentation carries {} channels and the dataset holds {}",
                self.channels.len(),
                names.len()
            )));
        }
        for (spec, name) in self.channels.iter().zip(names) {
            if &spec.name != name {
                return Err(ProtocolError::Invalid(format!(
                    "the view presentation names the channel {} where the dataset holds {name}",
                    spec.name
                )));
            }
        }
        Ok(())
    }

    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        if self.channels.is_empty() {
            return Err(ProtocolError::Invalid(
                "a view presentation carries at least one channel".to_string(),
            ));
        }
        if self.selected >= self.channels.len() {
            return Err(ProtocolError::Invalid(
                "a view presentation selects a channel outside its channels".to_string(),
            ));
        }
        for channel in &self.channels {
            channel.checked()?;
        }
        self.render.checked()
    }
}

impl ChannelSpec {
    pub(crate) fn of(name: &str, channel: &ChannelState) -> Self {
        Self {
            name: name.to_string(),
            enabled: channel.enabled(),
            opacity: channel.opacity(),
            window: WindowSpec {
                low: channel.window().min(),
                high: channel.window().max(),
            },
            projection: Some(ProjectionSpec::of(channel.projection())),
            gamma: channel.gamma(),
            equalized: channel.equalized(),
            transfer: channel.transfer().and_then(TransferSpec::of),
            tint: channel.tint(),
        }
    }
}

impl SnapshotSpec {
    pub const WIDTH: u32 = OutputSize::DEFAULT_WIDTH;
    pub const MIN: u32 = OutputSize::MIN;
    pub const MAX: u32 = OutputSize::MAX;

    pub fn of(export: Option<Export>, views: Vec<String>) -> Self {
        let (size, transparent) = match export {
            Some(export) if export.image >= Self::MIN => (
                OutputSize::of_width(export.image).clamped(),
                export.transparent,
            ),
            _ => (OutputSize::of_width(Self::WIDTH).clamped(), false),
        };
        Self {
            width: size.width(),
            height: size.height(),
            transparent,
            views,
            movies: false,
            sequences: false,
        }
    }

    pub fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    pub fn views(&self) -> &[String] {
        &self.views
    }

    pub fn movies(&self) -> bool {
        self.movies
    }

    pub fn sequences(&self) -> bool {
        self.sequences
    }

    pub fn with_movies(mut self, movies: bool) -> Self {
        self.movies = movies;
        self
    }

    pub fn with_sequences(mut self, sequences: bool) -> Self {
        self.sequences = sequences;
        self
    }

    fn output(&self) -> OutputSize {
        OutputSize::of(self.width, self.height)
    }

    pub fn size_for(&self, export: Option<Export>) -> [u32; 2] {
        match export {
            Some(export) if (Self::MIN..=Self::MAX).contains(&export.image) => {
                self.output().scaled(export.image).clamped().to_array()
            }
            _ => self.size(),
        }
    }

    pub fn film_size_for(&self, export: Option<Export>) -> [u32; 2] {
        match export {
            Some(export) if (Self::MIN..=Self::MAX).contains(&export.movie) => self
                .output()
                .scaled(export.movie)
                .clamped()
                .even()
                .to_array(),
            _ => self.size(),
        }
    }

    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        if !(Self::MIN..=Self::MAX).contains(&self.width)
            || !(Self::MIN..=Self::MAX).contains(&self.height)
        {
            return Err(ProtocolError::Invalid(format!(
                "a snapshot covers {}-{} pixels on each side",
                Self::MIN,
                Self::MAX
            )));
        }
        for (index, view) in self.views.iter().enumerate() {
            if view.trim().is_empty() {
                return Err(ProtocolError::Invalid(
                    "a snapshot names a non empty view".to_string(),
                ));
            }
            if self.views[..index].iter().any(|other| other == view) {
                return Err(ProtocolError::Invalid(format!(
                    "the snapshot renders the view {view} twice"
                )));
            }
        }
        Ok(())
    }
}

impl ExportSpec {
    pub fn of(export: Export) -> Self {
        Self {
            image: export.image,
            movie: export.movie,
            transparent: export.transparent,
        }
    }

    pub fn export(self) -> Export {
        Export::new(self.image, self.movie, self.transparent)
    }
}

impl CameraSpec {
    pub fn of(camera: CameraState) -> Self {
        Self {
            pivot: camera.pivot,
            yaw: camera.yaw,
            pitch: camera.pitch,
            distance: camera.distance,
            fov_y: camera.fov_y,
            projection: camera.projection.name().to_string(),
            aperture: camera.aperture,
            focus: camera.focus,
            slice: SliceSpec::of(camera.slice),
        }
    }

    pub fn camera(&self) -> CameraState {
        CameraState {
            pivot: self.pivot,
            yaw: self.yaw,
            pitch: self.pitch,
            distance: self.distance,
            fov_y: self.fov_y,
            projection: self.mode().expect("a checked camera names a projection"),
            aperture: self.aperture,
            focus: self.focus,
            slice: self.slice.and_then(SliceSpec::slice),
        }
    }

    pub fn mode(&self) -> Option<grana_display::CameraProjection> {
        grana_display::CameraProjection::from_name(&self.projection)
    }

    fn checked(&self) -> Result<(), ProtocolError> {
        if !self.pivot.iter().all(|value| value.is_finite())
            || !self.yaw.is_finite()
            || !self.pitch.is_finite()
            || !self.distance.is_finite()
            || self.distance <= 0.0
            || !self.fov_y.is_finite()
            || self.fov_y <= 1.0f32.to_radians()
            || self.fov_y >= 179.0f32.to_radians()
            || !self.aperture.is_finite()
            || !(0.0..=grana_display::APERTURE_LIMIT).contains(&self.aperture)
            || !self.focus.is_finite()
            || self.focus <= 0.0
            || self.focus > grana_display::FOCUS_LIMIT
            || self.mode().is_none()
            || self.slice.is_some_and(|slice| slice.slice().is_none())
        {
            return Err(ProtocolError::Invalid(
                "a view describes a plausible camera".to_string(),
            ));
        }
        Ok(())
    }
}

impl SliceSpec {
    pub fn of(slice: Option<grana_display::Slice>) -> Option<Self> {
        slice.map(|slice| Self {
            axis: slice.axis() as u8,
            right: slice.right().to_array(),
            up: slice.up().to_array(),
            step: slice.step(),
        })
    }

    pub fn slice(self) -> Option<grana_display::Slice> {
        grana_display::Slice::restore(self.axis as usize, self.right, self.up, self.step)
    }
}

impl LookSpec {
    pub(crate) fn of(look: &Look) -> Option<Self> {
        (!look.is_empty()).then(|| Self {
            channels: look
                .channels()
                .iter()
                .map(|channel| ChannelLookSpec {
                    enabled: channel.enabled(),
                    opacity: channel.opacity(),
                    gamma: channel.gamma(),
                    window: channel.window().map(|window| WindowSpec {
                        low: window.min(),
                        high: window.max(),
                    }),
                })
                .collect(),
            sets: look
                .sets()
                .iter()
                .map(|set| SetLookSpec {
                    key: set.key().to_string(),
                    visible: set.visible(),
                    opacity: set.opacity(),
                })
                .collect(),
            exposure: look.exposure(),
            clip: look.clip().map(|clip| {
                let (normal, offset) = clip.parts();
                ClipSpec { normal, offset }
            }),
        })
    }

    pub(crate) fn look(&self) -> Result<Look, &'static str> {
        let channels = self
            .channels
            .iter()
            .map(|channel| {
                let window = match channel.window {
                    Some(window) => {
                        if !window.low.is_finite()
                            || !window.high.is_finite()
                            || window.low > window.high
                        {
                            return Err("a channel look holds a finite ordered window");
                        }
                        Some(Intensity::new(window.low, window.high))
                    }
                    None => None,
                };
                ChannelLook::complete(channel.enabled, channel.opacity, channel.gamma, window)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let sets = self
            .sets
            .iter()
            .map(|set| SetLook::checked(set.key.clone(), set.visible, set.opacity))
            .collect::<Result<Vec<_>, _>>()?;
        let clip = match self.clip {
            Some(clip) => Some(
                clip.clip()
                    .ok_or("a look clips along a unit plane at a finite depth")?,
            ),
            None => None,
        };
        Look::complete(channels, sets, self.exposure, clip)
    }

    fn checked(&self, what: &str) -> Result<(), ProtocolError> {
        self.look()
            .map(|_| ())
            .map_err(|detail| ProtocolError::Invalid(format!("{what} {detail}")))
    }
}

impl TimelineSpec {
    pub fn of(timeline: &Timeline) -> Self {
        Self {
            fps: timeline.fps(),
            duration: timeline.duration(),
            keys: timeline
                .keys()
                .iter()
                .map(|key| KeySpec {
                    at: key.at,
                    time: key.time,
                    camera: CameraSpec::of(key.camera),
                    look: LookSpec::of(&key.look),
                })
                .collect(),
        }
    }

    pub fn timeline(&self) -> Result<Timeline, &'static str> {
        let keys = self
            .keys
            .iter()
            .map(|key| {
                let look = match &key.look {
                    Some(look) => look.look()?,
                    None => Look::empty(),
                };
                Ok(Keyframe {
                    at: key.at,
                    time: key.time,
                    camera: key.camera.camera(),
                    look,
                })
            })
            .collect::<Result<Vec<_>, &'static str>>()?;
        Timeline::from_parts(self.fps, self.duration, keys)
    }

    pub(super) fn checked(&self, what: &str) -> Result<(), ProtocolError> {
        for key in &self.keys {
            key.camera.checked()?;
            if let Some(look) = &key.look {
                look.checked(what)?;
            }
        }
        if !(1..=Timeline::MAX_FPS).contains(&self.fps) {
            return Err(ProtocolError::Invalid(format!(
                "{what} declares an impossible frame rate"
            )));
        }
        if !self.duration.is_finite()
            || self.duration <= 0.0
            || self.duration > Timeline::MAX_DURATION
        {
            return Err(ProtocolError::Invalid(format!(
                "{what} declares an impossible duration"
            )));
        }
        for key in &self.keys {
            if !key.at.is_finite() || !(0.0..=Timeline::MAX_DURATION).contains(&key.at) {
                return Err(ProtocolError::Invalid(format!(
                    "{what} places a keyframe outside its timeline"
                )));
            }
        }
        if self.keys.windows(2).any(|pair| pair[0].at >= pair[1].at) {
            return Err(ProtocolError::Invalid(format!(
                "{what} lists its keyframes out of order"
            )));
        }
        self.timeline()
            .map_err(|detail| ProtocolError::Invalid(format!("{what} {detail}")))?;
        Ok(())
    }
}

impl ChannelSpec {
    pub(super) fn checked(&self) -> Result<(), ProtocolError> {
        if self.name.trim().is_empty() {
            return Err(ProtocolError::Invalid(
                "a channel specification names a channel".to_string(),
            ));
        }
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err(ProtocolError::Invalid(format!(
                "the channel {} carries a unit opacity",
                self.name
            )));
        }
        if !(grana_volume::GAMMA_MINIMUM..=grana_volume::GAMMA_MAXIMUM).contains(&self.gamma) {
            return Err(ProtocolError::Invalid(format!(
                "the gamma of {} sits in the display gamma domain",
                self.name
            )));
        }
        if !self.window.low.is_finite()
            || !self.window.high.is_finite()
            || self.window.low > self.window.high
        {
            return Err(ProtocolError::Invalid(format!(
                "the window of {} is a finite ordered range",
                self.name
            )));
        }
        if let Some(transfer) = &self.transfer {
            transfer.checked(&self.name)?;
        }
        if let Some(tint) = self.tint
            && tint
                .iter()
                .any(|value| !(value.is_finite() && (0.0..=1.0).contains(value)))
        {
            return Err(ProtocolError::Invalid(format!(
                "the tint of {} is an srgb triple",
                self.name
            )));
        }
        Ok(())
    }
}

impl TransferSpec {
    pub fn of(transfer: &TransferFunction) -> Option<Self> {
        match transfer {
            TransferFunction::Ramp { .. } => Some(Self {
                stops: transfer
                    .stops()
                    .expect("a ramp transfer holds stops")
                    .iter()
                    .map(|stop| StopSpec {
                        position: stop.position(),
                        color: stop.color(),
                        opacity: stop.opacity(),
                    })
                    .collect(),
                table: None,
                identity: false,
            }),
            TransferFunction::Table { colors } => Some(Self {
                stops: Vec::new(),
                table: Some(colors.clone()),
                identity: false,
            }),
            TransferFunction::Identity => Some(Self {
                stops: Vec::new(),
                table: None,
                identity: true,
            }),
        }
    }

    pub fn transfer(&self) -> TransferFunction {
        if self.identity {
            return TransferFunction::identity();
        }
        match &self.table {
            Some(colors) => TransferFunction::indexed(colors.clone()),
            None => TransferFunction::new(
                self.stops
                    .iter()
                    .map(|stop| Stop::new(stop.position, stop.color, stop.opacity))
                    .collect(),
            ),
        }
    }

    pub(super) fn checked(&self, channel: &str) -> Result<(), ProtocolError> {
        let invalid = |detail: String| {
            Err(ProtocolError::Invalid(format!(
                "the transfer of the channel {channel} {detail}"
            )))
        };
        if self.identity {
            if !self.stops.is_empty() || self.table.is_some() {
                return invalid("holds an identity palette and other colours at once".to_string());
            }
            return Ok(());
        }
        if let Some(table) = &self.table {
            if !self.stops.is_empty() {
                return invalid("holds stops and a colour table at once".to_string());
            }
            if table.len() < 2 {
                return invalid("holds a colour table of at least two entries".to_string());
            }
            if table
                .iter()
                .flatten()
                .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
            {
                return invalid("holds an srgb colour table".to_string());
            }
            return Ok(());
        }
        if self.stops.is_empty() {
            return invalid("holds at least one stop".to_string());
        }
        for stop in &self.stops {
            if !stop.position.is_finite() || !(0.0..=1.0).contains(&stop.position) {
                return invalid("holds a stop inside the unit interval".to_string());
            }
            if stop
                .color
                .iter()
                .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
            {
                return invalid("holds an srgb stop color".to_string());
            }
            if !stop.opacity.is_finite() || !(0.0..=1.0).contains(&stop.opacity) {
                return invalid("holds a unit stop opacity".to_string());
            }
        }
        Ok(())
    }
}

impl RenderSpec {
    pub fn of(shading: Shading, exposure: f32, clip: Clip) -> Self {
        Self {
            exposure,
            shading: ShadingSpec {
                ambient: shading.ambient,
                diffuse: shading.diffuse,
                shadows: shading.shadows,
                azimuth: shading.azimuth,
                elevation: shading.elevation,
            },
            clip: ClipSpec::of(clip),
        }
    }

    pub fn clip(self) -> Clip {
        self.clip
            .and_then(ClipSpec::clip)
            .unwrap_or_else(Clip::none)
    }

    pub fn shading(self) -> Shading {
        Shading {
            ambient: self.shading.ambient,
            diffuse: self.shading.diffuse,
            shadows: self.shading.shadows,
            azimuth: self.shading.azimuth,
            elevation: self.shading.elevation,
        }
    }

    pub(super) fn checked(self) -> Result<(), ProtocolError> {
        let invalid =
            |detail: String| Err(ProtocolError::Invalid(format!("the rendering {detail}")));
        if !self.exposure.is_finite() || self.exposure <= 0.0 {
            return invalid("scales radiance by a positive exposure".to_string());
        }
        let shading = self.shading;
        for value in [shading.ambient, shading.diffuse] {
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return invalid("carries unit lighting weights".to_string());
            }
        }
        if !shading.shadows.is_finite() || !(0.0..=1.0).contains(&shading.shadows) {
            return invalid("carries a unit shadow strength".to_string());
        }
        if !shading.azimuth.is_finite() || shading.azimuth.abs() > grana_display::AZIMUTH_LIMIT {
            return invalid("stands its key light at a finite azimuth".to_string());
        }
        if !shading.elevation.is_finite()
            || shading.elevation.abs() > grana_display::ELEVATION_LIMIT
        {
            return invalid("stands its key light between the poles".to_string());
        }
        if let Some(clip) = self.clip
            && clip.clip().is_none()
        {
            return invalid("clips along a unit plane at a finite depth".to_string());
        }
        Ok(())
    }
}

impl ClipSpec {
    pub(crate) fn of(clip: Clip) -> Option<Self> {
        let (normal, offset) = clip.parts();
        clip.enabled().then_some(Self { normal, offset })
    }

    pub(crate) fn clip(self) -> Option<Clip> {
        Clip::restore(self.normal, self.offset)
    }
}

impl RegionSpec {
    pub fn of(region: grana_volume::Region, world: Vec3) -> Option<Self> {
        if !region.enabled() {
            return None;
        }
        let half = 0.5 * world;
        let center = region.center();
        Some(Self {
            center: [0, 1, 2].map(|index| (center[index] + half[index]) / world[index]),
            axes: [0, 1, 2].map(|index| region.axis(index).to_array()),
            half: region.half().to_array(),
        })
    }

    pub fn region(self, world: Vec3) -> grana_volume::Region {
        let half = 0.5 * world;
        let center = Vec3::new(
            self.center[0] * world.x - half.x,
            self.center[1] * world.y - half.y,
            self.center[2] * world.z - half.z,
        );
        grana_volume::Region::checked(center.to_array(), self.axes, self.half)
            .expect("a checked region spec describes an orthonormal box")
    }

    pub fn size(self) -> Vec3 {
        Vec3::from(self.half) * 2.0
    }

    pub(super) fn checked(self) -> Result<(), ProtocolError> {
        if self.center.iter().any(|value| !value.is_finite())
            || self.center.iter().any(|value| !(0.0..=1.0).contains(value))
        {
            return Err(ProtocolError::Invalid(
                "a region center lies inside the dataset".to_string(),
            ));
        }
        if self.half.iter().any(|value| !value.is_finite()) || self.half.iter().any(|&v| v <= 0.0) {
            return Err(ProtocolError::Invalid(
                "a region box holds a positive extent on every axis".to_string(),
            ));
        }
        if grana_volume::Region::checked(self.center, self.axes, self.half).is_none() {
            return Err(ProtocolError::Invalid(
                "a region box carries orthonormal axes".to_string(),
            ));
        }
        Ok(())
    }
}

impl MaterialSpec {
    pub fn of(material: Material) -> Option<Self> {
        if material == Material::DEFAULT {
            return None;
        }
        Some(Self {
            roughness: material.roughness(),
            metallic: material.metallic(),
        })
    }

    pub fn material(self) -> Material {
        Material::new(self.roughness, self.metallic)
    }

    pub(super) fn checked(self, name: &str) -> Result<(), ProtocolError> {
        for value in [self.roughness, self.metallic] {
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return Err(ProtocolError::Invalid(format!(
                    "{name} carries unit material weights"
                )));
            }
        }
        Ok(())
    }
}

impl SetSpec {
    pub fn mask(&self) -> Option<&str> {
        self.mask.as_deref()
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn thickness(&self) -> Option<f32> {
        self.track.map(|track| track.thickness)
    }

    pub fn track_visible(&self) -> Option<bool> {
        self.track.map(|track| track.visible)
    }

    pub fn measure(&self) -> Option<&MeasureSpec> {
        self.measure.as_ref()
    }

    pub fn material(&self) -> Material {
        self.material
            .map_or(Material::DEFAULT, MaterialSpec::material)
    }

    pub fn group(&self) -> Group {
        self.measure
            .as_ref()
            .map_or(Group::Object, MeasureSpec::group)
    }

    pub fn aggregate(&self) -> Aggregate {
        self.measure
            .as_ref()
            .map_or(Aggregate::MEAN, MeasureSpec::aggregate)
    }

    pub fn sweep_parameters(&self) -> Vec<(&'static str, f64)> {
        self.source.sweep_parameters()
    }
}

pub struct ResolvedMeasure {
    pub filters: Vec<Filter>,
    pub axes: Option<[usize; 2]>,
    pub lasso: Option<Lasso>,
    pub sort: Option<(usize, bool)>,
    pub shown: Vec<usize>,
}

impl MeasureSpec {
    pub fn group(&self) -> Group {
        Group::parse(&self.group).expect("a measure group names a table grouping")
    }

    pub fn aggregate(&self) -> Aggregate {
        Aggregate::parse(&self.aggregate).expect("a measure aggregate names a reduction")
    }

    pub fn scope(&self) -> Scope {
        self.scope.as_deref().map_or(Scope::All, |scope| {
            Scope::parse(scope).expect("a measure scope names a range")
        })
    }

    pub fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    pub fn plugin(&self) -> Option<(grana_plugin_api::Pinned, Vec<f32>)> {
        match (&self.plugin, &self.sha256) {
            (Some(name), Some(digest)) => Some((
                grana_plugin_api::Pinned::new(name.clone(), *digest),
                self.plugin_params.clone(),
            )),
            _ => None,
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn view(&self) -> Option<MeasureView> {
        self.view
            .as_deref()
            .map(|view| MeasureView::parse(view).expect("a measure view names a plot"))
    }

    pub fn axes(&self) -> Option<[&str; 2]> {
        self.axes.as_ref().map(|[x, y]| [x.as_str(), y.as_str()])
    }

    pub fn lasso(&self) -> Option<&LassoSpec> {
        self.lasso.as_ref()
    }

    pub fn compare(&self) -> &[String] {
        &self.compare
    }

    pub fn filters(&self, table: &Table) -> Result<Vec<Filter>, String> {
        self.filters
            .iter()
            .map(|filter| {
                let column = table
                    .column(&filter.column)
                    .ok_or_else(|| format!("the table has no column named {}", filter.column))?;
                match &filter.categories {
                    Some(codes) => {
                        if table.columns()[column].categories().is_none() {
                            return Err(format!(
                                "the table column {} is not categorical",
                                filter.column
                            ));
                        }
                        Ok(Filter::categories(column, codes.iter().copied()))
                    }
                    None => Ok(Filter::new(
                        column,
                        filter.minimum.ok_or_else(|| {
                            format!("the filter of {} has no minimum", filter.column)
                        })?,
                        filter.maximum.ok_or_else(|| {
                            format!("the filter of {} has no maximum", filter.column)
                        })?,
                    )),
                }
            })
            .collect()
    }

    pub fn resolve(&self, table: &Table) -> Result<ResolvedMeasure, String> {
        let column = |name: &str| {
            table
                .column(name)
                .ok_or_else(|| format!("the table has no column named {name}"))
        };
        let filters = self.filters(table)?;
        let axes = match &self.axes {
            None => None,
            Some([x, y]) => Some([column(x)?, column(y)?]),
        };
        let lasso = match &self.lasso {
            None => None,
            Some(lasso) => {
                let x = column(&lasso.x)?;
                let y = column(&lasso.y)?;
                Some(
                    Lasso::new(x, y, lasso.points.clone())
                        .ok_or_else(|| "the lasso gates a degenerate polygon".to_string())?,
                )
            }
        };
        let sort = match &self.sort {
            None => None,
            Some(sort) => Some((column(&sort.column)?, sort.descending)),
        };
        let mut shown = Vec::with_capacity(self.columns.len());
        for name in &self.columns {
            shown.push(column(name)?);
        }
        Ok(ResolvedMeasure {
            filters,
            axes,
            lasso,
            sort,
            shown,
        })
    }

    pub(super) fn checked(
        &self,
        set: &str,
        tracked: bool,
        molecules: bool,
    ) -> Result<(), ProtocolError> {
        let invalid =
            |detail: String| Err(ProtocolError::Invalid(format!("the set {set} {detail}")));
        let group = Group::parse(&self.group).ok_or_else(|| {
            ProtocolError::Invalid(format!("the set {set} names an unknown grouping"))
        })?;
        let aggregate = Aggregate::parse(&self.aggregate).ok_or_else(|| {
            ProtocolError::Invalid(format!("the set {set} names an unknown aggregate"))
        })?;
        if group == Group::Object && aggregate != Aggregate::MEAN {
            return invalid("measures objects without an aggregate".to_string());
        }
        if group == Group::Track && !tracked {
            return invalid("groups by tracks without tracking".to_string());
        }
        if group == Group::Molecule && !molecules {
            return invalid("groups by molecules without clustered localizations".to_string());
        }
        if let Some(scope) = &self.scope
            && Scope::parse(scope).is_none()
        {
            return invalid("names an unknown statistics range".to_string());
        }
        if let Some(view) = &self.view
            && MeasureView::parse(view).is_none()
        {
            return invalid("names an unknown statistics view".to_string());
        }
        if let Some(target) = &self.target
            && target.trim().is_empty()
        {
            return invalid("pairs with an unnamed object set".to_string());
        }
        if self.plugin.is_some() != self.sha256.is_some() {
            return invalid("pins its plugin by name and digest".to_string());
        }
        if self
            .plugin
            .as_deref()
            .is_some_and(|name| name.trim().is_empty())
        {
            return invalid("measures by an unnamed plugin".to_string());
        }
        if self.plugin.is_some() && group != Group::Object {
            return invalid("measures by a plugin without the object grouping".to_string());
        }
        if self.plugin_params.iter().any(|value| !value.is_finite()) {
            return invalid("measures by a plugin with non-finite parameters".to_string());
        }
        if let Some([x, y]) = &self.axes
            && (x.trim().is_empty() || y.trim().is_empty())
        {
            return invalid("names an empty plot axis".to_string());
        }
        if let Some(lasso) = &self.lasso {
            lasso.checked(set)?;
        }
        for filter in &self.filters {
            filter.checked(set)?;
        }
        for (index, column) in self.columns.iter().enumerate() {
            if column.trim().is_empty() {
                return invalid("shows an unnamed column".to_string());
            }
            if self.columns[..index].contains(column) {
                return invalid(format!("shows the column {column} twice"));
            }
        }
        for (index, column) in self.compare.iter().enumerate() {
            if column.trim().is_empty() {
                return invalid("compares an unnamed column".to_string());
            }
            if self.compare[..index].contains(column) {
                return invalid(format!("compares the column {column} twice"));
            }
        }
        if let Some(sort) = &self.sort
            && sort.column.trim().is_empty()
        {
            return invalid("sorts an unnamed column".to_string());
        }
        Ok(())
    }
}

impl SourceSpec {
    pub fn kind(&self) -> Option<ObjectKind> {
        match self {
            Self::Spots { .. }
            | Self::External { .. }
            | Self::Localizations { .. }
            | Self::FrameLocalizations { .. } => Some(ObjectKind::Spots),
            Self::Surfaces { .. } | Self::Segments { .. } | Self::Labels { .. } => {
                Some(ObjectKind::Surfaces)
            }
            Self::Filaments { .. } => Some(ObjectKind::Filaments),
            Self::Cells { .. } => Some(ObjectKind::Cells),
            Self::Spines { .. } => Some(ObjectKind::Spines),
            Self::Empty { object, .. } => ObjectKind::from_key(object),
            Self::Filtered { .. }
            | Self::Copy { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Transformed { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. } => None,
        }
    }

    pub fn channel(&self) -> Option<&str> {
        match self {
            Self::Spots { channel, .. }
            | Self::Surfaces { channel, .. }
            | Self::Filaments { channel, .. }
            | Self::Cells { channel, .. }
            | Self::Segments { channel, .. }
            | Self::Localizations { channel, .. }
            | Self::FrameLocalizations { channel, .. }
            | Self::Empty { channel, .. } => Some(channel),
            Self::Labels { .. }
            | Self::External { .. }
            | Self::Spines { .. }
            | Self::Filtered { .. }
            | Self::Copy { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Transformed { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. } => None,
        }
    }

    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Labels { label } => Some(label),
            Self::Spots { .. }
            | Self::External { .. }
            | Self::Localizations { .. }
            | Self::FrameLocalizations { .. }
            | Self::Empty { .. }
            | Self::Surfaces { .. }
            | Self::Filaments { .. }
            | Self::Cells { .. }
            | Self::Segments { .. }
            | Self::Spines { .. }
            | Self::Filtered { .. }
            | Self::Copy { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Transformed { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. } => None,
        }
    }

    pub fn file(&self) -> Option<&str> {
        match self {
            Self::External { file } | Self::Localizations { file, .. } => Some(file),
            Self::Spots { .. }
            | Self::Surfaces { .. }
            | Self::Filaments { .. }
            | Self::Cells { .. }
            | Self::Segments { .. }
            | Self::Labels { .. }
            | Self::Spines { .. }
            | Self::Empty { .. }
            | Self::FrameLocalizations { .. }
            | Self::Filtered { .. }
            | Self::Copy { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Transformed { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. } => None,
        }
    }

    pub fn molecules(&self) -> Option<&MoleculesSpec> {
        match self {
            Self::Localizations { molecules, .. } | Self::FrameLocalizations { molecules, .. } => {
                Some(molecules)
            }
            _ => None,
        }
    }

    pub fn params(&self) -> Option<ObjectParams> {
        Some(match *self {
            Self::Spots {
                diameter,
                diameter_y,
                diameter_z,
                contrast,
                ..
            } => ObjectParams::Spots(SpotParams::new(
                reach_of(diameter, diameter_y, diameter_z),
                contrast,
            )),
            Self::Surfaces {
                threshold,
                threshold_absolute,
                grain,
                grain_y,
                grain_z,
                split,
                min_volume,
                opening,
                closing,
                min_sphericity,
                min_mean_intensity,
                ..
            } => ObjectParams::Surfaces(SurfaceParams::new(
                threshold_of(threshold, threshold_absolute),
                reach_of(grain, grain_y, grain_z),
                split,
                min_volume,
                SurfaceFilter::new(opening, closing, min_sphericity, min_mean_intensity),
            )),
            Self::Filaments {
                threshold,
                threshold_absolute,
                min_length,
                min_diameter,
                max_diameter,
                ..
            } => ObjectParams::Filaments(FilamentParams::new(
                threshold_of(threshold, threshold_absolute),
                min_length,
                min_diameter,
                max_diameter.unwrap_or(f32::INFINITY),
            )),
            Self::Cells {
                reach,
                grain,
                grain_y,
                grain_z,
                ..
            } => ObjectParams::Cells(CellParams::new(reach, reach_of(grain, grain_y, grain_z))),
            Self::Labels { .. }
            | Self::Segments { .. }
            | Self::External { .. }
            | Self::Localizations { .. }
            | Self::FrameLocalizations { .. }
            | Self::Empty { .. }
            | Self::Spines { .. }
            | Self::Filtered { .. }
            | Self::Copy { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Transformed { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. } => {
                return None;
            }
        })
    }

    pub fn segment(&self) -> Result<Option<SegmentParams>, ProtocolError> {
        match self {
            Self::Segments {
                foreground,
                density,
                min_volume,
                ..
            } => SegmentParams::checked(*foreground, *density, *min_volume)
                .map(Some)
                .ok_or_else(|| {
                    let detail = if !SegmentParams::allows(0, *foreground) {
                        "needs a unit foreground threshold"
                    } else if !SegmentParams::allows(1, *density) {
                        "needs a bounded density threshold"
                    } else {
                        "needs a bounded minimum volume"
                    };
                    ProtocolError::Invalid(format!("a segments source {detail}"))
                }),
            _ => Ok(None),
        }
    }

    pub fn sweep_parameters(&self) -> Vec<(&'static str, f64)> {
        fn optional(
            parameters: &mut Vec<(&'static str, f64)>,
            name: &'static str,
            value: Option<f32>,
        ) {
            if let Some(value) = value {
                parameters.push((name, f64::from(value)));
            }
        }
        let mut parameters = Vec::new();
        match self {
            Self::Spots {
                diameter,
                diameter_y,
                diameter_z,
                contrast,
                ..
            } => {
                parameters.push(("diameter", f64::from(*diameter)));
                optional(&mut parameters, "diameter_y", *diameter_y);
                optional(&mut parameters, "diameter_z", *diameter_z);
                parameters.push(("contrast", f64::from(*contrast)));
            }
            Self::Surfaces {
                threshold,
                grain,
                grain_y,
                grain_z,
                split,
                min_volume,
                opening,
                closing,
                min_sphericity,
                min_mean_intensity,
                ..
            } => {
                parameters.push(("threshold", f64::from(*threshold)));
                parameters.push(("grain", f64::from(*grain)));
                optional(&mut parameters, "grain_y", *grain_y);
                optional(&mut parameters, "grain_z", *grain_z);
                parameters.push(("split", f64::from(*split)));
                parameters.push(("min_volume", f64::from(*min_volume)));
                parameters.push(("opening", f64::from(*opening)));
                parameters.push(("closing", f64::from(*closing)));
                parameters.push(("min_sphericity", f64::from(*min_sphericity)));
                parameters.push(("min_mean_intensity", f64::from(*min_mean_intensity)));
            }
            Self::Filaments {
                threshold,
                min_length,
                min_diameter,
                max_diameter,
                ..
            } => {
                parameters.push(("threshold", f64::from(*threshold)));
                parameters.push(("min_length", f64::from(*min_length)));
                parameters.push(("min_diameter", f64::from(*min_diameter)));
                optional(&mut parameters, "max_diameter", *max_diameter);
            }
            Self::Cells {
                reach,
                grain,
                grain_y,
                grain_z,
                ..
            } => {
                parameters.push(("reach", f64::from(*reach)));
                parameters.push(("grain", f64::from(*grain)));
                optional(&mut parameters, "grain_y", *grain_y);
                optional(&mut parameters, "grain_z", *grain_z);
            }
            Self::Segments {
                foreground,
                density,
                min_volume,
                ..
            } => {
                parameters.push(("foreground", f64::from(*foreground)));
                parameters.push(("density", f64::from(*density)));
                parameters.push(("min_volume", f64::from(*min_volume)));
            }
            Self::Localizations { molecules, .. } => {
                parameters.push(("pixel", f64::from(molecules.pixel)));
                parameters.push(("blur", f64::from(molecules.blur)));
                parameters.push(("depth", f64::from(molecules.depth)));
                optional(&mut parameters, "min_photons", molecules.min_photons);
                optional(&mut parameters, "max_precision", molecules.max_precision);
                parameters.push(("radius", f64::from(molecules.radius)));
                parameters.push(("dark", f64::from(molecules.dark)));
                parameters.push(("minimum", f64::from(molecules.minimum)));
            }
            Self::FrameLocalizations {
                diameter,
                contrast,
                molecules,
                ..
            } => {
                parameters.push(("diameter", f64::from(*diameter)));
                parameters.push(("contrast", f64::from(*contrast)));
                parameters.push(("pixel", f64::from(molecules.pixel)));
                parameters.push(("blur", f64::from(molecules.blur)));
                parameters.push(("depth", f64::from(molecules.depth)));
                optional(&mut parameters, "min_photons", molecules.min_photons);
                optional(&mut parameters, "max_precision", molecules.max_precision);
                parameters.push(("radius", f64::from(molecules.radius)));
                parameters.push(("dark", f64::from(molecules.dark)));
                parameters.push(("minimum", f64::from(molecules.minimum)));
            }
            Self::Labels { .. }
            | Self::External { .. }
            | Self::Spines { .. }
            | Self::Empty { .. }
            | Self::Filtered { .. }
            | Self::Copy { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Transformed { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. } => {}
        }
        parameters
    }

    pub(crate) fn set_sweep_parameter(
        &mut self,
        parameter: &str,
        value: f64,
    ) -> Result<(), ProtocolError> {
        fn float(value: f64, parameter: &str) -> Result<f32, ProtocolError> {
            if value.is_finite() {
                Ok(value as f32)
            } else {
                Err(ProtocolError::Invalid(format!(
                    "the sweep parameter {parameter} needs a finite value"
                )))
            }
        }
        fn count(value: f64, parameter: &str) -> Result<u32, ProtocolError> {
            if value.is_finite()
                && value.fract() == 0.0
                && (0.0..=f64::from(u32::MAX)).contains(&value)
            {
                Ok(value as u32)
            } else {
                Err(ProtocolError::Invalid(format!(
                    "the sweep parameter {parameter} needs a whole count"
                )))
            }
        }
        fn optional(
            slot: &mut Option<f32>,
            parameter: &str,
            name: &str,
            value: f64,
        ) -> Result<bool, ProtocolError> {
            if slot.is_some() && name == parameter {
                *slot = Some(float(value, parameter)?);
                Ok(true)
            } else {
                Ok(false)
            }
        }
        let invalid =
            || ProtocolError::Invalid(format!("the source names no sweep parameter {parameter}"));
        match self {
            Self::Spots {
                diameter,
                diameter_y,
                diameter_z,
                contrast,
                ..
            } => {
                if optional(diameter_y, parameter, "diameter_y", value)?
                    || optional(diameter_z, parameter, "diameter_z", value)?
                {
                    return Ok(());
                }
                match parameter {
                    "diameter" => *diameter = float(value, parameter)?,
                    "contrast" => *contrast = float(value, parameter)?,
                    _ => return Err(invalid()),
                }
            }
            Self::Surfaces {
                threshold,
                grain,
                grain_y,
                grain_z,
                split,
                min_volume,
                opening,
                closing,
                min_sphericity,
                min_mean_intensity,
                ..
            } => {
                if optional(grain_y, parameter, "grain_y", value)?
                    || optional(grain_z, parameter, "grain_z", value)?
                {
                    return Ok(());
                }
                match parameter {
                    "threshold" => *threshold = float(value, parameter)?,
                    "grain" => *grain = float(value, parameter)?,
                    "split" => *split = float(value, parameter)?,
                    "min_volume" => *min_volume = float(value, parameter)?,
                    "opening" => *opening = float(value, parameter)?,
                    "closing" => *closing = float(value, parameter)?,
                    "min_sphericity" => *min_sphericity = float(value, parameter)?,
                    "min_mean_intensity" => *min_mean_intensity = float(value, parameter)?,
                    _ => return Err(invalid()),
                }
            }
            Self::Filaments {
                threshold,
                min_length,
                min_diameter,
                max_diameter,
                ..
            } => {
                if optional(max_diameter, parameter, "max_diameter", value)? {
                    return Ok(());
                }
                match parameter {
                    "threshold" => *threshold = float(value, parameter)?,
                    "min_length" => *min_length = float(value, parameter)?,
                    "min_diameter" => *min_diameter = float(value, parameter)?,
                    _ => return Err(invalid()),
                }
            }
            Self::Cells {
                reach,
                grain,
                grain_y,
                grain_z,
                ..
            } => {
                if optional(grain_y, parameter, "grain_y", value)?
                    || optional(grain_z, parameter, "grain_z", value)?
                {
                    return Ok(());
                }
                match parameter {
                    "reach" => *reach = float(value, parameter)?,
                    "grain" => *grain = float(value, parameter)?,
                    _ => return Err(invalid()),
                }
            }
            Self::Segments {
                foreground,
                density,
                min_volume,
                ..
            } => match parameter {
                "foreground" => *foreground = float(value, parameter)?,
                "density" => *density = float(value, parameter)?,
                "min_volume" => *min_volume = float(value, parameter)?,
                _ => return Err(invalid()),
            },
            Self::Localizations { molecules, .. } => {
                if optional(&mut molecules.min_photons, parameter, "min_photons", value)?
                    || optional(
                        &mut molecules.max_precision,
                        parameter,
                        "max_precision",
                        value,
                    )?
                {
                    return Ok(());
                }
                match parameter {
                    "pixel" => molecules.pixel = float(value, parameter)?,
                    "blur" => molecules.blur = float(value, parameter)?,
                    "depth" => molecules.depth = float(value, parameter)?,
                    "radius" => molecules.radius = float(value, parameter)?,
                    "dark" => molecules.dark = count(value, parameter)?,
                    "minimum" => molecules.minimum = count(value, parameter)?,
                    _ => return Err(invalid()),
                }
            }
            Self::FrameLocalizations {
                diameter,
                contrast,
                molecules,
                ..
            } => {
                if optional(&mut molecules.min_photons, parameter, "min_photons", value)?
                    || optional(
                        &mut molecules.max_precision,
                        parameter,
                        "max_precision",
                        value,
                    )?
                {
                    return Ok(());
                }
                match parameter {
                    "diameter" => *diameter = float(value, parameter)?,
                    "contrast" => *contrast = float(value, parameter)?,
                    "pixel" => molecules.pixel = float(value, parameter)?,
                    "blur" => molecules.blur = float(value, parameter)?,
                    "depth" => molecules.depth = float(value, parameter)?,
                    "radius" => molecules.radius = float(value, parameter)?,
                    "dark" => molecules.dark = count(value, parameter)?,
                    "minimum" => molecules.minimum = count(value, parameter)?,
                    _ => return Err(invalid()),
                }
            }
            Self::Labels { .. }
            | Self::External { .. }
            | Self::Spines { .. }
            | Self::Empty { .. }
            | Self::Filtered { .. }
            | Self::Copy { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Transformed { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. } => return Err(invalid()),
        }
        Ok(())
    }

    pub fn seeds(&self) -> &[Vec<[f32; 3]>] {
        match self {
            Self::Surfaces { seeds, .. }
            | Self::Segments { seeds, .. }
            | Self::Filaments { seeds, .. } => seeds,
            Self::Spots { .. }
            | Self::Cells { .. }
            | Self::Labels { .. }
            | Self::External { .. }
            | Self::Localizations { .. }
            | Self::FrameLocalizations { .. }
            | Self::Spines { .. }
            | Self::Empty { .. }
            | Self::Filtered { .. }
            | Self::Copy { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Transformed { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. } => &[],
        }
    }

    pub fn seed_source(&self) -> Option<&str> {
        match self {
            Self::Surfaces { seed_source, .. }
            | Self::Segments { seed_source, .. }
            | Self::Filaments { seed_source, .. } => seed_source.as_deref(),
            Self::Cells { seed_source, .. } => Some(seed_source),
            Self::Spots { .. }
            | Self::Labels { .. }
            | Self::External { .. }
            | Self::Localizations { .. }
            | Self::FrameLocalizations { .. }
            | Self::Spines { .. }
            | Self::Empty { .. }
            | Self::Filtered { .. }
            | Self::Copy { .. }
            | Self::Edited { .. }
            | Self::FilamentEdited { .. }
            | Self::SpotEdited { .. }
            | Self::Masked { .. }
            | Self::Transformed { .. }
            | Self::Merged { .. }
            | Self::Boolean { .. } => None,
        }
    }

    pub(super) fn checked(&self, set: &str) -> Result<(), ProtocolError> {
        let invalid =
            |detail: String| Err(ProtocolError::Invalid(format!("the set {set} {detail}")));
        match self {
            Self::Spots {
                channel,
                diameter,
                diameter_y,
                diameter_z,
                contrast,
            } => {
                validate(channel, &format!("the channel of {set}"))?;
                if !(diameter.is_finite() && *diameter > 0.0) {
                    return invalid("needs a positive spot diameter".to_string());
                }
                if !diameter_y.is_none_or(|y| y.is_finite() && y > 0.0) {
                    return invalid("needs a positive spot width".to_string());
                }
                if !diameter_z.is_none_or(|z| z.is_finite() && z > 0.0) {
                    return invalid("needs a positive spot depth".to_string());
                }
                if !(contrast.is_finite() && *contrast >= 0.0) {
                    return invalid("needs a non-negative contrast threshold".to_string());
                }
            }
            Self::Surfaces {
                channel,
                threshold,
                threshold_absolute,
                grain,
                grain_y,
                grain_z,
                split,
                min_volume,
                opening,
                closing,
                min_sphericity,
                min_mean_intensity,
                seeds,
                seed_source,
            } => {
                validate(channel, &format!("the channel of {set}"))?;
                if *threshold_absolute {
                    if !threshold.is_finite() {
                        return invalid("needs a finite absolute surface threshold".to_string());
                    }
                } else if !(0.0..=1.0).contains(threshold) {
                    return invalid("needs a unit surface threshold".to_string());
                }
                if !(grain.is_finite() && *grain >= 0.0) {
                    return invalid("needs a non-negative surface grain".to_string());
                }
                if !grain_y.is_none_or(|y| y.is_finite() && y >= 0.0) {
                    return invalid("needs a non-negative surface width grain".to_string());
                }
                if !grain_z.is_none_or(|z| z.is_finite() && z >= 0.0) {
                    return invalid("needs a non-negative surface depth grain".to_string());
                }
                if !(0.0..=1.0).contains(split) {
                    return invalid("needs a unit surface split".to_string());
                }
                if !(min_volume.is_finite() && *min_volume >= 0.0) {
                    return invalid("needs a non-negative minimum volume".to_string());
                }
                if !(opening.is_finite() && *opening >= 0.0) {
                    return invalid("needs a non-negative surface opening radius".to_string());
                }
                if !(closing.is_finite() && *closing >= 0.0) {
                    return invalid("needs a non-negative surface closing radius".to_string());
                }
                if !(0.0..=1.0).contains(min_sphericity) {
                    return invalid("needs a unit sphericity filter".to_string());
                }
                if !(0.0..=1.0).contains(min_mean_intensity) {
                    return invalid("needs a unit intensity filter".to_string());
                }
                if seeds
                    .iter()
                    .flatten()
                    .any(|point| point.iter().any(|value| !value.is_finite()))
                {
                    return invalid("seeds finite points".to_string());
                }
                if let Some(source) = seed_source {
                    validate(source, "a seed source")?;
                    if !seeds.is_empty() {
                        return invalid("seeds from one source or from points".to_string());
                    }
                    if source == set {
                        return invalid("seeds from itself".to_string());
                    }
                }
            }
            Self::Filaments {
                channel,
                threshold,
                threshold_absolute,
                min_length,
                min_diameter,
                max_diameter,
                seeds,
                seed_source,
            } => {
                validate(channel, &format!("the channel of {set}"))?;
                if *threshold_absolute {
                    if !threshold.is_finite() {
                        return invalid("needs a finite absolute filament threshold".to_string());
                    }
                } else if !(0.0..=1.0).contains(threshold) {
                    return invalid("needs a unit filament threshold".to_string());
                }
                if !(min_length.is_finite() && *min_length > 0.0) {
                    return invalid("needs a positive minimum length".to_string());
                }
                if !(min_diameter.is_finite() && *min_diameter >= 0.0) {
                    return invalid("needs a non-negative minimum diameter".to_string());
                }
                if !max_diameter
                    .is_none_or(|value| value.is_finite() && value >= 0.0 && value >= *min_diameter)
                {
                    return invalid("needs a maximum diameter above the minimum".to_string());
                }
                if seeds
                    .iter()
                    .flatten()
                    .any(|point| point.iter().any(|value| !value.is_finite()))
                {
                    return invalid("seeds finite points".to_string());
                }
                if let Some(source) = seed_source {
                    validate(source, "a seed source")?;
                    if !seeds.is_empty() {
                        return invalid("seeds from one source or from points".to_string());
                    }
                    if source == set {
                        return invalid("seeds from itself".to_string());
                    }
                }
            }
            Self::Cells {
                channel,
                reach,
                grain,
                grain_y,
                grain_z,
                seed_source,
            } => {
                validate(channel, &format!("the channel of {set}"))?;
                if !(reach.is_finite() && *reach > 0.0) {
                    return invalid("needs a positive reach".to_string());
                }
                if !(grain.is_finite() && *grain >= 0.0) {
                    return invalid("needs a non-negative cell grain".to_string());
                }
                if !grain_y.is_none_or(|y| y.is_finite() && y >= 0.0) {
                    return invalid("needs a non-negative cell width grain".to_string());
                }
                if !grain_z.is_none_or(|z| z.is_finite() && z >= 0.0) {
                    return invalid("needs a non-negative cell depth grain".to_string());
                }
                validate(seed_source, "a cell nucleus source")?;
                if seed_source == set {
                    return invalid("grows from itself".to_string());
                }
            }
            Self::Segments {
                channel,
                foreground,
                density,
                min_volume,
                seeds,
                seed_source,
            } => {
                validate(channel, &format!("the channel of {set}"))?;
                if !SegmentParams::allows(0, *foreground) {
                    return invalid("needs a unit foreground threshold".to_string());
                }
                if !SegmentParams::allows(1, *density) {
                    return invalid("needs a bounded density threshold".to_string());
                }
                if !SegmentParams::allows(2, *min_volume) {
                    return invalid("needs a bounded minimum volume".to_string());
                }
                if seeds
                    .iter()
                    .flatten()
                    .any(|point| point.iter().any(|value| !value.is_finite()))
                {
                    return invalid("seeds finite points".to_string());
                }
                if let Some(source) = seed_source {
                    validate(source, "a seed source")?;
                    if !seeds.is_empty() {
                        return invalid("seeds from one source or from points".to_string());
                    }
                    if source == set {
                        return invalid("seeds from itself".to_string());
                    }
                }
            }
            Self::Labels { label } => {
                validate(label, &format!("the label image of {set}"))?;
            }
            Self::External { file } => {
                validate(file, &format!("the object file of {set}"))?;
            }
            Self::Empty { object, channel } => {
                validate(channel, &format!("the channel of {set}"))?;
                if ObjectKind::from_key(object).is_none() {
                    return invalid(format!("names the unknown object kind {object}"));
                }
            }
            Self::Localizations {
                channel,
                file,
                molecules,
            } => {
                validate(channel, &format!("the channel of {set}"))?;
                validate(file, &format!("the localization table of {set}"))?;
                molecules.checked(set)?;
            }
            Self::FrameLocalizations {
                channel,
                diameter,
                contrast,
                molecules,
            } => {
                validate(channel, &format!("the channel of {set}"))?;
                if grana_object::LocalizationParams::checked(*diameter, *contrast).is_none() {
                    return invalid(
                        "needs supported localization detection parameters".to_string(),
                    );
                }
                molecules.checked(set)?;
            }
            Self::Filtered {
                source,
                group,
                filters,
                lasso,
            } => {
                validate(source, &format!("the source of {set}"))?;
                let group = Group::parse(group).ok_or_else(|| {
                    ProtocolError::Invalid(format!("the set {set} filters an unknown grouping"))
                })?;
                if group == Group::Timepoint {
                    return invalid("filters objects or tracks".to_string());
                }
                if filters.is_empty() && lasso.is_none() {
                    return invalid("filters at least one measurement".to_string());
                }
                for filter in filters {
                    filter.checked(set)?;
                }
                if let Some(lasso) = lasso {
                    lasso.checked(set)?;
                }
            }
            Self::Copy { source } => {
                validate(source, &format!("the source of {set}"))?;
            }
            Self::Edited { source, edits } => {
                validate(source, &format!("the source of {set}"))?;
                if edits.is_empty() {
                    return invalid("edits at least one surface".to_string());
                }
                for edit in edits {
                    edit.clone().edit().map_err(|detail| {
                        ProtocolError::Invalid(format!("the set {set} {detail}"))
                    })?;
                }
            }
            Self::FilamentEdited { source, edits } => {
                validate(source, &format!("the source of {set}"))?;
                if edits.is_empty() {
                    return invalid("edits at least one filament".to_string());
                }
                for edit in edits {
                    edit.clone().edit().map_err(|detail| {
                        ProtocolError::Invalid(format!("the set {set} {detail}"))
                    })?;
                }
            }
            Self::Spines { source, edits } => {
                validate(source, &format!("the source of {set}"))?;
                if source == set {
                    return invalid("detects spines from itself".to_string());
                }
                for edit in edits {
                    edit.clone().edit().map_err(|detail| {
                        ProtocolError::Invalid(format!("the set {set} {detail}"))
                    })?;
                }
            }
            Self::SpotEdited { source, edits } => {
                validate(source, &format!("the source of {set}"))?;
                if source == set {
                    return invalid("edits its own spots".to_string());
                }
                if edits.is_empty() {
                    return invalid("edits at least one spot".to_string());
                }
                for edit in edits {
                    edit.clone().edit().map_err(|detail| {
                        ProtocolError::Invalid(format!("the set {set} {detail}"))
                    })?;
                }
            }
            Self::Masked { source, edits } => {
                validate(source, &format!("the source of {set}"))?;
                if source == set {
                    return invalid("edits its own mask".to_string());
                }
                if edits.is_empty() {
                    return invalid("paints at least one mask stroke".to_string());
                }
                for edit in edits {
                    edit.clone().edit().map_err(|detail| {
                        ProtocolError::Invalid(format!("the set {set} {detail}"))
                    })?;
                }
            }
            Self::Transformed {
                source,
                plugin,
                sha256: _,
                params,
            } => {
                validate(source, &format!("the source of {set}"))?;
                validate(plugin, "the transforming plugin")?;
                if source == set {
                    return invalid("transforms itself".to_string());
                }
                if params.iter().any(|value| !value.is_finite()) {
                    return invalid("transforms with non-finite parameters".to_string());
                }
            }
            Self::Merged { parts } => {
                if parts.is_empty() {
                    return invalid("merges at least one part".to_string());
                }
                for part in parts {
                    validate(&part.name, &format!("a merged part of {set}"))?;
                    part.source.checked(&part.name)?;
                }
            }
            Self::Boolean { left, right, .. } => {
                validate(left, &format!("the left source of {set}"))?;
                validate(right, &format!("the right source of {set}"))?;
                if left == right {
                    return invalid("combines one object set with itself".to_string());
                }
                if left == set || right == set {
                    return invalid("combines itself".to_string());
                }
            }
        }
        Ok(())
    }
}

impl FilterSpec {
    pub(crate) fn of_rule(column: &str, rule: &grana_measure::FilterRule) -> Self {
        match rule {
            grana_measure::FilterRule::Range { minimum, maximum } => Self {
                column: column.to_string(),
                minimum: Some(*minimum),
                maximum: Some(*maximum),
                categories: None,
            },
            grana_measure::FilterRule::Categories(codes) => Self {
                column: column.to_string(),
                minimum: None,
                maximum: None,
                categories: Some(codes.clone()),
            },
        }
    }

    pub(crate) fn of_range(column: &str, filter: &grana_scene::FilterRange) -> Self {
        Self::of_rule(column, filter.rule())
    }

    pub(crate) fn of_filter(column: &str, filter: &Filter) -> Self {
        Self::of_rule(column, filter.rule())
    }

    pub(super) fn checked(&self, set: &str) -> Result<(), ProtocolError> {
        if self.column.trim().is_empty() {
            return Err(ProtocolError::Invalid(format!(
                "the set {set} filters an unnamed column"
            )));
        }
        if let Some(codes) = &self.categories {
            if self.minimum.is_some() || self.maximum.is_some() {
                return Err(ProtocolError::Invalid(format!(
                    "the set {set} filters the column {} by both categories and a range",
                    self.column
                )));
            }
            for (index, code) in codes.iter().enumerate() {
                if codes[..index].contains(code) {
                    return Err(ProtocolError::Invalid(format!(
                        "the set {set} filters the category code {code} twice"
                    )));
                }
            }
            return Ok(());
        }
        let (Some(minimum), Some(maximum)) = (self.minimum, self.maximum) else {
            return Err(ProtocolError::Invalid(format!(
                "the set {set} filters the column {} without a range or categories",
                self.column
            )));
        };
        if !(minimum.is_finite() && maximum.is_finite()) {
            return Err(ProtocolError::Invalid(format!(
                "the set {set} filters a range that is not finite"
            )));
        }
        if minimum > maximum {
            return Err(ProtocolError::Invalid(format!(
                "the set {set} filters a range that is not ordered"
            )));
        }
        Ok(())
    }
}

impl LassoSpec {
    pub(super) fn checked(&self, set: &str) -> Result<(), ProtocolError> {
        if self.x.trim().is_empty() || self.y.trim().is_empty() {
            return Err(ProtocolError::Invalid(format!(
                "the set {set} gates an unnamed column"
            )));
        }
        if self.x == self.y {
            return Err(ProtocolError::Invalid(format!(
                "the set {set} gates one column twice"
            )));
        }
        if self.points.len() < 3 || self.points.iter().flatten().any(|value| !value.is_finite()) {
            return Err(ProtocolError::Invalid(format!(
                "the set {set} gates a polygon"
            )));
        }
        Ok(())
    }
}

impl Protocol {
    const MAX_NESTING: usize = 16;

    pub fn kind_of(&self, key: &str) -> Option<ObjectKind> {
        self.kind_of_key(key, 0)
    }

    pub fn channel_of<'a>(&'a self, key: &str) -> Option<&'a str> {
        self.channel_of_key(key, 0)
    }

    pub(crate) fn kind_of_source(&self, source: &SourceSpec) -> Option<ObjectKind> {
        self.kind_of_source_at(source, 0)
    }

    fn kind_of_key(&self, key: &str, depth: usize) -> Option<ObjectKind> {
        if depth >= Self::MAX_NESTING {
            return None;
        }
        let spec = self.sets.iter().find(|set| set.key == key)?;
        self.kind_of_source_at(&spec.source, depth + 1)
    }

    fn kind_of_source_at(&self, source: &SourceSpec, depth: usize) -> Option<ObjectKind> {
        if depth >= Self::MAX_NESTING {
            return None;
        }
        match source {
            SourceSpec::Spots { .. }
            | SourceSpec::Surfaces { .. }
            | SourceSpec::Filaments { .. }
            | SourceSpec::Cells { .. }
            | SourceSpec::Segments { .. }
            | SourceSpec::Labels { .. }
            | SourceSpec::External { .. }
            | SourceSpec::Localizations { .. }
            | SourceSpec::FrameLocalizations { .. }
            | SourceSpec::Empty { .. }
            | SourceSpec::Spines { .. } => source.kind(),
            SourceSpec::Filtered { source, .. }
            | SourceSpec::Copy { source }
            | SourceSpec::Edited { source, .. }
            | SourceSpec::FilamentEdited { source, .. }
            | SourceSpec::SpotEdited { source, .. }
            | SourceSpec::Masked { source, .. }
            | SourceSpec::Transformed { source, .. } => self.kind_of_key(source, depth + 1),
            SourceSpec::Merged { parts } => {
                self.kind_of_source_at(&parts.first()?.source, depth + 1)
            }
            SourceSpec::Boolean { left, .. } => self.kind_of_key(left, depth + 1),
        }
    }

    fn channel_of_key<'a>(&'a self, key: &str, depth: usize) -> Option<&'a str> {
        if depth >= Self::MAX_NESTING {
            return None;
        }
        let spec = self.sets.iter().find(|set| set.key == key)?;
        self.channel_of_source_at(&spec.source, depth + 1)
    }

    fn channel_of_source_at<'a>(&'a self, source: &'a SourceSpec, depth: usize) -> Option<&'a str> {
        if depth >= Self::MAX_NESTING {
            return None;
        }
        match source {
            SourceSpec::Spots { .. }
            | SourceSpec::Surfaces { .. }
            | SourceSpec::Filaments { .. }
            | SourceSpec::Cells { .. }
            | SourceSpec::Segments { .. }
            | SourceSpec::FrameLocalizations { .. }
            | SourceSpec::Empty { .. } => source.channel(),
            SourceSpec::Labels { .. }
            | SourceSpec::External { .. }
            | SourceSpec::Localizations { .. } => None,
            SourceSpec::Spines { .. } => source.channel(),
            SourceSpec::Filtered { source, .. }
            | SourceSpec::Copy { source }
            | SourceSpec::Edited { source, .. }
            | SourceSpec::FilamentEdited { source, .. }
            | SourceSpec::SpotEdited { source, .. }
            | SourceSpec::Masked { source, .. }
            | SourceSpec::Transformed { source, .. } => self.channel_of_key(source, depth + 1),
            SourceSpec::Merged { parts } => {
                self.channel_of_source_at(&parts.first()?.source, depth + 1)
            }
            SourceSpec::Boolean { left, .. } => self.channel_of_key(left, depth + 1),
        }
    }

    pub(super) fn source_kind_consistent(&self, key: &str) -> bool {
        let Some(kind) = self.kind_of(key) else {
            return false;
        };
        self.sets
            .iter()
            .find(|spec| spec.key == key)
            .is_some_and(|spec| match &spec.source {
                SourceSpec::Merged { parts } => parts
                    .iter()
                    .all(|part| self.kind_of_source(&part.source) == Some(kind)),
                SourceSpec::Boolean {
                    operator: SetOperator::Union,
                    right,
                    ..
                } => self.kind_of(right) == Some(kind),
                _ => true,
            })
    }
}

impl TrackSpec {
    pub(super) fn checked(&self, set: &str) -> Result<(), ProtocolError> {
        let invalid = |detail: String| {
            Err(ProtocolError::Invalid(format!(
                "the track of {set} {detail}"
            )))
        };
        let step = reach_of(self.max_step, self.max_step_y, self.max_step_z);
        let division = reach_of(
            self.division_range,
            self.division_range_y,
            self.division_range_z,
        );
        let merge = reach_of(self.merge_range, self.merge_range_y, self.merge_range_z);
        if !step.positive() {
            return invalid("needs a positive step on every axis".to_string());
        }
        if !division.positive() {
            return invalid("needs a positive division range on every axis".to_string());
        }
        if self.division
            && division
                .axes()
                .iter()
                .zip(step.axes())
                .any(|(range, step)| *range < step)
        {
            return invalid(
                "needs a division range that covers the step on every axis".to_string(),
            );
        }
        if !merge.positive() {
            return invalid("needs a positive merge range on every axis".to_string());
        }
        if !(0.0..=1.0).contains(&self.merge_overlap) {
            return invalid("needs a merge overlap within [0, 1]".to_string());
        }
        if !(self.thickness.is_finite() && self.thickness > 0.0) {
            return invalid("needs a positive tube thickness".to_string());
        }
        Ok(())
    }
}

impl CurationSpec {
    pub(super) fn checked(&self, set: &str, tracked: bool) -> Result<(), ProtocolError> {
        let invalid = |detail: String| {
            Err(ProtocolError::Invalid(format!(
                "the manual edits of {set} {detail}"
            )))
        };
        if self.removed.is_empty() && self.hidden.is_empty() && self.edits.is_empty() {
            return invalid("record no edit".to_string());
        }
        if !self.edits.is_empty() && !tracked {
            return invalid("edit tracks the set does not measure".to_string());
        }
        let removed = self
            .removed
            .iter()
            .map(|removal| (removal.frame, removal.anchors.as_slice()))
            .collect::<Vec<_>>();
        let hidden = self
            .hidden
            .iter()
            .map(|hidden| (hidden.frame, hidden.anchors.as_slice()))
            .collect::<Vec<_>>();
        for (entries, verb) in [(&removed, "remove"), (&hidden, "hide")] {
            if let Err(detail) = check_anchors(entries, verb) {
                return invalid(detail);
            }
        }
        for edit in &self.edits {
            let nodes = match edit {
                EditSpec::Cut { node } => vec![*node],
                EditSpec::Join { source, target } => {
                    if target.frame <= source.frame {
                        return invalid("join a later track that starts a lineage".to_string());
                    }
                    vec![*source, *target]
                }
                EditSpec::Divide {
                    parent,
                    first,
                    second,
                } => {
                    if first.frame <= parent.frame || second.frame <= parent.frame {
                        return invalid("divide a track into later daughter tracks".to_string());
                    }
                    if first.frame == second.frame && first.position == second.position {
                        return invalid("divide a track into two daughter tracks".to_string());
                    }
                    vec![*parent, *first, *second]
                }
                EditSpec::Merge {
                    first,
                    second,
                    child,
                } => {
                    if first.frame >= child.frame || second.frame >= child.frame {
                        return invalid("merge two earlier tracks into a later track".to_string());
                    }
                    if first.frame == second.frame && first.position == second.position {
                        return invalid("merge two parent tracks".to_string());
                    }
                    vec![*first, *second, *child]
                }
                EditSpec::Reparent { child, parent } => {
                    if child.frame <= parent.frame {
                        return invalid("parent a track on an earlier track".to_string());
                    }
                    vec![*child, *parent]
                }
                EditSpec::Detach { child } => vec![*child],
            };
            for node in nodes {
                if node.position.iter().any(|value| !value.is_finite()) {
                    return invalid(format!(
                        "name an object of the frame {} at a degenerate position",
                        node.frame
                    ));
                }
            }
        }
        Ok(())
    }
}

fn truth() -> bool {
    true
}

fn check_anchors(entries: &[(u32, &[AnchorSpec])], verb: &str) -> Result<(), String> {
    let mut previous = None;
    for (frame, anchors) in entries {
        if previous.is_some_and(|previous: u32| previous >= *frame) {
            return Err("are not ordered by frame".to_string());
        }
        previous = Some(*frame);
        if anchors.is_empty() {
            return Err(format!("{verb} no object from the frame {frame}"));
        }
        if anchors.iter().any(|anchor| {
            anchor.position.iter().any(|value| !value.is_finite())
                || (0..3).any(|axis| {
                    !(anchor.low[axis].is_finite() && anchor.high[axis].is_finite())
                        || anchor.low[axis] > anchor.high[axis]
                })
        }) {
            return Err(format!(
                "{verb} an object of the frame {frame} at a degenerate anchor"
            ));
        }
    }
    Ok(())
}

fn objects() -> String {
    "objects".to_string()
}

fn reach_of(lateral: f32, y: Option<f32>, z: Option<f32>) -> Reach {
    Reach::of([lateral, y.unwrap_or(lateral), z.unwrap_or(lateral)])
}

fn is_objects(value: &str) -> bool {
    value == "objects"
}

pub(super) fn validate(value: &str, what: &str) -> Result<(), ProtocolError> {
    if value.trim().is_empty() {
        return Err(ProtocolError::Invalid(format!("{what} is empty")));
    }
    Ok(())
}

fn is_true(value: &bool) -> bool {
    *value
}

pub(super) fn palette(name: &str) -> Option<Palette> {
    Palette::ALL
        .into_iter()
        .find(|palette| palette.name().eq_ignore_ascii_case(name))
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn threshold_of(value: f32, absolute: bool) -> ObjectThreshold {
    if absolute {
        ObjectThreshold::absolute(value)
    } else {
        ObjectThreshold::local(value)
    }
}

pub(crate) fn is_f32_zero(value: &f32) -> bool {
    *value == 0.0
}

fn is_zero(value: &i32) -> bool {
    *value == 0
}

fn is_u32_zero(value: &u32) -> bool {
    *value == 0
}

fn is_usize_zero(value: &usize) -> bool {
    *value == 0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverrideSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scene_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scene: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    well_row: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    well_column: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    well_field: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plate: Option<String>,
    protocol: Box<Protocol>,
}

pub struct OverrideParts {
    pub group: Option<String>,
    pub scene_name: Option<String>,
    pub scene: Option<usize>,
    pub well_row: Option<usize>,
    pub well_column: Option<usize>,
    pub well_field: Option<usize>,
    pub plate: Option<String>,
    pub protocol: Protocol,
}

impl OverrideSpec {
    pub fn from_parts(parts: OverrideParts) -> Self {
        let OverrideParts {
            group,
            scene_name,
            scene,
            well_row,
            well_column,
            well_field,
            plate,
            protocol,
        } = parts;
        Self {
            group,
            scene_name,
            scene,
            well_row,
            well_column,
            well_field,
            plate,
            protocol: Box::new(protocol),
        }
    }

    pub fn group(&self) -> Option<&str> {
        self.group.as_deref()
    }

    pub fn scene_name(&self) -> Option<&str> {
        self.scene_name.as_deref()
    }

    pub fn scene(&self) -> Option<usize> {
        self.scene
    }

    pub fn well_row(&self) -> Option<usize> {
        self.well_row
    }

    pub fn well_column(&self) -> Option<usize> {
        self.well_column
    }

    pub fn well_field(&self) -> Option<usize> {
        self.well_field
    }

    pub fn plate(&self) -> Option<&str> {
        self.plate.as_deref()
    }

    pub fn protocol(&self) -> &Protocol {
        &self.protocol
    }

    pub(crate) fn replace_protocol(&mut self, protocol: Protocol) {
        *self.protocol = protocol;
    }

    pub(crate) fn selector_empty(&self) -> bool {
        self.group.is_none()
            && self.scene_name.is_none()
            && self.scene.is_none()
            && self.well_row.is_none()
            && self.well_column.is_none()
            && self.well_field.is_none()
            && self.plate.is_none()
    }

    pub(crate) fn same_selector(&self, other: &Self) -> bool {
        self.group == other.group
            && self.scene_name == other.scene_name
            && self.scene == other.scene
            && self.well_row == other.well_row
            && self.well_column == other.well_column
            && self.well_field == other.well_field
            && self.plate == other.plate
    }
}

fn one() -> f32 {
    1.0
}

fn is_one(value: &f32) -> bool {
    *value == 1.0
}
