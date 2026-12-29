use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use grana_core::{
    CHANNEL_LIMIT, Calibration, CalibrationOrigin, Clip, Fingerprint, Intensity, Projection,
    Region, Spacing, Stop, TransferFunction,
};
use grana_display::{CameraState, Palette, Shading};
use grana_geometry::{Bounds, MeshGeometry, SurfaceShape};
use grana_measure::profile::{
    DISTANCE_BIN_LIMIT, DistanceBin, DistanceProfile, DistanceStat, Kymograph, Line, Profile,
    Sample, SampleContext,
};
use grana_measure::{
    Aggregate, ChildField, ChildMetric, ClassifierState, Group, Grouping, MeasureView, Measurement,
    Quantile, RelationField, Scope, Statistic, Threshold, Unit,
};
use grana_measure::{
    COLOC_BINS_MAX, COLOC_BINS_MIN, COLOC_BLOCK_MAX, COLOC_PERMUTATIONS_MAX, ColocCell, ColocCost,
    ColocFrame, ColocJoint, ColocMoments, ColocPair, ColocRanks, ColocSeries, ColocSeriesInfo,
    ColocSeriesParts, ColocSettings, ColocSignificance, ColocThresholds, ObjectColoc,
    ObjectColocValue,
};
use grana_object::{
    CellSet, FilamentEdit, FilamentEditKind, FilamentSet, FilamentStatistics, FilamentTopology,
    IntensityTable, Link, LinkConfidence, MaskEdit, MaskMode, MaskTool, MorphAxis,
    MorphProfile as ObjectMorph, MorphSample, ObjectId, ObjectIds, Occupancy, RelationFrame,
    RelationPair, RelationReading, SampleStatistics, Skeleton, SolvedConfidence, SpineEdit,
    SpineEditKind, SpineKind, SpineSet, SpineStatistics, SpotEdit, SpotEditKind, SurfaceMeasure,
    SurfaceSet, SurfaceStatistics, SurfaceTopology, TopologyGeometry, Track, TrackId, TrackIds,
    TrackLink, TrackNode, TrackSet, Truncation,
};
use grana_optics::{Kernel, MeasuredPsf, Psf, PsfParams};
use grana_scene::animation::{Animations, ChannelLook, Keyframe, Look, SetLook, Timeline};
use grana_scene::{
    Alignment, Annotation, AnnotationKind, AnnotationState, BackgroundSpec, BooleanSpec,
    ChannelState, ChannelStateParts, ColocResult, ColocState, ColorState, ColumnKey, Criteria,
    Curation, DerivedSpec, DistanceProfileEntry, DistanceSpec, Drift, Drifts, ExternalColumn,
    FilterRange, LabelExport, LassoPath, LinearSpec, LocalizationSource, MaskFilter, MeasureState,
    MorphProfile, ObjectAnchor, ObjectFrame, ObjectKind, ObjectParams, ObjectSetId, ObjectSetKey,
    Operation, Presentation, Provenance, RatioSpec, Recipe, Registration, RelationState,
    RestoreSpec, SceneState, SceneStateParts, Seeds, SetOperator, SetState, SetStateParts,
    SmoothSpec, SurfaceEdit, SurfaceEditKind, TrackAnchor, TrackEdit, TrackStyle, Visibility,
};
use grana_warp::{Grid, Warp};

use crate::codec::{Decode, Reader, reserve};
use crate::encode::{TAG_CELLS, TAG_FILAMENTS, TAG_SPINES, TAG_SPOTS, TAG_SURFACES};
use crate::project::{
    Export, GEOMETRY_LIMIT, LocalizationRecord, NamedView, Pane, Project, SPOT_LIMIT, Shape,
    Source, TOPOLOGY_LIMIT, ViewState,
};

const FAULT_LENGTH: &str = "the project data declares a length it cannot hold";
const FAULT_VALUE: &str = "the project data carries a value outside its domain";
const FAULT_SHAPE: &str = "the project data carries an inconsistent shape";
const FAULT_TAG: &str = "the project data carries an unknown variant tag";
const FAULT_SPILL: &str = "the project cannot store the geometry of a frame";
const MAX_PROVENANCE_DEPTH: usize = 32;

impl Decode for Project {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let shape = Shape::decode(reader)?;
        let source = Source::decode(reader)?;
        let fingerprint = Fingerprint::decode(reader)?;
        let scene = SceneState::decode(reader)?;
        let measure = MeasureState::decode(reader)?;
        let view = ViewState::decode(reader)?;
        let animations = Animations::decode(reader)?;
        let views = Vec::<NamedView>::decode(reader)?;
        let panes = Vec::<Pane>::decode(reader)?;
        let figure = grana_figure::Figure::decode(reader)?;
        let localizations = Vec::<LocalizationRecord>::decode(reader)?;
        if panes.is_empty()
            || view.timeline != *animations.current()
            || !figure.valid()
            || figure
                .view_panels()
                .any(|name| !views.iter().any(|view| view.name == name))
        {
            return Err(FAULT_SHAPE);
        }
        let mut reported = HashSet::with_capacity(localizations.len());
        for record in &localizations {
            if !scene.sets().iter().any(|set| set.id() == record.set())
                || !reported.insert(record.set())
            {
                return Err(FAULT_VALUE);
            }
        }
        let project = Self {
            shape,
            source,
            fingerprint,
            scene,
            measure,
            view,
            animations,
            views,
            panes,
            figure,
            localizations,
        };
        let unique = {
            let mut names = HashSet::with_capacity(project.views.len());
            project
                .views
                .iter()
                .all(|view| names.insert(view.name.as_str()))
        };
        if !unique {
            return Err(FAULT_VALUE);
        }
        Ok(project)
    }
}

impl Decode for Pane {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        Ok(Self {
            view: ViewState::decode(reader)?,
        })
    }
}

impl Decode for grana_figure::Figure {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let title = reader.string()?;
        let columns = reader.u8()?;
        let count = reader.count(8)?;
        let mut panels = Vec::with_capacity(reserve(count));
        for _ in 0..count {
            let title = reader.string()?;
            let kind = match reader.u8()? {
                0 => grana_figure::PanelKind::View {
                    view: reader.string()?,
                },
                1 => grana_figure::PanelKind::Plot,
                2 => {
                    let metric = decode_option_string(reader)?;
                    let group = decode_option_string(reader)?;
                    let key = decode_option_string(reader)?;
                    let axis = match reader.u8()? {
                        0 => grana_figure::Axis::Conditions,
                        1 => grana_figure::Axis::Frames,
                        _ => return Err(FAULT_TAG),
                    };
                    grana_figure::PanelKind::Comparison {
                        metric,
                        axis,
                        group,
                        key,
                    }
                }
                3 => grana_figure::PanelKind::Note {
                    text: reader.string()?,
                },
                _ => return Err(FAULT_TAG),
            };
            panels.push(grana_figure::Panel { title, kind });
        }
        let scale_enabled = reader.bool()?;
        let scale_length = match reader.bool()? {
            true => Some(reader.f32()?),
            false => None,
        };
        let legend_enabled = reader.bool()?;
        let figure = grana_figure::Figure {
            title,
            columns,
            panels,
            scale: grana_figure::Scale {
                enabled: scale_enabled,
                length: scale_length,
            },
            legend: grana_figure::Legend {
                enabled: legend_enabled,
            },
        };
        if !figure.valid() {
            return Err(FAULT_VALUE);
        }
        Ok(figure)
    }
}

fn decode_option_string(reader: &mut Reader<'_>) -> Result<Option<String>, &'static str> {
    match reader.bool()? {
        true => Ok(Some(reader.string()?)),
        false => Ok(None),
    }
}

impl Decode for NamedView {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let name = reader.string()?;
        let name = name.trim();
        if name.is_empty() {
            return Err(FAULT_VALUE);
        }
        Ok(Self {
            name: name.to_string(),
            view: ViewState::decode(reader)?,
            time: reader.u32()?,
            presentation: Presentation::decode(reader)?,
        })
    }
}

impl Decode for Presentation {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let channels = Vec::<ChannelState>::decode(reader)?;
        let selected = reader.count(1)?;
        let shading = Shading::decode(reader)?;
        let exposure = positive(reader.f32()?)?;
        let clip = Clip::decode(reader)?;
        Self::new(channels, selected, shading, exposure, clip).map_err(|_| FAULT_VALUE)
    }
}

impl Decode for DerivedSpec {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let source = reader.u32()? as usize;
        let name = reader.string()?;
        if name.trim().is_empty() {
            return Err(FAULT_VALUE);
        }
        let mut tint = [0.0; 3];
        for value in &mut tint {
            *value = reader.f32()?;
            if !(0.0..=1.0).contains(value) {
                return Err(FAULT_VALUE);
            }
        }
        let min = reader.f32()?;
        let max = reader.f32()?;
        if !(min.is_finite() && max.is_finite() && min < max) {
            return Err(FAULT_VALUE);
        }
        let operation = match reader.u8()? {
            0 => Operation::Mask {
                set: ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?,
            },
            1 => Operation::Restore(RestoreSpec::new(psf(reader)?, iterations(reader)?)),
            2 => {
                let sigma = reader.f32()?;
                if !(sigma.is_finite() && sigma > 0.0) {
                    return Err(FAULT_VALUE);
                }
                Operation::Smooth(SmoothSpec::new(sigma))
            }
            11 => {
                let threshold = reader.f32()?;
                if !threshold.is_finite() {
                    return Err(FAULT_VALUE);
                }
                Operation::Threshold(grana_scene::ThresholdSpec::new(threshold))
            }
            12 => {
                let radius = reader.f32()?;
                if !(radius.is_finite() && radius > 0.0) {
                    return Err(FAULT_VALUE);
                }
                Operation::Median(grana_scene::MedianSpec::new(radius))
            }
            13 => {
                let kind = grana_scene::MorphologyKind::from_code(reader.u8()?).ok_or(FAULT_TAG)?;
                let radius = reader.f32()?;
                if !(radius.is_finite() && radius > 0.0) {
                    return Err(FAULT_VALUE);
                }
                Operation::Morphology(grana_scene::MorphologySpec::new(kind, radius))
            }
            14 => {
                let kind = grana_scene::EnhanceKind::from_code(reader.u8()?).ok_or(FAULT_TAG)?;
                let sigma = reader.f32()?;
                if !(sigma.is_finite() && sigma > 0.0) {
                    return Err(FAULT_VALUE);
                }
                Operation::Enhance(grana_scene::EnhanceSpec::new(kind, sigma))
            }
            3 => {
                let radius = reader.f32()?;
                if !(radius.is_finite() && radius > 0.0) {
                    return Err(FAULT_VALUE);
                }
                Operation::Background(BackgroundSpec::new(radius))
            }
            4 => Operation::Ratio(RatioSpec::new(reader.u32()? as usize)),
            5 => Operation::Bleach,
            6 => {
                let count = reader.count(8)?;
                if count == 0 {
                    return Err(FAULT_VALUE);
                }
                let mut terms = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    let channel = reader.u32()? as usize;
                    let coefficient = reader.f32()?;
                    if !coefficient.is_finite() {
                        return Err(FAULT_VALUE);
                    }
                    terms.push(grana_scene::Term::new(channel, coefficient));
                }
                let offset = reader.f32()?;
                if !offset.is_finite() {
                    return Err(FAULT_VALUE);
                }
                if grana_scene::linear_is_identity(&terms, offset) || terms[0].channel() != source {
                    return Err(FAULT_VALUE);
                }
                Operation::Linear(LinearSpec::new(terms, offset))
            }
            15 => {
                let kind = grana_scene::StainKind::from_code(reader.u8()?).ok_or(FAULT_TAG)?;
                let channels = [
                    reader.u32()? as usize,
                    reader.u32()? as usize,
                    reader.u32()? as usize,
                ];
                if channels[0] != source
                    || channels[0] == channels[1]
                    || channels[0] == channels[2]
                    || channels[1] == channels[2]
                {
                    return Err(FAULT_VALUE);
                }
                Operation::Stain(grana_scene::StainSpec::new(kind, channels))
            }
            7 => {
                let operator =
                    grana_scene::BooleanOperator::from_code(reader.u8()?).ok_or(FAULT_TAG)?;
                let count = reader.count(4)?;
                if count < 2 {
                    return Err(FAULT_VALUE);
                }
                let mut channels = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    channels.push(reader.u32()? as usize);
                }
                if channels[0] != source {
                    return Err(FAULT_VALUE);
                }
                Operation::Boolean(BooleanSpec::new(operator, channels))
            }
            8 => {
                let name = reader.string()?;
                if name.trim().is_empty() {
                    return Err(FAULT_VALUE);
                }
                let digest =
                    grana_plugin_api::Digest::parse(&reader.string()?).ok_or(FAULT_VALUE)?;
                let count = reader.count(4)?;
                let mut params = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    let param = reader.f32()?;
                    if !param.is_finite() {
                        return Err(FAULT_VALUE);
                    }
                    params.push(param);
                }
                Operation::Plugin(grana_scene::PluginSpec::new(
                    grana_plugin_api::Pinned::new(name, digest),
                    params,
                ))
            }
            9 => {
                let count = reader.count(4)?;
                let mut channels = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    channels.push(reader.u32()? as usize);
                }
                if channels.first() != Some(&source) {
                    return Err(FAULT_VALUE);
                }
                let sigma = Option::<f32>::decode(reader)?;
                let classes = Vec::<String>::decode(reader)?;
                let target = reader.count(1)?;
                let count = reader.count(13)?;
                let mut strokes = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    let frame = reader.u32()?;
                    let class =
                        grana_scene::PixelStrokeClass::from_code(reader.u8()?).ok_or(FAULT_TAG)?;
                    let correction = reader.bool()?;
                    let radius = finite(reader.f32()?)?;
                    let count = reader.count(12)?;
                    let mut points = Vec::with_capacity(reserve(count));
                    for _ in 0..count {
                        points.push([
                            finite(reader.f32()?)?,
                            finite(reader.f32()?)?,
                            finite(reader.f32()?)?,
                        ]);
                    }
                    let stroke = if correction {
                        grana_scene::PixelStroke::corrected(frame, class, radius, points)
                    } else {
                        grana_scene::PixelStroke::new(frame, class, radius, points)
                    };
                    strokes.push(stroke.map_err(|_| FAULT_VALUE)?);
                }
                let model = if reader.bool()? {
                    let mean = Vec::<f64>::decode(reader)?;
                    let scale = Vec::<f64>::decode(reader)?;
                    let weights = Vec::<Vec<f64>>::decode(reader)?;
                    let bias = Vec::<f64>::decode(reader)?;
                    let count = reader.count(4)?;
                    let mut counts = Vec::with_capacity(reserve(count));
                    for _ in 0..count {
                        counts.push(reader.u32()? as usize);
                    }
                    let accuracy = reader.f32()?;
                    let features = channels.len() * if sigma.is_some() { 2 } else { 1 };
                    Some(
                        grana_scene::PixelModel::restore(
                            features,
                            classes.len(),
                            grana_scene::PixelModelState {
                                mean,
                                scale,
                                weights,
                                bias,
                                counts,
                                accuracy,
                            },
                        )
                        .map_err(|_| FAULT_VALUE)?,
                    )
                } else {
                    None
                };
                let output = grana_scene::PixelOutput::from_code(reader.u8()?).ok_or(FAULT_TAG)?;
                Operation::PixelClassifier(
                    grana_scene::PixelClassifierSpec::new(
                        channels, sigma, classes, target, strokes, model,
                    )
                    .and_then(|spec| spec.with_output(output))
                    .map_err(|_| FAULT_VALUE)?,
                )
            }
            10 => {
                let max_distance = reader.f32()?;
                if !(max_distance.is_finite() && max_distance > 0.0) {
                    return Err(FAULT_VALUE);
                }
                let set = if reader.bool()? {
                    Some(ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?)
                } else {
                    None
                };
                if min != 0.0 || max != max_distance {
                    return Err(FAULT_VALUE);
                }
                Operation::Distance(DistanceSpec::new(max_distance, set))
            }
            _ => return Err(FAULT_TAG),
        };
        Ok(Self::new(
            source,
            name,
            tint,
            Intensity::new(min, max),
            operation,
        ))
    }
}

fn psf(reader: &mut Reader<'_>) -> Result<Psf, &'static str> {
    match reader.u8()? {
        0 => {
            let mut params = [0.0; 5];
            for value in &mut params {
                *value = reader.f32()?;
            }
            let params = PsfParams::checked(params[0], params[1], params[2], params[3], params[4])
                .ok_or(FAULT_VALUE)?;
            Ok(Psf::theoretical(params))
        }
        1 => {
            let mut measured = [0.0; 3];
            for value in &mut measured {
                *value = reader.f32()?;
                if !(value.is_finite() && *value > 0.0) {
                    return Err(FAULT_VALUE);
                }
            }
            let mut dims = [0u32; 3];
            for value in &mut dims {
                *value = reader.u32()?;
                if *value % 2 == 0 || !(1..=63).contains(value) {
                    return Err(FAULT_VALUE);
                }
            }
            let layers = reader.u32()?;
            if !(1..=16).contains(&layers) {
                return Err(FAULT_VALUE);
            }
            let count = (dims[0] as u64 * dims[1] as u64 * dims[2] as u64) as usize;
            if count == 0 || count > 1 << 22 {
                return Err(FAULT_VALUE);
            }
            let mut kernels = Vec::with_capacity(reserve(layers as usize));
            for _ in 0..layers {
                let mut values = vec![0.0f32; count];
                let mut total = 0.0f32;
                for value in &mut values {
                    *value = reader.f32()?;
                    if !(value.is_finite() && *value >= 0.0) {
                        return Err(FAULT_VALUE);
                    }
                    total += *value;
                }
                if !(total.is_finite() && total > 0.0) {
                    return Err(FAULT_VALUE);
                }
                kernels.push(Kernel::from_values(dims, values));
            }
            Ok(Psf::measured(MeasuredPsf::new(
                Spacing::new(measured[0], measured[1], measured[2]),
                kernels,
            )))
        }
        _ => Err(FAULT_TAG),
    }
}

fn iterations(reader: &mut Reader<'_>) -> Result<u32, &'static str> {
    let iterations = reader.u32()?;
    if !(1..=1000).contains(&iterations) {
        return Err(FAULT_VALUE);
    }
    Ok(iterations)
}

impl Decode for Fingerprint {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let mut bytes = [0u8; 32];
        for byte in &mut bytes {
            *byte = reader.u8()?;
        }
        Ok(Fingerprint::new(bytes))
    }
}

impl Decode for Shape {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let mut extent = [0; 3];
        for value in &mut extent {
            *value = reader.u32()?;
            if *value == 0 {
                return Err(FAULT_VALUE);
            }
        }
        let mut spacing = [0.0; 3];
        for value in &mut spacing {
            *value = positive(reader.f32()?)?;
            if !Spacing::EDITABLE.contains(value) {
                return Err(FAULT_VALUE);
            }
        }
        let calibration = Calibration::from_index(reader.u8()?).ok_or(FAULT_VALUE)?;
        let frame_interval = positive(reader.f32()?)?;
        Ok(Self {
            extent,
            spacing,
            calibration,
            frame_interval,
        })
    }
}

impl Decode for Source {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        match reader.u8()? {
            0 => Ok(Self::Synthetic {
                name: reader.string()?,
            }),
            1 => Ok(Self::File {
                name: reader.string()?,
                path: PathBuf::decode(reader)?,
                series: usize::try_from(reader.u32()?)
                    .map_err(|_| "the project names an impossible series")?,
                group: Option::<String>::decode(reader)?,
                selection: Vec::<String>::decode(reader)?,
                spacing: decode_spacing(reader)?,
                time_pages: reader.bool()?,
            }),
            2 => Ok(Self::Remote {
                name: reader.string()?,
                url: reader.string()?,
                series: usize::try_from(reader.u32()?)
                    .map_err(|_| "the project names an impossible series")?,
                group: Option::<String>::decode(reader)?,
                selection: Vec::<String>::decode(reader)?,
                spacing: decode_spacing(reader)?,
            }),
            _ => Err("the project names an unknown dataset source"),
        }
    }
}

fn decode_spacing(reader: &mut Reader<'_>) -> Result<Option<[f32; 3]>, &'static str> {
    if !reader.bool()? {
        return Ok(None);
    }
    let mut spacing = [0.0f32; 3];
    for value in &mut spacing {
        *value = positive(reader.f32()?)?;
        if !Spacing::EDITABLE.contains(value) {
            return Err(FAULT_VALUE);
        }
    }
    Ok(Some(spacing))
}

impl Decode for ViewState {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let view = Self {
            camera: CameraState::decode(reader)?,
            timeline: Timeline::decode(reader)?,
            export: Export::decode(reader)?,
        };
        if !view.export.matches() {
            return Err(FAULT_VALUE);
        }
        Ok(view)
    }
}

impl Decode for Export {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        Ok(Self {
            image: reader.u32()?,
            movie: reader.u32()?,
            transparent: reader.bool()?,
        })
    }
}

impl Decode for Animations {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let count = reader.count(1)?;
        let mut entries = Vec::with_capacity(reserve(count));
        for _ in 0..count {
            let name = reader.string()?;
            let timeline = Timeline::decode(reader)?;
            entries.push((name, timeline));
        }
        let current = reader.count(0)?;
        Animations::from_parts(entries, current).map_err(|_| FAULT_VALUE)
    }
}

impl Decode for Timeline {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let fps = reader.u32()?;
        let duration = reader.f32()?;
        let keys = Vec::<Keyframe>::decode(reader)?;
        Timeline::from_parts(fps, duration, keys).map_err(|_| FAULT_VALUE)
    }
}

impl Decode for Keyframe {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let at = finite(reader.f32()?)?;
        let time = reader.u32()?;
        let camera = CameraState::decode(reader)?;
        let look = Look::decode(reader)?;
        Ok(Self {
            at,
            time,
            camera,
            look,
        })
    }
}

impl Decode for Look {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let channels = Vec::<ChannelLook>::decode(reader)?;
        let sets = Vec::<SetLook>::decode(reader)?;
        let exposure = if reader.bool()? {
            Some(positive(reader.f32()?)?)
        } else {
            None
        };
        let clip = if reader.bool()? {
            Some(Clip::decode(reader)?)
        } else {
            None
        };
        Look::complete(channels, sets, exposure, clip).map_err(|_| FAULT_VALUE)
    }
}

impl Decode for ChannelLook {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let enabled = reader.bool()?;
        let opacity = finite(reader.f32()?)?;
        let gamma = if reader.bool()? {
            Some(gamma(reader.f32()?)?)
        } else {
            None
        };
        let window = if reader.bool()? {
            Some(Intensity::decode(reader)?)
        } else {
            None
        };
        ChannelLook::complete(enabled, opacity, gamma, window).map_err(|_| FAULT_VALUE)
    }
}

impl Decode for SetLook {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let key = reader.string()?;
        let visible = reader.bool()?;
        let opacity = finite(reader.f32()?)?;
        SetLook::checked(key, visible, opacity).map_err(|_| FAULT_VALUE)
    }
}

impl Decode for CameraState {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let mut pivot = [0.0; 3];
        for value in &mut pivot {
            *value = finite(reader.f32()?)?;
        }
        let mut state = Self {
            pivot,
            yaw: finite(reader.f32()?)?,
            pitch: finite(reader.f32()?)?,
            distance: positive(reader.f32()?)?,
            fov_y: finite(reader.f32()?)?,
            projection: grana_display::CameraProjection::from_index(reader.u8()? as usize)
                .ok_or(FAULT_VALUE)?,
            aperture: non_negative(reader.f32()?)?,
            focus: positive(reader.f32()?)?,
            slice: None,
        };
        if reader.bool()? {
            let axis = reader.u8()? as usize;
            let mut right = [0.0; 3];
            for value in &mut right {
                *value = finite(reader.f32()?)?;
            }
            let mut up = [0.0; 3];
            for value in &mut up {
                *value = finite(reader.f32()?)?;
            }
            let step = positive(reader.f32()?)?;
            state.slice =
                Some(grana_display::Slice::restore(axis, right, up, step).ok_or(FAULT_VALUE)?);
        }
        if state.fov_y <= 1.0f32.to_radians()
            || state.fov_y >= 179.0f32.to_radians()
            || state.aperture > grana_display::APERTURE_LIMIT
            || state.focus > grana_display::FOCUS_LIMIT
        {
            return Err(FAULT_VALUE);
        }
        Ok(state)
    }
}

impl Decode for SceneState {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let channels = Vec::<ChannelState>::decode(reader)?;
        let derived = Vec::<Arc<DerivedSpec>>::decode(reader)?;
        let selected = reader.count(1)?;
        let shading = Shading::decode(reader)?;
        let exposure = positive(reader.f32()?)?;
        let region = Region::decode(reader)?;
        let clip = Clip::decode(reader)?;
        let mask = match reader.u64()? {
            0 => None,
            set => Some(set),
        };
        let mask_radius = non_negative(reader.f32()?)?;
        let mask_filter = decode_mask_filter(reader)?;
        let time = reader.u32()?;
        let sets = Vec::<SetState>::decode(reader)?;
        let coloc = ColocState::decode(reader)?;
        let drifts = Drifts::decode(reader)?;
        let registration = Registration::decode(reader)?;
        let annotations = AnnotationState::decode(reader)?;
        let profiles = Vec::<MorphProfile>::decode(reader)?;
        let distance_profiles = Vec::<DistanceProfileEntry>::decode(reader)?;
        let calibration = CalibrationOrigin::from_index(reader.u8()?).ok_or(FAULT_VALUE)?;
        let state = Self::new(SceneStateParts {
            channels,
            derived,
            selected,
            shading,
            exposure,
            region,
            clip,
            drifts,
            registration,
            mask,
            mask_filter,
            mask_radius,
            annotations,
            profiles,
            distance_profiles,
            time,
            sets,
            coloc,
            calibration,
        });
        state.check().map_err(|_| FAULT_SHAPE)?;
        Ok(state)
    }
}

impl Decode for DistanceProfileEntry {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let set = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?;
        let bin_width = positive(reader.f32()?)?;
        let name_count = reader.count(1)?;
        if name_count == 0 {
            return Err(FAULT_VALUE);
        }
        let mut names = Vec::with_capacity(reserve(name_count));
        for _ in 0..name_count {
            let name = reader.string()?;
            if name.trim().is_empty() {
                return Err(FAULT_VALUE);
            }
            names.push(name);
        }
        let inside = decode_distance_bins(reader, names.len())?;
        let outside = decode_distance_bins(reader, names.len())?;
        let profile =
            DistanceProfile::try_new(bin_width, names, inside, outside).ok_or(FAULT_VALUE)?;
        Ok(Self::new(set, profile))
    }
}

fn decode_distance_bins(
    reader: &mut Reader<'_>,
    channels: usize,
) -> Result<Vec<DistanceBin>, &'static str> {
    let count = reader.count(1)?;
    if count == 0 || count > DISTANCE_BIN_LIMIT {
        return Err(FAULT_VALUE);
    }
    let mut bins = Vec::with_capacity(reserve(count));
    for _ in 0..count {
        let mut stats = Vec::with_capacity(reserve(channels));
        for _ in 0..channels {
            let voxels = reader.u64()?;
            let mean = stable(reader.f64()?)?;
            let deviation = stable(reader.f64()?)?;
            if deviation < 0.0 || (voxels == 0 && (mean != 0.0 || deviation != 0.0)) {
                return Err(FAULT_VALUE);
            }
            stats.push(DistanceStat::new(voxels, mean, deviation));
        }
        bins.push(DistanceBin::new(stats));
    }
    Ok(bins)
}

impl Decode for AnnotationState {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let entries = Vec::<Annotation>::decode(reader)?;
        let mut counts = [0u32; 5];
        for count in &mut counts {
            *count = reader.u32()?;
        }
        Ok(Self { entries, counts })
    }
}

impl Decode for MorphProfile {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let set = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?;
        let object = ObjectId::from_raw(reader.u32()?).ok_or(FAULT_VALUE)?;
        let frame = reader.u32()?;
        let axis = match reader.u8()? {
            0 => MorphAxis::Principal,
            1 => MorphAxis::X,
            2 => MorphAxis::Y,
            3 => MorphAxis::Z,
            4 => {
                let direction = [
                    finite(reader.f32()?)?,
                    finite(reader.f32()?)?,
                    finite(reader.f32()?)?,
                ];
                if direction.iter().map(|value| value * value).sum::<f32>() <= 1.0e-12 {
                    return Err(FAULT_VALUE);
                }
                MorphAxis::Custom(direction)
            }
            _ => return Err(FAULT_TAG),
        };
        let direction = [
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
        ];
        let squared = direction.iter().map(|value| value * value).sum::<f32>();
        if (squared - 1.0).abs() > 1.0e-4 {
            return Err(FAULT_VALUE);
        }
        let start = [
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
        ];
        let length = positive(reader.f32()?)?;
        let count = reader.count(16)?;
        if count == 0 {
            return Err(FAULT_VALUE);
        }
        let mut samples = Vec::with_capacity(reserve(count));
        let mut previous = 0.0f32;
        for _ in 0..count {
            let offset = non_negative(reader.f32()?)?;
            if offset < previous || offset > length + 1.0e-4 * length.max(1.0) {
                return Err(FAULT_VALUE);
            }
            previous = offset;
            let width = non_negative(reader.f32()?)?;
            let area = non_negative(reader.f32()?)?;
            let perimeter = non_negative(reader.f32()?)?;
            samples.push(MorphSample::new(offset, width, area, perimeter));
        }
        let station = reader.count(0)?;
        if station >= samples.len() {
            return Err(FAULT_VALUE);
        }
        let groups = reader.count(4)?;
        let mut contours = Vec::with_capacity(reserve(groups));
        for _ in 0..groups {
            let points = reader.count(8)?;
            if !(3..=1024).contains(&points) {
                return Err(FAULT_VALUE);
            }
            let mut contour = Vec::with_capacity(reserve(points));
            for _ in 0..points {
                contour.push([finite(reader.f32()?)?, finite(reader.f32()?)?]);
            }
            contours.push(contour);
        }
        let shape = ObjectMorph::new(axis, direction, start, length, samples, station, contours);
        Ok(Self::new(set, object, frame, shape))
    }
}

impl Decode for Annotation {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let name = reader.string()?;
        if name.trim().is_empty() {
            return Err(FAULT_VALUE);
        }
        let visible = reader.bool()?;
        let frame = decode_frame(reader)?;
        let kind = AnnotationKind::decode(reader)?;
        let profile = match reader.u8()? {
            0 => None,
            1 => Some(decode_profile(reader, &kind)?),
            _ => return Err(FAULT_TAG),
        };
        let kymograph = match reader.u8()? {
            0 => None,
            1 => Some(decode_kymograph(reader, &kind)?),
            _ => return Err(FAULT_TAG),
        };
        let mut annotation = Self::new(name, frame, kind).with_visible(visible);
        annotation.set_profile(profile);
        annotation.set_kymograph(kymograph);
        Ok(annotation)
    }
}

fn decode_kymograph(
    reader: &mut Reader<'_>,
    kind: &AnnotationKind,
) -> Result<Kymograph, &'static str> {
    let end = kind.length().and(kind.end()).ok_or(FAULT_SHAPE)?;
    let line = Line::new(kind.anchor(), end);
    let spacing = finite(reader.f32()?)?;
    if spacing <= 0.0 {
        return Err(FAULT_VALUE);
    }
    let name_count = reader.count(1)?;
    if name_count == 0 {
        return Err(FAULT_VALUE);
    }
    let mut names = Vec::with_capacity(reserve(name_count));
    for _ in 0..name_count {
        let name = reader.string()?;
        if name.trim().is_empty() {
            return Err(FAULT_VALUE);
        }
        names.push(name);
    }
    let frame_count = reader.count(1)?;
    if frame_count == 0 {
        return Err(FAULT_VALUE);
    }
    let mut contexts = Vec::with_capacity(reserve(frame_count));
    let mut frames = Vec::with_capacity(reserve(frame_count));
    let mut expected: Option<Vec<f32>> = None;
    for index in 0..frame_count {
        let frame = reader.u32()?;
        let digest = reader.u64()?;
        if frame as usize != index {
            return Err(FAULT_VALUE);
        }
        let sample_count = reader.count(1)?;
        if sample_count == 0 {
            return Err(FAULT_VALUE);
        }
        let mut samples = Vec::with_capacity(reserve(sample_count));
        let mut offsets = Vec::with_capacity(sample_count);
        for _ in 0..sample_count {
            let offset = finite(reader.f32()?)?;
            if offset < 0.0
                || samples
                    .last()
                    .is_some_and(|sample: &Sample| offset < sample.offset())
            {
                return Err(FAULT_VALUE);
            }
            offsets.push(offset);
            let mut values = Vec::with_capacity(reserve(names.len()));
            for _ in 0..names.len() {
                values.push(reader.f32()?);
            }
            samples.push(Sample::new(offset, values));
        }
        match &expected {
            Some(first) if *first != offsets => return Err(FAULT_VALUE),
            None => expected = Some(offsets),
            _ => {}
        }
        contexts.push(SampleContext::new(frame, digest));
        frames.push(samples);
    }
    Kymograph::try_new(line, spacing, names, contexts, frames).ok_or(FAULT_VALUE)
}

fn decode_profile(reader: &mut Reader<'_>, kind: &AnnotationKind) -> Result<Profile, &'static str> {
    let end = kind.length().and(kind.end()).ok_or(FAULT_SHAPE)?;
    let line = Line::new(kind.anchor(), end);
    let frame = reader.u32()?;
    let digest = reader.u64()?;
    let spacing = finite(reader.f32()?)?;
    if spacing <= 0.0 {
        return Err(FAULT_VALUE);
    }
    let names = reader.count(1)?;
    if names == 0 {
        return Err(FAULT_VALUE);
    }
    let mut channels = Vec::with_capacity(reserve(names));
    for _ in 0..names {
        let name = reader.string()?;
        if name.trim().is_empty() {
            return Err(FAULT_VALUE);
        }
        channels.push(name);
    }
    let count = reader.count(1)?;
    if count == 0 {
        return Err(FAULT_VALUE);
    }
    let mut samples = Vec::with_capacity(reserve(count));
    let mut previous = 0.0f32;
    for _ in 0..count {
        let offset = finite(reader.f32()?)?;
        if offset < 0.0 || offset < previous {
            return Err(FAULT_VALUE);
        }
        previous = offset;
        let mut values = Vec::with_capacity(channels.len());
        for _ in 0..channels.len() {
            values.push(reader.f32()?);
        }
        samples.push(Sample::new(offset, values));
    }
    Ok(Profile::new(
        line,
        spacing,
        channels,
        samples,
        SampleContext::new(frame, digest),
    ))
}

fn decode_frame(reader: &mut Reader<'_>) -> Result<Option<u32>, &'static str> {
    match reader.u8()? {
        0 => Ok(None),
        1 => Ok(Some(reader.u32()?)),
        _ => Err(FAULT_TAG),
    }
}

impl Decode for AnnotationKind {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        match reader.u8()? {
            0 => Ok(AnnotationKind::point(decode_point(reader)?)),
            1 => {
                let from = decode_point(reader)?;
                let to = decode_point(reader)?;
                if from == to {
                    return Err(FAULT_VALUE);
                }
                Ok(AnnotationKind::distance(from, to))
            }
            2 => Ok(AnnotationKind::text(decode_point(reader)?)),
            3 => {
                let vertex = decode_point(reader)?;
                let first = decode_point(reader)?;
                let second = decode_point(reader)?;
                if vertex == first || vertex == second {
                    return Err(FAULT_VALUE);
                }
                Ok(AnnotationKind::angle(vertex, first, second))
            }
            4 => {
                let vertices = decode_vertices(reader, 2)?;
                AnnotationKind::try_polyline(vertices).ok_or(FAULT_VALUE)
            }
            5 => {
                let vertices = decode_vertices(reader, 3)?;
                AnnotationKind::try_contour(vertices).ok_or(FAULT_VALUE)
            }
            _ => Err(FAULT_TAG),
        }
    }
}

fn decode_vertices(reader: &mut Reader<'_>, minimum: usize) -> Result<Vec<[f32; 3]>, &'static str> {
    let count = reader.count(12)?;
    if count < minimum || count > grana_scene::VERTEX_LIMIT {
        return Err(FAULT_VALUE);
    }
    let mut vertices = Vec::with_capacity(reserve(count));
    for _ in 0..count {
        vertices.push(decode_point(reader)?);
    }
    Ok(vertices)
}

fn decode_point(reader: &mut Reader<'_>) -> Result<[f32; 3], &'static str> {
    let mut at = [0.0; 3];
    for value in &mut at {
        *value = finite(reader.f32()?)?;
    }
    Ok(at)
}

fn srgb(reader: &mut Reader<'_>) -> Result<[f32; 3], &'static str> {
    let mut color = [0.0; 3];
    for value in &mut color {
        *value = unit(reader.f32()?)?;
    }
    Ok(color)
}

fn decode_tint(reader: &mut Reader<'_>) -> Result<Option<[f32; 3]>, &'static str> {
    match reader.bool()? {
        true => Ok(Some(srgb(reader)?)),
        false => Ok(None),
    }
}

impl Decode for ChannelState {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let enabled = reader.bool()?;
        let opacity = unit(reader.f32()?)?;
        let projection = Projection::from_index(reader.u8()? as usize).ok_or(FAULT_TAG)?;
        let window = Intensity::decode(reader)?;
        let tint = decode_tint(reader)?;
        let transfer = if reader.bool()? {
            Some(TransferFunction::decode(reader)?)
        } else {
            None
        };
        let (gamma, equalized) = (gamma(reader.f32()?)?, reader.bool()?);
        Ok(Self::new(ChannelStateParts {
            enabled,
            opacity,
            window,
            projection,
            gamma,
            equalized,
            tint,
            transfer,
        }))
    }
}

impl Decode for TransferFunction {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        match reader.u8()? {
            0 => {
                let stops = Vec::<Stop>::decode(reader)?;
                if stops.is_empty() {
                    return Err(FAULT_SHAPE);
                }
                Ok(Self::new(stops))
            }
            1 => {
                let count = reader.count(2)?;
                if count < 2 {
                    return Err(FAULT_SHAPE);
                }
                let mut colors = Vec::with_capacity(count);
                for _ in 0..count {
                    let mut color = [0.0; 3];
                    for value in &mut color {
                        *value = unit(reader.f32()?)?;
                    }
                    colors.push(color);
                }
                Ok(Self::indexed(colors))
            }
            2 => Ok(Self::identity()),
            _ => Err(FAULT_TAG),
        }
    }
}

impl Decode for Stop {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let position = unit(reader.f32()?)?;
        let mut color = [0.0; 3];
        for value in &mut color {
            *value = unit(reader.f32()?)?;
        }
        Ok(Self::new(position, color, unit(reader.f32()?)?))
    }
}

impl Decode for Shading {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        Ok(Self {
            ambient: unit(reader.f32()?)?,
            diffuse: unit(reader.f32()?)?,
            shadows: unit(reader.f32()?)?,
            azimuth: degrees(reader.f32()?, grana_display::AZIMUTH_LIMIT)?,
            elevation: degrees(reader.f32()?, grana_display::ELEVATION_LIMIT)?,
        })
    }
}

impl Decode for Intensity {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let minimum = finite(reader.f32()?)?;
        let maximum = finite(reader.f32()?)?;
        if minimum > maximum {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(minimum, maximum))
    }
}

impl Decode for Region {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let mut center = [0.0; 3];
        for value in &mut center {
            *value = finite(reader.f32()?)?;
        }
        let mut axes = [[0.0; 3]; 3];
        for axis in &mut axes {
            for value in axis {
                *value = finite(reader.f32()?)?;
            }
        }
        let mut half = [0.0; 3];
        for value in &mut half {
            *value = finite(reader.f32()?)?;
        }
        let mut region = Self::checked(center, axes, half).ok_or(FAULT_VALUE)?;
        region.set_enabled(reader.bool()?);
        Ok(region)
    }
}

impl Decode for Clip {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let mut normal = [0.0; 3];
        for value in &mut normal {
            *value = finite(reader.f32()?)?;
        }
        let offset = finite(reader.f32()?)?;
        Self::restore(normal, offset).ok_or(FAULT_VALUE)
    }
}

impl Decode for SetState {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let id = reader.u64()?;
        if id == 0 {
            return Err(FAULT_VALUE);
        }
        let kind = match reader.u8()? {
            0 => ObjectKind::Spots,
            1 => ObjectKind::Surfaces,
            2 => ObjectKind::Filaments,
            3 => ObjectKind::Cells,
            4 => ObjectKind::Spines,
            _ => return Err(FAULT_SHAPE),
        };
        let key = ObjectSetKey::parse(&reader.string()?).ok_or(FAULT_VALUE)?;
        let name = reader.string()?;
        if name.is_empty() {
            return Err(FAULT_VALUE);
        }
        let channel = reader.count(1)?;
        let mut color = [0.0; 3];
        for value in &mut color {
            *value = unit(reader.f32()?)?;
        }
        let visible = reader.bool()?;
        let labels = reader.bool()?;
        let label = Option::<ColumnKey>::decode(reader)?;
        let hidden = {
            let frames = reader.count(1)?;
            let mut hidden = Vec::with_capacity(frames.min(4096));
            for _ in 0..frames {
                hidden.push(decode_ids(reader)?);
            }
            Arc::new(hidden)
        };
        let opacity = unit(reader.f32()?)?;
        let material = grana_display::Material::new(unit(reader.f32()?)?, unit(reader.f32()?)?);
        let params = ObjectParams::decode(reader)?;
        let track_style = TrackStyle::decode(reader)?;
        let tracks = Option::<Arc<TrackSet>>::decode(reader)?;
        let object_color = ColorState::<ColumnKey>::decode(reader)?;
        let track_color = ColorState::<ColumnKey>::decode(reader)?;
        let classifier = Option::<ClassifierState>::decode(reader)?;
        let grouping = Grouping::decode(reader)?;
        let object_coloc = Option::<Arc<ObjectColoc>>::decode(reader)?;
        let label_export = Option::<LabelExport>::decode(reader)?;
        let localization = Option::<LocalizationSource>::decode(reader)?;
        let alignment = Alignment::decode(reader)?;
        let detection_mask = Option::<u64>::decode(reader)?;
        let mesh_count = reader.count(3)?;
        let mut meshes = Vec::with_capacity(mesh_count);
        for _ in 0..mesh_count {
            let format = match reader.u8()? {
                0 => grana_geometry::export::Format::Obj,
                1 => grana_geometry::export::Format::Stl,
                2 => grana_geometry::export::Format::Glb,
                _ => return Err(FAULT_SHAPE),
            };
            if meshes.contains(&format) {
                return Err(FAULT_SHAPE);
            }
            meshes.push(format);
        }
        let export_count = reader.count(3)?;
        let mut track_exports = Vec::with_capacity(export_count);
        for _ in 0..export_count {
            let format = grana_scene::TrackExport::from_index(reader.u8()?).ok_or(FAULT_SHAPE)?;
            if track_exports.contains(&format) {
                return Err(FAULT_SHAPE);
            }
            track_exports.push(format);
        }
        let spatialdata = reader.bool()?;
        let seeds = decode_seeds(reader)?;
        let frames = decode_frames(reader, kind)?;
        let relations = Vec::<RelationState>::decode(reader)?;
        let provenance = Provenance::decode(reader)?;
        let version = reader.u32()?;
        let curation = Arc::<Curation>::decode(reader)?;
        let visibility = Visibility::decode(reader)?;
        let external = {
            let count = reader.count(1)?;
            let mut held = Vec::with_capacity(reserve(count));
            for _ in 0..count {
                held.push(ExternalColumn::decode(reader)?);
            }
            held
        };
        let formulas = {
            let count = reader.count(1)?;
            let mut held = Vec::with_capacity(reserve(count));
            for _ in 0..count {
                let label = reader.string()?;
                let key = reader.string()?;
                let expression = reader.string()?;
                held.push(
                    grana_scene::FormulaColumn::new(label, key, &expression)
                        .map_err(|_| FAULT_VALUE)?,
                );
            }
            held
        };
        let state = Self::new(SetStateParts {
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
            detection_mask,
            meshes,
            track_exports,
            spatialdata,
            seeds,
            frames,
            relations,
            visibility,
            provenance,
            version,
            curation,
            document: grana_scene::Revision::FIRST,
        });
        validate_visibility(state.visibility(), state.frames(), state.tracks())?;
        Ok(state)
    }
}

impl Decode for ExternalColumn {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let label = reader.string()?;
        let key = reader.string()?;
        match reader.u8()? {
            0 => {
                let unit = unit_of(reader.u8()?)?;
                let count = reader.count(12)?;
                let mut values = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    let id = ObjectId::new(reader.u32()?);
                    let value = reader.f64()?;
                    if !value.is_finite() {
                        return Err(FAULT_VALUE);
                    }
                    values.push((id, value));
                }
                Ok(ExternalColumn::new(label, key, unit, values))
            }
            1 => {
                let count = reader.count(1)?;
                let mut categories = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    let category = reader.string()?;
                    if categories.contains(&category) {
                        return Err(FAULT_SHAPE);
                    }
                    categories.push(category);
                }
                if categories.is_empty() {
                    return Err(FAULT_SHAPE);
                }
                let count = reader.count(8)?;
                let mut codes = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    let id = ObjectId::new(reader.u32()?);
                    let code = reader.u32()?;
                    if code as usize >= categories.len() {
                        return Err(FAULT_VALUE);
                    }
                    codes.push((id, code));
                }
                Ok(ExternalColumn::categorical(label, key, categories, codes))
            }
            _ => Err(FAULT_SHAPE),
        }
    }
}

fn unit_of(tag: u8) -> Result<Unit, &'static str> {
    Ok(match tag {
        0 => Unit::Count,
        1 => Unit::Percent,
        2 => Unit::Second,
        3 => Unit::Micrometer,
        4 => Unit::SquareMicrometer,
        5 => Unit::CubicMicrometer,
        6 => Unit::MicrometerPerSecond,
        7 => Unit::SquareMicrometerPerSecond,
        8 => Unit::Voxel,
        9 => Unit::SquareVoxel,
        10 => Unit::CubicVoxel,
        11 => Unit::VoxelPerSecond,
        12 => Unit::SquareVoxelPerSecond,
        13 => Unit::MicrometerInverse,
        14 => Unit::VoxelInverse,
        15 => Unit::MicrometerPerSecondSquared,
        16 => Unit::VoxelPerSecondSquared,
        _ => return Err(FAULT_TAG),
    })
}

impl Decode for grana_measure::Mask {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let rows = reader.count(1)?;
        let words = rows.div_ceil(u64::BITS as usize);
        let mut bits = Vec::with_capacity(reserve(words));
        for _ in 0..words {
            bits.push(reader.u64()?);
        }
        Self::from_words(rows, bits).ok_or(FAULT_VALUE)
    }
}

impl Decode for Visibility {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        match reader.u8()? {
            0 => Ok(Self::All),
            1 => Ok(Self::Objects(decode_ids(reader)?)),
            2 => Ok(Self::Tracks(decode_track_ids(reader)?)),
            3 => {
                let mask = Arc::new(grana_measure::Mask::decode(reader)?);
                let count = reader.count(8)?;
                let mut rows = HashMap::with_capacity(reserve(count));
                for _ in 0..count {
                    let group = reader.u32()?;
                    let row = reader.u32()?;
                    if rows.insert(group, row).is_some() {
                        return Err(FAULT_VALUE);
                    }
                }
                Ok(Self::Molecules {
                    mask,
                    rows: Arc::new(rows),
                })
            }
            _ => Err(FAULT_SHAPE),
        }
    }
}

fn decode_frames(
    reader: &mut Reader<'_>,
    kind: ObjectKind,
) -> Result<Vec<Option<grana_scene::Frame>>, &'static str> {
    let frames = reader.count(1)?;
    let mut decoded = Vec::with_capacity(frames.min(4096));
    for _ in 0..frames {
        if !reader.bool()? {
            decoded.push(None);
            continue;
        }
        reader.step();
        let frame = match reader.u8()? {
            TAG_SPOTS => {
                if kind != ObjectKind::Spots {
                    return Err(FAULT_SHAPE);
                }
                let writer = spool(reader, SPOT_LIMIT)?;
                grana_scene::Frame::paged_spilled(writer).map_err(|error| match error {
                    grana_store::Error::Corrupt => FAULT_VALUE,
                    _ => FAULT_SPILL,
                })?
            }
            TAG_SURFACES => {
                if kind != ObjectKind::Surfaces {
                    return Err(FAULT_SHAPE);
                }
                grana_scene::Frame::resident(Arc::new(ObjectFrame::Surfaces(SurfaceSet::decode(
                    reader,
                )?)))
            }
            TAG_FILAMENTS => {
                if kind != ObjectKind::Filaments {
                    return Err(FAULT_SHAPE);
                }
                grana_scene::Frame::resident(Arc::new(ObjectFrame::Filaments(FilamentSet::decode(
                    reader,
                )?)))
            }
            TAG_CELLS => {
                if kind != ObjectKind::Cells {
                    return Err(FAULT_SHAPE);
                }
                grana_scene::Frame::resident(Arc::new(ObjectFrame::Cells(CellSet::decode(reader)?)))
            }
            TAG_SPINES => {
                if kind != ObjectKind::Spines {
                    return Err(FAULT_SHAPE);
                }
                grana_scene::Frame::resident(Arc::new(ObjectFrame::Spines(SpineSet::decode(
                    reader,
                )?)))
            }
            _ => return Err(FAULT_SHAPE),
        };
        decoded.push(Some(frame));
    }
    Ok(decoded)
}

fn validate_visibility(
    visibility: &Visibility,
    slots: &[Option<grana_scene::Frame>],
    tracks: Option<&TrackSet>,
) -> Result<(), &'static str> {
    let holds = match visibility {
        Visibility::All => true,
        Visibility::Objects(ids) => {
            let wanted: HashSet<ObjectId> = ids.as_slice().iter().copied().collect();
            let mut present = HashSet::new();
            for frame in slots.iter().flatten() {
                for id in frame.ids().as_slice() {
                    present.insert(*id);
                }
            }
            wanted.iter().all(|id| present.contains(id))
        }
        Visibility::Tracks(ids) => {
            tracks.is_some_and(|tracks| ids.as_slice().iter().all(|id| tracks.contains(*id)))
        }
        Visibility::Molecules { mask, rows } => mask.rows() == rows.len(),
    };
    if holds { Ok(()) } else { Err(FAULT_SHAPE) }
}

impl Decode for Provenance {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        decode_provenance(reader, 0)
    }
}

impl Decode for Curation {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let removed_frames = reader.count(8)?;
        let mut removed = Vec::with_capacity(reserve(removed_frames));
        for _ in 0..removed_frames {
            removed.push(decode_anchors(reader)?);
        }
        let hidden_frames = reader.count(8)?;
        let mut hidden = Vec::with_capacity(reserve(hidden_frames));
        for _ in 0..hidden_frames {
            hidden.push(decode_anchors(reader)?);
        }
        let edits = reader.count(9)?;
        let mut edits_vec = Vec::with_capacity(reserve(edits));
        for _ in 0..edits {
            edits_vec.push(TrackEdit::decode(reader)?);
        }
        Curation::restored(removed_frames, &removed, &hidden, &edits_vec).map_err(|_| FAULT_VALUE)
    }
}

fn decode_anchors(reader: &mut Reader<'_>) -> Result<Vec<ObjectAnchor>, &'static str> {
    let objects = reader.count(8)?;
    let mut frame = Vec::with_capacity(reserve(objects));
    for _ in 0..objects {
        let position = [
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
        ];
        let low = [
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
        ];
        let high = [
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
        ];
        if (0..3).any(|axis| low[axis] > high[axis]) {
            return Err(FAULT_SHAPE);
        }
        frame.push(ObjectAnchor::new(
            position,
            grana_geometry::Bounds::new(low, high),
        ));
    }
    Ok(frame)
}

impl Decode for TrackEdit {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let node = |reader: &mut Reader<'_>| -> Result<TrackAnchor, &'static str> {
            let time = reader.u32()?;
            let id = decode_id(reader)?;
            let position = [
                finite(reader.f32()?)?,
                finite(reader.f32()?)?,
                finite(reader.f32()?)?,
            ];
            Ok(TrackAnchor::new(time, id, position))
        };
        Ok(match reader.u8()? {
            0 => Self::Cut(node(reader)?),
            1 => Self::Join {
                source: node(reader)?,
                target: node(reader)?,
            },
            2 => Self::Divide {
                parent: node(reader)?,
                first: node(reader)?,
                second: node(reader)?,
            },
            3 => Self::Reparent {
                child: node(reader)?,
                parent: node(reader)?,
            },
            4 => Self::Detach {
                child: node(reader)?,
            },
            5 => Self::Merge {
                first: node(reader)?,
                second: node(reader)?,
                child: node(reader)?,
            },
            _ => return Err(FAULT_TAG),
        })
    }
}

fn decode_provenance(reader: &mut Reader<'_>, depth: usize) -> Result<Provenance, &'static str> {
    if depth >= MAX_PROVENANCE_DEPTH {
        return Err(FAULT_SHAPE);
    }
    match reader.u8()? {
        0 => Ok(Provenance::Detection),
        1 => Ok(Provenance::Filtered {
            source: ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?,
            criteria: Criteria::decode(reader)?,
        }),
        2 => Ok(Provenance::Copied {
            source: ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?,
        }),
        7 => {
            let source = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?;
            let count = reader.count(9)?;
            let mut edits = Vec::with_capacity(reserve(count));
            for _ in 0..count {
                let frame = reader.u32()?;
                let kind = SurfaceEditKind::parse(reader.u8()? as usize).ok_or(FAULT_TAG)?;
                let anchors = decode_anchors(reader)?;
                edits.push(SurfaceEdit::restored(frame, kind, anchors).map_err(|_| FAULT_VALUE)?);
            }
            if edits.is_empty() {
                return Err(FAULT_VALUE);
            }
            Ok(Provenance::Edited { source, edits })
        }
        8 => {
            let source = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?;
            let count = reader.count(22)?;
            let mut strokes = Vec::with_capacity(reserve(count));
            for _ in 0..count {
                let frame = reader.u32()?;
                let anchors = decode_anchors(reader)?;
                if anchors.len() != 1 {
                    return Err(FAULT_VALUE);
                }
                let tool = MaskTool::parse(reader.u8()? as usize).ok_or(FAULT_TAG)?;
                let mode = MaskMode::parse(reader.u8()? as usize).ok_or(FAULT_TAG)?;
                let radius = finite(reader.f32()?)?;
                let tolerance = finite(reader.f32()?)?;
                let points = reader.count(12)?;
                let mut path = Vec::with_capacity(reserve(points));
                for _ in 0..points {
                    path.push([
                        finite(reader.f32()?)?,
                        finite(reader.f32()?)?,
                        finite(reader.f32()?)?,
                    ]);
                }
                let edit = match tool {
                    MaskTool::Brush => MaskEdit::brush(frame, anchors[0], mode, radius, path)
                        .map_err(|_| FAULT_VALUE)?,
                    MaskTool::Wand => {
                        let at = *path.first().ok_or(FAULT_VALUE)?;
                        MaskEdit::wand(frame, anchors[0], mode, tolerance, at)
                            .map_err(|_| FAULT_VALUE)?
                    }
                };
                strokes.push(edit);
            }
            if strokes.is_empty() {
                return Err(FAULT_VALUE);
            }
            Ok(Provenance::Masked { source, strokes })
        }
        12 => {
            let source = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?;
            let count = reader.count(32)?;
            let mut edits = Vec::with_capacity(reserve(count));
            for _ in 0..count {
                let frame = reader.u32()?;
                let kind = FilamentEditKind::parse(reader.u8()? as usize).ok_or(FAULT_TAG)?;
                let object = if reader.bool()? {
                    let anchors = decode_anchors(reader)?;
                    if anchors.len() != 1 {
                        return Err(FAULT_VALUE);
                    }
                    Some(anchors[0])
                } else {
                    None
                };
                let at = if reader.bool()? {
                    Some([
                        finite(reader.f32()?)?,
                        finite(reader.f32()?)?,
                        finite(reader.f32()?)?,
                    ])
                } else {
                    None
                };
                let target = if reader.bool()? {
                    Some([
                        finite(reader.f32()?)?,
                        finite(reader.f32()?)?,
                        finite(reader.f32()?)?,
                    ])
                } else {
                    None
                };
                let radius = if reader.bool()? {
                    Some(finite(reader.f32()?)?)
                } else {
                    None
                };
                let points = reader.count(12)?;
                let mut path = Vec::with_capacity(reserve(points));
                for _ in 0..points {
                    path.push([
                        finite(reader.f32()?)?,
                        finite(reader.f32()?)?,
                        finite(reader.f32()?)?,
                    ]);
                }
                edits.push(
                    FilamentEdit::restored(frame, kind, object, at, target, radius, path)
                        .map_err(|_| FAULT_VALUE)?,
                );
            }
            if edits.is_empty() {
                return Err(FAULT_VALUE);
            }
            Ok(Provenance::FilamentEdited { source, edits })
        }
        13 => {
            let source = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?;
            let count = reader.count(24)?;
            let mut edits = Vec::with_capacity(reserve(count));
            for _ in 0..count {
                let frame = reader.u32()?;
                let kind = SpineEditKind::parse(reader.u8()? as usize).ok_or(FAULT_TAG)?;
                let edit = match kind {
                    SpineEditKind::Add => {
                        let base = [
                            finite(reader.f32()?)?,
                            finite(reader.f32()?)?,
                            finite(reader.f32()?)?,
                        ];
                        let tip = [
                            finite(reader.f32()?)?,
                            finite(reader.f32()?)?,
                            finite(reader.f32()?)?,
                        ];
                        let neck = finite(reader.f32()?)?;
                        let head = finite(reader.f32()?)?;
                        SpineEdit::restored(
                            frame,
                            kind,
                            None,
                            Some(base),
                            Some(tip),
                            Some(neck),
                            Some(head),
                            None,
                        )
                    }
                    SpineEditKind::Remove => {
                        let anchors = decode_anchors(reader)?;
                        if anchors.len() != 1 {
                            return Err(FAULT_VALUE);
                        }
                        SpineEdit::restored(
                            frame,
                            kind,
                            Some(anchors[0]),
                            None,
                            None,
                            None,
                            None,
                            None,
                        )
                    }
                    SpineEditKind::Classify => {
                        let anchors = decode_anchors(reader)?;
                        if anchors.len() != 1 {
                            return Err(FAULT_VALUE);
                        }
                        let class =
                            SpineKind::from_index(reader.u8()? as usize).ok_or(FAULT_TAG)?;
                        SpineEdit::restored(
                            frame,
                            kind,
                            Some(anchors[0]),
                            None,
                            None,
                            None,
                            None,
                            Some(class),
                        )
                    }
                }
                .map_err(|_| FAULT_VALUE)?;
                edits.push(edit);
            }
            Ok(Provenance::Spines { source, edits })
        }
        14 => {
            let source = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?;
            let count = reader.count(21)?;
            let mut edits = Vec::with_capacity(reserve(count));
            for _ in 0..count {
                let frame = reader.u32()?;
                let kind = SpotEditKind::parse(reader.u8()? as usize).ok_or(FAULT_TAG)?;
                let edit = match kind {
                    SpotEditKind::Add => {
                        let center = [
                            finite(reader.f32()?)?,
                            finite(reader.f32()?)?,
                            finite(reader.f32()?)?,
                        ];
                        let radius = finite(reader.f32()?)?;
                        SpotEdit::restored(frame, kind, None, Some(center), Some(radius))
                    }
                    SpotEditKind::Move => {
                        let anchors = decode_anchors(reader)?;
                        if anchors.len() != 1 {
                            return Err(FAULT_VALUE);
                        }
                        let center = [
                            finite(reader.f32()?)?,
                            finite(reader.f32()?)?,
                            finite(reader.f32()?)?,
                        ];
                        SpotEdit::restored(frame, kind, Some(anchors[0]), Some(center), None)
                    }
                    SpotEditKind::Resize => {
                        let anchors = decode_anchors(reader)?;
                        if anchors.len() != 1 {
                            return Err(FAULT_VALUE);
                        }
                        let radius = finite(reader.f32()?)?;
                        SpotEdit::restored(frame, kind, Some(anchors[0]), None, Some(radius))
                    }
                }
                .map_err(|_| FAULT_VALUE)?;
                edits.push(edit);
            }
            if edits.is_empty() {
                return Err(FAULT_VALUE);
            }
            Ok(Provenance::SpotEdited { source, edits })
        }
        15 => {
            let operator = SetOperator::from_index(reader.u8()?).ok_or(FAULT_TAG)?;
            let left = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?;
            let right = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?;
            if left == right {
                return Err(FAULT_VALUE);
            }
            Ok(Provenance::Boolean {
                operator,
                left,
                right,
            })
        }
        3 => {
            let count = reader.count(1)?;
            let mut parts = Vec::new();
            for _ in 0..count {
                parts.push(decode_recipe(reader, depth + 1)?);
            }
            Ok(Provenance::Merged { parts })
        }
        4 => {
            let label = reader.string()?;
            if label.trim().is_empty() {
                return Err(FAULT_VALUE);
            }
            Ok(Provenance::Imported { label })
        }
        5 => {
            let file = reader.string()?;
            if file.trim().is_empty() {
                return Err(FAULT_VALUE);
            }
            let count = reader.count(1)?;
            let mut paths = Vec::with_capacity(reserve(count));
            for _ in 0..count {
                let path = reader.string()?;
                if path.trim().is_empty() {
                    return Err(FAULT_VALUE);
                }
                paths.push(path);
            }
            Ok(Provenance::Interop {
                file,
                related: paths,
            })
        }
        9 => {
            let file = reader.string()?;
            if file.trim().is_empty() {
                return Err(FAULT_VALUE);
            }
            let intensities =
                grana_scene::IntensitySource::from_index(reader.u8()?).ok_or(FAULT_TAG)?;
            Ok(Provenance::Attached { file, intensities })
        }
        16 => {
            let diameter = finite(reader.f32()?)?;
            let contrast = finite(reader.f32()?)?;
            let params =
                grana_object::LocalizationParams::checked(diameter, contrast).ok_or(FAULT_VALUE)?;
            Ok(Provenance::Localized { params })
        }
        10 => Ok(Provenance::Traced {
            channel: reader.count(1)?,
        }),
        11 => {
            let source = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?;
            let name = reader.string()?;
            if name.trim().is_empty() {
                return Err(FAULT_VALUE);
            }
            let digest = grana_plugin_api::Digest::parse(&reader.string()?).ok_or(FAULT_VALUE)?;
            let count = reader.u32()?;
            let mut params = Vec::with_capacity(reserve(count as usize));
            for _ in 0..count {
                params.push(finite(reader.f32()?)?);
            }
            Ok(Provenance::Transformed {
                source,
                pinned: grana_plugin_api::Pinned::new(name, digest),
                params,
            })
        }
        6 => {
            let foreground = reader.f32()?;
            let density = reader.f32()?;
            let minimum = reader.f32()?;
            let scale = reader.f32()?;
            let params = grana_scene::SegmentParams::checked(foreground, density, minimum, scale)
                .ok_or(FAULT_VALUE)?;
            Ok(Provenance::Segmented { params })
        }
        _ => Err(FAULT_TAG),
    }
}

fn decode_recipe(reader: &mut Reader<'_>, depth: usize) -> Result<Recipe, &'static str> {
    let name = reader.string()?;
    if name.trim().is_empty() {
        return Err(FAULT_VALUE);
    }
    let channel = reader.count(1)?;
    let params = ObjectParams::decode(reader)?;
    let seeds = decode_seeds(reader)?;
    match &seeds {
        Seeds::Points(frames) => {
            if params.kind() != ObjectKind::Surfaces && frames.iter().any(|frame| !frame.is_empty())
            {
                return Err(FAULT_SHAPE);
            }
        }
        Seeds::Source(_) => {
            if !matches!(params.kind(), ObjectKind::Surfaces | ObjectKind::Cells) {
                return Err(FAULT_SHAPE);
            }
        }
    }
    Ok(Recipe::new(
        name,
        channel,
        params,
        seeds,
        Curation::decode(reader)?,
        decode_provenance(reader, depth)?,
    ))
}

impl Decode for Criteria {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let group = group(reader.u8()?)?;
        if group == Group::Timepoint {
            return Err(FAULT_VALUE);
        }
        let filters = Vec::<FilterRange>::decode(reader)?;
        let lasso = Option::<LassoPath>::decode(reader)?;
        if filters.is_empty() && lasso.is_none() {
            return Err(FAULT_VALUE);
        }
        Ok(Criteria::new(group, filters, lasso))
    }
}

impl Decode for FilterRange {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let key = reader.string()?;
        if key.trim().is_empty() {
            return Err(FAULT_VALUE);
        }
        match reader.u8()? {
            0 => {
                let minimum = precise(reader)?;
                let maximum = precise(reader)?;
                if !(minimum.is_finite() && maximum.is_finite()) || minimum > maximum {
                    return Err(FAULT_VALUE);
                }
                Ok(FilterRange::new(&key, minimum, maximum))
            }
            1 => {
                let count = reader.count(1)?;
                let mut codes = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    let code = reader.u32()?;
                    if codes.contains(&code) {
                        return Err(FAULT_VALUE);
                    }
                    codes.push(code);
                }
                Ok(FilterRange::categories(&key, codes))
            }
            _ => Err(FAULT_SHAPE),
        }
    }
}

impl Decode for LassoPath {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let x = reader.string()?;
        let y = reader.string()?;
        if x.trim().is_empty() || y.trim().is_empty() || x == y {
            return Err(FAULT_VALUE);
        }
        let count = reader.count(3)?;
        let mut points = Vec::with_capacity(reserve(count));
        for _ in 0..count {
            let mut point = [0.0f32; 2];
            for value in &mut point {
                *value = finite(reader.f32()?)?;
            }
            points.push(point);
        }
        LassoPath::new(&x, &y, points).ok_or(FAULT_VALUE)
    }
}

impl Decode for LabelExport {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let path = reader.string()?;
        let frames = reader.u32()?;
        let labels = reader.u32()?;
        if path.trim().is_empty() || frames == 0 || labels == 0 {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(path, frames, labels))
    }
}

impl Decode for LocalizationSource {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let pixel = finite(reader.f32()?)?;
        let width = reader.u32()?;
        let height = reader.u32()?;
        let volume = reader.bool()?;
        let photons = reader.bool()?;
        let group_colored = reader.bool()?;
        if !pixel.is_finite() || pixel <= 0.0 || width == 0 || height == 0 {
            return Err(FAULT_VALUE);
        }
        let frames = [reader.u32()?, reader.u32()?];
        let spec_pixel = finite(reader.f32()?)?;
        let blur = reader.f32()?;
        let depth = reader.f32()?;
        let filter_photons = finite(reader.f32()?)?;
        let filter_precision = finite(reader.f32()?)?;
        let radius = finite(reader.f32()?)?;
        let dark = reader.u32()?;
        let minimum = reader.u32()?;
        let projected = reader.bool()?;
        let clustered = reader.bool()?;
        if frames[0] > frames[1]
            || !spec_pixel.is_finite()
            || spec_pixel <= 0.0
            || !blur.is_finite()
            || blur < 0.0
            || !radius.is_finite()
            || radius <= 0.0
            || minimum == 0
        {
            return Err(FAULT_VALUE);
        }
        if !(0.0..=grana_object::LocalizationFilter::PHOTONS_MAXIMUM).contains(&filter_photons)
            || !(0.0..=grana_object::LocalizationFilter::PRECISION_MAXIMUM)
                .contains(&filter_precision)
            || filter_photons > 0.0 && !photons
            || !(0.0..=grana_object::LocalizationSpec::DEPTH_MAXIMUM).contains(&depth)
        {
            return Err(FAULT_VALUE);
        }
        let spec = grana_object::LocalizationSpec::new(frames, spec_pixel, blur)
            .at_depth(depth)
            .at_filter(grana_object::LocalizationFilter::new(
                filter_photons,
                filter_precision,
            ));
        let source = Self::new(pixel, width, height, volume, photons, spec);
        Ok(source
            .with_clusters(grana_object::ClusterSpec::new(radius, dark, minimum))
            .with_group_colored(group_colored)
            .with_projected(projected)
            .with_clustered(clustered))
    }
}

impl Decode for Alignment {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let channel = reader.u32()? as usize;
        if channel >= CHANNEL_LIMIT {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(
            channel,
            Drift::decode(reader)?,
            Registration::decode(reader)?,
        ))
    }
}

impl Decode for RelationState {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let target = reader.u64()?;
        if target == 0 {
            return Err(FAULT_VALUE);
        }
        let shift = reader.i32()?;
        let key = reader.string()?;
        if key.trim().is_empty() {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(
            target,
            shift,
            key,
            Vec::<Option<Arc<RelationFrame>>>::decode(reader)?,
        ))
    }
}

impl Decode for RelationFrame {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let sources = decode_ids(reader)?;
        let targets = decode_ids(reader)?;
        let count = sources.len();
        let mut readings = Vec::with_capacity(count.min(1 << 16));
        for _ in 0..count {
            let reach = reader.f32()?;
            if reach.is_nan() || reach < 0.0 {
                return Err(FAULT_VALUE);
            }
            let span = reader.f32()?;
            if span.is_nan() || span < 0.0 {
                return Err(FAULT_VALUE);
            }
            let within = reader.f32()?;
            if !(0.0..=1.0).contains(&within) {
                return Err(FAULT_VALUE);
            }
            let area = reader.f32()?;
            if !area.is_finite() || area < 0.0 {
                return Err(FAULT_VALUE);
            }
            let overlapping = reader.u32()?;
            let partner = match ObjectId::from_raw(reader.u32()?) {
                Some(id) if targets.contains(id) => Some(id),
                Some(_) => return Err(FAULT_VALUE),
                None => None,
            };
            readings.push(RelationReading::new(
                reach,
                span,
                within,
                area,
                overlapping,
                partner,
            ));
        }
        let pairs = reader.count(24)?;
        let mut rows: Vec<RelationPair> = Vec::with_capacity(pairs.min(1 << 16));
        for _ in 0..pairs {
            let source = ObjectId::from_raw(reader.u32()?).ok_or(FAULT_VALUE)?;
            let target = ObjectId::from_raw(reader.u32()?).ok_or(FAULT_VALUE)?;
            let contact = reader.f32()?;
            let distance = reader.f32()?;
            let inside = reader.f32()?;
            let center = reader.f32()?;
            if !sources.contains(source)
                || !targets.contains(target)
                || rows.last().is_some_and(|previous| {
                    (previous.source(), previous.target()) >= (source, target)
                })
                || !contact.is_finite()
                || contact < 0.0
                || !distance.is_finite()
                || distance < 0.0
                || !(0.0..=1.0).contains(&inside)
                || !center.is_finite()
                || center < 0.0
            {
                return Err(FAULT_VALUE);
            }
            rows.push(RelationPair::new(
                source, target, contact, distance, inside, center,
            ));
        }
        Ok(Self::new(sources, targets, readings, rows))
    }
}

impl Decode for ObjectParams {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let kind = match reader.u8()? {
            0 => ObjectKind::Spots,
            1 => ObjectKind::Surfaces,
            2 => ObjectKind::Filaments,
            3 => ObjectKind::Cells,
            4 => ObjectKind::Spines,
            _ => return Err(FAULT_SHAPE),
        };

        match kind {
            ObjectKind::Spines => Ok(Self::Spines(grana_object::SpineParams)),
            ObjectKind::Spots => {
                let diameter = reach(reader)?;
                if !diameter.positive() {
                    return Err(FAULT_VALUE);
                }
                let threshold = non_negative(reader.f32()?)?;
                Ok(Self::Spots(grana_object::SpotParams::new(
                    diameter, threshold,
                )))
            }
            ObjectKind::Surfaces => {
                let raw = reader.f32()?;
                let grain = reach(reader)?;
                let split = unit(reader.f32()?)?;
                let min_volume = non_negative(reader.f32()?)?;
                let opening = non_negative(reader.f32()?)?;
                let closing = non_negative(reader.f32()?)?;
                let min_sphericity = unit(reader.f32()?)?;
                let min_mean_intensity = unit(reader.f32()?)?;
                let threshold = if reader.bool()? {
                    if !raw.is_finite() {
                        return Err(FAULT_VALUE);
                    }
                    grana_object::Threshold::absolute(raw)
                } else {
                    grana_object::Threshold::local(unit(raw)?)
                };
                let polarity =
                    grana_object::Polarity::from_code(reader.u8()?).ok_or(FAULT_VALUE)?;
                Ok(Self::Surfaces(
                    grana_object::SurfaceParams::new(
                        threshold,
                        grain,
                        split,
                        min_volume,
                        grana_object::SurfaceFilter::new(
                            opening,
                            closing,
                            min_sphericity,
                            min_mean_intensity,
                        ),
                    )
                    .with_polarity(polarity),
                ))
            }
            ObjectKind::Filaments => {
                let raw = reader.f32()?;
                let min_length = positive(reader.f32()?)?;
                let absolute = reader.bool()?;
                let min_diameter = non_negative(reader.f32()?)?;
                let max_diameter = reader.f32()?;
                if max_diameter.is_nan() || max_diameter < min_diameter {
                    return Err(FAULT_VALUE);
                }
                let threshold = if absolute {
                    if !raw.is_finite() {
                        return Err(FAULT_VALUE);
                    }
                    grana_object::Threshold::absolute(raw)
                } else {
                    grana_object::Threshold::local(unit(raw)?)
                };
                let polarity =
                    grana_object::Polarity::from_code(reader.u8()?).ok_or(FAULT_VALUE)?;
                Ok(Self::Filaments(
                    grana_object::FilamentParams::new(
                        threshold,
                        min_length,
                        min_diameter,
                        max_diameter,
                    )
                    .with_polarity(polarity),
                ))
            }
            ObjectKind::Cells => {
                let reach_value = positive(reader.f32()?)?;
                let grain = reach(reader)?;
                Ok(Self::Cells(grana_object::CellParams::new(
                    reach_value,
                    grain,
                )))
            }
        }
    }
}

impl Decode for TrackStyle {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let step = reach(reader)?;
        let max_gap = reader.u32()?;
        let division = reader.bool()?;
        let division_range = reach(reader)?;
        let merge = reader.bool()?;
        let merge_range = reach(reader)?;
        let merge_overlap = reader.f32()?;
        let thickness = positive(reader.f32()?)?;
        let visible = reader.bool()?;
        if !step.positive() || !division_range.positive() || !merge_range.positive() {
            return Err(FAULT_VALUE);
        }
        let reached = division_range
            .axes()
            .iter()
            .zip(step.axes())
            .all(|(range, step)| *range >= step);
        if (division && !reached) || !(0.0..=1.0).contains(&merge_overlap) {
            return Err(FAULT_VALUE);
        }
        let mut style = Self::new(
            grana_object::TrackParams::new(
                step,
                max_gap,
                grana_object::TrackEvents::new(
                    division,
                    division_range,
                    merge,
                    merge_range,
                    merge_overlap,
                ),
            ),
            thickness,
        );
        style.set_visible(visible);
        Ok(style)
    }
}

impl Decode for TrackSet {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let frame_interval = positive(reader.f32()?)?;
        let tracks = Vec::<Track>::decode(reader)?;
        let links = Vec::<TrackLink>::decode(reader)?;
        Self::try_with_links(frame_interval, tracks, links).map_err(|_| FAULT_SHAPE)
    }
}

impl Decode for Track {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let id = decode_track_id(reader)?;
        let nodes = Vec::<TrackNode>::decode(reader)?;
        if nodes.is_empty()
            || !nodes
                .windows(2)
                .all(|pair| pair[1].time() == pair[0].time() + 1)
        {
            return Err(FAULT_SHAPE);
        }
        Ok(Self::new(id, nodes))
    }
}

impl Decode for TrackLink {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let parent = decode_track_id(reader)?;
        let child = decode_track_id(reader)?;
        let kind = match reader.u8()? {
            0 => Link::Gap,
            1 => Link::Division,
            2 => Link::Merge,
            _ => return Err(FAULT_VALUE),
        };
        let confidence = match reader.u8()? {
            0 => LinkConfidence::Manual,
            1 => LinkConfidence::Solved(SolvedConfidence::new(reader.f64()?).ok_or(FAULT_VALUE)?),
            _ => return Err(FAULT_VALUE),
        };
        if parent == child {
            return Err(FAULT_SHAPE);
        }
        Ok(match confidence {
            LinkConfidence::Solved(confidence) => {
                TrackLink::solved(parent, child, kind, confidence)
            }
            LinkConfidence::Manual => TrackLink::new(parent, child, kind),
        })
    }
}

impl Decode for TrackNode {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let time = reader.u32()?;
        let id = decode_id(reader)?;
        let mut centroid = [0.0; 3];
        for value in &mut centroid {
            *value = finite(reader.f32()?)?;
        }
        Ok(Self::new(time, id, centroid))
    }
}

impl Decode for Palette {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        Palette::from_index(reader.u8()?).ok_or(FAULT_SHAPE)
    }
}

impl<M: Decode> Decode for ColorState<M> {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let metric = Option::<M>::decode(reader)?;
        let palette = Palette::decode(reader)?;
        let reversed = reader.bool()?;
        let manual = match reader.bool()? {
            true => {
                let minimum = finite(reader.f32()?)?;
                let maximum = finite(reader.f32()?)?;
                if minimum > maximum {
                    return Err(FAULT_VALUE);
                }
                Some((minimum, maximum))
            }
            false => None,
        };
        Ok(Self {
            metric,
            palette,
            reversed,
            manual,
        })
    }
}

impl Decode for Measurement {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let measurement = match reader.u8()? {
            0 => Self::Position(reader.u8()? as usize),
            1 => Self::Diameter,
            2 => Self::Contrast,
            3 => Self::Volume,
            4 => Self::Area,
            5 => Self::Sphericity,
            6 => Self::Voxels,
            13 => Self::MaxDiameter,
            14 => Self::HullVolume,
            15 => Self::Ellipsoid(reader.u8()? as usize),
            7 => Self::Length,
            8 => Self::Branches,
            9 => Self::Terminals,
            10 => Self::Junctions,
            11 => Self::Nodes,
            12 => Self::Intensity {
                channel: reader.u32()? as usize,
                statistic: Statistic::from_index(reader.u8()?).ok_or(FAULT_SHAPE)?,
            },
            16 => Self::NucleusVolume,
            17 => Self::NucleusArea,
            18 => Self::NucleusSphericity,
            19 => Self::CytoplasmVolume,
            20 => Self::NuclearRatio,
            21 => Self::Precision(reader.u8()? as usize),
            22 => Self::Truncated,
            23 => Self::BranchDepth,
            24 => Self::Strahler,
            25 => Self::ShollPeakRadius,
            26 => Self::ShollPeakIntersections,
            27 => Self::Perimeter,
            28 => Self::Spines,
            29 => Self::SpineDensity,
            30 => Self::SpineLength,
            31 => Self::SpineHeadDiameter,
            32 => Self::SpineNeckDiameter,
            33 => Self::SpineType,
            34 => Self::InstantSpeed,
            35 => Self::InstantAcceleration,
            36 => Self::StartDisplacement,
            37 => Self::TrackAge,
            38 => Self::Generation,
            39 => Self::RootTrack,
            40 => Self::DivisionFrame,
            41 => Self::CellCycle,
            _ => return Err(FAULT_SHAPE),
        };
        if let Self::Position(axis) = measurement
            && axis >= 3
        {
            return Err(FAULT_VALUE);
        }
        if let Self::Ellipsoid(axis) = measurement
            && axis >= 3
        {
            return Err(FAULT_VALUE);
        }
        if let Self::Precision(axis) = measurement
            && axis >= 3
        {
            return Err(FAULT_VALUE);
        }
        Ok(measurement)
    }
}

impl Decode for ColumnKey {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        ColumnKey::restore(reader.string()?).ok_or(FAULT_VALUE)
    }
}

impl Decode for ObjectColocValue {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let voxels = reader.u64()?;
        let mut sums = [0.0; 5];
        for sum in &mut sums {
            *sum = reader.f64()?;
        }
        if !sums.iter().all(|sum| sum.is_finite() && *sum >= 0.0) {
            return Err(FAULT_VALUE);
        }
        let mut value = Self::new(voxels, sums);
        value.set_ranks(decode_ranks(reader)?);
        Ok(value)
    }
}

impl Decode for ObjectColoc {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let pair = ColocPair::decode(reader)?;
        let level = reader.count(0)?;
        let frames = reader.count(4)?;
        if frames > 0 {
            let mut values = Vec::with_capacity(frames.min(4096));
            for _ in 0..frames {
                let objects = reader.count(48)?;
                let mut frame = Vec::with_capacity(reserve(objects));
                for _ in 0..objects {
                    frame.push(ObjectColocValue::decode(reader)?);
                }
                values.push(frame);
            }
            return Ok(Self::new(pair, level, values));
        }
        Err(FAULT_SHAPE)
    }
}

impl Decode for ClassifierState {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let features = Vec::<String>::decode(reader)?;
        let classes = Vec::<String>::decode(reader)?;
        let mean = Vec::<f64>::decode(reader)?;
        let scale = Vec::<f64>::decode(reader)?;
        let weights = Vec::<Vec<f64>>::decode(reader)?;
        let bias = Vec::<f64>::decode(reader)?;
        let count = reader.count(4)?;
        let mut counts = Vec::with_capacity(reserve(count));
        for _ in 0..count {
            counts.push(reader.u32()? as usize);
        }
        let accuracy = reader.f32()?;
        let count = reader.count(4)?;
        let mut corrections = Vec::with_capacity(reserve(count));
        for _ in 0..count {
            let object = ObjectId::from_raw(reader.u32()?).ok_or(FAULT_VALUE)?;
            let class = reader.u32()?;
            corrections.push((object, class));
        }
        let state = Self {
            features,
            classes,
            mean,
            scale,
            weights,
            bias,
            counts,
            accuracy,
            corrections,
        };
        grana_measure::Classifier::restore(state.clone()).map_err(|_| FAULT_VALUE)?;
        Ok(state)
    }
}

impl Decode for Grouping {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        match reader.u8()? {
            0 => Ok(Self::Threshold(
                Threshold::new(precise(reader)?).ok_or(FAULT_VALUE)?,
            )),
            1 => Ok(Self::Quantile(
                Quantile::new(Measurement::decode(reader)?, reader.u32()?).ok_or(FAULT_VALUE)?,
            )),
            2 => {
                let column = reader.string()?;
                if column.trim().is_empty() {
                    return Err(FAULT_VALUE);
                }
                Ok(Self::Category { column })
            }
            3 => {
                let count = reader.count(4)?;
                let mut classes = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    let name = reader.string()?;
                    let expression = reader.string()?;
                    let condition =
                        grana_measure::Formula::parse(&expression).map_err(|_| FAULT_VALUE)?;
                    classes.push(grana_measure::Rule::new(name, condition).ok_or(FAULT_VALUE)?);
                }
                let fallback = if reader.bool()? {
                    Some(reader.string()?)
                } else {
                    None
                };
                Ok(Self::Rules(
                    grana_measure::Rules::new(classes, fallback).ok_or(FAULT_VALUE)?,
                ))
            }
            _ => Err(FAULT_SHAPE),
        }
    }
}

impl Decode for ChildField {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        match reader.u8()? {
            0 => Ok(Self::Count),
            1 => Ok(Self::Stat {
                metric: ChildMetric::decode(reader)?,
                statistic: Statistic::from_index(reader.u8()?).ok_or(FAULT_SHAPE)?,
            }),
            _ => Err(FAULT_SHAPE),
        }
    }
}

impl Decode for ChildMetric {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        Ok(match reader.u8()? {
            0 => Self::Diameter,
            1 => Self::Contrast,
            2 => Self::Volume,
            3 => Self::Area,
            4 => Self::Sphericity,
            5 => Self::Voxels,
            6 => Self::Length,
            7 => Self::Branches,
            8 => Self::Terminals,
            9 => Self::Junctions,
            10 => Self::Nodes,
            11 => Self::Intensity(reader.u32()? as usize),
            12 => Self::Perimeter,
            _ => return Err(FAULT_SHAPE),
        })
    }
}

impl Decode for CellSet {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let bodies = SurfaceSet::decode(reader)?;
        let nuclei = Vec::<SurfaceStatistics>::decode(reader)?;
        let count = reader.count(1)?;
        let mut nucleus_ids = Vec::with_capacity(reserve(count));
        for _ in 0..count {
            nucleus_ids.push(decode_id(reader)?);
        }
        if nuclei.len() != bodies.object_count() || nucleus_ids.len() != nuclei.len() {
            return Err(FAULT_SHAPE);
        }
        Ok(Self::new(bodies, nuclei, nucleus_ids))
    }
}

fn spool(reader: &mut Reader<'_>, limit: u64) -> Result<grana_store::SpilledWriter, &'static str> {
    let length = reader.blob_length()?;
    if length as u64 > limit {
        return Err(FAULT_LENGTH);
    }
    let mut writer = reader
        .store()
        .spill_writer(length as u64)
        .map_err(|_| FAULT_SPILL)?;
    reader.blob_body(&mut writer, length)?;
    Ok(writer)
}

fn decode_geometry(reader: &mut Reader<'_>) -> Result<MeshGeometry, &'static str> {
    reader.step();
    let writer = spool(reader, GEOMETRY_LIMIT)?;
    MeshGeometry::spilled(writer).map_err(|error| match error {
        grana_store::Error::Corrupt => FAULT_SHAPE,
        _ => FAULT_SPILL,
    })
}

impl Decode for SurfaceSet {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let level = reader.count(1)?;
        let ids = decode_ids(reader)?;
        let objects = Vec::<SurfaceStatistics>::decode(reader)?;
        let geometry = decode_geometry(reader)?;
        let intensities = IntensityTable::decode(reader)?;
        let Some(set) = Self::from_geometry(level, ids, geometry, objects, intensities)
            .map_err(|_| FAULT_SPILL)?
        else {
            return Err(FAULT_SHAPE);
        };
        let set = match reader.u8()? {
            0 => set,
            1 => {
                reader.step();
                let writer = spool(reader, TOPOLOGY_LIMIT)?;
                let probe = {
                    let mut source = writer.reader();
                    SurfaceTopology::probe_reader(&mut source).ok_or(FAULT_SHAPE)?
                };
                if probe.level() != level {
                    return Err(FAULT_SHAPE);
                }
                let basins = probe.basins() as u32;
                let groups = reader.count(size_of::<u32>())?;
                if groups != set.objects().len() {
                    return Err(FAULT_SHAPE);
                }
                let mut leaves = Vec::with_capacity(reserve(groups));
                for _ in 0..groups {
                    let count = reader.count(size_of::<u32>())?;
                    let mut held = Vec::with_capacity(reserve(count));
                    for _ in 0..count {
                        let basin = reader.u32()?;
                        if basin >= basins {
                            return Err(FAULT_VALUE);
                        }
                        held.push(basin);
                    }
                    leaves.push(held);
                }
                let removed = reader.count(size_of::<u32>())?;
                let mut pruned = Vec::with_capacity(reserve(removed));
                for _ in 0..removed {
                    let basin = reader.u32()?;
                    if basin >= basins || pruned.last().is_some_and(|last| *last >= basin) {
                        return Err(FAULT_VALUE);
                    }
                    pruned.push(basin);
                }
                let set = set.with_cut(leaves, pruned);
                let topology_store = writer.store();
                let id = writer
                    .commit::<SurfaceTopology>()
                    .map_err(|error| match error {
                        grana_store::Error::Corrupt => FAULT_SHAPE,
                        _ => FAULT_SPILL,
                    })?;
                let topology = TopologyGeometry::from_spill(&topology_store, id, probe);
                set.with_topology(topology)
            }
            _ => return Err(FAULT_TAG),
        };
        let set = match reader.u8()? {
            0 => set,
            1 => {
                let count = reader.count(size_of::<u32>())?;
                if count != set.objects().len() {
                    return Err(FAULT_SHAPE);
                }
                let mut sources = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    sources.push(reader.u32()?);
                }
                set.with_sources(sources)
            }
            _ => return Err(FAULT_TAG),
        };
        let set = match reader.u8()? {
            0 => set,
            1 => {
                let label_level = reader.count(1)?;
                let label_origin = [reader.u32()?, reader.u32()?, reader.u32()?];
                let label_extent = [reader.u32()?, reader.u32()?, reader.u32()?];
                let slots = reader.u32()?;
                if slots as usize != set.objects().len() {
                    return Err(FAULT_SHAPE);
                }
                let count = reader.count(16)?;
                let mut runs = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    runs.push([reader.u32()?, reader.u32()?, reader.u32()?, reader.u32()?]);
                }
                let labels = grana_object::VoxelLabels::from_parts(
                    label_level,
                    label_origin,
                    label_extent,
                    slots,
                    runs,
                )
                .ok_or(FAULT_VALUE)?;
                set.with_label_map(std::sync::Arc::new(labels))
            }
            _ => return Err(FAULT_TAG),
        };
        Ok(set)
    }
}

impl Decode for SurfaceStatistics {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let voxel_count = reader.u64()?;
        let volume = reader.f64()?;
        let area = reader.f64()?;
        let enclosed = reader.f64()?;
        let mut centroid = [0.0; 3];
        for value in &mut centroid {
            *value = finite(reader.f32()?)?;
        }
        if voxel_count == 0
            || !(volume.is_finite() && volume > 0.0)
            || !(area.is_finite() && area > 0.0)
            || !(enclosed.is_finite() && enclosed >= 0.0)
        {
            return Err(FAULT_VALUE);
        }
        let bounds = Bounds::decode(reader)?;
        let shape = match reader.u8()? {
            0 => None,
            1 => {
                let mut axes = [0.0; 3];
                for axis in &mut axes {
                    *axis = reader.f64()?;
                }
                let diameter = reader.f64()?;
                let hull_volume = reader.f64()?;
                if axes.iter().any(|axis| !axis.is_finite() || *axis < 0.0)
                    || !(diameter.is_finite() && diameter >= 0.0)
                    || !(hull_volume.is_finite() && hull_volume >= 0.0)
                    || axes[0] < axes[1]
                    || axes[1] < axes[2]
                {
                    return Err(FAULT_VALUE);
                }
                Some(SurfaceShape::new(axes, diameter, hull_volume))
            }
            _ => return Err(FAULT_TAG),
        };
        let truncation = match reader.u8()? {
            0 => Truncation::Complete,
            1 => Truncation::Truncated,
            _ => return Err(FAULT_TAG),
        };
        Ok(Self::new(
            Occupancy::new(voxel_count, volume),
            SurfaceMeasure::new(area, enclosed),
            centroid,
            bounds,
            shape,
            truncation,
        ))
    }
}

impl Decode for FilamentSet {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let level = reader.count(1)?;
        let ids = decode_ids(reader)?;
        let objects = Vec::<FilamentStatistics>::decode(reader)?;
        let skeletons = Vec::<Skeleton>::decode(reader)?;
        let geometry = decode_geometry(reader)?;
        let intensities = IntensityTable::decode(reader)?;
        let set = match Self::from_geometry(level, ids, geometry, objects, skeletons, intensities) {
            Ok(Some(set)) => set,
            Ok(None) => return Err(FAULT_SHAPE),
            Err(_) => return Err(FAULT_SPILL),
        };
        match reader.u8()? {
            0 => Ok(set),
            1 => {
                let count = reader.count(size_of::<u32>())?;
                if count != set.objects().len() {
                    return Err(FAULT_SHAPE);
                }
                let mut sources = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    sources.push(reader.u32()?);
                }
                Ok(set.with_sources(sources))
            }
            _ => Err(FAULT_TAG),
        }
    }
}

impl Decode for SpineSet {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let level = reader.count(1)?;
        let ids = decode_ids(reader)?;
        let objects = Vec::<SpineStatistics>::decode(reader)?;
        let geometry = decode_geometry(reader)?;
        let intensities = IntensityTable::decode(reader)?;
        let set = match Self::from_geometry(level, ids, geometry, objects, intensities) {
            Ok(Some(set)) => set,
            Ok(None) => return Err(FAULT_SHAPE),
            Err(_) => return Err(FAULT_SPILL),
        };
        match reader.u8()? {
            0 => Ok(set),
            1 => {
                let count = reader.count(size_of::<u32>())?;
                if count != set.objects().len() {
                    return Err(FAULT_SHAPE);
                }
                let mut sources = Vec::with_capacity(reserve(count));
                for _ in 0..count {
                    sources.push(reader.u32()?);
                }
                Ok(set.with_sources(sources))
            }
            _ => Err(FAULT_TAG),
        }
    }
}

impl Decode for SpineStatistics {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let kind = SpineKind::from_index(reader.u8()? as usize).ok_or(FAULT_TAG)?;
        let length = reader.f64()?;
        let head_diameter = reader.f32()?;
        let neck_diameter = reader.f32()?;
        if !(length.is_finite() && length > 0.0)
            || !(head_diameter.is_finite() && head_diameter > 0.0)
            || !(neck_diameter.is_finite() && neck_diameter > 0.0)
        {
            return Err(FAULT_VALUE);
        }
        let mut centroid = [0.0; 3];
        for value in &mut centroid {
            *value = finite(reader.f32()?)?;
        }
        let bounds = Bounds::decode(reader)?;
        Ok(Self::new(
            kind,
            length,
            head_diameter,
            neck_diameter,
            centroid,
            bounds,
        ))
    }
}

impl Decode for Skeleton {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let count = reader.count(16)?;
        let mut nodes = Vec::with_capacity(reserve(count));
        for _ in 0..count {
            nodes.push([
                finite(reader.f32()?)?,
                finite(reader.f32()?)?,
                finite(reader.f32()?)?,
                positive(reader.f32()?)?,
            ]);
        }
        let count = reader.count(8)?;
        let mut edges = Vec::with_capacity(reserve(count));
        for _ in 0..count {
            edges.push([reader.u32()?, reader.u32()?]);
        }
        let holds = edges.iter().all(|edge| {
            edge[0] != edge[1]
                && (edge[0] as usize) < nodes.len()
                && (edge[1] as usize) < nodes.len()
        });
        match holds {
            true => Ok(Skeleton::new(nodes, edges)),
            false => Err(FAULT_VALUE),
        }
    }
}

impl Decode for FilamentStatistics {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let length = reader.f64()?;
        let diameter = reader.f64()?;
        let volume = reader.f64()?;
        let topology = FilamentTopology::decode(reader)?;
        let mut centroid = [0.0; 3];
        for value in &mut centroid {
            *value = finite(reader.f32()?)?;
        }
        let bounds = Bounds::decode(reader)?;
        if !(length.is_finite() && length > 0.0)
            || !(diameter.is_finite() && diameter > 0.0)
            || !(volume.is_finite() && volume > 0.0)
        {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(
            length, diameter, volume, topology, centroid, bounds,
        ))
    }
}

impl Decode for FilamentTopology {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let branches = reader.u32()?;
        let terminals = reader.u32()?;
        let junctions = reader.u32()?;
        let nodes = reader.u32()?;
        if branches == 0 || nodes == 0 || terminals > 2 * branches || junctions >= branches {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(branches, terminals, junctions, nodes))
    }
}

impl Decode for Bounds {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let mut minimum = [0.0; 3];
        for value in &mut minimum {
            *value = finite(reader.f32()?)?;
        }
        let mut maximum = [0.0; 3];
        for value in &mut maximum {
            *value = finite(reader.f32()?)?;
        }
        if !(0..3).all(|axis| minimum[axis] <= maximum[axis]) {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(minimum, maximum))
    }
}

impl Decode for IntensityTable {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let channels = reader.u32()? as usize;
        let objects = reader.u32()? as usize;
        if channels == 0 {
            return Err(FAULT_VALUE);
        }
        let total = match channels.checked_mul(objects) {
            Some(total) if total <= reader.remaining() => total,
            _ => return Err(FAULT_SHAPE),
        };
        let mut values = Vec::with_capacity(total.min(1 << 16));
        for _ in 0..total {
            values.push(if reader.bool()? {
                Some(SampleStatistics::decode(reader)?)
            } else {
                None
            });
        }
        Ok(Self::new(channels, values))
    }
}

impl Decode for SampleStatistics {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let mean = stable(reader.f64()?)?;
        let minimum = stable(reader.f64()?)?;
        let maximum = stable(reader.f64()?)?;
        let deviation = stable(reader.f64()?)?;
        let sum = reader.f64()?;
        if minimum > mean || mean > maximum || deviation < 0.0 || !(sum.is_finite() && sum >= 0.0) {
            return Err(FAULT_VALUE);
        }
        let shape = |reader: &mut Reader<'_>| -> Result<Option<f64>, &'static str> {
            let value = reader.f64()?;
            if value.is_nan() {
                Ok(None)
            } else if value.is_finite() {
                Ok(Some(value))
            } else {
                Err(FAULT_VALUE)
            }
        };
        let lower_quartile = shape(reader)?;
        let median = shape(reader)?;
        let upper_quartile = shape(reader)?;
        let skewness = shape(reader)?;
        let kurtosis = shape(reader)?;
        let ordered = |low: Option<f64>, high: Option<f64>| {
            low.zip(high).is_none_or(|(held, next)| held <= next)
        };
        if ![lower_quartile, median, upper_quartile]
            .into_iter()
            .flatten()
            .all(|value| minimum <= value && value <= maximum)
            || !ordered(lower_quartile, median)
            || !ordered(median, upper_quartile)
            || !ordered(lower_quartile, upper_quartile)
        {
            return Err(FAULT_VALUE);
        }
        Ok(Self::measured(
            mean,
            minimum,
            maximum,
            deviation,
            sum,
            grana_object::SampleShape::new(
                lower_quartile,
                median,
                upper_quartile,
                skewness,
                kurtosis,
            ),
        ))
    }
}

impl Decode for MeasureState {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let set = Option::<u64>::decode(reader)?;
        if set == Some(0) {
            return Err(FAULT_VALUE);
        }
        let target = Option::<u64>::decode(reader)?;
        if target == Some(0) || target.zip(set).is_some_and(|(target, set)| target == set) {
            return Err(FAULT_VALUE);
        }
        let group = group(reader.u8()?)?;
        let aggregate = aggregate(reader.u8()?)?;
        let scope = Scope::from_index(reader.u8()?).ok_or(FAULT_TAG)?;
        let filters = Vec::<FilterRange>::decode(reader)?;
        let lasso = match reader.u8()? {
            0 => None,
            1 => Some(LassoPath::decode(reader)?),
            _ => return Err(FAULT_SHAPE),
        };
        let sort = match reader.u8()? {
            0 => None,
            1 => Some((key(reader)?, reader.bool()?)),
            _ => return Err(FAULT_SHAPE),
        };
        let count = reader.count(1)?;
        let mut columns = Vec::with_capacity(count.min(1 << 16));
        for _ in 0..count {
            columns.push((key(reader)?, reader.bool()?));
        }
        let visibility = reader.bool()?;
        let view = MeasureView::from_index(reader.u8()?).ok_or(FAULT_TAG)?;
        let axes = match reader.u8()? {
            0 => None,
            1 => Some([key(reader)?, key(reader)?]),
            _ => return Err(FAULT_SHAPE),
        };
        let plugin = match reader.u8()? {
            0 => None,
            1 => {
                let name = reader.string()?;
                if name.trim().is_empty() {
                    return Err(FAULT_VALUE);
                }
                let digest =
                    grana_plugin_api::Digest::parse(&reader.string()?).ok_or(FAULT_VALUE)?;
                let count = reader.u32()?;
                let mut params = Vec::with_capacity(reserve(count as usize));
                for _ in 0..count {
                    params.push(finite(reader.f32()?)?);
                }
                Some((grana_plugin_api::Pinned::new(name, digest), params))
            }
            _ => return Err(FAULT_SHAPE),
        };
        Ok(Self {
            set,
            target,
            group,
            aggregate,
            scope,
            filters,
            lasso,
            sort,
            columns,
            visibility,
            view,
            axes,
            plugin,
        })
    }
}

impl<T: Decode> Decode for Vec<T> {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let count = reader.count(1)?;
        let mut values = Vec::with_capacity(count.min(1 << 16));
        for _ in 0..count {
            values.push(T::decode(reader)?);
        }
        Ok(values)
    }
}

impl Decode for Registration {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let reference = reader.u32()? as usize;
        let channels = reader.count(1)?;
        if channels > CHANNEL_LIMIT {
            return Err(FAULT_VALUE);
        }
        let mut warps = Vec::with_capacity(channels.min(1 << 10));
        for _ in 0..channels {
            warps.push(Warp::decode(reader)?);
        }
        if warps.is_empty() {
            if reference != 0 {
                return Err(FAULT_VALUE);
            }
            return Ok(Registration::default());
        }
        if reference >= warps.len() || !warps[reference].identity() {
            return Err(FAULT_VALUE);
        }
        Ok(Registration::new(reference, warps))
    }
}

impl Decode for Drifts {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let count = reader.count(1)?;
        if count > CHANNEL_LIMIT {
            return Err(FAULT_VALUE);
        }
        let mut drifts = Drifts::new();
        for _ in 0..count {
            let drift = Drift::decode(reader)?;
            if drift.channel() >= CHANNEL_LIMIT || drifts.get(drift.channel()).is_some() {
                return Err(FAULT_VALUE);
            }
            drifts = drifts.placed(drift);
        }
        Ok(drifts)
    }
}

impl Decode for Drift {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let channel = reader.u32()? as usize;
        let reference = reader.u32()?;
        let frames = reader.count(1)?;
        let mut warps = Vec::with_capacity(frames.min(1 << 16));
        for _ in 0..frames {
            warps.push(Warp::decode(reader)?);
        }
        if warps.is_empty() {
            if reference != 0 {
                return Err(FAULT_VALUE);
            }
            return Ok(Drift::default());
        }
        if reference as usize >= warps.len() || !warps[reference as usize].identity() {
            return Err(FAULT_VALUE);
        }
        if warps.iter().any(|warp| warp.magnitude() > Drift::LIMIT) {
            return Err(FAULT_VALUE);
        }
        Ok(Drift::new(channel, reference, warps))
    }
}

impl Decode for Warp {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        match reader.u8()? {
            0 => {
                let mut offset = [0f32; 3];
                for value in &mut offset {
                    *value = finite(reader.f32()?)?;
                }
                Ok(Self::shift(offset))
            }
            1 => {
                let mut dims = [0u32; 3];
                for value in &mut dims {
                    *value = reader.u32()?;
                }
                if dims.contains(&0) {
                    return Err(FAULT_VALUE);
                }
                let mut origin = [0f32; 3];
                for value in &mut origin {
                    *value = finite(reader.f32()?)?;
                }
                let mut step = [0f32; 3];
                for value in &mut step {
                    *value = finite(reader.f32()?)?;
                    if *value == 0.0 {
                        return Err(FAULT_VALUE);
                    }
                }
                let count = dims[0] as u64 * dims[1] as u64 * dims[2] as u64;
                if count == 0 || count > u64::from(u32::MAX) || reader.count(12)? as u64 != count {
                    return Err(FAULT_VALUE);
                }
                let mut values = Vec::with_capacity(reserve(count as usize));
                for _ in 0..count {
                    let mut value = [0f32; 3];
                    for component in &mut value {
                        *component = finite(reader.f32()?)?;
                    }
                    values.push(value);
                }
                let code = reader.u8()?;
                let interpolation =
                    grana_warp::Interpolation::from_code(code).ok_or(FAULT_VALUE)?;
                Ok(Self::field(
                    Grid::new(dims, origin, step, values).interpolated(interpolation),
                ))
            }
            2 => {
                let mut matrix = [[0f32; 3]; 3];
                for value in matrix.iter_mut().flatten() {
                    *value = finite(reader.f32()?)?;
                }
                let mut offset = [0f32; 3];
                for value in &mut offset {
                    *value = finite(reader.f32()?)?;
                }
                Ok(Self::affine(matrix, offset))
            }
            _ => Err(FAULT_TAG),
        }
    }
}

impl Decode for ColocState {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let state = Self {
            pair: Option::<ColocPair>::decode(reader)?,
            results: Vec::<ColocResult>::decode(reader)?,
            settings: ColocSettings::decode(reader)?,
            revision: grana_scene::Revision::FIRST,
        };
        let mut pairs = HashSet::with_capacity(state.results.len());
        for result in &state.results {
            if !pairs.insert((result.pair().a(), result.pair().b())) {
                return Err(FAULT_SHAPE);
            }
        }
        Ok(state)
    }
}

impl Decode for ColocResult {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        Ok(Self::from_parts(
            ColocThresholds::decode(reader)?,
            ColocSeries::decode(reader)?,
        ))
    }
}

impl Decode for ColocPair {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let a = reader.count(1)?;
        let b = reader.count(1)?;
        if a == b {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(a, b))
    }
}

impl Decode for ColocThresholds {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let a = reader.f64()?;
        let b = reader.f64()?;
        if !a.is_finite() || !b.is_finite() {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(a, b))
    }
}

impl Decode for ColocSettings {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let permutations = reader.u32()?;
        let block = reader.u32()?;
        let precision = reader.u8()?;
        if !(1..=COLOC_PERMUTATIONS_MAX).contains(&permutations)
            || !(1..=COLOC_BLOCK_MAX).contains(&block)
        {
            return Err(FAULT_VALUE);
        }
        let Some(precision) = grana_measure::ColocPrecision::from_index(precision) else {
            return Err(FAULT_VALUE);
        };
        Ok(Self::new(permutations, block).with_precision(precision))
    }
}

impl Decode for ColocSeries {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let pair = ColocPair::decode(reader)?;
        let info = ColocSeriesInfo::decode(reader)?;
        let bins = reader.count(1)?;
        if !(COLOC_BINS_MIN..=COLOC_BINS_MAX).contains(&bins) {
            return Err(FAULT_VALUE);
        }
        let frames = Vec::<ColocFrame>::decode(reader)?;
        let cells = Vec::<Vec<ColocCell>>::decode(reader)?;
        let significance = Option::<ColocSignificance>::decode(reader)?;
        let cost = ColocCost::decode(reader)?;
        if frames.is_empty() || cells.len() != frames.len() {
            return Err(FAULT_SHAPE);
        }
        if frames.iter().any(|frame| frame.bins() != bins) {
            return Err(FAULT_SHAPE);
        }
        let Some(joint) = ColocJoint::checked(bins, cells) else {
            return Err(FAULT_SHAPE);
        };
        if frames.iter().zip(joint.frames()).any(|(frame, cells)| {
            cells.iter().map(|cell| cell.count()).sum::<u64>() != frame.moments().voxels()
        }) {
            return Err(FAULT_SHAPE);
        }
        let voxels = frames
            .iter()
            .map(|frame| frame.moments().voxels())
            .sum::<u64>();
        if voxels == 0 || cost.voxels() != voxels {
            return Err(FAULT_SHAPE);
        }
        if let Some(significance) = significance
            && significance.randomizations() != cost.randomizations()
        {
            return Err(FAULT_SHAPE);
        }
        let ranks = decode_ranks(reader)?;
        let mut ranges = [[0.0f32; 2]; 2];
        for range in &mut ranges {
            range[0] = reader.f32()?;
            range[1] = reader.f32()?;
        }
        if ranges.iter().flatten().any(|v| !v.is_finite()) || ranges.iter().any(|r| r[1] < 0.0) {
            return Err(FAULT_VALUE);
        }
        let pair_count = reader.count(1)?;
        if pair_count != frames.len() {
            return Err(FAULT_SHAPE);
        }
        let mut frame_pairs = Vec::with_capacity(frames.len());
        for frame in &frames {
            let count = reader.count(1)?;
            if count as u64 != frame.raw().voxels() {
                return Err(FAULT_SHAPE);
            }
            let mut pairs = Vec::with_capacity(count);
            for _ in 0..count {
                let a = reader.f32()?;
                let b = reader.f32()?;
                if !a.is_finite() || !b.is_finite() {
                    return Err(FAULT_VALUE);
                }
                pairs.push((a, b));
            }
            frame_pairs.push(pairs);
        }
        Ok(Self::from_parts(ColocSeriesParts {
            pair,
            info,
            bins,
            frames,
            joint,
            frame_pairs,
            ranges,
            significance,
            cost,
            ranks,
        }))
    }
}

impl Decode for ColocSeriesInfo {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let level = reader.count(1)?;
        let stride = reader.u32()?;
        let coverage = reader.f32()?;
        let mask = Option::<u64>::decode(reader)?;
        if stride == 0 || !(coverage.is_finite() && (0.0..=1.0).contains(&coverage)) {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(level, stride, mask, coverage))
    }
}

impl Decode for ColocSignificance {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let p = reader.f64()?;
        let randomizations = reader.u32()?;
        if !p.is_finite()
            || !(0.0..=1.0).contains(&p)
            || !(1..=COLOC_PERMUTATIONS_MAX).contains(&randomizations)
        {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(p, randomizations))
    }
}

impl Decode for ColocCost {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let voxels = reader.u64()?;
        let randomizations = reader.u32()?;
        let blocks = reader.u64()?;
        if voxels == 0 || blocks == 0 || !(1..=COLOC_PERMUTATIONS_MAX).contains(&randomizations) {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(voxels, randomizations, blocks))
    }
}

impl Decode for ColocFrame {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let moments = ColocMoments::decode(reader)?;
        let raw = ColocMoments::decode(reader)?;
        let a_by_b = Vec::<f64>::decode(reader)?;
        let b_by_a = Vec::<f64>::decode(reader)?;
        if a_by_b.is_empty() || a_by_b.len() != b_by_a.len() || a_by_b.len() > COLOC_BINS_MAX {
            return Err(FAULT_SHAPE);
        }
        if a_by_b
            .iter()
            .chain(&b_by_a)
            .any(|value| !value.is_finite() || *value < 0.0)
        {
            return Err(FAULT_VALUE);
        }
        if moments.voxels() != raw.voxels() {
            return Err(FAULT_SHAPE);
        }
        let mut frame = Self::from_parts(moments, raw, a_by_b, b_by_a);
        frame.set_ranks(decode_ranks(reader)?);
        Ok(frame)
    }
}

impl Decode for ColocCell {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let cell = reader.u32()?;
        let count = reader.u64()?;
        if count == 0 {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(cell, count))
    }
}

impl Decode for ColocMoments {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let voxels = reader.u64()?;
        let mut sums = [0.0; 5];
        for value in &mut sums {
            *value = reader.f64()?;
        }
        if sums.iter().any(|value| !value.is_finite() || *value < 0.0) {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(voxels, sums))
    }
}

impl<T: Decode> Decode for Option<T> {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        match reader.bool()? {
            true => Ok(Some(T::decode(reader)?)),
            false => Ok(None),
        }
    }
}

fn decode_seeds(reader: &mut Reader<'_>) -> Result<Seeds, &'static str> {
    match reader.u8()? {
        0 => {
            let frames = reader.count(4)?;
            let mut seeds = Vec::new();
            for _ in 0..frames {
                let count = reader.count(12)?;
                let mut frame = Vec::new();
                for _ in 0..count {
                    let mut position = [0.0f32; 3];
                    for value in &mut position {
                        *value = finite(reader.f32()?)?;
                    }
                    frame.push(position);
                }
                seeds.push(frame);
            }
            Ok(Seeds::Points(seeds))
        }
        1 => {
            let source = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT_VALUE)?;
            Ok(Seeds::Source(source))
        }
        _ => Err(FAULT_TAG),
    }
}

fn group(tag: u8) -> Result<Group, &'static str> {
    Group::ALL
        .into_iter()
        .find(|group| group.index() == tag)
        .ok_or(FAULT_SHAPE)
}

fn aggregate(tag: u8) -> Result<Aggregate, &'static str> {
    Aggregate::ALL
        .into_iter()
        .find(|aggregate| aggregate.index() == tag)
        .ok_or(FAULT_SHAPE)
}

fn decode_mask_filter(reader: &mut Reader<'_>) -> Result<Option<MaskFilter>, &'static str> {
    if !reader.bool()? {
        return Ok(None);
    }
    let target = reader.u64()?;
    let shift = reader.i32()?;
    let field = RelationField::from_index(reader.u8()?).ok_or(FAULT_VALUE)?;
    let minimum = precise(reader)?;
    let maximum = precise(reader)?;
    if !RelationField::CONTINUOUS.contains(&field)
        || !minimum.is_finite()
        || !maximum.is_finite()
        || minimum > maximum
    {
        return Err(FAULT_VALUE);
    }
    let Some(target) = ObjectSetId::from_raw(target) else {
        return Err(FAULT_VALUE);
    };
    Ok(Some(MaskFilter::new(
        target, shift, field, minimum, maximum,
    )))
}

fn key(reader: &mut Reader<'_>) -> Result<String, &'static str> {
    let key = reader.string()?;
    if key.trim().is_empty() {
        return Err(FAULT_VALUE);
    }
    Ok(key)
}

fn finite(value: f32) -> Result<f32, &'static str> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(FAULT_VALUE)
    }
}
fn stable(value: f64) -> Result<f64, &'static str> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(FAULT_VALUE)
    }
}

fn decode_ranks(reader: &mut Reader<'_>) -> Result<ColocRanks, &'static str> {
    let spearman = Option::<f64>::decode(reader)?;
    let icq = Option::<f64>::decode(reader)?;
    if spearman.is_some_and(|value| !value.is_finite() || !(-1.0..=1.0).contains(&value))
        || icq.is_some_and(|value| !value.is_finite() || !(-0.5..=0.5).contains(&value))
    {
        return Err(FAULT_VALUE);
    }
    Ok(ColocRanks::new(spearman, icq))
}

fn precise(reader: &mut Reader<'_>) -> Result<f64, &'static str> {
    stable(reader.f64()?)
}

fn reach(reader: &mut Reader<'_>) -> Result<grana_core::Reach, &'static str> {
    Ok(grana_core::Reach::of([
        non_negative(reader.f32()?)?,
        non_negative(reader.f32()?)?,
        non_negative(reader.f32()?)?,
    ]))
}
fn gamma(value: f32) -> Result<f32, &'static str> {
    if (grana_core::GAMMA_MINIMUM..=grana_core::GAMMA_MAXIMUM).contains(&value) {
        Ok(value)
    } else {
        Err(FAULT_VALUE)
    }
}
fn positive(value: f32) -> Result<f32, &'static str> {
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(FAULT_VALUE)
    }
}

fn non_negative(value: f32) -> Result<f32, &'static str> {
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(FAULT_VALUE)
    }
}

fn unit(value: f32) -> Result<f32, &'static str> {
    if (0.0..=1.0).contains(&value) {
        Ok(value)
    } else {
        Err(FAULT_VALUE)
    }
}

fn degrees(value: f32, limit: f32) -> Result<f32, &'static str> {
    if value.is_finite() && value.abs() <= limit {
        Ok(value)
    } else {
        Err(FAULT_VALUE)
    }
}

fn decode_id(reader: &mut Reader<'_>) -> Result<ObjectId, &'static str> {
    ObjectId::from_raw(reader.u32()?).ok_or(FAULT_VALUE)
}

fn decode_track_id(reader: &mut Reader<'_>) -> Result<TrackId, &'static str> {
    TrackId::from_raw(reader.u32()?).ok_or(FAULT_VALUE)
}

fn decode_track_ids(reader: &mut Reader<'_>) -> Result<TrackIds, &'static str> {
    let count = reader.count(1)?;
    let mut ids = Vec::with_capacity(reserve(count));
    for _ in 0..count {
        ids.push(decode_track_id(reader)?);
    }
    TrackIds::checked(ids).ok_or(FAULT_VALUE)
}

fn decode_ids(reader: &mut Reader<'_>) -> Result<ObjectIds, &'static str> {
    let count = reader.count(1)?;
    let mut ids = Vec::with_capacity(reserve(count));
    for _ in 0..count {
        ids.push(decode_id(reader)?);
    }
    ObjectIds::checked(ids).ok_or(FAULT_VALUE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{Encode, Reader};
    use grana_base::codec::Encoder;

    #[test]
    fn distance_profile_entry_round_trips_through_the_project_codec() {
        let profile = grana_measure::profile::DistanceProfile::new(
            0.25,
            vec!["First".to_string(), "Second".to_string()],
            vec![grana_measure::profile::DistanceBin::new(vec![
                grana_measure::profile::DistanceStat::new(3, 0.4, 0.1),
                grana_measure::profile::DistanceStat::new(3, 0.8, 0.2),
            ])],
            vec![grana_measure::profile::DistanceBin::new(vec![
                grana_measure::profile::DistanceStat::new(2, 0.05, 0.01),
                grana_measure::profile::DistanceStat::EMPTY,
            ])],
        );
        let entry = DistanceProfileEntry::new(ObjectSetId::from_raw(7).unwrap(), profile);
        let mut bytes = Vec::new();
        entry.encode(&mut Encoder::memory(&mut bytes));
        let store = grana_store::SpillStore::memory();
        let cancel = grana_base::sync::Cancel::new();
        let mut source: &[u8] = &bytes;
        let mut progress = |_| {};
        let mut reader = Reader::new(&mut source, bytes.len(), store, &cancel, &mut progress);
        let decoded = DistanceProfileEntry::decode(&mut reader).unwrap();
        assert_eq!(decoded, entry);
    }

    #[test]
    fn classifier_corrections_and_pixel_output_round_trip_through_the_project_codec() {
        use grana_scene::{
            DerivedSpec, PixelClassifierSpec, PixelModel, PixelModelState, PixelOutput,
            PixelStroke, PixelStrokeClass,
        };

        let state = ClassifierState {
            features: vec!["csv_score".to_string()],
            classes: vec!["A".to_string(), "B".to_string()],
            mean: vec![0.0],
            scale: vec![1.0],
            weights: vec![vec![1.0], vec![0.0]],
            bias: vec![0.0, 0.0],
            counts: vec![2, 2],
            accuracy: 1.0,
            corrections: vec![(ObjectId::new(4), 1)],
        };
        let mut bytes = Vec::new();
        state.encode(&mut Encoder::memory(&mut bytes));
        let cancel = grana_base::sync::Cancel::new();
        let mut source: &[u8] = &bytes;
        let mut progress = |_| {};
        let mut reader = Reader::new(
            &mut source,
            bytes.len(),
            grana_store::SpillStore::memory(),
            &cancel,
            &mut progress,
        );
        let decoded = ClassifierState::decode(&mut reader).unwrap();
        assert_eq!(decoded, state);

        let stroke =
            PixelStroke::new(0, PixelStrokeClass::FOREGROUND, 0.5, vec![[0.0, 0.0, 0.0]]).unwrap();
        let correction =
            PixelStroke::corrected(0, PixelStrokeClass::BACKGROUND, 0.5, vec![[1.0, 1.0, 0.0]])
                .unwrap();
        let model = PixelModel::restore(
            1,
            2,
            PixelModelState {
                mean: vec![0.5],
                scale: vec![1.0],
                weights: vec![vec![1.0], vec![0.0]],
                bias: vec![0.0, 0.0],
                counts: vec![2, 2],
                accuracy: 1.0,
            },
        )
        .unwrap();
        let spec = PixelClassifierSpec::new(
            vec![0],
            None,
            vec!["Foreground".to_string(), "Background".to_string()],
            0,
            vec![stroke, correction],
            Some(model),
        )
        .unwrap()
        .with_output(PixelOutput::Uncertainty)
        .unwrap();
        let derived = DerivedSpec::pixel_classified(spec, "classifier", [1.0, 0.0, 0.0]);
        let mut bytes = Vec::new();
        derived.encode(&mut Encoder::memory(&mut bytes));
        let mut source: &[u8] = &bytes;
        let mut reader = Reader::new(
            &mut source,
            bytes.len(),
            grana_store::SpillStore::memory(),
            &cancel,
            &mut progress,
        );
        let decoded = DerivedSpec::decode(&mut reader).unwrap();
        assert_eq!(decoded, derived);
    }

    #[test]
    fn column_coloring_and_tracked_measurements_round_trip() {
        let mut coloring = grana_scene::Coloring::new();
        coloring.set_metric(Some(ColumnKey::new("csv_score")));
        coloring.set_palette(Palette::Magma);
        coloring.set_reversed(true);
        coloring.set_manual(Some((0.0, 4.0)));
        let state = coloring.state();
        let mut bytes = Vec::new();
        state.encode(&mut Encoder::memory(&mut bytes));
        let cancel = grana_base::sync::Cancel::new();
        let mut source: &[u8] = &bytes;
        let mut progress = |_| {};
        let mut reader = Reader::new(
            &mut source,
            bytes.len(),
            grana_store::SpillStore::memory(),
            &cancel,
            &mut progress,
        );
        let decoded = ColorState::<ColumnKey>::decode(&mut reader).unwrap();
        assert_eq!(decoded, state);
        for measurement in [
            Measurement::InstantSpeed,
            Measurement::InstantAcceleration,
            Measurement::StartDisplacement,
            Measurement::TrackAge,
            Measurement::Generation,
            Measurement::RootTrack,
            Measurement::DivisionFrame,
            Measurement::CellCycle,
        ] {
            let mut bytes = Vec::new();
            measurement.encode(&mut Encoder::memory(&mut bytes));
            let mut source: &[u8] = &bytes;
            let mut reader = Reader::new(
                &mut source,
                bytes.len(),
                grana_store::SpillStore::memory(),
                &cancel,
                &mut progress,
            );
            assert_eq!(Measurement::decode(&mut reader).unwrap(), measurement);
        }
    }
}
