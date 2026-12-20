#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    Read {
        path: String,
        detail: String,
    },
    Write {
        path: String,
        detail: String,
    },
    Create {
        path: String,
        detail: String,
    },
    Remove {
        path: String,
        detail: String,
    },
    Seek {
        path: String,
        detail: String,
    },
    InvalidCorrection {
        path: String,
        detail: String,
    },
    InvalidRunRecord {
        path: String,
        detail: String,
    },
    RunRecordVersion {
        path: String,
    },
    NoRunRecord {
        path: String,
    },
    RunRecordReopen {
        title: String,
    },
    RunRecordStatus {
        status: String,
        title: String,
    },
    RunProtocolUnreadable {
        detail: String,
    },
    RunRecordDataset {
        key: String,
        scene: usize,
    },
    Serialize {
        detail: String,
    },
    TileCount {
        path: String,
        tiles: usize,
        grid: usize,
    },
    NoRenderer,
    SharedFolder {
        path: String,
    },
    Cancelled,
    NoFrameRender {
        path: String,
    },
    InternalFault {
        subject: String,
        detail: String,
    },
    VectorFormat {
        path: String,
    },
    SvgPages {
        path: String,
        pages: usize,
    },
    VectorPoint,
    VectorRaster,
    NoPage {
        path: String,
    },
    RecordedNoPicture,
    RecordedSize {
        path: String,
        width: u32,
        height: u32,
        page_width: u32,
        page_height: u32,
    },
    PageSerialize {
        detail: String,
    },
    PageParse {
        detail: String,
    },
    PageUtf8 {
        path: String,
        detail: String,
    },
    RecordedBitmap,
    SheetEmpty,
    CellNucleus,
    PairChannels {
        channels: usize,
        first: usize,
        second: usize,
    },
    ColocIntensity,
    DistanceProfileEmpty,
    DistanceProfileMemory {
        voxels: u64,
    },
    DistanceProfileKind {
        name: String,
    },
    NoOverlap,
    MaskNoVoxel,
    MaskFrames {
        masked: u32,
        frames: u32,
    },
    ChannelRequested {
        channels: usize,
        channel: usize,
    },
    DetectIntensity,
    FilamentTooLarge,
    FilamentTooSmall,
    OneFrameAlign,
    ReferenceFrame {
        frames: u32,
        reference: u32,
    },
    FrameOutside {
        frames: u32,
        frame: u32,
    },
    AlignIntensity,
    TooSmallAlign,
    OneChannelAlign,
    ReferenceChannel {
        channels: usize,
        reference: usize,
    },
    ChannelAlignIntensity {
        channel: String,
    },
    AlignStructure {
        first: String,
        second: String,
    },
    EditFrame {
        frame: u32,
    },
    EditNoObjects {
        frame: u32,
    },
    MaskSurfaceOnly,
    StrokeNoSurface {
        frame: u32,
        stroke: usize,
    },
    LevelMissing {
        level: usize,
    },
    WandUnclosed,
    ChannelMissing {
        channel: usize,
    },
    MaskRebuild {
        voxels: u64,
    },
    MaskClosed,
    SurfaceMergeOnly,
    NoVoxelTrace,
    MembraneIntensity,
    CellSurface,
    GrowTooLarge,
    SegmentFailed {
        detail: String,
    },
    SegmentMemory {
        gibibytes: f64,
    },
    SeedEveryFrame,
    SeedNoObject,
    BeadMissing {
        channel: usize,
    },
    NoLabelImage {
        name: String,
    },
    LabelGrid {
        name: String,
        held: String,
        dataset: String,
    },
    LabelSlip {
        name: String,
        slip: f32,
    },
    GraphNotSurface,
    GraphNotFilament,
    GraphNoIntensity {
        node: String,
    },
    TileExtent,
    SuperResolutionFormat {
        extension: String,
    },
    SuperResolutionExtension,
    ComposeEmpty,
    ComposeTiff,
    RenderedMapped,
    LevelOverlap {
        level: usize,
    },
    NoChannelExport,
    NoStoredLevel,
    ArchiveExtension {
        path: String,
    },
    ExportChannel {
        channel: usize,
    },
    ExportLevel {
        level: usize,
    },
    VoxelTypes {
        held: String,
        format: String,
    },
    LabelLimit {
        name: String,
        labels: usize,
        limit: u32,
    },
    TiffLabels {
        labels: usize,
    },
    TiffDepth {
        level: usize,
        planes: u32,
        depth: u32,
    },
    MeshNoSet,
    MeshFrame {
        name: String,
        time: u32,
    },
    LabelLevel,
    LabelFrameEmpty {
        time: u32,
    },
    NoMeasurementPoint,
    CacheLabels,
    CacheChannels,
    CacheMeasure,
    OperatorHalo {
        name: String,
    },
    ThresholdValue {
        name: String,
    },
    MedianRadius {
        name: String,
    },
    MorphologyRadius {
        name: String,
    },
    EnhanceSigma {
        name: String,
    },
    ManualLabelKind {
        name: String,
    },
    ManualLabelName,
    ManualLabelDuplicate {
        name: String,
    },
    ManualLabelLimit {
        limit: usize,
    },
    ManualLabelColumn {
        name: String,
    },
    ManualLabelObject {
        time: u32,
        object: u32,
    },
    ManualLabelCode {
        code: u32,
    },
    ComponentsPresence {
        name: String,
    },
    NotOperator {
        name: String,
    },
    OperatorReadsDataset {
        name: String,
    },
    RestoreStored,
    RestoreIntensity,
    RatioChannels,
    LinearEmpty,
    LinearChannels,
    DerivedLevel {
        level: usize,
    },
    StoredChannels {
        stored: usize,
        channel: usize,
    },
    RegionOutside,
    BleachStored,
    MaskedEmpty {
        set: String,
        mask: String,
    },
    CellNoNucleus {
        name: String,
    },
    TrackImport,
    NoLabelImageNamed,
    LocalizationEmpty {
        name: String,
    },
    LocalizationDetectEmpty {
        name: String,
    },
    PhotonMissing {
        name: String,
    },
    NoLocalizationTable {
        name: String,
    },
    CompositionMissing {
        key: String,
    },
    CompositionTable {
        key: String,
    },
    ClusterLeft {
        name: String,
    },
    MoleculeNone {
        name: String,
    },
    NoEdits {
        name: String,
    },
    ObjectsNone {
        name: String,
    },
    LabelObjects {
        name: String,
    },
    LabelHidden {
        name: String,
    },
    LabelLocal,
    LabelAddress {
        limit: u32,
    },
    ColocNoResult {
        first: String,
        second: String,
    },
    ObjectColocNone {
        name: String,
    },
    ObjectColocNoResult {
        name: String,
    },
    LeftScene {
        name: String,
    },
    SetLeft,
    TableUngrouped {
        set: String,
    },
    PoseMissing,
    ExportResidency {
        width: u32,
        height: u32,
        bricks: usize,
        level: usize,
        capacity: usize,
    },
    ImageOneFrame,
    LineageOneFrame,
    LineageBackdrop,
    ChartOneFrame,
    ChartBackdrop,
    TextureMemory {
        width: u32,
        height: u32,
        gibibytes: u32,
    },
    OutputSize {
        width: u32,
        height: u32,
    },
    StillFormat {
        path: String,
    },
    ReadbackEightBit,
    ReadbackMemory {
        width: u32,
        height: u32,
        mebibytes: u32,
        limit: u32,
    },
    VectorNoRenderer,
    VectorOneFrame,
    PixelLimit {
        width: u32,
        height: u32,
        limit: u32,
    },
    SurfaceLayers {
        frame: u32,
        drawn: usize,
        carried: usize,
        dropped: usize,
    },
    LevelResidency {
        level: usize,
        frame: u32,
        needed: usize,
    },
    StreamResolve,
    SampleCount {
        drawn: usize,
        promised: usize,
    },
    ReadbackStalled,
    BlackFrame,
    LevelAddress {
        level: usize,
        first: usize,
    },
    TextureBudget {
        width: u32,
        height: u32,
        own: f64,
        consumers: f64,
        allowance: f64,
    },
    LineageSetMissing,
    LineageNone {
        name: String,
    },
    LineageFrame {
        name: String,
        frames: usize,
    },
    LineagePoints {
        tracks: usize,
        wide: u32,
        tall: u32,
        width: u32,
        height: u32,
    },
    TruncationShow {
        level: usize,
        shown: usize,
        total: usize,
    },
    TruncationWait {
        level: usize,
        waiting: usize,
        total: usize,
    },
    CurationRemovedFrames,
    CurationHiddenFrames,
    TrackEditFrame {
        frame: u32,
        frames: usize,
    },
    JoinTimeAxis,
    DivisionTimeAxis,
    DivisionTwoDaughters,
    ReparentTimeAxis,
    MergeTimeAxis,
    MergeTwoParents,
    FrameMergeKind,
    SetMergeItself,
    MergeSourceMissing,
    MergeTargetMissing,
    SetMergeKind,
    MergeFiltered,
    MergeDerived,
    MergeSeeded,
    MergeSeedCycle,
    SetFramesMismatch {
        name: String,
    },
    SetAlignmentMismatch {
        name: String,
    },
    SetResolutionMismatch {
        name: String,
    },
    CellNucleusMissing {
        name: String,
    },
    CellNucleusFrame {
        name: String,
        time: u32,
    },
    CellNucleusIndex {
        name: String,
        nucleus: u32,
        cell: usize,
        time: u32,
        held: usize,
    },
    NucleusLeft {
        nucleus: u32,
        cell: usize,
    },
    ChannelLimit {
        base: usize,
        limit: usize,
    },
    DerivedOutsideDataset,
    DerivedNameMismatch {
        derived: String,
        channel: String,
    },
    DerivedNameRepeat {
        name: String,
    },
    DerivedReadsForward {
        name: String,
    },
    RatioReadsForward {
        name: String,
    },
    RatioSelfDivide {
        name: String,
    },
    MaskSetMissing {
        name: String,
    },
    DistanceSetMissing {
        name: String,
    },
    DistanceSource {
        name: String,
    },
    DistanceRange {
        name: String,
    },
    DerivedReadsMissing {
        name: String,
    },
    DerivedOperandMissing {
        name: String,
        operand: usize,
    },
    MaskChannelDataset,
    MaskSetAbsent,
    MaskNoObjects {
        name: String,
    },
    MaskAlready {
        object: String,
        channel: String,
    },
    MaskChannelBinds,
    DerivedReadsDataset,
    RatioReadsDataset,
    RatioDistinct,
    DerivedHeld {
        name: String,
    },
    RemoveDerivedOnly,
    DerivedReadByDerived,
    DerivedMeasured,
    DerivedAligned,
    OperatorDerivedOnly,
    DerivedMissing,
    OperatorIntensity {
        name: String,
    },
    OperatorKind {
        name: String,
    },
    DerivedMasksMerge,
    DeleteFrameMissing {
        time: u32,
    },
    DeleteObjectMissing {
        time: u32,
        object: u32,
    },
    KeepCountMismatch {
        time: u32,
        held: usize,
        named: usize,
    },
    ObjectRetain {
        time: u32,
        detail: String,
    },
    EditRetain {
        time: u32,
        detail: String,
    },
    CellRescale,
    FilterSourceLeft {
        name: String,
    },
    FilterKeepsNone {
        derived: String,
        source: String,
    },
    BooleanSameSource,
    BooleanKind {
        name: String,
    },
    BooleanChannels {
        name: String,
    },
    BooleanSourceLeft {
        name: String,
    },
    RecalibrationBlocked {
        work: String,
    },
    RecalibrationScaling {
        blocked: Vec<Fault>,
    },
    RescaleScalarLength,
    RescaleMaskRadius,
    RescaleSurfaceRadius,
    RescaleFilamentLength,
    RescaleLocalizationLength,
    MaskRadiusAxis,
    RegionRotated,
    MaskRelationLeft {
        name: String,
    },
    MaskRelationMissing {
        source: String,
        target: String,
        time: u32,
    },
    MaskRelationMismatch {
        source: String,
        target: String,
        time: u32,
    },
    ClassifierFeatures,
    ClassifierFeatureSet,
    ClassifierMeasurements,
    ClassifierMeasurement {
        key: String,
    },
    ClassifierRows,
    ClassifierLabels,
    ClassifierSamples {
        minimum: usize,
        classes: usize,
        rows: usize,
    },
    ClassifierKeepFeatures,
    ClassifierClasses,
    ClassifierWeights,
    ClassifierFinite,
    ClassifierPositiveScale,
    ClassifierAccuracy,
    ClassifierMissing {
        name: String,
    },
    ClassifierCorrectionObject {
        object: u32,
    },
    ClassifierPreset {
        detail: String,
    },
    PixelFeatures,
    PixelFeatureRepeat,
    PixelSmoothSigma,
    PixelClasses,
    PixelSamples {
        minimum: usize,
        classes: usize,
        rows: usize,
    },
    PixelWeights,
    PixelFinite,
    PixelPositiveScale,
    PixelAccuracy,
    PixelStrokeFrame {
        frame: u32,
    },
    PixelStrokeLimit {
        limit: usize,
        points: usize,
    },
    PixelStrokeFinite,
    PixelPreset {
        detail: String,
    },
    PixelChannelMissing {
        name: String,
    },
    FormulaExpression {
        detail: String,
    },
    FormulaKey {
        key: String,
    },
    FormulaDuplicate {
        key: String,
    },
    FormulaMissing {
        key: String,
    },
    TableObjectColumn,
    TableRows,
    TableColumns,
    TableObjectTwice {
        object: u32,
    },
    TableObjectId {
        row: usize,
    },
    PluginInUse {
        name: String,
    },
    RescaleClassifier,
    PointSamplerChannels {
        measured: usize,
        channels: usize,
    },
    FilterColumn {
        key: String,
    },
    LassoColumn {
        key: String,
    },
    LassoDegenerate,
    BrushRadius,
    BrushPoints,
    WandTolerance,
    MaskStrokeLimit {
        limit: usize,
        points: usize,
    },
    MaskStrokeFinite,
    MergeAnchors {
        frame: u32,
        anchors: usize,
    },
    SplitAnchors {
        frame: u32,
        anchors: usize,
    },
    FrameInterval,
    TrackInterval,
    TrackIdTwice,
    TrackNoNodes,
    TrackConsecutive,
    DetectionOneTrack,
    TrackLinkTwice,
    TrackLinkMissing,
    TrackChildOrder,
    TrackLinkDegree,
    TrackDivideMerge,
    TrackLinkKind,
    DetectionTwice,
    LineageFanIn {
        detection: u32,
        frame: u32,
        sources: usize,
    },
    LineageFanOut {
        detection: u32,
        frame: u32,
        targets: usize,
    },
    LineageCycle,
    LineageDivideMerge,
    LineageLinkKind,
    MaskVoxels {
        voxels: u64,
        radius: f32,
    },
    FilamentRescale,
    ProfileChannels,
    ProfileVoxelSize,
    ProfileOutside,
    ProfileNoVoxel,
    RecoveryStore,
    RecoverySerialize {
        detail: String,
    },
    RecoveryDocument,
    FilterInputNeeded,
    FilterTimepoint,
    ObjectSetBusy,
    MeasurementTableMissing,
    ObjectSetMissing,
    DatasetNotOpen,
    ObjectTracksMissing,
    FilterKeepsNoObject,
    ObjectSetNoFilter,
    EditSceneLeft,
    ObjectSetEditsMissing,
    SurfaceEditedSet,
    FilamentEditedSet,
    EditSurfaceTwice,
    MergeTwoSurfaces,
    EditNoSurface,
    SurfaceEditKindOnly,
    SurfaceEditMissing {
        time: u32,
        surfaces: usize,
    },
    FilamentEditKindOnly,
    FilamentEditMissing {
        time: u32,
        filaments: usize,
    },
    FilamentEditValue {
        verb: String,
    },
    FilamentEditBranch {
        verb: String,
        frame: u32,
    },
    FilamentEditEmpty {
        verb: String,
        frame: u32,
    },
    SpineEditedSet,
    SpineEditKindOnly,
    SpineEditMissing {
        time: u32,
        spines: usize,
    },
    SpineEditValue {
        verb: String,
    },
    SpineEditEmpty {
        verb: String,
    },
    SpineSourceOnly,
    SpotEditedSet,
    SpotEditKindOnly,
    SpotEditMissing {
        time: u32,
        spots: usize,
    },
    SpotEditValue {
        verb: String,
    },
    EditSurfacesFrame,
    FilterObjectSet,
    FilterColumnIndex,
    LassoPolygon,
    EditSetLeft,
    DatasetBeforePaint,
    ExportAlreadyRunning,
    LocalizationSpotExport,
    LocalizationExtension {
        path: String,
    },
    LabelExportRunning,
    LabelDetection,
    LabelNoZarr,
    GeffObjectsEmpty {
        name: String,
    },
    GeffSurfaceMissing {
        object: usize,
    },
    GeffCellMissing {
        object: usize,
    },
    GeffFilamentMissing {
        object: usize,
    },
    GeffMeshAbsent,
    GeffObjectMesh {
        object: usize,
    },
    SampleNoTriangle,
    SampleNoEdge,
    SampleExtent,
    SampleFiniteExtent,
    SampleObjectOutside,
    SuperresTableAbsent,
    SuperresSlice {
        slices: usize,
        slice: usize,
    },
    SuperresComposeTwo,
    LocalizationNoFrames,
    LocalizationTableRender,
    LocalizationTableExport,
    LocalizationTableCluster,
    SuperresSpotSet,
    LocalizationCamera,
    DatasetStillOpening,
    DatasetBeforeAnalysis,
    MoleculeSpotSet,
    DatasetBeforeCapture,
    DatasetBeforeProtocol,
    ImarisChannels,
    DatasetChannels {
        count: usize,
        limit: usize,
    },
    DatasetFingerprint {
        detail: String,
    },
    ImportsObjects {
        path: String,
        detail: String,
    },
    ProjectFormat {
        path: String,
        detail: String,
    },
    StitchGrid {
        columns: usize,
        rows: usize,
        tiles: usize,
    },
    ImportFramesGeometry,
    MeshVertexLimit,
    SurfaceTriangleVertex,
    ProtocolChannelLimit {
        derived: usize,
        base: usize,
        limit: usize,
    },
    ObjectMixedFrames,
    FilamentLength,
    SurfaceEmpty,
    SurfaceEnclosesNoVolume,
    SurfaceExtentDegenerate,
    ObjectHoldsNoMesh,
    ObjectsHoldNoMesh {
        count: usize,
    },
    MeshExports {
        detail: String,
    },
    PackageExists {
        path: String,
    },
    ProtocolRemovedFrame {
        frame: u32,
        frames: usize,
    },
    ProtocolHiddenFrame {
        frame: u32,
        frames: usize,
    },
    TrackEditObject {
        frame: u32,
        position: [f32; 3],
    },
    MaskEditMode {
        mode: String,
    },
    DeformLatticeMissing {
        frame: usize,
    },
    DeformLatticeCount {
        frame: usize,
        nodes: u64,
        lattice: u64,
    },
    RegistrationLatticeMissing {
        channel: usize,
    },
    RegistrationLatticeCount {
        channel: usize,
        nodes: u64,
        lattice: u64,
    },
    External {
        detail: String,
    },
    TimeStillOnly,
    LineageNoCamera,
    LineageNoTransparency,
    LineageNoHeight,
    SequenceFolderExists {
        path: String,
    },
    DatasetNoFrames,
    LineagePageFormat,
    RenderFormat {
        extension: String,
    },
    InputMissing {
        path: String,
    },
    OpenTimeout {
        path: String,
        seconds: u64,
    },
    NoViewNamed {
        path: String,
        view: String,
    },
    NoObjectSetNamed {
        path: String,
        set: String,
    },
    NoTrackedLineage {
        name: String,
    },
    ChannelsOpening {
        path: String,
    },
    CouldNotOpen {
        path: String,
    },
    FiducialBeads {
        minimum: usize,
        reference: usize,
        moving: usize,
    },
    FiducialPairs {
        pairs: usize,
        reach: f32,
    },
    FiducialFinite,
    FiducialField,
    DriftOneFrame,
    DriftReference {
        frames: usize,
        reference: u32,
    },
    DriftPoints {
        points: usize,
    },
    DriftReferenceEmpty,
    DriftUnresolved {
        solved: usize,
        segments: usize,
        frames: usize,
    },
    DriftNonFinite,
    FilamentSheet,
    FilamentTooDense {
        object: usize,
    },
    SeedMiss {
        seed: usize,
    },
    SeedShared {
        seed: usize,
    },
    SurfaceTooLarge,
    SurfaceMemory {
        volume: u64,
        working: u64,
        budget: u64,
    },
    SurfaceTileMemory {
        tile: usize,
        bytes: u64,
        budget: u64,
    },
    SurfaceFragment {
        bytes: u64,
        limit: u64,
    },
    SeedsShareBasin {
        first: usize,
        second: usize,
    },
    SeedObjectLost {
        seed: usize,
    },
    SurfaceEditAnchor {
        verb: String,
        frame: u32,
        anchor: usize,
        anchors: usize,
    },
    SurfaceEditCollision {
        verb: String,
        frame: u32,
    },
    SurfaceNoBasins,
    SurfaceObject {
        object: usize,
    },
    ObjectBasins,
    SeededMergeSplit,
    SurfaceNoTopology,
    ObjectOneBasin,
    ObjectNoTriangles {
        object: usize,
    },
}

impl Fault {
    pub fn external(detail: impl Into<String>) -> Self {
        Self::External {
            detail: detail.into(),
        }
    }

    pub fn text(&self) -> String {
        match self {
            Self::Read { path, detail } => format!("failed to read {path}: {detail}"),
            Self::Write { path, detail } => format!("failed to write {path}: {detail}"),
            Self::Create { path, detail } => format!("failed to create {path}: {detail}"),
            Self::Remove { path, detail } => format!("failed to remove {path}: {detail}"),
            Self::Seek { path, detail } => format!("failed to seek {path}: {detail}"),
            Self::InvalidCorrection { path, detail } => format!("{path} is not a valid correction: {detail}"),
            Self::InvalidRunRecord { path, detail } => format!("{path} is not a valid run record: {detail}"),
            Self::RunRecordVersion { path } => format!("{path} was written by another version of the run record"),
            Self::NoRunRecord { path } => format!("{path} holds no run record"),
            Self::RunRecordReopen { title } => format!("the run record names the dataset {title} it cannot reopen"),
            Self::RunRecordStatus { status, title } => format!("the run record holds the status {status} of {title}"),
            Self::RunProtocolUnreadable { detail } => format!("the run carries no readable protocol: {detail}"),
            Self::RunRecordDataset { key, scene } => format!("the run record does not name the dataset {key} scene {scene}"),
            Self::Serialize { detail } => format!("the record does not serialize: {detail}"),
            Self::TileCount { path, tiles, grid } => format!("{path} holds {tiles} tiles and the grid names {grid}"),
            Self::NoRenderer => "the protocol requests captures but this run carries no renderer"
                    .to_string(),
            Self::SharedFolder { path } => format!("two datasets share the output folder {path}"),
            Self::Cancelled => "the operation was cancelled".to_string(),
            Self::NoFrameRender { path } => format!("{path} holds no frame to render"),
            Self::InternalFault { subject, detail } => format!("{subject} failed after an internal fault: {detail}"),
            Self::VectorFormat { path } => format!("a vector page is saved as SVG or PDF, not `{path}`"),
            Self::SvgPages { path, pages } => format!("{path} is written as SVG one page at a time, not {pages} pages"),
            Self::VectorPoint => "a vector page covers at least one point".to_string(),
            Self::VectorRaster => "a vector page holds outlines, lines and fields, not rasters".to_string(),
            Self::NoPage { path } => format!("{path} carries no page to write"),
            Self::RecordedNoPicture => "a recorded page carries no picture to read".to_string(),
            Self::RecordedSize {
                path,
                width,
                height,
                page_width,
                page_height,
            } => format!(
                    "the recorded picture {path} spans {width} by {height}, not the page's {page_width} by {page_height}"
                ),
            Self::PageSerialize { detail } => format!("a page cannot be recorded: {detail}"),
            Self::PageParse { detail } => format!("a recorded page cannot be read: {detail}"),
            Self::PageUtf8 { path, detail } => format!("{path} holds no recorded page: {detail}"),
            Self::RecordedBitmap => "a raster is not part of a recorded vector page".to_string(),
            Self::SheetEmpty => {
                    "the quality sheet found no dataset snapshot to draw, so the batch wrote none"
                        .to_string()
                }
            Self::CellNucleus => "cells grow from a nucleus object set".to_string(),
            Self::PairChannels {
                channels,
                first,
                second,
            } => format!(
                    "the dataset has {channels} channels but the pair names {first} and {second}"
                ),
            Self::ColocIntensity => "the selected channels have no intensity range to colocalize".to_string(),
            Self::DistanceProfileEmpty => "the object set holds no voxel to profile".to_string(),
            Self::DistanceProfileMemory { voxels } => format!("the distance profile needs {voxels} voxels in one grid, beyond its limit"),
            Self::DistanceProfileKind { name } => format!("{name} holds no surfaces, spots, filaments or cells to profile"),
            Self::NoOverlap => "the region does not overlap the dataset".to_string(),
            Self::MaskNoVoxel => "the analysis mask covers no voxels of the colocalization region"
                    .to_string(),
            Self::MaskFrames { masked, frames } => format!(
                    "the object masks cover {masked} frames and the dataset holds {frames}"
                ),
            Self::ChannelRequested { channels, channel } => format!(
                    "the dataset has {channels} channels but channel {channel} was requested"
                ),
            Self::DetectIntensity => "the selected channel has no intensity range to detect".to_string(),
            Self::FilamentTooLarge => "the dataset is too large to trace filaments at any resolution level"
                    .to_string(),
            Self::FilamentTooSmall => "the dataset is too small to trace filaments".to_string(),
            Self::OneFrameAlign => "the dataset holds one frame to align".to_string(),
            Self::ReferenceFrame { frames, reference } => format!(
                    "the dataset holds {frames} frames but frame {reference} was requested as the reference"
                ),
            Self::FrameOutside { frames, frame } => format!("the dataset holds {frames} frames but frame {frame} was requested"),
            Self::AlignIntensity => "the selected channel has no intensity range to align".to_string(),
            Self::TooSmallAlign => "the dataset is too small to align".to_string(),
            Self::OneChannelAlign => "the dataset holds one channel to align".to_string(),
            Self::ReferenceChannel {
                channels,
                reference,
            } => format!(
                    "the dataset has {channels} channels but channel {reference} was requested as the reference"
                ),
            Self::ChannelAlignIntensity { channel } => format!("the channel {channel} has no intensity range to align"),
            Self::AlignStructure { first, second } => format!(
                    "the channel {first} shares too little structure with {second} to align"
                ),
            Self::EditFrame { frame } => format!("the edits name frame {frame}, which the object set does not hold"),
            Self::EditNoObjects { frame } => format!("the edits name frame {frame}, which detected no objects"),
            Self::MaskSurfaceOnly => "only surfaces and cells carry an editable mask".to_string(),
            Self::StrokeNoSurface { frame, stroke } => format!(
                    "the mask edits of frame {frame} find no surface for stroke {stroke}"
                ),
            Self::LevelMissing { level } => format!("the dataset holds no resolution level {level}"),
            Self::WandUnclosed => "the magic wand reaches the volume before it closes".to_string(),
            Self::ChannelMissing { channel } => format!("the dataset holds no channel {channel}"),
            Self::MaskRebuild { voxels } => format!(
                    "an edited mask covers {voxels} voxels and cannot rebuild its surface"
                ),
            Self::MaskClosed => "the edited mask closes no surface".to_string(),
            Self::SurfaceMergeOnly => "only surfaces can be merged or split".to_string(),
            Self::NoVoxelTrace => "the dataset holds no voxel to trace a surface from".to_string(),
            Self::MembraneIntensity => "the cell membrane channel has no intensity range".to_string(),
            Self::CellSurface => "the cells grow from a surface object set".to_string(),
            Self::GrowTooLarge => "the dataset is too large to grow cells at any resolution level"
                    .to_string(),
            Self::SegmentFailed { detail } => format!("the segmentation model failed: {detail}"),
            Self::SegmentMemory { gibibytes } => format!(
                    "the segmentation plan cannot claim the {gibibytes:.1} GiB of graphics memory it needs"
                ),
            Self::SeedEveryFrame => "the seed points cover every frame of the dataset".to_string(),
            Self::SeedNoObject => "the seed points mark no object".to_string(),
            Self::BeadMissing { channel } => format!("the channel {channel} carries no bead to register"),
            Self::NoLabelImage { name } => format!("the dataset holds no label image named {name}"),
            Self::LabelGrid {
                name,
                held,
                dataset,
            } => format!(
                    "the label image {name} samples no grid of the dataset: the label holds {held}, the dataset holds {dataset}"
                ),
            Self::LabelSlip { name, slip } => format!(
                    "the label image {name} sits {slip:.3} voxels off the grid it samples, so its voxels would not line up with the dataset"
                ),
            Self::GraphNotSurface => "a surface graph holds a shape that is not a surface".to_string(),
            Self::GraphNotFilament => "a filament graph holds a shape that is not a filament".to_string(),
            Self::GraphNoIntensity { node } => format!("the graph carries no intensities for node {node}"),
            Self::TileExtent => "the sampled tile disagrees with its extent".to_string(),
            Self::SuperResolutionFormat { extension } => format!(
                    "a super-resolution image writes a PNG or an OME-TIFF, not `.{extension}`"
                ),
            Self::SuperResolutionExtension => "a super-resolution image names a file extension to write".to_string(),
            Self::ComposeEmpty => "a composed image layers at least one source".to_string(),
            Self::ComposeTiff => "a composed image writes an OME-TIFF".to_string(),
            Self::RenderedMapped => "a rendered stack keeps its mapped pixels".to_string(),
            Self::LevelOverlap { level } => format!(
                    "the region does not overlap resolution level {level} of the dataset"
                ),
            Self::NoChannelExport => "the dataset holds no channel to export".to_string(),
            Self::NoStoredLevel => "the dataset holds no stored resolution level".to_string(),
            Self::ArchiveExtension { path } => format!("an archive path ends with .ome.zarr or .ome.tif, not {path}"),
            Self::ExportChannel { channel } => format!("the export names no channel {channel}"),
            Self::ExportLevel { level } => format!("the export names no resolution level {level}"),
            Self::VoxelTypes { held, format } => format!(
                    "the dataset stores the voxel types {held} and {format}, which no export channel unites"
                ),
            Self::LabelLimit {
                name,
                labels,
                limit,
            } => format!(
                    "a label image addresses at most {limit} objects, and {name} holds {labels}"
                ),
            Self::TiffLabels { labels } => format!(
                    "an OME-TIFF archive carries no object label layer, and this dataset holds {labels}; export it as OME-Zarr to keep them"
                ),
            Self::TiffDepth {
                level,
                planes,
                depth,
            } => format!(
                    "resolution level {level} stores {planes} planes where level 0 stores {depth}, and an OME-TIFF keeps one depth for every level; export it as OME-Zarr to keep the whole pyramid"
                ),
            Self::MeshNoSet => "the mesh export names no object set".to_string(),
            Self::MeshFrame { name, time } => format!("{name} holds no frame {time}"),
            Self::LabelLevel => "the label image names a level the dataset does not hold".to_string(),
            Self::LabelFrameEmpty { time } => format!("the object set holds no objects at frame {time}"),
            Self::CacheLabels => "the cached surface labels are not unique positive object ids".to_string(),
            Self::CacheChannels => "the cached surface measures another set of channels".to_string(),
            Self::CacheMeasure => "the cached surface does not agree with its measurements".to_string(),
            Self::NoMeasurementPoint => "the scene holds no measurement point to tabulate".to_string(),
            Self::OperatorHalo { name } => format!(
                    "the operator channel {name} needs a halo wider than its volume"
                ),
            Self::ThresholdValue { name } => format!("the threshold channel {name} needs a finite threshold"),
            Self::MedianRadius { name } => format!("the median channel {name} needs a radius inside its volume"),
            Self::MorphologyRadius { name } => format!(
                    "the morphology channel {name} needs a radius inside its volume and halo limit"
                ),
            Self::EnhanceSigma { name } => format!(
                    "the enhancement channel {name} needs a sigma inside its volume and halo limit"
                ),
            Self::ManualLabelKind { name } => format!("the object set {name} does not carry manual labels"),
            Self::ManualLabelName => "a manual label needs a name".to_string(),
            Self::ManualLabelDuplicate { name } => format!("the object set already carries the label {name}"),
            Self::ManualLabelLimit { limit } => format!("an object set carries at most {limit} manual labels"),
            Self::ManualLabelColumn { name } => format!("the object set {name} has no manual label column"),
            Self::ManualLabelObject { time, object } => format!("frame {time} holds no object {object} to label"),
            Self::ManualLabelCode { code } => format!("the manual label code {code} names no listed label"),
            Self::ComponentsPresence { name } => format!("connected components need a presence channel, not {name}"),
            Self::NotOperator { name } => format!("{name} is not an operator channel"),
            Self::OperatorReadsDataset { name } => format!("the operator channel {name} reads a channel of the dataset"),
            Self::RestoreStored => "a restored channel restores a stored channel".to_string(),
            Self::RestoreIntensity => "the restored channel carries no intensity range".to_string(),
            Self::RatioChannels => "a ratio channel divides two distinct channels of the dataset".to_string(),
            Self::LinearEmpty => "a linear channel sums the channels it names".to_string(),
            Self::LinearChannels => "a linear channel sums channels of the dataset".to_string(),
            Self::DerivedLevel { level } => format!("the derived channel has no resolution level {level}"),
            Self::StoredChannels { stored, channel } => format!(
                    "the dataset holds {stored} stored channels and no channel {channel}"
                ),
            Self::RegionOutside => "the requested region lies outside the volume".to_string(),
            Self::BleachStored => "a bleach correction normalizes a stored channel".to_string(),
            Self::MaskedEmpty { set, mask } => format!("the set {set} is masked by {mask}, which detected no objects"),
            Self::CellNoNucleus { name } => format!("the cells {name} grow from no nucleus object set"),
            Self::TrackImport => "imported tracks belong to a single dataset and cannot be batched"
                    .to_string(),
            Self::NoLabelImageNamed => "the object set names no label image".to_string(),
            Self::LocalizationEmpty { name } => format!("the localization table of {name} holds no localization"),
            Self::LocalizationDetectEmpty { name } => format!("detecting {name} found no localization in the image frames"),
            Self::PhotonMissing { name } => format!(
                    "the localization table of {name} carries no photon count to filter"
                ),
            Self::NoLocalizationTable { name } => format!("{name} carries no localization table to render"),
            Self::CompositionMissing { key } => format!("the composition names the missing object set {key}"),
            Self::CompositionTable { key } => format!("the composition names {key}, which carries no localization table"),
            Self::ClusterLeft { name } => format!("{name} left the scene before it clustered"),
            Self::MoleculeNone { name } => format!("the localizations of {name} produced no molecule"),
            Self::NoEdits { name } => format!("{name} carries no edits"),
            Self::ObjectsNone { name } => format!("{name} detected no objects"),
            Self::LabelObjects { name } => format!("{name} holds no objects to label"),
            Self::LabelHidden { name } => format!("{name} hides every object it labels"),
            Self::LabelLocal => "label images are written into local OME-Zarr datasets".to_string(),
            Self::LabelAddress { limit } => format!("a label image addresses at most {limit} objects"),
            Self::ColocNoResult { first, second } => format!("the colocalization of {first} with {second} produced no result"),
            Self::ObjectColocNone { name } => format!("{name} detected no objects to colocalize"),
            Self::ObjectColocNoResult { name } => format!("the object colocalization of {name} produced no result"),
            Self::LeftScene { name } => format!("the object set {name} left the scene"),
            Self::SetLeft => "the object set left the scene".to_string(),
            Self::TableUngrouped { set } => format!("the object set {set} cannot be grouped that way"),
            Self::PoseMissing => "an export holds at least one pose".to_string(),
            Self::ExportResidency {
                width,
                height,
                bricks,
                level,
                capacity,
            } => format!(
                    "a {width} × {height} export shows {bricks} bricks at the coarsest level {level} and the residency holds {capacity}; lower the export width or zoom in"
                ),
            Self::ImageOneFrame => "an image export renders exactly one frame".to_string(),
            Self::LineageOneFrame => "a lineage page highlights exactly one frame".to_string(),
            Self::LineageBackdrop => "a lineage page paints its own backdrop".to_string(),
            Self::ChartOneFrame => "a statistics chart names exactly one frame".to_string(),
            Self::ChartBackdrop => "a statistics chart paints its own backdrop".to_string(),
            Self::OutputSize { width, height } => format!(
                    "an export at {width} × {height} lies outside its supported size; keep both edges between 64 and 16384 pixels"
                ),
            Self::TextureMemory {
                width,
                height,
                gibibytes,
            } => format!(
                    "a sixteen bit still at {width} × {height} needs more than {gibibytes} GiB of texture memory; lower the export width"
                ),
            Self::StillFormat { path } => format!("a still image is saved as PNG or OME-TIFF, not `{path}`"),
            Self::ReadbackEightBit => "an export reads back an eight bit colour target".to_string(),
            Self::ReadbackMemory {
                width,
                height,
                mebibytes,
                limit,
            } => format!(
                    "a {width} × {height} export reads {mebibytes} MiB back at a time and this device holds at most {limit} MiB per buffer; lower the export size"
                ),
            Self::VectorNoRenderer => "a vector page is written without a renderer".to_string(),
            Self::VectorOneFrame => "a vector figure renders exactly one frame".to_string(),
            Self::PixelLimit {
                width,
                height,
                limit,
            } => format!(
                    "a {width} × {height} export exceeds the {limit} pixel limit of this device"
                ),
            Self::SurfaceLayers {
                frame,
                drawn,
                carried,
                dropped,
            } => format!(
                    "frame {frame} of the export draws {drawn} of the {carried} surface layers its scene carries and drops {dropped} of them; the surface budget cannot hold the layers this frame promises"
                ),
            Self::LevelResidency {
                level,
                frame,
                needed,
            } => format!(
                    "the export reached level {level} while frame {frame} needs level {needed}; the residency cannot hold the detail this export promises"
                ),
            Self::StreamResolve => "the export could not resolve the volume being streamed".to_string(),
            Self::SampleCount { drawn, promised } => format!(
                    "the export drew {drawn} of the {promised} samples its frame promises"
                ),
            Self::ReadbackStalled => "the export readback ring stalled".to_string(),
            Self::BlackFrame => {
                    "the captured frame is entirely black: the graphics driver returned an empty frame"
                        .to_string()
                }
            Self::LevelAddress { level, first } => format!(
                    "an export at this size needs level {level} but the renderer addresses levels {first} and coarser"
                ),
            Self::TextureBudget {
                width,
                height,
                own,
                consumers,
                allowance,
            } => format!(
                    "a {width} × {height} export holds {own:.1} MiB of its own textures, the other consumers hold {consumers:.1} MiB and the device allowance holds {allowance:.1} MiB; lower the export size"
                ),
            Self::LineageSetMissing => "the lineage names an object set the scene does not hold".to_string(),
            Self::LineageNone { name } => format!("{name} holds no tracked lineage"),
            Self::LineageFrame { name, frames } => format!("the lineage of {name} names a frame outside the {frames} frames"),
            Self::LineagePoints {
                tracks,
                wide,
                tall,
                width,
                height,
            } => format!(
                    "a lineage of {tracks} tracks spans {wide} × {tall} points, not {width} × {height}"
                ),
            Self::TruncationShow {
                level,
                shown,
                total,
            } => format!(
                    "an export at level {level} shows {shown} bricks and the residency holds {total} of them; lower the export width or zoom in"
                ),
            Self::TruncationWait {
                level,
                waiting,
                total,
            } => format!(
                    "an export at level {level} waits for {waiting} of the {total} bricks it shows; lower the export width or zoom in"
                ),
            Self::TimeStillOnly => "--time names one frame, so it only applies to a still image, a figure or a lineage".to_string(),
            Self::LineageNoCamera => "--view names a camera, which a lineage page does not read".to_string(),
            Self::LineageNoTransparency => "--transparent applies to a rendered image, not a lineage page".to_string(),
            Self::LineageNoHeight => "a lineage page sizes itself to its tracks, so --height does not apply".to_string(),
            Self::SequenceFolderExists { path } => format!("{path} already exists, and a frame sequence writes a new folder"),
            Self::DatasetNoFrames => "the dataset holds no frame to render".to_string(),
            Self::LineagePageFormat => "a lineage page is saved as SVG or PDF".to_string(),
            Self::RenderFormat { extension } => format!(
                    "a render writes PNG, OME-TIFF, SVG, PDF, MP4, MOV or a frame folder, not `.{extension}`"
                ),
            Self::InputMissing { path } => format!("{path} does not exist"),
            Self::OpenTimeout { path, seconds } => format!("{path} did not open within {seconds} seconds"),
            Self::NoViewNamed { path, view } => format!("{path} holds no view named `{view}`"),
            Self::NoObjectSetNamed { path, set } => format!("{path} holds no object set named `{set}`"),
            Self::NoTrackedLineage { name } => format!("`{name}` holds no tracked lineage"),
            Self::ChannelsOpening { path } => format!("{path} has not finished opening its channels"),
            Self::CouldNotOpen { path } => format!("{path} could not be opened"),
            Self::CurationRemovedFrames => "the manual removals cover another set of frames".to_string(),
            Self::CurationHiddenFrames => "the hidden objects cover another set of frames".to_string(),
            Self::TrackEditFrame { frame, frames } => format!("a track edit names the frame {frame} of {frames}"),
            Self::JoinTimeAxis => "a track join follows the time axis".to_string(),
            Self::DivisionTimeAxis => "a division follows the time axis".to_string(),
            Self::DivisionTwoDaughters => "a division names two daughter tracks".to_string(),
            Self::ReparentTimeAxis => "a parent track ends before its daughter starts".to_string(),
            Self::MergeTimeAxis => "a merge follows the time axis".to_string(),
            Self::MergeTwoParents => "a merge names two parent tracks".to_string(),
            Self::FrameMergeKind => "an object frame merges into a frame of its own kind".to_string(),
            Self::SetMergeItself => "an object set merges into another object set".to_string(),
            Self::MergeSourceMissing => "the absorbed object set is missing from the scene".to_string(),
            Self::MergeTargetMissing => "the merged object set is missing from the scene".to_string(),
            Self::SetMergeKind => "an object set merges into a set of its own kind".to_string(),
            Self::MergeFiltered => "an object set that other object sets filter from cannot be merged"
                    .to_string(),
            Self::MergeDerived => "an object set derived from the merged object set cannot be merged into it"
                    .to_string(),
            Self::MergeSeeded => "an object set seeded by the merged object set cannot absorb it"
                    .to_string(),
            Self::MergeSeedCycle => "the merge would close a cycle of seed sources".to_string(),
            Self::SetFramesMismatch { name } => format!("the object set {name} covers another set of frames"),
            Self::SetAlignmentMismatch { name } => format!("the object set {name} stands in another frame"),
            Self::SetResolutionMismatch { name } => format!("the object set {name} detects another resolution"),
            Self::CellNucleusMissing { name } => format!(
                    "the cell object set {name} names no nucleus set the scene still holds"
                ),
            Self::CellNucleusFrame { name, time } => format!(
                    "the cell object set {name} grows from a nucleus set that holds no frame {time}"
                ),
            Self::CellNucleusIndex {
                name,
                nucleus,
                cell,
                time,
                held,
            } => format!(
                    "the cell object set {name} names the nucleus {nucleus} of cell {cell} at frame {time}, and the set it grew from holds {held} other nuclei"
                ),
            Self::NucleusLeft { nucleus, cell } => format!(
                    "the nucleus {nucleus} of cell {cell} left the object set it grew from"
                ),
            Self::ChannelLimit { base, limit } => format!("the dataset holds {base} channels and grana displays at most {limit}"),
            Self::DerivedOutsideDataset => "a derived channel lies outside the dataset".to_string(),
            Self::DerivedNameMismatch { derived, channel } => format!(
                    "the derived channel {derived} does not match the dataset channel {channel}"
                ),
            Self::DerivedNameRepeat { name } => format!("the derived channel {name} repeats a channel name"),
            Self::DerivedReadsForward { name } => format!("the derived channel {name} reads a channel that follows it"),
            Self::RatioReadsForward { name } => format!("the ratio channel {name} divides a channel that follows it"),
            Self::RatioSelfDivide { name } => format!("the ratio channel {name} divides two distinct channels"),
            Self::MaskSetMissing { name } => format!(
                    "the mask channel {name} names an object set that left the scene"
                ),
            Self::DistanceSetMissing { name } => format!(
                    "the distance channel {name} names an object set that left the scene"
                ),
            Self::DistanceSource { name } => format!(
                    "the distance channel {name} derives from a channel that carries no label or mask"
                ),
            Self::DistanceRange { name } => format!(
                    "the distance channel {name} caps its range outside the volume"
                ),
            Self::DerivedReadsMissing { name } => format!(
                    "the derived channel {name} reads a channel the dataset does not hold"
                ),
            Self::DerivedOperandMissing { name, operand } => format!(
                    "the derived channel {name} reads the channel {operand} the dataset does not hold"
                ),
            Self::MaskChannelDataset => "a mask channel masks a channel of the dataset".to_string(),
            Self::MaskSetAbsent => "the masked object set is missing from the scene".to_string(),
            Self::MaskNoObjects { name } => format!("{name} detected no objects to mask"),
            Self::MaskAlready { object, channel } => format!("{object} already masks {channel}"),
            Self::MaskChannelBinds => "a mask channel binds the objects it masks".to_string(),
            Self::DerivedReadsDataset => "a derived channel reads a channel of the dataset".to_string(),
            Self::RatioReadsDataset => "a ratio channel divides a channel of the dataset".to_string(),
            Self::RatioDistinct => "a ratio channel divides two distinct channels".to_string(),
            Self::DerivedHeld { name } => format!("the scene already holds {name}"),
            Self::RemoveDerivedOnly => "only a derived channel can be removed".to_string(),
            Self::DerivedReadByDerived => "a derived channel reads this derived channel".to_string(),
            Self::DerivedMeasured => "an object set measures this derived channel".to_string(),
            Self::DerivedAligned => "the drift correction aligns this derived channel".to_string(),
            Self::OperatorDerivedOnly => "only a derived channel is an operator".to_string(),
            Self::DerivedMissing => "the derived channel is missing from the scene".to_string(),
            Self::OperatorIntensity { name } => format!("the operator channel {name} declares a positive intensity span"),
            Self::OperatorKind { name } => format!("{name} is not the kind of operator this change edits"),
            Self::DerivedMasksMerge => "a mask channel derives from the merged object set".to_string(),
            Self::DeleteFrameMissing { time } => format!("the deleted objects name the frame {time} of no picture"),
            Self::DeleteObjectMissing { time, object } => format!("the frame {time} holds no object {object} of the set"),
            Self::KeepCountMismatch {
                time,
                held,
                named,
            } => format!("the frame {time} holds {held} objects and {named} are named"),
            Self::ObjectRetain { time, detail } => format!("the objects of frame {time} cannot be dropped: {detail}"),
            Self::EditRetain { time, detail } => format!(
                    "the edits of frame {time} cannot drop the objects they hide: {detail}"
                ),
            Self::CellRescale => {
                    "a cell frame is rescaled with the nucleus statistics of the set it grew from"
                        .to_string()
                }
            Self::FilterSourceLeft { name } => format!("{name} filters an object set that left the scene"),
            Self::FilterKeepsNone { derived, source } => format!("the filter of {derived} keeps no object of {source}"),
            Self::BooleanSameSource => "a boolean operation combines one object set with itself".to_string(),
            Self::BooleanKind { name } => format!("the boolean union combines {name} of another object kind"),
            Self::BooleanChannels { name } => format!("the boolean union combines {name} measured in another channel set"),
            Self::BooleanSourceLeft { name } => format!("{name} combines an object set that left the scene"),
            Self::RecalibrationBlocked { work } => format!(
                    "the voxel size cannot change while the scene holds {work}; delete it first"
                ),
            Self::RecalibrationScaling { blocked } => {
                let detail = blocked
                    .iter()
                    .map(|fault| fault.text())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                        "a per-axis voxel size cannot carry {detail}; change the axes together, or discard the results"
                    )
            }
            Self::RescaleScalarLength => "a derived channel with a scalar smoothing or background length".to_string(),
            Self::RescaleMaskRadius => "an analysis mask with a positive radius".to_string(),
            Self::RescaleSurfaceRadius => "a surface object set with a positive opening or closing radius".to_string(),
            Self::RescaleFilamentLength => "a filament object set whose length filter is a scalar length".to_string(),
            Self::RescaleLocalizationLength => "a localization object set with a scalar precision or cluster radius"
                    .to_string(),
            Self::RescaleClassifier => "a pixel classifier with scalar annotations or smoothing".to_string(),
            Self::MaskRadiusAxis => {
                    "the analysis mask radius is one length for every axis, and a per-axis voxel size cannot carry it; set the mask radius to 0 or change the axes together"
                        .to_string()
                }
            Self::RegionRotated => {
                    "the region is rotated away from the voxel axes and the new voxel size cannot re-express it; align the region to the axes first"
                        .to_string()
                }
            Self::MaskRelationLeft { name } => format!(
                    "the analysis mask relates {name} to an object set that left the scene"
                ),
            Self::MaskRelationMissing {
                source,
                target,
                time,
            } => format!(
                    "the analysis mask needs the relation of {source} to {target} at frame {time}"
                ),
            Self::MaskRelationMismatch {
                source,
                target,
                time,
            } => format!(
                    "the relation of {source} to {target} measures other objects at frame {time} than the frame holds"
                ),
            Self::ClassifierFeatures => "a classifier trains on at least one column".to_string(),
            Self::ClassifierFeatureSet => "a classifier trains on distinct numeric columns of its object set".to_string(),
            Self::ClassifierMeasurements => "the object set holds no rows to train on".to_string(),
            Self::ClassifierMeasurement { key } => format!("the table holds no {key} column"),
            Self::ClassifierRows => "a training row lies outside the measurement table".to_string(),
            Self::ClassifierLabels => "a labelled classifier needs a manual label column with at least two classes".to_string(),
            Self::ClassifierSamples {
                minimum,
                classes,
                rows,
            } => format!(
                    "a classifier needs at least {minimum} finite samples in every class across {classes} classes, and the labels keep {rows} objects"
                ),
            Self::ClassifierKeepFeatures => "a classifier keeps at least one column".to_string(),
            Self::ClassifierClasses => "a classifier names at least two distinct non-empty classes".to_string(),
            Self::ClassifierWeights => "a classifier keeps one weight per feature and class".to_string(),
            Self::ClassifierFinite => "a classifier keeps finite coefficients".to_string(),
            Self::ClassifierPositiveScale => "a classifier scales its features by positive factors".to_string(),
            Self::ClassifierAccuracy => "a classifier records a finite accuracy".to_string(),
            Self::ClassifierMissing { name } => format!("the object set {name} has no classifier"),
            Self::ClassifierCorrectionObject { object } => format!("the object set holds no object {object} to correct"),
            Self::ClassifierPreset { detail } => format!("the classifier preset is malformed: {detail}"),
            Self::PixelFeatures => "a pixel classifier reads at least one feature channel".to_string(),
            Self::PixelFeatureRepeat => "a pixel classifier lists each feature channel once".to_string(),
            Self::PixelSmoothSigma => "a smoothed pixel feature blurs by a positive distance".to_string(),
            Self::PixelClasses => "a pixel classifier names at least two distinct non-empty classes".to_string(),
            Self::PixelSamples {
                minimum,
                classes,
                rows,
            } => format!(
                    "a pixel classifier needs at least {minimum} voxels with finite features in every one of {classes} classes, and the annotations keep {rows} voxels"
                ),
            Self::PixelWeights => "a pixel classifier keeps one coefficient per feature and class".to_string(),
            Self::PixelFinite => "a pixel classifier keeps finite coefficients".to_string(),
            Self::PixelPositiveScale => "a pixel classifier scales its features by positive factors".to_string(),
            Self::PixelAccuracy => "a pixel classifier records a finite accuracy".to_string(),
            Self::PixelStrokeFrame { frame } => format!("a pixel annotation names frame {frame} of the dataset"),
            Self::PixelStrokeLimit { limit, points } => format!("a pixel stroke reaches {limit} points and names {points}"),
            Self::PixelStrokeFinite => "a pixel stroke paints finite points".to_string(),
            Self::PixelPreset { detail } => format!("the pixel classifier preset is malformed: {detail}"),
            Self::PixelChannelMissing { name } => format!("the pixel classifier preset names the missing channel {name}"),
            Self::FormulaExpression { detail } => format!("the formula column is invalid: {detail}"),
            Self::FormulaKey { key } => format!("a formula column uses the invalid key {key}"),
            Self::FormulaDuplicate { key } => format!("the formula column {key} repeats a column of its object set"),
            Self::FormulaMissing { key } => format!("the formula reads the missing column {key}"),
            Self::TableObjectColumn => "the table needs an object column named object".to_string(),
            Self::TableRows => "the table holds no rows for this object set".to_string(),
            Self::TableColumns => "the table holds no columns beside the object column".to_string(),
            Self::TableObjectTwice { object } => format!("the table names the object {object} twice"),
            Self::TableObjectId { row } => format!("row {row} does not name a positive object id"),
            Self::PluginInUse { name } => format!("the current analysis uses the plugin {name}"),
            Self::PointSamplerChannels { measured, channels } => format!(
                    "the point sampler measured {measured} channels where the dataset holds {channels}"
                ),
            Self::FilterColumn { key } => format!("the derived object set filters the missing column {key}"),
            Self::LassoColumn { key } => format!("the derived object set gates the missing column {key}"),
            Self::LassoDegenerate => "the derived object set gates a degenerate polygon".to_string(),
            Self::BrushRadius => "a brush stroke carries a positive radius".to_string(),
            Self::BrushPoints => "a brush stroke paints at least one point".to_string(),
            Self::WandTolerance => "a wand stroke carries a unit tolerance".to_string(),
            Self::MaskStrokeLimit { limit, points } => format!("a mask stroke reaches {limit} points and names {points}"),
            Self::MaskStrokeFinite => "a mask stroke paints finite points".to_string(),
            Self::MergeAnchors { frame, anchors } => format!(
                    "a merge of frame {frame} joins at least two objects and names {anchors}"
                ),
            Self::SplitAnchors { frame, anchors } => format!(
                    "a split of frame {frame} divides one object and names {anchors}"
                ),
            Self::FrameInterval => "the frame interval is a positive finite duration".to_string(),
            Self::TrackInterval => "the frame interval is a positive duration".to_string(),
            Self::TrackIdTwice => "a track id appears twice".to_string(),
            Self::TrackNoNodes => "a track holds at least one node".to_string(),
            Self::TrackConsecutive => "track nodes follow consecutive frames".to_string(),
            Self::DetectionOneTrack => "every detection belongs to one track".to_string(),
            Self::TrackLinkTwice => "a track link appears twice".to_string(),
            Self::TrackLinkMissing => "a track link names a missing track".to_string(),
            Self::TrackChildOrder => "a child track starts after its parent ends".to_string(),
            Self::TrackLinkDegree => "a track follows at most two tracks and leads to two".to_string(),
            Self::TrackDivideMerge => "a track divides into a merge".to_string(),
            Self::TrackLinkKind => "a track link carries the wrong kind".to_string(),
            Self::DetectionTwice => "a detection appears twice".to_string(),
            Self::LineageFanIn {
                detection,
                frame,
                sources,
            } => format!(
                    "the detection {detection} of the frame {frame} follows {sources} detections"
                ),
            Self::LineageFanOut {
                detection,
                frame,
                targets,
            } => format!(
                    "the detection {detection} of the frame {frame} leads to {targets} detections"
                ),
            Self::LineageCycle => "the detections of a lineage form a cycle".to_string(),
            Self::LineageDivideMerge => "a detection divides into a merge".to_string(),
            Self::LineageLinkKind => "a lineage link carries a kind its detections do not hold".to_string(),
            Self::MaskVoxels { voxels, radius } => format!(
                    "the analysis mask holds {voxels} voxels and cannot grow by {radius} µm"
                ),
            Self::FilamentRescale => {
                    "the filament set keeps no centreline to measure its lengths from, so a per-axis voxel size cannot carry it"
                        .to_string()
                }
            Self::ProfileChannels => "a profile samples at least one channel".to_string(),
            Self::ProfileVoxelSize => "the dataset declares a positive voxel size".to_string(),
            Self::ProfileOutside => "a profile segment falls outside the dataset".to_string(),
            Self::ProfileNoVoxel => "a profile segment covers no voxel".to_string(),
            Self::RecoveryStore => "the recovery store is not available".to_string(),
            Self::RecoverySerialize { detail } => format!("the recovery does not serialize: {detail}"),
            Self::RecoveryDocument => "the analysis holds no recoverable document".to_string(),
            Self::FilterInputNeeded => "a statistics filter or lasso is needed".to_string(),
            Self::FilterTimepoint => "objects cannot be filtered by a timepoint table".to_string(),
            Self::ObjectSetBusy => "the object set is busy with an analysis".to_string(),
            Self::MeasurementTableMissing => "the object set holds no measurement table".to_string(),
            Self::ObjectSetMissing => "the object set is missing from the scene".to_string(),
            Self::DatasetNotOpen => "no dataset is open".to_string(),
            Self::ObjectTracksMissing => "the object set carries no tracks".to_string(),
            Self::FilterKeepsNoObject => "the statistics filters keep no object".to_string(),
            Self::ObjectSetNoFilter => "the object set holds no statistics filter".to_string(),
            Self::EditSceneLeft => "the scene left before its edit started".to_string(),
            Self::ObjectSetEditsMissing => "the object set carries no edits".to_string(),
            Self::SurfaceEditedSet => "the object set carries surface edits".to_string(),
            Self::FilamentEditedSet => "the object set carries filament edits".to_string(),
            Self::EditSurfaceTwice => "the surface edit names one surface twice".to_string(),
            Self::MergeTwoSurfaces => "merging needs two distinct surfaces".to_string(),
            Self::EditNoSurface => "the object set holds no surface here".to_string(),
            Self::SurfaceEditKindOnly => "only surfaces can be merged or split".to_string(),
            Self::SurfaceEditMissing { time, surfaces } => format!(
                    "the frame {time} holds {surfaces} surfaces but not the one it edits"
                ),
            Self::FilamentEditKindOnly => "only a filament set can be trimmed, extended or branched".to_string(),
            Self::FilamentEditMissing { time, filaments } => format!(
                    "the frame {time} holds {filaments} filaments but not the one it edits"
                ),
            Self::FilamentEditValue { verb } => format!("the filament {verb} carries a point or radius outside its domain"),
            Self::FilamentEditBranch { verb, frame } => format!("the filament {verb} of frame {frame} finds no branch at the point"),
            Self::FilamentEditEmpty { verb, frame } => format!("the filament {verb} of frame {frame} leaves no filament behind"),
            Self::SpineEditedSet => "the object set carries spine edits".to_string(),
            Self::SpineEditKindOnly => "only a spine set can be edited".to_string(),
            Self::SpineEditMissing { time, spines } => format!("the frame {time} holds {spines} spines but not the one it edits"),
            Self::SpineEditValue { verb } => format!("the spine {verb} carries values outside its domain"),
            Self::SpineEditEmpty { verb } => format!("the spine {verb} leaves no spine behind"),
            Self::SpineSourceOnly => "spines are detected from a filament object set".to_string(),
            Self::SpotEditedSet => "the object set carries spot edits".to_string(),
            Self::SpotEditKindOnly => "only a spot set can be edited".to_string(),
            Self::SpotEditMissing { time, spots } => format!("the frame {time} holds {spots} spots but not the one it edits"),
            Self::SpotEditValue { verb } => format!("the spot {verb} carries values outside its domain"),
            Self::FilterObjectSet => "choose an object set before filtering objects".to_string(),
            Self::FilterColumnIndex => "the statistics filter names a missing column".to_string(),
            Self::LassoPolygon => "the statistics lasso gates a degenerate polygon".to_string(),
            Self::EditSetLeft => "the edited object set left the scene".to_string(),
            Self::DatasetBeforePaint => "open a dataset before painting a mask".to_string(),
            Self::EditSurfacesFrame => "the edited surfaces share no frame".to_string(),
            Self::ExportAlreadyRunning => "an export is already running".to_string(),
            Self::LabelExportRunning => "a label export is already running".to_string(),
            Self::LocalizationSpotExport => "only a spot object set exports localizations".to_string(),
            Self::LocalizationExtension { path } => format!(
                    "a Picasso localization table path ends with .hdf5 or .h5, not {path}"
                ),
            Self::LabelDetection => "the object set is being detected before it is labelled".to_string(),
            Self::LabelNoZarr => "the dataset has no OME-Zarr folder to label".to_string(),
            Self::GeffObjectsEmpty { name } => format!("{name} holds no visible object to export"),
            Self::GeffSurfaceMissing { object } => format!("the surface {object} left its frame"),
            Self::GeffCellMissing { object } => format!("the cell {object} left its frame"),
            Self::GeffFilamentMissing { object } => format!("the filament {object} left its frame"),
            Self::GeffMeshAbsent => "the object frame carries no mesh".to_string(),
            Self::GeffObjectMesh { object } => format!("the object {object} carries no mesh"),
            Self::SampleNoTriangle => "the surface holds no triangle to sample".to_string(),
            Self::SampleNoEdge => "the filament holds no edge to sample".to_string(),
            Self::SampleExtent => "the sampled region disagrees with its extent".to_string(),
            Self::SampleFiniteExtent => "the sampled object holds a finite extent".to_string(),
            Self::SampleObjectOutside => "the sampled object lies outside the dataset".to_string(),
            Self::SuperresTableAbsent => "the object set holds no super-resolution image".to_string(),
            Self::SuperresSlice { slices, slice } => format!(
                    "the super-resolution image holds {slices} slices and slice {slice} is past its deepest"
                ),
            Self::SuperresComposeTwo => {
                    "render at least two localization channels before composing their image"
                        .to_string()
                }
            Self::LocalizationNoFrames => "the localization range holds no frame with localizations".to_string(),
            Self::LocalizationTableRender => "the object set carries no localization table to render".to_string(),
            Self::LocalizationTableExport => "the object set carries no localization table to export".to_string(),
            Self::LocalizationTableCluster => "the object set carries no localization table to cluster".to_string(),
            Self::SuperresSpotSet => "a super-resolution image renders a spot object set".to_string(),
            Self::LocalizationCamera => "the localization table carries no camera pixel".to_string(),
            Self::DatasetStillOpening => "the dataset is still opening".to_string(),
            Self::DatasetBeforeAnalysis => "open a dataset before analysing it".to_string(),
            Self::MoleculeSpotSet => "molecules cluster a spot object set".to_string(),
            Self::DatasetBeforeCapture => "open a dataset before capturing its protocol".to_string(),
            Self::DatasetBeforeProtocol => "open a dataset before applying a protocol".to_string(),
            Self::ImarisChannels => "the Imaris statistics do not measure every channel".to_string(),
            Self::DatasetChannels { count, limit } => format!("the dataset has {count} channels, grana displays at most {limit}"),
            Self::DatasetFingerprint { detail } => format!("the dataset cannot be fingerprinted: {detail}"),
            Self::ImportsObjects { path, detail } => format!("the objects of {path} could not be read: {detail}"),
            Self::ProjectFormat { path, detail } => format!("the project `{path}` is invalid: {detail}"),
            Self::StitchGrid {
                columns,
                rows,
                tiles,
            } => format!("the {columns} × {rows} grid does not cover {tiles} tiles"),
            Self::ImportFramesGeometry => "the object holds no frame with geometry".to_string(),
            Self::MeshVertexLimit => "the surface holds more vertices than a mesh addresses".to_string(),
            Self::SurfaceTriangleVertex => "a surface triangle names a vertex the file does not hold".to_string(),
            Self::ProtocolChannelLimit {
                derived,
                base,
                limit,
            } => format!(
                    "the protocol derives {derived} channels over the {base} stored channels of a dataset that displays at most {limit}"
                ),
            Self::ObjectMixedFrames => "the object holds mixed frames".to_string(),
            Self::FilamentLength => "a filament holds no measurable length".to_string(),
            Self::SurfaceEmpty => "the surface is empty".to_string(),
            Self::SurfaceEnclosesNoVolume => "the surface encloses no volume".to_string(),
            Self::SurfaceExtentDegenerate => "the surface names a degenerate extent".to_string(),
            Self::ObjectHoldsNoMesh => "the object set holds no mesh at this frame".to_string(),
            Self::ObjectsHoldNoMesh { count } => format!("none of the {count} object sets holds a mesh at this frame"),
            Self::MeshExports { detail } => format!("could not write every mesh: {detail}"),
            Self::PackageExists { path } => format!("{path} already exists"),
            Self::ProtocolRemovedFrame { frame, frames } => format!("the protocol removes objects from the frame {frame} of {frames}"),
            Self::ProtocolHiddenFrame { frame, frames } => format!("the protocol hides objects of the frame {frame} of {frames}"),
            Self::TrackEditObject { frame, position } => format!(
                    "the track edit names no object of the frame {frame} near {position:?}"
                ),
            Self::MaskEditMode { mode } => format!("the mask edit carries the unknown mode {mode}"),
            Self::DeformLatticeMissing { frame } => format!("the deformation of frame {frame} names no displacement lattice"),
            Self::DeformLatticeCount {
                frame,
                nodes,
                lattice,
            } => format!(
                    "frame {frame} holds {nodes} displacement nodes and its lattice holds {lattice}"
                ),
            Self::RegistrationLatticeMissing { channel } => format!(
                    "the deformation of channel {channel} names no displacement lattice"
                ),
            Self::RegistrationLatticeCount {
                channel,
                nodes,
                lattice,
            } => format!(
                    "channel {channel} holds {nodes} displacement nodes and its lattice holds {lattice}"
                ),
            Self::FiducialBeads {
                minimum,
                reference,
                moving,
            } => format!(
                    "a fiducial registration reads at least {minimum} beads per channel and the table holds {reference} and {moving}"
                ),
            Self::FiducialPairs { pairs, reach } => format!(
                    "the beads of the two channels share {pairs} positions within {reach:.2} µm to register"
                ),
            Self::FiducialFinite => "a fiducial registration reads finite bead positions".to_string(),
            Self::FiducialField => "the beads span no field to register".to_string(),
            Self::DriftOneFrame => "the object set holds one frame to align".to_string(),
            Self::DriftReference {
                frames,
                reference,
            } => format!(
                    "the object set holds {frames} frames but frame {reference} was requested as the drift reference"
                ),
            Self::DriftPoints { points } => format!("the object set holds {points} localizations, too few to align"),
            Self::DriftReferenceEmpty => "the reference frames hold no localization to pair".to_string(),
            Self::DriftUnresolved {
                solved,
                segments,
                frames,
            } => format!(
                    "the drift is resolved on {solved} of {segments} segments, too few to interpolate across {frames} frames"
                ),
            Self::DriftNonFinite => "the drift estimate carries a non-finite offset".to_string(),
            Self::FilamentSheet => {
                    "the filament mask holds a sheet, and a sheet carries no thinned line to trace"
                        .to_string()
                }
            Self::FilamentTooDense { object } => format!(
                    "the filament {object} outruns the cells an implicit body may hold"
                ),
            Self::SeedMiss { seed } => format!("the seed point {seed} does not mark a solid surface voxel"),
            Self::SeedShared { seed } => format!("the seed point {seed} marks the voxel of another seed point"),
            Self::SurfaceTooLarge => "the dataset is too large to detect surfaces at any resolution level"
                    .to_string(),
            Self::SurfaceMemory {
                volume,
                working,
                budget,
            } => format!(
                    "the surface detection needs {volume} bytes of volume state and {working} bytes of working set, and its budget holds {budget} bytes"
                ),
            Self::SurfaceTileMemory {
                tile,
                bytes,
                budget,
            } => format!(
                    "the surface tile {tile} needs {bytes} bytes at its smallest pad, and a worker holds {budget} bytes"
                ),
            Self::SurfaceFragment { bytes, limit } => {
                    format!("a surface tile grows to {bytes} bytes of fragments beyond the {limit} byte limit")
                }
            Self::SeedsShareBasin { first, second } => format!(
                    "the seed points {first} and {second} share one watershed basin and cannot cut it apart"
                ),
            Self::SeedObjectLost { seed } => format!(
                    "the seed point {seed} no longer marks an object of the detected surface"
                ),
            Self::SurfaceEditAnchor {
                verb,
                frame,
                anchor,
                anchors,
            } => format!(
                    "the {verb} of frame {frame} cannot match its anchor {anchor} of {anchors} to an object of the surface set"
                ),
            Self::SurfaceEditCollision { verb, frame } => format!(
                    "the {verb} of frame {frame} matches two recorded objects to one surface"
                ),
            Self::SurfaceNoBasins => "the surface set names no watershed basins to edit".to_string(),
            Self::SurfaceObject { object } => format!("the surface set holds no object {object}"),
            Self::ObjectBasins => "the object holds no watershed basins to split".to_string(),
            Self::SeededMergeSplit => "a seeded surface cannot be merged or split".to_string(),
            Self::SurfaceNoTopology => "the surface set carries no watershed topology to edit".to_string(),
            Self::ObjectOneBasin => "the object is one watershed basin and cannot be split".to_string(),
            Self::ObjectNoTriangles { object } => format!("the edited object {object} carries no surface triangles"),
            Self::External { detail } => detail.clone(),
        }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text())
    }
}

impl std::error::Error for Fault {}

impl From<String> for Fault {
    fn from(detail: String) -> Self {
        Self::External { detail }
    }
}

impl From<&str> for Fault {
    fn from(detail: &str) -> Self {
        Self::External {
            detail: detail.to_string(),
        }
    }
}
