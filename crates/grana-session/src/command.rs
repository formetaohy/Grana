use std::path::PathBuf;

use grana_display::{Coloring, Material, Shading};
use grana_measure::{
    Aggregate, ColocPair, ColocSettings, ColocThresholds, Filter, Group, Grouping, Lasso,
    MeasureView, PlotAxis, Scope,
};
use grana_mesh::Format as MeshFormat;
use grana_object::{
    FilamentEdit, MaskMode, MaskTool, ObjectAnchor, ObjectId, SpineEdit, SpotEdit, TrackId,
    TrackParams,
};
use grana_optics::Psf;

use grana_scene::{
    AnnotationId, BooleanOperator, ColumnKey, MaskFilter, MorphAxis, MorphProfileId, ObjectKind,
    ObjectParams, ObjectSetId, Retention, SegmentParams, Selection, Term,
};
use grana_volume::{Clip, Intensity, Projection, Region, Spacing, TransferFunction};

pub(crate) use grana_project::Export;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshScope {
    Selected(ObjectSetId),
    Every,
}

#[derive(Clone)]
pub enum Command {
    DismissNotice,
    OpenAny,
    OpenDataset,
    OpenImage,
    OpenTiles,
    OpenPath(PathBuf),
    OpenRemote(String),
    OpenRecent(usize),
    RecoverAnalysis,
    DiscardAnalysis,
    OpenProject,
    OpenPackage,
    SaveProject,
    SaveProjectAs,
    SaveSnapshot,
    SaveFigure,
    SetFigure(grana_board::Figure),
    SaveFigurePlate(grana_board::Format),
    SaveLineage,
    SaveChart,
    SaveComparison,
    SetTime(u32),
    SelectSeries(usize),
    SelectField(usize),
    Select(Option<Selection>),
    ToggleSelect(Selection),
    RenameObject {
        set: ObjectSetId,
        name: String,
    },
    ReorderObject {
        set: ObjectSetId,
        index: usize,
    },
    DeleteObject {
        set: ObjectSetId,
        time: u32,
        object: ObjectId,
    },
    DeleteFiltered,
    ExtractFiltered,
    DuplicateObject(ObjectSetId),
    MergeObjects {
        source: ObjectSetId,
        target: ObjectSetId,
    },
    BooleanObjects {
        left: ObjectSetId,
        right: ObjectSetId,
        operator: grana_scene::SetOperator,
    },
    MergeSurfaces {
        set: ObjectSetId,
        time: u32,
        objects: Vec<ObjectId>,
    },
    SplitSurface {
        set: ObjectSetId,
        time: u32,
        object: ObjectId,
    },
    EditFilament {
        set: ObjectSetId,
        edit: FilamentEdit,
    },
    DetectSpines(ObjectSetId),
    EditSpine {
        set: ObjectSetId,
        edit: SpineEdit,
    },
    EditSpot {
        set: ObjectSetId,
        edit: SpotEdit,
    },
    PaintMask {
        set: ObjectSetId,
        frame: u32,
        anchor: ObjectAnchor,
        tool: MaskTool,
        mode: MaskMode,
        radius: f32,
        tolerance: f32,
        points: Vec<[f32; 3]>,
    },
    ClearMask(ObjectSetId),
    AddObject(ObjectKind),
    AddComponents {
        channel: usize,
    },
    AddSegment,
    SetSegment {
        set: ObjectSetId,
        params: SegmentParams,
    },
    AddMaskChannel {
        set: ObjectSetId,
    },
    AddSetDistanceChannel {
        set: ObjectSetId,
    },
    AddDistanceChannel {
        source: usize,
    },
    AddRestoreChannel {
        source: usize,
        psf: Psf,
        iterations: u32,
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
        kind: grana_scene::MorphologyKind,
        radius: f32,
    },
    AddEnhanceChannel {
        source: usize,
        kind: grana_scene::EnhanceKind,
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
    AddBleachChannel {
        source: usize,
    },
    AddPluginChannel {
        source: usize,
        pinned: grana_plugin_api::Pinned,
        params: Vec<f32>,
    },
    AddPixelClassifier {
        source: usize,
    },
    PaintPixelStroke {
        channel: usize,
        frame: u32,
        class: grana_scene::PixelStrokeClass,
        radius: f32,
        points: Vec<[f32; 3]>,
    },
    ClearPixelStrokes {
        channel: usize,
    },
    SetPixelClassifierChannels {
        channel: usize,
        channels: Vec<usize>,
    },
    SetPixelClassifierSigma {
        channel: usize,
        sigma: Option<f32>,
    },
    AddPixelClass {
        channel: usize,
        name: String,
    },
    SetPixelTarget {
        channel: usize,
        target: usize,
    },
    SetPixelOutput {
        channel: usize,
        output: grana_scene::PixelOutput,
    },
    TrainPixelClassifier {
        channel: usize,
        fresh: bool,
    },
    ExportPixelClassifier {
        channel: usize,
    },
    ImportPixelClassifier {
        channel: usize,
    },
    ApplyPluginTransform {
        set: ObjectSetId,
        pinned: grana_plugin_api::Pinned,
        params: Vec<f32>,
    },
    InstallPlugin,
    RemovePlugin {
        name: String,
    },
    UnmixChannels {
        dyes: Vec<(String, Vec<f32>)>,
    },
    SetSmoothChannel {
        channel: usize,
        sigma: f32,
    },
    SetThresholdChannel {
        channel: usize,
        threshold: f32,
    },
    SetMedianChannel {
        channel: usize,
        radius: f32,
    },
    SetMorphologyChannel {
        channel: usize,
        radius: f32,
    },
    SetEnhanceChannel {
        channel: usize,
        sigma: f32,
    },
    SetDistanceChannel {
        channel: usize,
        max_distance: f32,
    },
    SetBackgroundChannel {
        channel: usize,
        radius: f32,
    },
    SetRatioChannel {
        channel: usize,
        denominator: usize,
    },
    SetArithmeticChannel {
        channel: usize,
        terms: Vec<Term>,
        offset: f32,
    },
    SetBooleanChannel {
        channel: usize,
        operator: BooleanOperator,
        channels: Vec<usize>,
    },
    SetPluginChannel {
        channel: usize,
        params: Vec<f32>,
    },
    CalibratePsf {
        source: usize,
        threshold: f32,
        separation: f32,
    },
    SetRestore {
        channel: usize,
        psf: Psf,
        iterations: u32,
    },
    ExportPsf {
        channel: usize,
    },
    ImportRestorePsf {
        channel: usize,
    },
    AddRestoreFromPsf {
        source: usize,
    },
    RemoveDerivedChannel {
        channel: usize,
    },
    ImportLabels {
        label: String,
    },
    ImportTable {
        set: ObjectSetId,
    },
    ImportTracks,
    ImportTrackMate,
    ImportLocalizations,
    DetectLocalizations,
    ExportGeff(ObjectSetId),
    ExportTrackMate(ObjectSetId),
    ExportCtc(ObjectSetId),
    ExportLocalizations(ObjectSetId),
    RemoveObject(ObjectSetId),
    AddSeed {
        set: ObjectSetId,
        position: [f32; 3],
    },
    RemoveSeed {
        set: ObjectSetId,
        index: usize,
    },
    ClearSeeds(ObjectSetId),
    SetSeedSource {
        set: ObjectSetId,
        source: Option<ObjectSetId>,
    },
    Detect(ObjectSetId),
    CancelDetect(ObjectSetId),
    ClearObject(ObjectSetId),
    AddRelation {
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
    },
    MoveRelation {
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
        next: i32,
    },
    RemoveRelation {
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
    },
    Track(ObjectSetId),
    CancelTrack(ObjectSetId),
    ClearTracks(ObjectSetId),
    SelectChannel(usize),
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
    SetTransfer {
        channel: usize,
        transfer: TransferFunction,
    },
    SetObjectVisible {
        set: ObjectSetId,
        visible: bool,
    },
    SetObjectLabels {
        set: ObjectSetId,
        labels: bool,
    },
    SetLabelMetric {
        set: ObjectSetId,
        metric: Option<ColumnKey>,
    },
    AddManualLabel {
        set: ObjectSetId,
        name: String,
    },
    SetManualLabel {
        set: ObjectSetId,
        time: u32,
        objects: Vec<ObjectId>,
        label: Option<u32>,
    },
    SetObjectHidden {
        set: ObjectSetId,
        time: u32,
        objects: Vec<ObjectId>,
        hidden: bool,
    },
    ClearHidden(ObjectSetId),
    SetObjectColor {
        set: ObjectSetId,
        color: [f32; 3],
    },
    SetObjectOpacity {
        set: ObjectSetId,
        opacity: f32,
    },
    SetObjectMaterial {
        set: ObjectSetId,
        material: Material,
    },
    SetObjectParams {
        set: ObjectSetId,
        params: ObjectParams,
    },
    SetObjectColoring {
        set: ObjectSetId,
        coloring: Coloring<ColumnKey>,
    },
    SetObjectMeshes {
        set: ObjectSetId,
        meshes: Vec<MeshFormat>,
    },
    SetObjectTrackExports {
        set: ObjectSetId,
        exports: Vec<grana_scene::TrackExport>,
    },
    SetObjectSpatialData {
        set: ObjectSetId,
        spatialdata: bool,
    },
    SetMask(Option<ObjectSetId>),
    SetMaskRadius(f32),
    SetMaskFilter(Option<MaskFilter>),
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
    SelectAnnotation(Option<AnnotationId>),
    SetAnnotationVisible {
        id: AnnotationId,
        visible: bool,
    },
    SetAnnotationKind {
        id: AnnotationId,
        kind: grana_scene::AnnotationKind,
    },
    SetAnnotationFrame {
        id: AnnotationId,
        frame: Option<u32>,
    },
    SampleProfile {
        id: AnnotationId,
    },
    SampleKymograph {
        id: AnnotationId,
    },
    SamplePoint {
        id: AnnotationId,
    },
    RemoveAnnotation(AnnotationId),
    ClearAnnotations,
    CreateMorphProfile {
        set: ObjectSetId,
        frame: u32,
        object: ObjectId,
        axis: MorphAxis,
    },
    SetMorphAxis {
        id: MorphProfileId,
        axis: MorphAxis,
    },
    SetMorphStation {
        id: MorphProfileId,
        station: usize,
    },
    RemoveMorphProfile {
        id: MorphProfileId,
    },
    SetTrackParams {
        set: ObjectSetId,
        params: TrackParams,
    },
    SetTrackVisible {
        set: ObjectSetId,
        visible: bool,
    },
    SetTrackThickness {
        set: ObjectSetId,
        thickness: f32,
    },
    SetTrackColoring {
        set: ObjectSetId,
        coloring: Coloring<ColumnKey>,
    },
    SelectTrack {
        set: ObjectSetId,
        track: Option<TrackId>,
    },
    CutTrack {
        set: ObjectSetId,
        time: u32,
        object: ObjectId,
    },
    JoinTracks {
        set: ObjectSetId,
        source: (u32, ObjectId),
        target: (u32, ObjectId),
    },
    DivideTracks {
        set: ObjectSetId,
        parent: (u32, ObjectId),
        first: (u32, ObjectId),
        second: (u32, ObjectId),
    },
    MergeTracks {
        set: ObjectSetId,
        first: (u32, ObjectId),
        second: (u32, ObjectId),
        child: (u32, ObjectId),
    },
    ReparentTrack {
        set: ObjectSetId,
        child: (u32, ObjectId),
        parent: (u32, ObjectId),
    },
    DetachTrack {
        set: ObjectSetId,
        child: (u32, ObjectId),
    },
    SetRegion(Region),
    SetClip(Clip),
    SetCalibration {
        spacing: Spacing,
        frame_interval: f32,
        retention: Retention,
    },
    SetExposure(f32),
    SetShading(Shading),
    ResetRendering,
    SetMeasureSet(Option<ObjectSetId>),
    SetMeasureTarget(Option<ObjectSetId>),
    SetMeasurePlugin(Option<(grana_plugin_api::Pinned, Vec<f32>)>),
    TrainClassifier {
        set: ObjectSetId,
        features: Vec<String>,
    },
    TrainLabelledClassifier {
        set: ObjectSetId,
        features: Vec<String>,
    },
    CorrectClassifierObjects {
        set: ObjectSetId,
        objects: Vec<ObjectId>,
        class: Option<u32>,
    },
    RefineClassifier {
        set: ObjectSetId,
    },
    SampleUncertainObjects {
        set: ObjectSetId,
    },
    ExportClassifierPreset {
        set: ObjectSetId,
    },
    ImportClassifierPreset {
        set: ObjectSetId,
    },
    ClearClassifier(ObjectSetId),
    SetGrouping {
        set: ObjectSetId,
        grouping: Grouping,
    },
    AddFormulaColumn {
        set: ObjectSetId,
        label: String,
        key: String,
        expression: String,
    },
    RemoveFormulaColumn {
        set: ObjectSetId,
        index: usize,
    },
    SetMeasureGroup(Group),
    SetMeasureAggregate(Aggregate),
    SetMeasureScope(Scope),
    AddFilter,
    RemoveFilter(usize),
    SetFilter {
        index: usize,
        filter: Filter,
    },
    RetargetFilter {
        index: usize,
        column: usize,
    },
    SetLasso(Option<Lasso>),
    SetColumnVisible {
        index: usize,
        visible: bool,
    },
    ShowAllColumns,
    SetMeasureVisibility(bool),
    SetMeasureView(MeasureView),
    SetPlotAxis {
        axis: PlotAxis,
        column: usize,
    },
    SetGate {
        column: usize,
        minimum: f64,
        maximum: f64,
    },
    SetCategoryGate {
        column: usize,
        categories: Vec<u32>,
    },
    ToggleSort(usize),
    SetColocPair(ColocPair),
    SetColocThresholds(ColocThresholds),
    SetColocSettings(ColocSettings),
    RemoveColocResult(ColocPair),
    ComputeColoc,
    CancelColoc,
    ComputeObjectColoc(ObjectSetId),
    CancelObjectColoc(ObjectSetId),
    ClearObjectColoc(ObjectSetId),
    ComputeDistanceProfile(ObjectSetId),
    CancelDistanceProfile(ObjectSetId),
    ClearDistanceProfile(ObjectSetId),
    ExportDistanceProfileCsv(ObjectSetId),
    ExportDistanceProfileSvg(ObjectSetId),
    ExportMorphProfileCsv(MorphProfileId),
    ExportMorphProfileSvg(MorphProfileId),
    AnalyzeLocalizations(ObjectSetId),
    SetLocalizationSpec {
        set: ObjectSetId,
        spec: grana_object::LocalizationSpec,
    },
    SetLocalizationGroupColored {
        set: ObjectSetId,
        group_colored: bool,
    },
    SetLocalizationProjected {
        set: ObjectSetId,
        projected: bool,
    },
    SetLocalizationClusters {
        set: ObjectSetId,
        clusters: grana_object::ClusterSpec,
    },
    SetLocalizationLayer {
        set: ObjectSetId,
        layer: usize,
    },
    ClusterLocalizations(ObjectSetId),
    EstimateLocalizationClusters(ObjectSetId),
    CancelClusters(ObjectSetId),
    CancelLocalizations(ObjectSetId),
    ClearLocalizations(ObjectSetId),
    ExportLocalizationImage(ObjectSetId),
    ExportLocalizationComposite,
    ComputeDrift,
    ComputeLocalizationDrift(ObjectSetId),
    CancelDrift,
    ClearDrift,
    SetDriftReference(u32),
    SetDriftOffset {
        time: u32,
        offset: [f32; 3],
    },
    RegisterChannels(usize),
    RegisterFromLocalizations(usize),
    CancelRegistration,
    ClearRegistration,
    ExportColoc,
    ExportMeasure,
    ExportSholl(ObjectSetId),
    ExportPoints,
    ExportProvenance,
    ExportPackage,
    ExportRelation {
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
    },
    ExportMeshes {
        scope: MeshScope,
        format: MeshFormat,
    },
    ExportLabels(ObjectSetId),
    ExportLabelArchive(ObjectSetId),
    ExportAllLabels,
    ExportDataset,
    ExportSpatialData,
    ExportPlate,
    CaptureProtocol,
    ApplyProtocol,
    LoadProtocol,
    SaveProtocol,
    SetWorkflowStep {
        step: String,
        enabled: bool,
    },
    SetWorkflowParameter {
        step: String,
        parameter: String,
        value: f64,
    },
    AddBatchDatasets,
    AddBatchRemote(String),
    ClearBatchDatasets,
    ChooseBatchOutput,
    OpenBatchRun,
    ReviewBatchDataset(usize),
    RecordBatchCorrection,
    ClearBatchCorrection,
    SetBatchJobs(u32),
    SetBatchProject(bool),
    SetBatchChannels(bool),
    SetBatchMovies(bool),
    SetBatchSequences(bool),
    SweepBatchDataset {
        dataset: usize,
        set: String,
        parameter: String,
        value: f64,
    },
    ClearBatchSweep(usize),
    SetStitchGrid {
        rows: usize,
        columns: usize,
    },
    SetStitchChannel(usize),
    SetStitchSeries(usize),
    ConfirmStitch,
    CancelStitch,
    RunBatch,
    PauseBatch,
    ResumeBatch,
    CancelBatch,
    SetKeyframe,
    SaveView,
    ApplyView(usize),
    RemoveView(usize),
    ClearKeyframes,
    DeleteKeyframe(usize),
    SetTimelineFps(u32),
    SetTimelineDuration(f32),
    SaveAnimation {
        name: String,
    },
    SelectAnimation(usize),
    RemoveAnimation(usize),
    ExportMovie {
        transparent: bool,
    },
    SetExport(Export),
    ExportSequence,
    CancelExport,
    Undo,
    Redo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    AddObject,
    AddSegment,
    RemoveObject,
    RenameObject,
    ReorderObject,
    DeleteObject,
    DeleteFiltered,
    ExtractFiltered,
    DuplicateObject,
    MergeObjects,
    BooleanObjects,
    EditObjects,
    FilamentEdit,
    SpineEdit,
    SpotEdit,
    MaskEdit,
    ClearMask,
    ClearObject,
    Seed,
    SeedSource,
    Detect,
    Relation,
    Track,
    ClearTracks,
    CutTrack,
    JoinTracks,
    DivideTracks,
    MergeTracks,
    ReparentTrack,
    DetachTrack,
    ChannelEnabled,
    ChannelOpacity,
    ChannelProjection,
    ChannelGamma,
    ChannelEqualized,
    ChannelTint,
    Window,
    ResetWindow,
    Transfer,
    Derived,
    PluginTransform,
    ObjectVisible,
    ObjectLabels,
    ObjectHidden,
    ObjectColor,
    ObjectOpacity,
    ObjectMaterial,
    ObjectParameters,
    ObjectColoring,
    ObjectMeshes,
    ObjectTrackExports,
    ObjectSpatialData,
    Mask,
    Annotation,
    Morphology,
    TrackVisible,
    TrackThickness,
    TrackColoring,
    TrackParameters,
    Localization,
    Cluster,
    Region,
    Calibration,
    Clip,
    Exposure,
    Shading,
    ResetRendering,
    Classifier,
    ClassGrouping,
    Labeling,
    Formula,
    ImportTable,
    MeasureGroup,
    MeasureAggregate,
    MeasureScope,
    MeasureSet,
    MeasureTarget,
    MeasureColumns,
    MeasureView,
    MeasureAxes,
    MeasureSort,
    MeasureLasso,
    MeasureFilter,
    AddFilter,
    RemoveFilter,
    MeasureVisibility,
    ColocPair,
    ColocThresholds,
    ColocSettings,
    ColocResult,
    ComputeColoc,
    ObjectColoc,
    DistanceProfile,
    Drift,
    Registration,
    Keyframe,
    Animation,
    NamedView,
    Figure,
    Export,
    TimelineFps,
    TimelineDuration,
}

impl Action {
    fn continuous(self) -> bool {
        matches!(
            self,
            Self::ChannelOpacity
                | Self::ChannelGamma
                | Self::Window
                | Self::Transfer
                | Self::ObjectColor
                | Self::ObjectOpacity
                | Self::ObjectMaterial
                | Self::ObjectParameters
                | Self::ObjectColoring
                | Self::MaskEdit
                | Self::TrackThickness
                | Self::TrackColoring
                | Self::TrackParameters
                | Self::Localization
                | Self::Region
                | Self::Exposure
                | Self::Shading
                | Self::Annotation
                | Self::Morphology
                | Self::MeasureFilter
                | Self::ColocThresholds
                | Self::ColocSettings
                | Self::Mask
                | Self::Drift
                | Self::Clip
                | Self::TimelineFps
                | Self::TimelineDuration
        )
    }

    fn asynchronous(self) -> bool {
        matches!(
            self,
            Self::Detect
                | Self::Track
                | Self::ComputeColoc
                | Self::ObjectColoc
                | Self::DistanceProfile
                | Self::Cluster
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Edit {
    action: Action,
    target: u64,
}

impl Edit {
    pub(crate) fn new(action: Action) -> Self {
        Self { action, target: 0 }
    }

    pub(crate) fn targeted(action: Action, target: u64) -> Self {
        Self { action, target }
    }

    pub(crate) fn action(self) -> Action {
        self.action
    }

    pub(crate) fn target(self) -> u64 {
        self.target
    }

    pub(crate) fn continuous(self) -> bool {
        self.action.continuous()
    }

    pub(crate) fn asynchronous(self) -> bool {
        self.action.asynchronous()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Nature {
    Document,
    DocumentAuthored,
    View(Option<Edit>),
    Authored,
    Edit(Edit),
}

impl Command {
    pub(crate) fn nature(&self) -> Nature {
        match self {
            Self::DismissNotice => Nature::View(None),
            Self::OpenAny => Nature::Document,
            Self::OpenDataset => Nature::Document,
            Self::OpenImage => Nature::Document,
            Self::OpenTiles => Nature::Document,
            Self::OpenPath(..) => Nature::Document,
            Self::OpenRemote(..) => Nature::Document,
            Self::OpenRecent(..) => Nature::Document,
            Self::OpenProject => Nature::Document,
            Self::RecoverAnalysis => Nature::DocumentAuthored,
            Self::OpenPackage => Nature::DocumentAuthored,
            Self::RenameObject { set, .. } => {
                Nature::Edit(Edit::targeted(Action::RenameObject, set.raw()))
            }
            Self::ReorderObject { .. } => Nature::Edit(Edit::new(Action::ReorderObject)),
            Self::DeleteObject { set, .. } => {
                Nature::Edit(Edit::targeted(Action::DeleteObject, set.raw()))
            }
            Self::DeleteFiltered => Nature::Edit(Edit::new(Action::DeleteFiltered)),
            Self::ExtractFiltered => Nature::Edit(Edit::new(Action::ExtractFiltered)),
            Self::DuplicateObject(_) => Nature::Edit(Edit::new(Action::DuplicateObject)),
            Self::MergeObjects { target, .. } => {
                Nature::Edit(Edit::targeted(Action::MergeObjects, target.raw()))
            }
            Self::BooleanObjects { left, .. } => {
                Nature::Edit(Edit::targeted(Action::BooleanObjects, left.raw()))
            }
            Self::MergeSurfaces { set, .. } => {
                Nature::Edit(Edit::targeted(Action::EditObjects, set.raw()))
            }
            Self::SplitSurface { set, .. } => {
                Nature::Edit(Edit::targeted(Action::EditObjects, set.raw()))
            }
            Self::EditFilament { set, .. } => {
                Nature::Edit(Edit::targeted(Action::FilamentEdit, set.raw()))
            }
            Self::DetectSpines(source) => {
                Nature::Edit(Edit::targeted(Action::SpineEdit, source.raw()))
            }
            Self::EditSpine { set, .. } => {
                Nature::Edit(Edit::targeted(Action::SpineEdit, set.raw()))
            }
            Self::EditSpot { set, .. } => Nature::Edit(Edit::targeted(Action::SpotEdit, set.raw())),
            Self::PaintMask { set, .. } => {
                Nature::Edit(Edit::targeted(Action::MaskEdit, set.raw()))
            }
            Self::ClearMask(set) => Nature::Edit(Edit::targeted(Action::ClearMask, set.raw())),
            Self::AddObject(_) => Nature::Edit(Edit::new(Action::AddObject)),
            Self::AddComponents { .. } => Nature::Edit(Edit::new(Action::AddObject)),
            Self::AddSegment => Nature::Edit(Edit::new(Action::AddObject)),
            Self::SetSegment { set, .. } => {
                Nature::Edit(Edit::targeted(Action::ObjectParameters, set.raw()))
            }
            Self::AddMaskChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddSetDistanceChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddDistanceChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddRestoreChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddSmoothChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddThresholdChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddMedianChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddMorphologyChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddEnhanceChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddBackgroundChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddRatioChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddArithmeticChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddBooleanChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddBleachChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddPluginChannel { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::AddPixelClassifier { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::PaintPixelStroke { channel, .. }
            | Self::ClearPixelStrokes { channel }
            | Self::SetPixelClassifierChannels { channel, .. }
            | Self::SetPixelClassifierSigma { channel, .. }
            | Self::AddPixelClass { channel, .. }
            | Self::SetPixelTarget { channel, .. }
            | Self::SetPixelOutput { channel, .. }
            | Self::TrainPixelClassifier { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::ExportPixelClassifier { .. } => Nature::View(None),
            Self::ImportPixelClassifier { channel } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::ApplyPluginTransform { set, .. } => {
                Nature::Edit(Edit::targeted(Action::PluginTransform, set.raw()))
            }
            Self::UnmixChannels { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::SetSmoothChannel { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::SetThresholdChannel { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::SetMedianChannel { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::SetMorphologyChannel { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::SetEnhanceChannel { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::SetDistanceChannel { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::SetBackgroundChannel { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::SetRatioChannel { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::SetArithmeticChannel { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::SetBooleanChannel { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::SetPluginChannel { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::CalibratePsf { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::SetRestore { channel, .. } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::ExportPsf { .. } => Nature::View(None),
            Self::ImportRestorePsf { channel } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::AddRestoreFromPsf { .. } => Nature::Edit(Edit::new(Action::Derived)),
            Self::RemoveDerivedChannel { channel } => {
                Nature::Edit(Edit::targeted(Action::Derived, *channel as u64))
            }
            Self::ImportLabels { .. } => Nature::Edit(Edit::new(Action::AddObject)),
            Self::ImportTable { set } => {
                Nature::Edit(Edit::targeted(Action::ImportTable, set.raw()))
            }
            Self::InstallPlugin | Self::RemovePlugin { .. } => Nature::Authored,
            Self::ImportTracks => Nature::Edit(Edit::new(Action::AddObject)),
            Self::ImportTrackMate => Nature::Edit(Edit::new(Action::AddObject)),
            Self::ImportLocalizations => Nature::Edit(Edit::new(Action::AddObject)),
            Self::DetectLocalizations => Nature::Edit(Edit::new(Action::AddObject)),
            Self::RemoveObject(_) => Nature::Edit(Edit::new(Action::RemoveObject)),
            Self::AddSeed { set, .. } => Nature::Edit(Edit::targeted(Action::Seed, set.raw())),
            Self::RemoveSeed { set, .. } => Nature::Edit(Edit::targeted(Action::Seed, set.raw())),
            Self::ClearSeeds(set) => Nature::Edit(Edit::targeted(Action::Seed, set.raw())),
            Self::SetSeedSource { set, .. } => {
                Nature::Edit(Edit::targeted(Action::SeedSource, set.raw()))
            }
            Self::Detect(set) => Nature::Edit(Edit::targeted(Action::Detect, set.raw())),
            Self::ClearObject(_) => Nature::Edit(Edit::new(Action::ClearObject)),
            Self::AddRelation { target, .. } => {
                Nature::Edit(Edit::targeted(Action::Relation, target.raw()))
            }
            Self::MoveRelation { target, .. } => {
                Nature::Edit(Edit::targeted(Action::Relation, target.raw()))
            }
            Self::RemoveRelation { target, .. } => {
                Nature::Edit(Edit::targeted(Action::Relation, target.raw()))
            }
            Self::Track(set) => Nature::Edit(Edit::targeted(Action::Track, set.raw())),
            Self::ClearTracks(_) => Nature::Edit(Edit::new(Action::ClearTracks)),
            Self::SetObjectHidden { set, .. } => {
                Nature::Edit(Edit::targeted(Action::ObjectHidden, set.raw()))
            }
            Self::ClearHidden(set) => Nature::Edit(Edit::targeted(Action::ObjectHidden, set.raw())),
            Self::SetObjectParams { set, .. } => {
                Nature::Edit(Edit::targeted(Action::ObjectParameters, set.raw()))
            }
            Self::SetMask(_) => Nature::Edit(Edit::new(Action::Mask)),
            Self::SetMaskRadius(_) => Nature::Edit(Edit::new(Action::Mask)),
            Self::SetMaskFilter(_) => Nature::Edit(Edit::new(Action::Mask)),
            Self::AddPoint { .. } => Nature::Edit(Edit::new(Action::Annotation)),
            Self::AddDistance { .. } => Nature::Edit(Edit::new(Action::Annotation)),
            Self::AddAngle { .. } => Nature::Edit(Edit::new(Action::Annotation)),
            Self::AddPolyline { .. } => Nature::Edit(Edit::new(Action::Annotation)),
            Self::AddContour { .. } => Nature::Edit(Edit::new(Action::Annotation)),
            Self::AddText { .. } => Nature::Edit(Edit::new(Action::Annotation)),
            Self::RenameAnnotation { id, .. } => {
                Nature::Edit(Edit::targeted(Action::Annotation, id.raw()))
            }
            Self::SetAnnotationKind { id, .. } => {
                Nature::Edit(Edit::targeted(Action::Annotation, id.raw()))
            }
            Self::SetAnnotationFrame { id, .. } => {
                Nature::Edit(Edit::targeted(Action::Annotation, id.raw()))
            }
            Self::SampleProfile { id } => {
                Nature::Edit(Edit::targeted(Action::Annotation, id.raw()))
            }
            Self::SampleKymograph { id } => {
                Nature::Edit(Edit::targeted(Action::Annotation, id.raw()))
            }
            Self::SamplePoint { .. } => Nature::View(None),
            Self::RemoveAnnotation(_) => Nature::Edit(Edit::new(Action::Annotation)),
            Self::ClearAnnotations => Nature::Edit(Edit::new(Action::Annotation)),
            Self::CreateMorphProfile { set, .. } => {
                Nature::Edit(Edit::targeted(Action::Morphology, set.raw()))
            }
            Self::SetMorphAxis { id, .. } => {
                Nature::Edit(Edit::targeted(Action::Morphology, id.raw()))
            }
            Self::SetMorphStation { id, .. } => {
                Nature::Edit(Edit::targeted(Action::Morphology, id.raw()))
            }
            Self::RemoveMorphProfile { id } => {
                Nature::Edit(Edit::targeted(Action::Morphology, id.raw()))
            }
            Self::SetTrackParams { set, .. } => {
                Nature::Edit(Edit::targeted(Action::TrackParameters, set.raw()))
            }
            Self::CutTrack { .. } => Nature::Edit(Edit::new(Action::CutTrack)),
            Self::JoinTracks { .. } => Nature::Edit(Edit::new(Action::JoinTracks)),
            Self::DivideTracks { .. } => Nature::Edit(Edit::new(Action::DivideTracks)),
            Self::MergeTracks { .. } => Nature::Edit(Edit::new(Action::MergeTracks)),
            Self::ReparentTrack { .. } => Nature::Edit(Edit::new(Action::ReparentTrack)),
            Self::DetachTrack { .. } => Nature::Edit(Edit::new(Action::DetachTrack)),
            Self::TrainClassifier { set, .. }
            | Self::TrainLabelledClassifier { set, .. }
            | Self::CorrectClassifierObjects { set, .. }
            | Self::RefineClassifier { set }
            | Self::ImportClassifierPreset { set } => {
                Nature::Edit(Edit::targeted(Action::Classifier, set.raw()))
            }
            Self::SampleUncertainObjects { .. } | Self::ExportClassifierPreset { .. } => {
                Nature::View(None)
            }
            Self::ClearClassifier(set) => {
                Nature::Edit(Edit::targeted(Action::Classifier, set.raw()))
            }
            Self::SetGrouping { set, .. } => {
                Nature::Edit(Edit::targeted(Action::ClassGrouping, set.raw()))
            }
            Self::AddManualLabel { set, .. } | Self::SetManualLabel { set, .. } => {
                Nature::Edit(Edit::targeted(Action::Labeling, set.raw()))
            }
            Self::AddFormulaColumn { set, .. } | Self::RemoveFormulaColumn { set, .. } => {
                Nature::Edit(Edit::targeted(Action::Formula, set.raw()))
            }
            Self::SetColocPair(_) => Nature::Edit(Edit::new(Action::ColocPair)),
            Self::SetColocThresholds(_) => Nature::Edit(Edit::new(Action::ColocThresholds)),
            Self::SetColocSettings(_) => Nature::Edit(Edit::new(Action::ColocSettings)),
            Self::RemoveColocResult(_) => Nature::Edit(Edit::new(Action::ColocResult)),
            Self::ComputeColoc => Nature::Edit(Edit::new(Action::ComputeColoc)),
            Self::ComputeObjectColoc(set) => {
                Nature::Edit(Edit::targeted(Action::ObjectColoc, set.raw()))
            }
            Self::ClearObjectColoc(set) => {
                Nature::Edit(Edit::targeted(Action::ObjectColoc, set.raw()))
            }
            Self::ComputeDistanceProfile(set) => {
                Nature::Edit(Edit::targeted(Action::DistanceProfile, set.raw()))
            }
            Self::ClearDistanceProfile(set) => {
                Nature::Edit(Edit::targeted(Action::DistanceProfile, set.raw()))
            }
            Self::CancelDistanceProfile(..)
            | Self::ExportDistanceProfileCsv(..)
            | Self::ExportDistanceProfileSvg(..)
            | Self::ExportMorphProfileCsv(..)
            | Self::ExportMorphProfileSvg(..) => Nature::View(None),
            Self::ClusterLocalizations(set) => {
                Nature::Edit(Edit::targeted(Action::Cluster, set.raw()))
            }
            Self::EstimateLocalizationClusters(set) => {
                Nature::Edit(Edit::targeted(Action::Localization, set.raw()))
            }
            Self::ClearDrift => Nature::Edit(Edit::new(Action::Drift)),
            Self::SetDriftReference(_) => Nature::Edit(Edit::new(Action::Drift)),
            Self::SetDriftOffset { .. } => Nature::Edit(Edit::new(Action::Drift)),
            Self::ClearRegistration => Nature::Edit(Edit::new(Action::Registration)),
            Self::ApplyProtocol => Nature::DocumentAuthored,
            Self::SaveView => Nature::Edit(Edit::new(Action::NamedView)),
            Self::RemoveView(_) => Nature::Edit(Edit::new(Action::NamedView)),
            Self::SetFigure(_) => Nature::Edit(Edit::new(Action::Figure)),
            Self::SaveFigurePlate(_) => Nature::View(None),
            Self::ClearKeyframes => Nature::Edit(Edit::new(Action::Keyframe)),
            Self::DeleteKeyframe(_) => Nature::Edit(Edit::new(Action::Keyframe)),
            Self::SetTimelineFps(_) => Nature::Edit(Edit::new(Action::TimelineFps)),
            Self::SetTimelineDuration(_) => Nature::Edit(Edit::new(Action::TimelineDuration)),
            Self::SaveAnimation { .. } => Nature::Edit(Edit::new(Action::Animation)),
            Self::SelectAnimation(_) => Nature::Edit(Edit::new(Action::Animation)),
            Self::RemoveAnimation(_) => Nature::Edit(Edit::new(Action::Animation)),
            Self::SetChannelEnabled { channel, .. } => Nature::View(Some(Edit::targeted(
                Action::ChannelEnabled,
                *channel as u64,
            ))),
            Self::SetChannelOpacity { channel, .. } => Nature::View(Some(Edit::targeted(
                Action::ChannelOpacity,
                *channel as u64,
            ))),
            Self::SetChannelTint { channel, .. } => {
                Nature::View(Some(Edit::targeted(Action::ChannelTint, *channel as u64)))
            }
            Self::SetChannelProjection { channel, .. } => Nature::View(Some(Edit::targeted(
                Action::ChannelProjection,
                *channel as u64,
            ))),
            Self::SetChannelGamma { channel, .. } => {
                Nature::View(Some(Edit::targeted(Action::ChannelGamma, *channel as u64)))
            }
            Self::SetChannelEqualized { channel, .. } => Nature::View(Some(Edit::targeted(
                Action::ChannelEqualized,
                *channel as u64,
            ))),
            Self::PercentileWindow(channel) => {
                Nature::View(Some(Edit::targeted(Action::Window, *channel as u64)))
            }
            Self::SetWindow { channel, .. } => {
                Nature::View(Some(Edit::targeted(Action::Window, *channel as u64)))
            }
            Self::ResetWindow(channel) => {
                Nature::View(Some(Edit::targeted(Action::ResetWindow, *channel as u64)))
            }
            Self::SetTransfer { channel, .. } => {
                Nature::View(Some(Edit::targeted(Action::Transfer, *channel as u64)))
            }
            Self::SetObjectVisible { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::ObjectVisible, set.raw())))
            }
            Self::SetObjectLabels { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::ObjectLabels, set.raw())))
            }
            Self::SetLabelMetric { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::ObjectLabels, set.raw())))
            }
            Self::SetObjectColor { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::ObjectColor, set.raw())))
            }
            Self::SetObjectOpacity { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::ObjectOpacity, set.raw())))
            }
            Self::SetObjectMaterial { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::ObjectMaterial, set.raw())))
            }
            Self::SetObjectColoring { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::ObjectColoring, set.raw())))
            }
            Self::SetObjectMeshes { set, .. } => {
                Nature::Edit(Edit::targeted(Action::ObjectMeshes, set.raw()))
            }
            Self::SetObjectTrackExports { set, .. } => {
                Nature::Edit(Edit::targeted(Action::ObjectTrackExports, set.raw()))
            }
            Self::SetObjectSpatialData { set, .. } => {
                Nature::Edit(Edit::targeted(Action::ObjectSpatialData, set.raw()))
            }
            Self::SetAnnotationVisible { .. } => Nature::View(Some(Edit::new(Action::Annotation))),
            Self::SetTrackVisible { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::TrackVisible, set.raw())))
            }
            Self::SetTrackThickness { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::TrackThickness, set.raw())))
            }
            Self::SetTrackColoring { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::TrackColoring, set.raw())))
            }
            Self::SetRegion(_) => Nature::View(Some(Edit::new(Action::Region))),
            Self::SetCalibration { .. } => Nature::Edit(Edit::new(Action::Calibration)),
            Self::SetClip(_) => Nature::View(Some(Edit::new(Action::Clip))),
            Self::SetExposure(_) => Nature::View(Some(Edit::new(Action::Exposure))),
            Self::SetShading(_) => Nature::View(Some(Edit::new(Action::Shading))),
            Self::ResetRendering => Nature::View(Some(Edit::new(Action::ResetRendering))),
            Self::SetMeasureSet(_) => Nature::View(None),
            Self::SetMeasurePlugin(_) => Nature::View(None),
            Self::SetMeasureTarget(_) => Nature::View(None),
            Self::SetMeasureGroup(_) => Nature::View(Some(Edit::new(Action::MeasureGroup))),
            Self::SetMeasureAggregate(_) => Nature::View(Some(Edit::new(Action::MeasureAggregate))),
            Self::SetMeasureScope(_) => Nature::View(Some(Edit::new(Action::MeasureScope))),
            Self::AddFilter => Nature::View(Some(Edit::new(Action::AddFilter))),
            Self::RemoveFilter(_) => Nature::View(Some(Edit::new(Action::RemoveFilter))),
            Self::SetFilter { index, .. } => {
                Nature::View(Some(Edit::targeted(Action::MeasureFilter, *index as u64)))
            }
            Self::RetargetFilter { index, .. } => {
                Nature::View(Some(Edit::targeted(Action::MeasureFilter, *index as u64)))
            }
            Self::SetLasso(_) => Nature::View(Some(Edit::new(Action::MeasureLasso))),
            Self::SetColumnVisible { index, .. } => {
                Nature::View(Some(Edit::targeted(Action::MeasureColumns, *index as u64)))
            }
            Self::ShowAllColumns => Nature::View(Some(Edit::new(Action::MeasureColumns))),
            Self::SetMeasureVisibility(_) => {
                Nature::View(Some(Edit::new(Action::MeasureVisibility)))
            }
            Self::SetMeasureView(_) => Nature::View(Some(Edit::new(Action::MeasureView))),
            Self::SetPlotAxis { column, .. } => {
                Nature::View(Some(Edit::targeted(Action::MeasureAxes, *column as u64)))
            }
            Self::SetGate { column, .. } => {
                Nature::View(Some(Edit::targeted(Action::MeasureFilter, *column as u64)))
            }
            Self::SetCategoryGate { column, .. } => {
                Nature::View(Some(Edit::targeted(Action::MeasureFilter, *column as u64)))
            }
            Self::ToggleSort(column) => {
                Nature::View(Some(Edit::targeted(Action::MeasureSort, *column as u64)))
            }
            Self::SetLocalizationSpec { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::Localization, set.raw())))
            }
            Self::SetLocalizationGroupColored { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::Localization, set.raw())))
            }
            Self::SetLocalizationProjected { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::Localization, set.raw())))
            }
            Self::SetLocalizationClusters { set, .. } => {
                Nature::View(Some(Edit::targeted(Action::Localization, set.raw())))
            }
            Self::ApplyView(_) => Nature::View(Some(Edit::new(Action::NamedView))),
            Self::SetExport(_) => Nature::View(Some(Edit::new(Action::Export))),
            Self::SaveSnapshot => Nature::View(None),
            Self::SaveFigure => Nature::View(None),
            Self::SaveLineage => Nature::View(None),
            Self::SaveChart => Nature::View(None),
            Self::SaveComparison => Nature::View(None),
            Self::SetTime(..) => Nature::View(None),
            Self::SelectSeries(..) => Nature::View(None),
            Self::SelectField(..) => Nature::View(None),
            Self::Select(..) => Nature::View(None),
            Self::ToggleSelect(..) => Nature::View(None),
            Self::ExportGeff(..) => Nature::View(None),
            Self::ExportTrackMate(..) => Nature::View(None),
            Self::ExportCtc(..) => Nature::View(None),
            Self::ExportLocalizations(..) => Nature::View(None),
            Self::CancelDetect(..) => Nature::View(None),
            Self::CancelTrack(..) => Nature::View(None),
            Self::SelectChannel(..) => Nature::View(None),
            Self::SelectAnnotation(..) => Nature::View(None),
            Self::SelectTrack { .. } => Nature::View(None),
            Self::CancelColoc => Nature::View(None),
            Self::CancelObjectColoc(..) => Nature::View(None),
            Self::SetLocalizationLayer { .. } => Nature::View(None),
            Self::CancelClusters(..) => Nature::View(None),
            Self::ExportLocalizationComposite => Nature::View(None),
            Self::CancelDrift => Nature::View(None),
            Self::CancelRegistration => Nature::View(None),
            Self::ExportColoc => Nature::View(None),
            Self::ExportMeasure => Nature::View(None),
            Self::ExportSholl(..) => Nature::View(None),
            Self::ExportPoints => Nature::View(None),
            Self::ExportProvenance => Nature::View(None),
            Self::ExportPackage => Nature::View(None),
            Self::ExportRelation { .. } => Nature::View(None),
            Self::ExportMeshes { .. } => Nature::View(None),
            Self::ExportLabels(..) => Nature::View(None),
            Self::ExportLabelArchive(..) => Nature::View(None),
            Self::ExportAllLabels => Nature::View(None),
            Self::ExportDataset => Nature::View(None),
            Self::ExportSpatialData => Nature::View(None),
            Self::ExportPlate => Nature::View(None),
            Self::CancelStitch => Nature::View(None),
            Self::ExportMovie { .. } => Nature::View(None),
            Self::ExportSequence => Nature::View(None),
            Self::CancelExport => Nature::View(None),
            Self::DiscardAnalysis => Nature::Authored,
            Self::SaveProject => Nature::Authored,
            Self::SaveProjectAs => Nature::Authored,
            Self::AnalyzeLocalizations(..) => Nature::Authored,
            Self::CancelLocalizations(..) => Nature::Authored,
            Self::ClearLocalizations(..) => Nature::Authored,
            Self::ExportLocalizationImage(..) => Nature::Authored,
            Self::ComputeDrift => Nature::Authored,
            Self::ComputeLocalizationDrift(..) => Nature::Authored,
            Self::RegisterChannels(..) => Nature::Authored,
            Self::RegisterFromLocalizations(..) => Nature::Authored,
            Self::CaptureProtocol => Nature::Authored,
            Self::LoadProtocol => Nature::Authored,
            Self::SaveProtocol => Nature::Authored,
            Self::SetWorkflowStep { .. } => Nature::Authored,
            Self::SetWorkflowParameter { .. } => Nature::Authored,
            Self::AddBatchDatasets => Nature::Authored,
            Self::AddBatchRemote(..) => Nature::Authored,
            Self::ClearBatchDatasets => Nature::Authored,
            Self::ChooseBatchOutput => Nature::Authored,
            Self::OpenBatchRun => Nature::Authored,
            Self::ReviewBatchDataset(..) => Nature::DocumentAuthored,
            Self::RecordBatchCorrection => Nature::Authored,
            Self::ClearBatchCorrection => Nature::Authored,
            Self::SetBatchJobs(..) => Nature::Authored,
            Self::SetBatchProject(..) => Nature::Authored,
            Self::SetBatchChannels(..) => Nature::Authored,
            Self::SetBatchMovies(..) => Nature::Authored,
            Self::SetBatchSequences(..) => Nature::Authored,
            Self::SweepBatchDataset { .. } => Nature::Authored,
            Self::ClearBatchSweep(..) => Nature::Authored,
            Self::SetStitchGrid { .. } => Nature::Authored,
            Self::SetStitchChannel(..) => Nature::Authored,
            Self::SetStitchSeries(..) => Nature::Authored,
            Self::ConfirmStitch => Nature::Authored,
            Self::RunBatch => Nature::Authored,
            Self::PauseBatch => Nature::Authored,
            Self::ResumeBatch => Nature::Authored,
            Self::CancelBatch => Nature::Authored,
            Self::SetKeyframe => Nature::Edit(Edit::new(Action::Keyframe)),
            Self::Undo => Nature::Authored,
            Self::Redo => Nature::Authored,
        }
    }

    pub fn replaces_document(&self) -> bool {
        matches!(self.nature(), Nature::Document | Nature::DocumentAuthored)
    }

    pub fn replaces_dataset(&self) -> bool {
        self.replaces_document() && !matches!(self, Self::ApplyProtocol)
    }

    pub(crate) fn authors(&self) -> bool {
        matches!(
            self.nature(),
            Nature::DocumentAuthored | Nature::Authored | Nature::Edit(_)
        )
    }

    pub(crate) fn edit(&self) -> Option<Edit> {
        match self.nature() {
            Nature::Edit(edit) | Nature::View(Some(edit)) => Some(edit),
            Nature::Document | Nature::DocumentAuthored | Nature::View(None) | Nature::Authored => {
                None
            }
        }
    }
}
