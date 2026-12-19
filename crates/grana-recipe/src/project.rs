use std::path::Path;
use std::time::{Duration, Instant};

use grana_display::{Camera, OutputSize};
use grana_measure::{Aggregate, Group, Scope};
use grana_object::{Threshold, TrackParams};
use grana_scene::{
    AnnotationKind, BooleanOperator, EnhanceKind, MorphologyKind, ObjectKind, ObjectParams,
    ObjectSetId, Scene, SegmentParams, Term,
};
use grana_session::{Command, Kind, Session};
use grana_sync::Cancel;
use grana_volume::Reach;
use serde::Deserialize;

use crate::Error;
use crate::params::{RenderParams, parse_projection};

const SETTLE_LIMIT: Duration = Duration::from_secs(3600);
const POLL: Duration = Duration::from_millis(1);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ChannelRef {
    Index(usize),
    Name(String),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ObjectRef {
    Index(usize),
    Name(String),
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum ObjectKindArg {
    Spots,
    Surfaces,
    Filaments,
    Cells,
    Spines,
}

impl ObjectKindArg {
    fn kind(self) -> ObjectKind {
        match self {
            Self::Spots => ObjectKind::Spots,
            Self::Surfaces => ObjectKind::Surfaces,
            Self::Filaments => ObjectKind::Filaments,
            Self::Cells => ObjectKind::Cells,
            Self::Spines => ObjectKind::Spines,
        }
    }

    fn label(self) -> &'static str {
        self.kind().key()
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum MorphologyArg {
    Dilate,
    Erode,
    Open,
    Close,
    TopHat,
    BlackHat,
}

impl MorphologyArg {
    fn kind(self) -> MorphologyKind {
        match self {
            Self::Dilate => MorphologyKind::Dilate,
            Self::Erode => MorphologyKind::Erode,
            Self::Open => MorphologyKind::Open,
            Self::Close => MorphologyKind::Close,
            Self::TopHat => MorphologyKind::TopHat,
            Self::BlackHat => MorphologyKind::BlackHat,
        }
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum EnhanceArg {
    Gradient,
    Tubeness,
    Dog,
}

impl EnhanceArg {
    fn kind(self) -> EnhanceKind {
        match self {
            Self::Gradient => EnhanceKind::Gradient,
            Self::Tubeness => EnhanceKind::Tubeness,
            Self::Dog => EnhanceKind::Dog,
        }
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum BooleanArg {
    And,
    Or,
}

impl BooleanArg {
    fn operator(self) -> BooleanOperator {
        match self {
            Self::And => BooleanOperator::And,
            Self::Or => BooleanOperator::Or,
        }
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum ThresholdMode {
    Local,
    Absolute,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(untagged)]
enum ReachSpec {
    Uniform(f32),
    Axes([f32; 3]),
}

impl ReachSpec {
    fn reach(self, field: &str) -> Result<Reach, Error> {
        let axes = match self {
            Self::Uniform(value) => [value; 3],
            Self::Axes(axes) => axes,
        };
        if axes.iter().any(|value| !value.is_finite() || *value < 0.0) {
            return Err(Error::detail(format!(
                "`{field}` is a non-negative finite length on every axis"
            )));
        }
        Ok(Reach::of(axes))
    }

    fn positive(self, field: &str) -> Result<Reach, Error> {
        let reach = self.reach(field)?;
        if !reach.positive() {
            return Err(Error::detail(format!(
                "`{field}` is a positive length on every axis"
            )));
        }
        Ok(reach)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TermSpec {
    channel: ChannelRef,
    coefficient: f32,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ParamSpec {
    diameter: Option<ReachSpec>,
    contrast: Option<f32>,
    threshold: Option<f32>,
    threshold_mode: Option<ThresholdMode>,
    grain: Option<ReachSpec>,
    splitting: Option<f32>,
    min_volume: Option<f32>,
    opening: Option<f32>,
    closing: Option<f32>,
    min_sphericity: Option<f32>,
    min_mean_intensity: Option<f32>,
    min_length: Option<f32>,
    min_diameter: Option<f32>,
    max_diameter: Option<f32>,
    reach: Option<f32>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct SegmentSpec {
    foreground: Option<f32>,
    density: Option<f32>,
    min_volume: Option<f32>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct TrackSpec {
    max_step: Option<ReachSpec>,
    max_gap: Option<u32>,
    division: Option<bool>,
    division_range: Option<ReachSpec>,
    merge: Option<bool>,
    merge_range: Option<ReachSpec>,
    merge_overlap: Option<f32>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
enum Step {
    Time {
        frame: u32,
    },
    Channel {
        channel: ChannelRef,
        #[serde(default)]
        enabled: Option<bool>,
        #[serde(default)]
        opacity: Option<f32>,
        #[serde(default)]
        window: Option<[f32; 2]>,
        #[serde(default)]
        percentile: Option<bool>,
        #[serde(default)]
        reset_window: Option<bool>,
        #[serde(default)]
        tint: Option<[f32; 3]>,
        #[serde(default)]
        projection: Option<String>,
        #[serde(default)]
        gamma: Option<f32>,
        #[serde(default)]
        equalized: Option<bool>,
    },
    Smooth {
        source: ChannelRef,
        sigma: f32,
    },
    Threshold {
        source: ChannelRef,
        threshold: f32,
    },
    Median {
        source: ChannelRef,
        radius: f32,
    },
    Morphology {
        source: ChannelRef,
        kind: MorphologyArg,
        radius: f32,
    },
    Enhance {
        source: ChannelRef,
        kind: EnhanceArg,
        sigma: f32,
    },
    Background {
        source: ChannelRef,
        radius: f32,
    },
    Ratio {
        numerator: ChannelRef,
        denominator: ChannelRef,
    },
    Arithmetic {
        terms: Vec<TermSpec>,
        offset: f32,
    },
    Boolean {
        operator: BooleanArg,
        channels: Vec<ChannelRef>,
    },
    Distance {
        source: ChannelRef,
    },
    Bleach {
        source: ChannelRef,
    },
    RemoveChannel {
        channel: ChannelRef,
    },
    Object {
        kind: ObjectKindArg,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        channel: Option<ChannelRef>,
        #[serde(default)]
        params: Option<ParamSpec>,
        #[serde(default)]
        detect: Option<bool>,
    },
    Segment {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        channel: Option<ChannelRef>,
        #[serde(default)]
        params: Option<SegmentSpec>,
        #[serde(default)]
        detect: Option<bool>,
    },
    Track {
        object: ObjectRef,
        #[serde(default)]
        params: Option<TrackSpec>,
    },
    Measure {
        #[serde(default)]
        object: Option<ObjectRef>,
        #[serde(default)]
        target: Option<ObjectRef>,
        #[serde(default)]
        group: Option<String>,
        #[serde(default)]
        aggregate: Option<String>,
        #[serde(default)]
        scope: Option<String>,
    },
    AnnotationPoint {
        at: [f32; 3],
        #[serde(default)]
        frame: Option<u32>,
        #[serde(default)]
        name: Option<String>,
    },
    AnnotationDistance {
        from: [f32; 3],
        to: [f32; 3],
        #[serde(default)]
        frame: Option<u32>,
        #[serde(default)]
        name: Option<String>,
    },
    AnnotationAngle {
        vertex: [f32; 3],
        first: [f32; 3],
        second: [f32; 3],
        #[serde(default)]
        frame: Option<u32>,
        #[serde(default)]
        name: Option<String>,
    },
    AnnotationPolyline {
        points: Vec<[f32; 3]>,
        #[serde(default)]
        frame: Option<u32>,
        #[serde(default)]
        name: Option<String>,
    },
    AnnotationContour {
        points: Vec<[f32; 3]>,
        #[serde(default)]
        frame: Option<u32>,
        #[serde(default)]
        name: Option<String>,
    },
    AnnotationText {
        at: [f32; 3],
        text: String,
        #[serde(default)]
        frame: Option<u32>,
        #[serde(default)]
        name: Option<String>,
    },
    View {
        name: String,
        #[serde(default)]
        params: RenderParams,
    },
}

impl Step {
    fn label(&self) -> &'static str {
        match self {
            Self::Time { .. } => "time",
            Self::Channel { .. } => "channel",
            Self::Smooth { .. } => "smooth",
            Self::Threshold { .. } => "threshold",
            Self::Median { .. } => "median",
            Self::Morphology { .. } => "morphology",
            Self::Enhance { .. } => "enhance",
            Self::Background { .. } => "background",
            Self::Ratio { .. } => "ratio",
            Self::Arithmetic { .. } => "arithmetic",
            Self::Boolean { .. } => "boolean",
            Self::Distance { .. } => "distance",
            Self::Bleach { .. } => "bleach",
            Self::RemoveChannel { .. } => "remove-channel",
            Self::Object { .. } => "object",
            Self::Segment { .. } => "segment",
            Self::Track { .. } => "track",
            Self::Measure { .. } => "measure",
            Self::AnnotationPoint { .. } => "annotation-point",
            Self::AnnotationDistance { .. } => "annotation-distance",
            Self::AnnotationAngle { .. } => "annotation-angle",
            Self::AnnotationPolyline { .. } => "annotation-polyline",
            Self::AnnotationContour { .. } => "annotation-contour",
            Self::AnnotationText { .. } => "annotation-text",
            Self::View { .. } => "view",
        }
    }
}

impl Recipe {
    pub fn read(path: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(path).map_err(|error| {
            Error::detail(format!(
                "failed to read the recipe {}: {error}",
                path.display()
            ))
        })?;
        Self::parse(&text, &path.display().to_string())
    }

    pub fn parse(text: &str, origin: &str) -> Result<Self, Error> {
        toml::from_str(text).map_err(|error| {
            Error::detail(format!("the recipe at {origin} is not valid toml: {error}"))
        })
    }

    pub fn step_count(&self) -> usize {
        self.steps.len()
    }

    pub fn step_label(&self, position: usize) -> Option<&'static str> {
        self.steps.get(position).map(Step::label)
    }

    pub fn apply_step(
        &self,
        session: &mut Session,
        position: usize,
        cancel: &Cancel,
    ) -> Result<(), Error> {
        if session.scene().is_none() {
            return Err(Error::detail(
                "the recipe opens a dataset before it runs".to_string(),
            ));
        }
        let Some(step) = self.steps.get(position) else {
            return Err(Error::detail(format!(
                "the recipe holds no step {}",
                position + 1
            )));
        };
        let index = position + 1;
        if cancel.cancelled() {
            return Err(Error::detail("cancelled"));
        }
        step.apply(session)
            .and_then(|()| settle(session, cancel))
            .map_err(|error| match error {
                Error::Detail(detail) => Error::step(index, detail),
                other => other,
            })?;
        if cancel.cancelled() {
            return Err(Error::detail("cancelled"));
        }
        Ok(())
    }

    pub fn run(
        &self,
        session: &mut Session,
        cancel: &Cancel,
        progress: &mut dyn FnMut(usize, usize, &'static str),
    ) -> Result<(), Error> {
        if session.scene().is_none() {
            return Err(Error::detail(
                "the recipe opens a dataset before it runs".to_string(),
            ));
        }
        let total = self.steps.len();
        for position in 0..total {
            let index = position + 1;
            progress(index, total, self.steps[position].label());
            self.apply_step(session, position, cancel)?;
        }
        Ok(())
    }
}

fn settle(session: &mut Session, cancel: &Cancel) -> Result<(), Error> {
    let started = Instant::now();
    loop {
        if cancel.cancelled() {
            return Err(Error::detail("cancelled"));
        }
        session.poll();
        if let Some(message) = session.message()
            && message.kind() == Kind::Error
        {
            let detail = message.text(grana_i18n::Language::English);
            session.execute(Command::DismissNotice);
            return Err(Error::detail(detail));
        }
        if !session.running() && session.loading().is_none() && !session.transferring() {
            return Ok(());
        }
        if started.elapsed() >= SETTLE_LIMIT {
            return Err(Error::detail(format!(
                "the session did not settle within {} seconds",
                SETTLE_LIMIT.as_secs()
            )));
        }
        std::thread::sleep(POLL);
    }
}

fn resolve_channel(scene: &Scene, reference: &ChannelRef) -> Result<usize, Error> {
    let count = scene.dataset.channels().len();
    match reference {
        ChannelRef::Index(index) => {
            if *index >= count {
                Err(Error::detail(format!(
                    "the channel {index} lies outside the {count} channels"
                )))
            } else {
                Ok(*index)
            }
        }
        ChannelRef::Name(name) => scene
            .dataset
            .channels()
            .iter()
            .position(|channel| channel.name() == name)
            .ok_or_else(|| Error::detail(format!("no channel is named `{name}`"))),
    }
}

fn resolve_object(scene: &Scene, reference: &ObjectRef) -> Result<ObjectSetId, Error> {
    match reference {
        ObjectRef::Index(index) => scene
            .objects
            .iter()
            .nth(*index)
            .map(|set| set.id())
            .ok_or_else(|| {
                Error::detail(format!(
                    "the object set {index} lies outside the {} sets",
                    scene.objects.len()
                ))
            }),
        ObjectRef::Name(name) => {
            let matches = scene
                .objects
                .iter()
                .filter(|set| set.name() == name)
                .map(|set| set.id())
                .collect::<Vec<_>>();
            match matches.as_slice() {
                [only] => Ok(*only),
                [] => Err(Error::detail(format!("no object set is named `{name}`"))),
                _ => Err(Error::detail(format!(
                    "several object sets are named `{name}`"
                ))),
            }
        }
    }
}

fn require_scene(session: &Session) -> Result<&Scene, Error> {
    session
        .scene()
        .ok_or_else(|| Error::detail("the session holds no scene".to_string()))
}

fn reject<T>(value: &Option<T>, kind: &str, field: &str) -> Result<(), Error> {
    if value.is_some() {
        Err(Error::detail(format!(
            "`{field}` does not apply to {kind} objects"
        )))
    } else {
        Ok(())
    }
}

fn finite_point(point: [f32; 3], subject: &str) -> Result<(), Error> {
    if point.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(Error::detail(format!("the {subject} names a finite point")))
    }
}

fn set_value(
    params: &mut ObjectParams,
    index: usize,
    value: f32,
    field: &str,
    kind: &str,
) -> Result<(), Error> {
    if params.set_value(index, value) {
        Ok(())
    } else {
        Err(Error::detail(format!(
            "`{field}` holds a value outside the {kind} domain"
        )))
    }
}

fn set_reach(
    params: &mut ObjectParams,
    start: usize,
    reach: Reach,
    field: &str,
    kind: &str,
) -> Result<(), Error> {
    for (axis, value) in reach.axes().into_iter().enumerate() {
        set_value(params, start + axis, value, field, kind)?;
    }
    Ok(())
}

fn apply_threshold(
    params: &mut ObjectParams,
    threshold: Option<f32>,
    mode: Option<ThresholdMode>,
    kind: &str,
) -> Result<(), Error> {
    match (threshold, mode) {
        (None, None) => Ok(()),
        (None, Some(_)) => Err(Error::detail(
            "`threshold_mode` requires `threshold`".to_string(),
        )),
        (Some(value), mode) => {
            let threshold = match mode.unwrap_or(ThresholdMode::Local) {
                ThresholdMode::Local => {
                    if !(value.is_finite() && (0.0..=1.0).contains(&value)) {
                        return Err(Error::detail(
                            "a local threshold lies inside the unit interval".to_string(),
                        ));
                    }
                    Threshold::local(value)
                }
                ThresholdMode::Absolute => {
                    if !value.is_finite() {
                        return Err(Error::detail("an absolute threshold is finite".to_string()));
                    }
                    Threshold::absolute(value)
                }
            };
            if params.set_threshold(threshold) {
                Ok(())
            } else {
                Err(Error::detail(format!(
                    "`threshold` does not apply to {kind} objects"
                )))
            }
        }
    }
}

fn apply_object_params(
    kind: ObjectKindArg,
    params: &mut ObjectParams,
    spec: &ParamSpec,
) -> Result<(), Error> {
    let label = kind.label();
    match kind.kind() {
        ObjectKind::Spots => {
            reject(&spec.threshold, label, "threshold")?;
            reject(&spec.threshold_mode, label, "threshold_mode")?;
            reject(&spec.grain, label, "grain")?;
            reject(&spec.splitting, label, "splitting")?;
            reject(&spec.min_volume, label, "min_volume")?;
            reject(&spec.opening, label, "opening")?;
            reject(&spec.closing, label, "closing")?;
            reject(&spec.min_sphericity, label, "min_sphericity")?;
            reject(&spec.min_mean_intensity, label, "min_mean_intensity")?;
            reject(&spec.min_length, label, "min_length")?;
            reject(&spec.min_diameter, label, "min_diameter")?;
            reject(&spec.max_diameter, label, "max_diameter")?;
            reject(&spec.reach, label, "reach")?;
            if let Some(diameter) = spec.diameter {
                let reach = diameter.positive("diameter")?;
                set_reach(params, 0, reach, "diameter", label)?;
            }
            if let Some(contrast) = spec.contrast {
                if !(contrast.is_finite() && contrast >= 0.0) {
                    return Err(Error::detail(
                        "a spot contrast is a non-negative finite number".to_string(),
                    ));
                }
                set_value(params, 3, contrast, "contrast", label)?;
            }
        }
        ObjectKind::Surfaces => {
            reject(&spec.diameter, label, "diameter")?;
            reject(&spec.contrast, label, "contrast")?;
            reject(&spec.min_length, label, "min_length")?;
            reject(&spec.min_diameter, label, "min_diameter")?;
            reject(&spec.max_diameter, label, "max_diameter")?;
            reject(&spec.reach, label, "reach")?;
            apply_threshold(params, spec.threshold, spec.threshold_mode, label)?;
            if let Some(grain) = spec.grain {
                let reach = grain.reach("grain")?;
                set_reach(params, 1, reach, "grain", label)?;
            }
            if let Some(splitting) = spec.splitting {
                if !(splitting.is_finite() && (0.0..=1.0).contains(&splitting)) {
                    return Err(Error::detail(
                        "`splitting` lies inside the unit interval".to_string(),
                    ));
                }
                set_value(params, 4, splitting, "splitting", label)?;
            }
            if let Some(min_volume) = spec.min_volume {
                if !(min_volume.is_finite() && min_volume >= 0.0) {
                    return Err(Error::detail(
                        "`min_volume` is a non-negative finite volume".to_string(),
                    ));
                }
                set_value(params, 5, min_volume, "min_volume", label)?;
            }
            if let Some(opening) = spec.opening {
                if !(opening.is_finite() && opening >= 0.0) {
                    return Err(Error::detail(
                        "`opening` is a non-negative finite length".to_string(),
                    ));
                }
                set_value(params, 6, opening, "opening", label)?;
            }
            if let Some(closing) = spec.closing {
                if !(closing.is_finite() && closing >= 0.0) {
                    return Err(Error::detail(
                        "`closing` is a non-negative finite length".to_string(),
                    ));
                }
                set_value(params, 7, closing, "closing", label)?;
            }
            if let Some(sphericity) = spec.min_sphericity {
                if !(sphericity.is_finite() && (0.0..=1.0).contains(&sphericity)) {
                    return Err(Error::detail(
                        "`min_sphericity` lies inside the unit interval".to_string(),
                    ));
                }
                set_value(params, 8, sphericity, "min_sphericity", label)?;
            }
            if let Some(intensity) = spec.min_mean_intensity {
                if !(intensity.is_finite() && (0.0..=1.0).contains(&intensity)) {
                    return Err(Error::detail(
                        "`min_mean_intensity` lies inside the unit interval".to_string(),
                    ));
                }
                set_value(params, 9, intensity, "min_mean_intensity", label)?;
            }
        }
        ObjectKind::Filaments => {
            reject(&spec.diameter, label, "diameter")?;
            reject(&spec.contrast, label, "contrast")?;
            reject(&spec.grain, label, "grain")?;
            reject(&spec.splitting, label, "splitting")?;
            reject(&spec.min_volume, label, "min_volume")?;
            reject(&spec.opening, label, "opening")?;
            reject(&spec.closing, label, "closing")?;
            reject(&spec.min_sphericity, label, "min_sphericity")?;
            reject(&spec.min_mean_intensity, label, "min_mean_intensity")?;
            reject(&spec.reach, label, "reach")?;
            apply_threshold(params, spec.threshold, spec.threshold_mode, label)?;
            if let Some(min_length) = spec.min_length {
                if !(min_length.is_finite() && min_length > 0.0) {
                    return Err(Error::detail(
                        "`min_length` is a positive finite length".to_string(),
                    ));
                }
                set_value(params, 1, min_length, "min_length", label)?;
            }
            let min_diameter = spec.min_diameter.unwrap_or(0.0);
            let max_diameter = spec.max_diameter.unwrap_or(f32::INFINITY);
            if !min_diameter.is_finite() || min_diameter < 0.0 {
                return Err(Error::detail(
                    "`min_diameter` is a non-negative finite length".to_string(),
                ));
            }
            if !max_diameter.is_finite() || max_diameter < min_diameter {
                return Err(Error::detail(
                    "`max_diameter` is a finite length at least `min_diameter`".to_string(),
                ));
            }
            if let Some(min_diameter) = spec.min_diameter {
                set_value(params, 2, min_diameter, "min_diameter", label)?;
            }
            if let Some(max_diameter) = spec.max_diameter {
                set_value(params, 3, max_diameter, "max_diameter", label)?;
            }
        }
        ObjectKind::Cells => {
            reject(&spec.diameter, label, "diameter")?;
            reject(&spec.contrast, label, "contrast")?;
            reject(&spec.threshold, label, "threshold")?;
            reject(&spec.threshold_mode, label, "threshold_mode")?;
            reject(&spec.splitting, label, "splitting")?;
            reject(&spec.min_volume, label, "min_volume")?;
            reject(&spec.opening, label, "opening")?;
            reject(&spec.closing, label, "closing")?;
            reject(&spec.min_sphericity, label, "min_sphericity")?;
            reject(&spec.min_mean_intensity, label, "min_mean_intensity")?;
            reject(&spec.min_length, label, "min_length")?;
            reject(&spec.min_diameter, label, "min_diameter")?;
            reject(&spec.max_diameter, label, "max_diameter")?;
            if let Some(reach) = spec.reach {
                if !(reach.is_finite() && reach > 0.0) {
                    return Err(Error::detail(
                        "`reach` is a positive finite multiple".to_string(),
                    ));
                }
                set_value(params, 0, reach, "reach", label)?;
            }
            if let Some(grain) = spec.grain {
                let reach = grain.reach("grain")?;
                set_reach(params, 1, reach, "grain", label)?;
            }
        }
        ObjectKind::Spines => {
            reject(&spec.diameter, label, "diameter")?;
            reject(&spec.contrast, label, "contrast")?;
            reject(&spec.threshold, label, "threshold")?;
            reject(&spec.threshold_mode, label, "threshold_mode")?;
            reject(&spec.grain, label, "grain")?;
            reject(&spec.splitting, label, "splitting")?;
            reject(&spec.min_volume, label, "min_volume")?;
            reject(&spec.opening, label, "opening")?;
            reject(&spec.closing, label, "closing")?;
            reject(&spec.min_sphericity, label, "min_sphericity")?;
            reject(&spec.min_mean_intensity, label, "min_mean_intensity")?;
            reject(&spec.min_length, label, "min_length")?;
            reject(&spec.min_diameter, label, "min_diameter")?;
            reject(&spec.max_diameter, label, "max_diameter")?;
            reject(&spec.reach, label, "reach")?;
        }
    }
    Ok(())
}

fn apply_track_params(current: TrackParams, spec: &TrackSpec) -> Result<TrackParams, Error> {
    let mut params = current;
    if let Some(step) = spec.max_step {
        params = params.with_max_step(step.positive("max_step")?);
    }
    if let Some(gap) = spec.max_gap {
        params = params.with_max_gap(gap);
    }
    let mut events = params.events();
    if let Some(division) = spec.division {
        events = events.with_division(division);
    }
    if let Some(range) = spec.division_range {
        events = events.with_division_range(range.positive("division_range")?);
    }
    if let Some(merge) = spec.merge {
        events = events.with_merge(merge);
    }
    if let Some(range) = spec.merge_range {
        events = events.with_merge_range(range.positive("merge_range")?);
    }
    if let Some(overlap) = spec.merge_overlap {
        if !(overlap.is_finite() && (0.0..=1.0).contains(&overlap)) {
            return Err(Error::detail(
                "`merge_overlap` lies inside the unit interval".to_string(),
            ));
        }
        events = events.with_merge_overlap(overlap);
    }
    Ok(params.with_events(events))
}

fn parse_group(text: &str) -> Result<Group, Error> {
    match text.trim().to_ascii_lowercase().as_str() {
        "object" | "objects" => Ok(Group::Object),
        "track" | "tracks" => Ok(Group::Track),
        "timepoint" | "timepoints" => Ok(Group::Timepoint),
        "molecule" | "molecules" => Ok(Group::Molecule),
        other => Err(Error::detail(format!(
            "`{other}` names no measurement group; use objects, tracks, timepoints or molecules"
        ))),
    }
}

fn parse_aggregate(text: &str) -> Result<Aggregate, Error> {
    Aggregate::parse(text.trim().to_ascii_lowercase().as_str()).ok_or_else(|| {
        Error::detail(format!(
            "`{text}` names no aggregate; use mean, sum, min, max, std, mad, median or p05..p95"
        ))
    })
}

fn parse_scope(text: &str) -> Result<Scope, Error> {
    Scope::parse(text.trim().to_ascii_lowercase().as_str())
        .ok_or_else(|| Error::detail(format!("`{text}` names no scope; use all or current")))
}

fn add_annotation(
    session: &mut Session,
    frame: Option<u32>,
    name: Option<String>,
    command: Command,
) -> Result<(), Error> {
    if let Some(frame) = frame {
        let frames = require_scene(session)?.frame_count();
        if frame >= frames {
            return Err(Error::detail(format!(
                "the frame {frame} lies outside the dataset's {frames} frames"
            )));
        }
        session.execute(Command::SetTime(frame));
    }
    let before = require_scene(session)?.annotations.len();
    session.execute(command);
    let id = {
        let scene = require_scene(session)?;
        if scene.annotations.len() != before + 1 {
            return Err(Error::detail(
                "the annotation was not added to the scene".to_string(),
            ));
        }
        scene
            .annotations
            .id_at(before)
            .ok_or_else(|| Error::detail("the annotation holds no id".to_string()))?
    };
    if let Some(name) = name {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::detail("an annotation name is non-empty".to_string()));
        }
        session.execute(Command::RenameAnnotation {
            id,
            name: name.to_string(),
        });
    }
    Ok(())
}

fn validate_name(name: &Option<String>) -> Result<(), Error> {
    if let Some(name) = name
        && name.trim().is_empty()
    {
        return Err(Error::detail("a name is non-empty".to_string()));
    }
    Ok(())
}

impl Step {
    fn apply(&self, session: &mut Session) -> Result<(), Error> {
        match self {
            Self::Time { frame } => {
                let frames = require_scene(session)?.frame_count();
                if *frame >= frames {
                    return Err(Error::detail(format!(
                        "the frame {frame} lies outside the dataset's {frames} frames"
                    )));
                }
                session.execute(Command::SetTime(*frame));
            }
            Self::Channel {
                channel,
                enabled,
                opacity,
                window,
                percentile,
                reset_window,
                tint,
                projection,
                gamma,
                equalized,
            } => {
                let index = resolve_channel(require_scene(session)?, channel)?;
                let choices = usize::from(window.is_some())
                    + usize::from(percentile == &Some(true))
                    + usize::from(reset_window == &Some(true));
                if choices > 1 {
                    return Err(Error::detail(
                        "a channel sets at most one of `window`, `percentile` and `reset_window`"
                            .to_string(),
                    ));
                }
                let indexed = require_scene(session)?.dataset.channels()[index].indexed();
                if let Some(enabled) = enabled {
                    session.execute(Command::SetChannelEnabled {
                        channel: index,
                        enabled: *enabled,
                    });
                }
                if let Some(opacity) = opacity {
                    if !(opacity.is_finite() && (0.0..=1.0).contains(opacity)) {
                        return Err(Error::detail(
                            "an opacity lies inside the unit interval".to_string(),
                        ));
                    }
                    session.execute(Command::SetChannelOpacity {
                        channel: index,
                        opacity: *opacity,
                    });
                }
                if let Some(window) = window {
                    if !(window[0].is_finite() && window[1].is_finite() && window[0] <= window[1]) {
                        return Err(Error::detail(
                            "a window holds finite ordered bounds".to_string(),
                        ));
                    }
                    if indexed {
                        return Err(Error::detail(
                            "an indexed channel follows the window of its source palette"
                                .to_string(),
                        ));
                    }
                    session.execute(Command::SetWindow {
                        channel: index,
                        window: grana_volume::Intensity::new(window[0], window[1]),
                    });
                }
                if percentile == &Some(true) {
                    if indexed {
                        return Err(Error::detail(
                            "an indexed channel carries no histogram to equalize".to_string(),
                        ));
                    }
                    session.execute(Command::PercentileWindow(index));
                }
                if reset_window == &Some(true) {
                    session.execute(Command::ResetWindow(index));
                }
                if let Some(tint) = tint {
                    if !tint
                        .iter()
                        .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
                    {
                        return Err(Error::detail(
                            "a tint is an srgb triple inside the unit interval".to_string(),
                        ));
                    }
                    if indexed {
                        return Err(Error::detail(
                            "an indexed channel follows the tint of its source palette".to_string(),
                        ));
                    }
                    session.execute(Command::SetChannelTint {
                        channel: index,
                        tint: *tint,
                    });
                }
                if let Some(projection) = projection.as_deref() {
                    let projection = parse_projection(projection).ok_or_else(|| {
                        Error::detail(format!(
                            "`{projection}` names no projection; use maximum, blend or shading"
                        ))
                    })?;
                    session.execute(Command::SetChannelProjection {
                        channel: index,
                        projection,
                    });
                }
                if let Some(gamma) = gamma {
                    if !(gamma.is_finite()
                        && (grana_volume::GAMMA_MINIMUM..=grana_volume::GAMMA_MAXIMUM)
                            .contains(gamma))
                    {
                        return Err(Error::detail(format!(
                            "a gamma lies between {} and {}",
                            grana_volume::GAMMA_MINIMUM,
                            grana_volume::GAMMA_MAXIMUM
                        )));
                    }
                    if indexed && *gamma != 1.0 {
                        return Err(Error::detail(
                            "an indexed channel carries no gamma curve".to_string(),
                        ));
                    }
                    if !indexed {
                        session.execute(Command::SetChannelGamma {
                            channel: index,
                            gamma: *gamma,
                        });
                    }
                }
                if let Some(equalized) = equalized {
                    if *equalized {
                        if indexed {
                            return Err(Error::detail(
                                "an indexed channel carries no equalization".to_string(),
                            ));
                        }
                        if require_scene(session)?.channel(index).histogram().is_none() {
                            return Err(Error::detail(
                                "the channel holds no histogram to equalize".to_string(),
                            ));
                        }
                    }
                    session.execute(Command::SetChannelEqualized {
                        channel: index,
                        equalized: *equalized,
                    });
                }
            }
            Self::Smooth { source, sigma } => {
                if !(sigma.is_finite() && *sigma > 0.0) {
                    return Err(Error::detail(
                        "a smoothing sigma is a positive finite length".to_string(),
                    ));
                }
                let source = resolve_channel(require_scene(session)?, source)?;
                session.execute(Command::AddSmoothChannel {
                    source,
                    sigma: *sigma,
                });
            }
            Self::Threshold { source, threshold } => {
                if !threshold.is_finite() {
                    return Err(Error::detail("a threshold is finite".to_string()));
                }
                let source = resolve_channel(require_scene(session)?, source)?;
                session.execute(Command::AddThresholdChannel {
                    source,
                    threshold: *threshold,
                });
            }
            Self::Median { source, radius } => {
                if !(radius.is_finite() && *radius > 0.0) {
                    return Err(Error::detail(
                        "a median radius is a positive finite length".to_string(),
                    ));
                }
                let source = resolve_channel(require_scene(session)?, source)?;
                session.execute(Command::AddMedianChannel {
                    source,
                    radius: *radius,
                });
            }
            Self::Morphology {
                source,
                kind,
                radius,
            } => {
                if !(radius.is_finite() && *radius > 0.0) {
                    return Err(Error::detail(
                        "a morphology radius is a positive finite length".to_string(),
                    ));
                }
                let source = resolve_channel(require_scene(session)?, source)?;
                session.execute(Command::AddMorphologyChannel {
                    source,
                    kind: kind.kind(),
                    radius: *radius,
                });
            }
            Self::Enhance {
                source,
                kind,
                sigma,
            } => {
                if !(sigma.is_finite() && *sigma > 0.0) {
                    return Err(Error::detail(
                        "an enhancement sigma is a positive finite length".to_string(),
                    ));
                }
                let source = resolve_channel(require_scene(session)?, source)?;
                session.execute(Command::AddEnhanceChannel {
                    source,
                    kind: kind.kind(),
                    sigma: *sigma,
                });
            }
            Self::Background { source, radius } => {
                if !(radius.is_finite() && *radius > 0.0) {
                    return Err(Error::detail(
                        "a background radius is a positive finite length".to_string(),
                    ));
                }
                let source = resolve_channel(require_scene(session)?, source)?;
                session.execute(Command::AddBackgroundChannel {
                    source,
                    radius: *radius,
                });
            }
            Self::Ratio {
                numerator,
                denominator,
            } => {
                let scene = require_scene(session)?;
                let numerator = resolve_channel(scene, numerator)?;
                let denominator = resolve_channel(scene, denominator)?;
                if numerator == denominator {
                    return Err(Error::detail(
                        "a ratio divides two distinct channels".to_string(),
                    ));
                }
                session.execute(Command::AddRatioChannel {
                    numerator,
                    denominator,
                });
            }
            Self::Arithmetic { terms, offset } => {
                if terms.is_empty() {
                    return Err(Error::detail(
                        "an arithmetic channel sums at least one term".to_string(),
                    ));
                }
                if !offset.is_finite() {
                    return Err(Error::detail("an arithmetic offset is finite".to_string()));
                }
                let scene = require_scene(session)?;
                let mut resolved = Vec::with_capacity(terms.len());
                for term in terms {
                    if !term.coefficient.is_finite() {
                        return Err(Error::detail(
                            "an arithmetic coefficient is finite".to_string(),
                        ));
                    }
                    let channel = resolve_channel(scene, &term.channel)?;
                    resolved.push(Term::new(channel, term.coefficient));
                }
                session.execute(Command::AddArithmeticChannel {
                    terms: resolved,
                    offset: *offset,
                });
            }
            Self::Boolean { operator, channels } => {
                if channels.len() < 2 {
                    return Err(Error::detail(
                        "a boolean channel combines at least two presence channels".to_string(),
                    ));
                }
                let scene = require_scene(session)?;
                let resolved = channels
                    .iter()
                    .map(|channel| resolve_channel(scene, channel))
                    .collect::<Result<Vec<_>, Error>>()?;
                session.execute(Command::AddBooleanChannel {
                    operator: operator.operator(),
                    channels: resolved,
                });
            }
            Self::Distance { source } => {
                let source = resolve_channel(require_scene(session)?, source)?;
                session.execute(Command::AddDistanceChannel { source });
            }
            Self::Bleach { source } => {
                let source = resolve_channel(require_scene(session)?, source)?;
                session.execute(Command::AddBleachChannel { source });
            }
            Self::RemoveChannel { channel } => {
                let channel = resolve_channel(require_scene(session)?, channel)?;
                session.execute(Command::RemoveDerivedChannel { channel });
            }
            Self::Object {
                kind,
                name,
                channel,
                params,
                detect,
            } => {
                validate_name(name)?;
                if let Some(channel) = channel {
                    let index = resolve_channel(require_scene(session)?, channel)?;
                    session.execute(Command::SelectChannel(index));
                }
                let before = require_scene(session)?
                    .objects
                    .iter()
                    .map(|set| set.id())
                    .collect::<Vec<_>>();
                session.execute(Command::AddObject(kind.kind()));
                let set = require_scene(session)?
                    .objects
                    .iter()
                    .map(|set| set.id())
                    .find(|id| !before.contains(id))
                    .ok_or_else(|| {
                        Error::detail("the object set was not added to the scene".to_string())
                    })?;
                if let Some(name) = name {
                    session.execute(Command::RenameObject {
                        set,
                        name: name.trim().to_string(),
                    });
                }
                if let Some(spec) = params {
                    let spacing = require_scene(session)?.dataset.spacing();
                    let mut object_params = kind.kind().default_params(spacing);
                    apply_object_params(*kind, &mut object_params, spec)?;
                    session.execute(Command::SetObjectParams {
                        set,
                        params: object_params,
                    });
                }
                if detect.unwrap_or(true) {
                    session.execute(Command::Detect(set));
                }
            }
            Self::Segment {
                name,
                channel,
                params,
                detect,
            } => {
                validate_name(name)?;
                if let Some(channel) = channel {
                    let index = resolve_channel(require_scene(session)?, channel)?;
                    session.execute(Command::SelectChannel(index));
                }
                let before = require_scene(session)?
                    .objects
                    .iter()
                    .map(|set| set.id())
                    .collect::<Vec<_>>();
                session.execute(Command::AddSegment);
                let set = require_scene(session)?
                    .objects
                    .iter()
                    .map(|set| set.id())
                    .find(|id| !before.contains(id))
                    .ok_or_else(|| {
                        Error::detail("the segment set was not added to the scene".to_string())
                    })?;
                if let Some(name) = name {
                    session.execute(Command::RenameObject {
                        set,
                        name: name.trim().to_string(),
                    });
                }
                let depth = require_scene(session)?.dataset.extent().z();
                let defaults = SegmentParams::new(depth);
                let spec = params.as_ref();
                let foreground = spec
                    .and_then(|spec| spec.foreground)
                    .unwrap_or_else(|| defaults.foreground_threshold());
                let density = spec
                    .and_then(|spec| spec.density)
                    .unwrap_or_else(|| defaults.density_threshold());
                let min_volume = spec
                    .and_then(|spec| spec.min_volume)
                    .unwrap_or_else(|| defaults.minimum_volume());
                let segment = SegmentParams::checked(foreground, density, min_volume).ok_or_else(
                    || {
                        Error::detail(
                            "segment parameters hold foreground and density inside 0..=1 and a positive minimum volume"
                                .to_string(),
                        )
                    },
                )?;
                if params.is_some() {
                    session.execute(Command::SetSegment {
                        set,
                        params: segment,
                    });
                }
                if detect.unwrap_or(true) {
                    session.execute(Command::Detect(set));
                }
            }
            Self::Track { object, params } => {
                let set = resolve_object(require_scene(session)?, object)?;
                if let Some(spec) = params {
                    let current = require_scene(session)?
                        .objects
                        .get(set)
                        .map(|object| object.track_style().params())
                        .ok_or_else(|| {
                            Error::detail("the tracked object set is missing".to_string())
                        })?;
                    let params = apply_track_params(current, spec)?;
                    session.execute(Command::SetTrackParams { set, params });
                }
                session.execute(Command::Track(set));
            }
            Self::Measure {
                object,
                target,
                group,
                aggregate,
                scope,
            } => {
                let group = group.as_deref().map(parse_group).transpose()?;
                let aggregate = aggregate.as_deref().map(parse_aggregate).transpose()?;
                let scope = scope.as_deref().map(parse_scope).transpose()?;
                let scene = require_scene(session)?;
                let set = object
                    .as_ref()
                    .map(|object| resolve_object(scene, object))
                    .transpose()?;
                let target = target
                    .as_ref()
                    .map(|target| resolve_object(scene, target))
                    .transpose()?;
                if let (Some(set), Some(target)) = (set, target)
                    && set == target
                {
                    return Err(Error::detail(
                        "a measure target names another object set".to_string(),
                    ));
                }
                session.execute(Command::SetMeasureSet(set));
                if target.is_some() || set.is_some() {
                    session.execute(Command::SetMeasureTarget(target));
                }
                if let Some(group) = group {
                    session.execute(Command::SetMeasureGroup(group));
                }
                if let Some(aggregate) = aggregate {
                    session.execute(Command::SetMeasureAggregate(aggregate));
                }
                if let Some(scope) = scope {
                    session.execute(Command::SetMeasureScope(scope));
                }
            }
            Self::AnnotationPoint { at, frame, name } => {
                validate_name(name)?;
                finite_point(*at, "annotation point")?;
                add_annotation(session, *frame, name.clone(), Command::AddPoint { at: *at })?;
            }
            Self::AnnotationDistance {
                from,
                to,
                frame,
                name,
            } => {
                validate_name(name)?;
                finite_point(*from, "annotation distance")?;
                finite_point(*to, "annotation distance")?;
                if from == to {
                    return Err(Error::detail(
                        "an annotation distance spans two distinct points".to_string(),
                    ));
                }
                add_annotation(
                    session,
                    *frame,
                    name.clone(),
                    Command::AddDistance {
                        from: *from,
                        to: *to,
                    },
                )?;
            }
            Self::AnnotationAngle {
                vertex,
                first,
                second,
                frame,
                name,
            } => {
                validate_name(name)?;
                finite_point(*vertex, "annotation angle")?;
                finite_point(*first, "annotation angle")?;
                finite_point(*second, "annotation angle")?;
                if vertex == first || vertex == second {
                    return Err(Error::detail(
                        "an annotation angle spans two arms from its vertex".to_string(),
                    ));
                }
                add_annotation(
                    session,
                    *frame,
                    name.clone(),
                    Command::AddAngle {
                        vertex: *vertex,
                        first: *first,
                        second: *second,
                    },
                )?;
            }
            Self::AnnotationPolyline {
                points,
                frame,
                name,
            } => {
                validate_name(name)?;
                if AnnotationKind::try_polyline(points.clone()).is_none() {
                    return Err(Error::detail(
                        "an annotation polyline names at least two distinct finite points"
                            .to_string(),
                    ));
                }
                add_annotation(
                    session,
                    *frame,
                    name.clone(),
                    Command::AddPolyline {
                        points: points.clone(),
                    },
                )?;
            }
            Self::AnnotationContour {
                points,
                frame,
                name,
            } => {
                validate_name(name)?;
                if AnnotationKind::try_contour(points.clone()).is_none() {
                    return Err(Error::detail(
                        "an annotation contour encloses an area with distinct finite corners"
                            .to_string(),
                    ));
                }
                add_annotation(
                    session,
                    *frame,
                    name.clone(),
                    Command::AddContour {
                        points: points.clone(),
                    },
                )?;
            }
            Self::AnnotationText {
                at,
                text,
                frame,
                name,
            } => {
                validate_name(name)?;
                finite_point(*at, "annotation text")?;
                if text.trim().is_empty() {
                    return Err(Error::detail("an annotation text is non-empty".to_string()));
                }
                add_annotation(
                    session,
                    *frame,
                    name.clone(),
                    Command::AddText {
                        at: *at,
                        text: text.clone(),
                    },
                )?;
            }
            Self::View { name, params } => {
                if name.trim().is_empty() {
                    return Err(Error::detail(
                        "a named view carries a non-empty name".to_string(),
                    ));
                }
                let mut camera = Camera::new(35.0);
                let aspect = OutputSize::ASPECT[0] as f32 / OutputSize::ASPECT[1] as f32;
                let world = require_scene(session)?.dataset.world_size();
                camera.fit(world, aspect);
                params.apply_scene(session)?;
                params.apply_camera(session, &mut camera, aspect)?;
                let mut export = session.export();
                if let Some(width) = params.width {
                    if !(OutputSize::MIN..=OutputSize::MAX).contains(&width) {
                        return Err(Error::detail(format!(
                            "a view width lies between {} and {} pixels",
                            OutputSize::MIN,
                            OutputSize::MAX
                        )));
                    }
                    export.image = width;
                    export.movie = width;
                }
                if let Some(transparent) = params.transparent {
                    export.transparent = transparent;
                }
                let view = grana_project::ViewState {
                    camera: camera.state(),
                    timeline: session.timeline().clone(),
                    export,
                };
                session
                    .store_named_view(name, view)
                    .map_err(|fault| Error::detail(fault.to_string()))?;
            }
        }
        Ok(())
    }
}
