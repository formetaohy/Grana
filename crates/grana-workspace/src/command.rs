use grana_display::Shading;
use grana_measure::{Aggregate, Group, Scope};
use grana_object::TrackParams;
use grana_scene::{
    AnnotationId, BooleanOperator, EnhanceKind, MorphologyKind, ObjectKind, ObjectParams,
    ObjectSetId, SegmentParams, Term,
};
use grana_volume::{Clip, Intensity, Projection};

#[derive(Clone)]
pub enum Command {
    SetTime(u32),
    SelectChannel(usize),
    AddObject(ObjectKind),
    RenameObject {
        set: ObjectSetId,
        name: String,
    },
    SetObjectParams {
        set: ObjectSetId,
        params: ObjectParams,
    },
    AddSegment,
    SetSegment {
        set: ObjectSetId,
        params: SegmentParams,
    },
    AddSmoothChannel {
        source: usize,
        sigma: f32,
    },
    AddThresholdChannel {
        source: usize,
        threshold: f32,
    },
    AddMedianChannel {
        source: usize,
        radius: f32,
    },
    AddMorphologyChannel {
        source: usize,
        kind: MorphologyKind,
        radius: f32,
    },
    AddEnhanceChannel {
        source: usize,
        kind: EnhanceKind,
        sigma: f32,
    },
    AddBackgroundChannel {
        source: usize,
        radius: f32,
    },
    AddRatioChannel {
        numerator: usize,
        denominator: usize,
    },
    AddArithmeticChannel {
        terms: Vec<Term>,
        offset: f32,
    },
    AddBooleanChannel {
        operator: BooleanOperator,
        channels: Vec<usize>,
    },
    AddDistanceChannel {
        source: usize,
    },
    AddBleachChannel {
        source: usize,
    },
    RemoveDerivedChannel {
        channel: usize,
    },
    Detect(ObjectSetId),
    Track(ObjectSetId),
    SetTrackParams {
        set: ObjectSetId,
        params: TrackParams,
    },
    SetChannelEnabled {
        channel: usize,
        enabled: bool,
    },
    SetChannelOpacity {
        channel: usize,
        opacity: f32,
    },
    SetChannelTint {
        channel: usize,
        tint: [f32; 3],
    },
    SetChannelProjection {
        channel: usize,
        projection: Projection,
    },
    SetChannelGamma {
        channel: usize,
        gamma: f32,
    },
    SetChannelEqualized {
        channel: usize,
        equalized: bool,
    },
    PercentileWindow(usize),
    SetWindow {
        channel: usize,
        window: Intensity,
    },
    ResetWindow(usize),
    AddPoint {
        at: [f32; 3],
    },
    AddDistance {
        from: [f32; 3],
        to: [f32; 3],
    },
    AddAngle {
        vertex: [f32; 3],
        first: [f32; 3],
        second: [f32; 3],
    },
    AddPolyline {
        points: Vec<[f32; 3]>,
    },
    AddContour {
        points: Vec<[f32; 3]>,
    },
    AddText {
        at: [f32; 3],
        text: String,
    },
    RenameAnnotation {
        id: AnnotationId,
        name: String,
    },
    SetClip(Clip),
    SetExposure(f32),
    SetShading(Shading),
    SetMeasureSet(Option<ObjectSetId>),
    SetMeasureTarget(Option<ObjectSetId>),
    SetMeasureGroup(Group),
    SetMeasureAggregate(Aggregate),
    SetMeasureScope(Scope),
}
