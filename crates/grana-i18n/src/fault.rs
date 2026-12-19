use crate::Language;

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

    pub fn text(&self, language: Language) -> String {
        let english = language == Language::English;
        match self {
            Self::Read { path, detail } => match english {
                true => format!("failed to read {path}: {detail}"),
                false => format!("读取 {path} 失败：{detail}"),
            },
            Self::Write { path, detail } => match english {
                true => format!("failed to write {path}: {detail}"),
                false => format!("写入 {path} 失败：{detail}"),
            },
            Self::Create { path, detail } => match english {
                true => format!("failed to create {path}: {detail}"),
                false => format!("创建 {path} 失败：{detail}"),
            },
            Self::Remove { path, detail } => match english {
                true => format!("failed to remove {path}: {detail}"),
                false => format!("删除 {path} 失败：{detail}"),
            },
            Self::Seek { path, detail } => match english {
                true => format!("failed to seek {path}: {detail}"),
                false => format!("定位 {path} 失败：{detail}"),
            },
            Self::InvalidCorrection { path, detail } => match english {
                true => format!("{path} is not a valid correction: {detail}"),
                false => format!("{path} 不是有效的修正：{detail}"),
            },
            Self::InvalidRunRecord { path, detail } => match english {
                true => format!("{path} is not a valid run record: {detail}"),
                false => format!("{path} 不是有效的运行记录：{detail}"),
            },
            Self::RunRecordVersion { path } => match english {
                true => format!("{path} was written by another version of the run record"),
                false => format!("{path} 由另一个版本的运行记录写成"),
            },
            Self::NoRunRecord { path } => match english {
                true => format!("{path} holds no run record"),
                false => format!("{path} 中没有运行记录"),
            },
            Self::RunRecordReopen { title } => match english {
                true => format!("the run record names the dataset {title} it cannot reopen"),
                false => format!("运行记录记录了无法重新打开的数据集 {title}"),
            },
            Self::RunRecordStatus { status, title } => match english {
                true => format!("the run record holds the status {status} of {title}"),
                false => format!("运行记录中 {title} 的状态为 {status}"),
            },
            Self::RunProtocolUnreadable { detail } => match english {
                true => format!("the run carries no readable protocol: {detail}"),
                false => format!("运行没有可读取的协议：{detail}"),
            },
            Self::RunRecordDataset { key, scene } => match english {
                true => format!("the run record does not name the dataset {key} scene {scene}"),
                false => format!("运行记录没有名为 {key} 序列 {scene} 的数据集"),
            },
            Self::Serialize { detail } => match english {
                true => format!("the record does not serialize: {detail}"),
                false => format!("记录无法序列化：{detail}"),
            },
            Self::TileCount { path, tiles, grid } => match english {
                true => format!("{path} holds {tiles} tiles and the grid names {grid}"),
                false => format!("{path} 有 {tiles} 块瓦片，网格需要 {grid} 块"),
            },
            Self::NoRenderer => match english {
                true => "the protocol requests captures but this run carries no renderer"
                    .to_string(),
                false => "协议要求抓图，但本次运行没有渲染器".to_string(),
            },
            Self::SharedFolder { path } => match english {
                true => format!("two datasets share the output folder {path}"),
                false => format!("两个数据集共用输出文件夹 {path}"),
            },
            Self::Cancelled => match english {
                true => "the operation was cancelled".to_string(),
                false => "操作已取消".to_string(),
            },
            Self::NoFrameRender { path } => match english {
                true => format!("{path} holds no frame to render"),
                false => format!("{path} 没有可渲染的帧"),
            },
            Self::InternalFault { subject, detail } => match english {
                true => format!("{subject} failed after an internal fault: {detail}"),
                false => format!("{subject} 因内部错误失败：{detail}"),
            },
            Self::VectorFormat { path } => match english {
                true => format!("a vector page is saved as SVG or PDF, not `{path}`"),
                false => format!("矢量页面保存为 SVG 或 PDF，不是 `{path}`"),
            },
            Self::SvgPages { path, pages } => match english {
                true => format!("{path} is written as SVG one page at a time, not {pages} pages"),
                false => format!("{path} 写成 SVG 时一次一页，不能是 {pages} 页"),
            },
            Self::VectorPoint => match english {
                true => "a vector page covers at least one point".to_string(),
                false => "矢量页面至少覆盖一个点".to_string(),
            },
            Self::VectorRaster => match english {
                true => "a vector page holds outlines, lines and fields, not rasters".to_string(),
                false => "矢量页面只容纳轮廓、线条与色块，不能放位图".to_string(),
            },
            Self::NoPage { path } => match english {
                true => format!("{path} carries no page to write"),
                false => format!("{path} 没有可写出的页面"),
            },
            Self::RecordedNoPicture => match english {
                true => "a recorded page carries no picture to read".to_string(),
                false => "记录的页面没有可读取的图片".to_string(),
            },
            Self::RecordedSize {
                path,
                width,
                height,
                page_width,
                page_height,
            } => match english {
                true => format!(
                    "the recorded picture {path} spans {width} by {height}, not the page's {page_width} by {page_height}"
                ),
                false => format!(
                    "记录的图片 {path} 尺寸为 {width} × {height}，不是页面的 {page_width} × {page_height}"
                ),
            },
            Self::PageSerialize { detail } => match english {
                true => format!("a page cannot be recorded: {detail}"),
                false => format!("页面无法记录：{detail}"),
            },
            Self::PageParse { detail } => match english {
                true => format!("a recorded page cannot be read: {detail}"),
                false => format!("记录的页面无法读取：{detail}"),
            },
            Self::PageUtf8 { path, detail } => match english {
                true => format!("{path} holds no recorded page: {detail}"),
                false => format!("{path} 中没有记录的页面：{detail}"),
            },
            Self::RecordedBitmap => match english {
                true => "a raster is not part of a recorded vector page".to_string(),
                false => "位图不属于记录的矢量页面".to_string(),
            },
            Self::SheetEmpty => match english {
                true => {
                    "the quality sheet found no dataset snapshot to draw, so the batch wrote none"
                        .to_string()
                }
                false => "质量拼图没有找到可绘制的数据集快照，本次未写出".to_string(),
            },
            Self::CellNucleus => match english {
                true => "cells grow from a nucleus object set".to_string(),
                false => "细胞从核对象集生长".to_string(),
            },
            Self::PairChannels {
                channels,
                first,
                second,
            } => match english {
                true => format!(
                    "the dataset has {channels} channels but the pair names {first} and {second}"
                ),
                false => format!("数据集有 {channels} 个通道，配对却用了 {first} 与 {second}"),
            },
            Self::ColocIntensity => match english {
                true => "the selected channels have no intensity range to colocalize".to_string(),
                false => "所选通道没有可共定位的强度范围".to_string(),
            },
            Self::DistanceProfileEmpty => match english {
                true => "the object set holds no voxel to profile".to_string(),
                false => "对象集没有可剖面的体素".to_string(),
            },
            Self::DistanceProfileMemory { voxels } => match english {
                true => format!("the distance profile needs {voxels} voxels in one grid, beyond its limit"),
                false => format!("距离剖面需要 {voxels} 个体素的网格，超出上限"),
            },
            Self::DistanceProfileKind { name } => match english {
                true => format!("{name} holds no surfaces, spots, filaments or cells to profile"),
                false => format!("{name} 不含可计算距离剖面的表面、斑点、丝状体或细胞"),
            },
            Self::NoOverlap => match english {
                true => "the region does not overlap the dataset".to_string(),
                false => "区域与数据集不相交".to_string(),
            },
            Self::MaskNoVoxel => match english {
                true => "the analysis mask covers no voxels of the colocalization region"
                    .to_string(),
                false => "分析掩膜没有覆盖共定位区域的任何体素".to_string(),
            },
            Self::MaskFrames { masked, frames } => match english {
                true => format!(
                    "the object masks cover {masked} frames and the dataset holds {frames}"
                ),
                false => format!("对象掩膜覆盖 {masked} 帧，而数据集有 {frames} 帧"),
            },
            Self::ChannelRequested { channels, channel } => match english {
                true => format!(
                    "the dataset has {channels} channels but channel {channel} was requested"
                ),
                false => format!("数据集有 {channels} 个通道，请求的是通道 {channel}"),
            },
            Self::DetectIntensity => match english {
                true => "the selected channel has no intensity range to detect".to_string(),
                false => "所选通道没有可检测的强度范围".to_string(),
            },
            Self::FilamentTooLarge => match english {
                true => "the dataset is too large to trace filaments at any resolution level"
                    .to_string(),
                false => "数据集太大，任何分辨率层级都无法追踪纤维".to_string(),
            },
            Self::FilamentTooSmall => match english {
                true => "the dataset is too small to trace filaments".to_string(),
                false => "数据集太小，无法追踪纤维".to_string(),
            },
            Self::OneFrameAlign => match english {
                true => "the dataset holds one frame to align".to_string(),
                false => "数据集只有一帧，无法对齐".to_string(),
            },
            Self::ReferenceFrame { frames, reference } => match english {
                true => format!(
                    "the dataset holds {frames} frames but frame {reference} was requested as the reference"
                ),
                false => format!("数据集有 {frames} 帧，参考帧却是 {reference}"),
            },
            Self::FrameOutside { frames, frame } => match english {
                true => format!("the dataset holds {frames} frames but frame {frame} was requested"),
                false => format!("数据集有 {frames} 帧，请求的是第 {frame} 帧"),
            },
            Self::AlignIntensity => match english {
                true => "the selected channel has no intensity range to align".to_string(),
                false => "所选通道没有可对齐的强度范围".to_string(),
            },
            Self::TooSmallAlign => match english {
                true => "the dataset is too small to align".to_string(),
                false => "数据集太小，无法对齐".to_string(),
            },
            Self::OneChannelAlign => match english {
                true => "the dataset holds one channel to align".to_string(),
                false => "数据集只有一个通道，无法对齐".to_string(),
            },
            Self::ReferenceChannel {
                channels,
                reference,
            } => match english {
                true => format!(
                    "the dataset has {channels} channels but channel {reference} was requested as the reference"
                ),
                false => format!("数据集有 {channels} 个通道，参考通道却是 {reference}"),
            },
            Self::ChannelAlignIntensity { channel } => match english {
                true => format!("the channel {channel} has no intensity range to align"),
                false => format!("通道 {channel} 没有可对齐的强度范围"),
            },
            Self::AlignStructure { first, second } => match english {
                true => format!(
                    "the channel {first} shares too little structure with {second} to align"
                ),
                false => format!("通道 {first} 与 {second} 的共有结构太少，无法对齐"),
            },
            Self::EditFrame { frame } => match english {
                true => format!("the edits name frame {frame}, which the object set does not hold"),
                false => format!("编辑指向第 {frame} 帧，对象集没有这一帧"),
            },
            Self::EditNoObjects { frame } => match english {
                true => format!("the edits name frame {frame}, which detected no objects"),
                false => format!("编辑指向第 {frame} 帧，该帧没有检测到对象"),
            },
            Self::MaskSurfaceOnly => match english {
                true => "only surfaces and cells carry an editable mask".to_string(),
                false => "只有表面和细胞带有可编辑的掩膜".to_string(),
            },
            Self::StrokeNoSurface { frame, stroke } => match english {
                true => format!(
                    "the mask edits of frame {frame} find no surface for stroke {stroke}"
                ),
                false => format!("第 {frame} 帧的掩膜编辑找不到笔画 {stroke} 对应的表面"),
            },
            Self::LevelMissing { level } => match english {
                true => format!("the dataset holds no resolution level {level}"),
                false => format!("数据集没有分辨率层级 {level}"),
            },
            Self::WandUnclosed => match english {
                true => "the magic wand reaches the volume before it closes".to_string(),
                false => "魔棒在闭合前先触达了体数据边界".to_string(),
            },
            Self::ChannelMissing { channel } => match english {
                true => format!("the dataset holds no channel {channel}"),
                false => format!("数据集没有通道 {channel}"),
            },
            Self::MaskRebuild { voxels } => match english {
                true => format!(
                    "an edited mask covers {voxels} voxels and cannot rebuild its surface"
                ),
                false => format!("编辑后的掩膜覆盖 {voxels} 个体素，无法重建表面"),
            },
            Self::MaskClosed => match english {
                true => "the edited mask closes no surface".to_string(),
                false => "编辑后的掩膜围不出表面".to_string(),
            },
            Self::SurfaceMergeOnly => match english {
                true => "only surfaces can be merged or split".to_string(),
                false => "只有表面可以合并或拆分".to_string(),
            },
            Self::NoVoxelTrace => match english {
                true => "the dataset holds no voxel to trace a surface from".to_string(),
                false => "数据集没有可追踪表面的体素".to_string(),
            },
            Self::MembraneIntensity => match english {
                true => "the cell membrane channel has no intensity range".to_string(),
                false => "细胞膜通道没有强度范围".to_string(),
            },
            Self::CellSurface => match english {
                true => "the cells grow from a surface object set".to_string(),
                false => "细胞从表面对象集生长".to_string(),
            },
            Self::GrowTooLarge => match english {
                true => "the dataset is too large to grow cells at any resolution level"
                    .to_string(),
                false => "数据集太大，任何分辨率层级都无法生长细胞".to_string(),
            },
            Self::SegmentFailed { detail } => match english {
                true => format!("the segmentation model failed: {detail}"),
                false => format!("分割模型失败：{detail}"),
            },
            Self::SegmentMemory { gibibytes } => match english {
                true => format!(
                    "the segmentation plan cannot claim the {gibibytes:.1} GiB of graphics memory it needs"
                ),
                false => format!("分割方案无法申请所需的 {gibibytes:.1} GiB 显存"),
            },
            Self::SeedEveryFrame => match english {
                true => "the seed points cover every frame of the dataset".to_string(),
                false => "种子点覆盖了数据集的每一帧".to_string(),
            },
            Self::SeedNoObject => match english {
                true => "the seed points mark no object".to_string(),
                false => "种子点没有标出任何对象".to_string(),
            },
            Self::BeadMissing { channel } => match english {
                true => format!("the channel {channel} carries no bead to register"),
                false => format!("通道 {channel} 没有可配准的微球"),
            },
            Self::NoLabelImage { name } => match english {
                true => format!("the dataset holds no label image named {name}"),
                false => format!("数据集没有名为 {name} 的标签图像"),
            },
            Self::LabelGrid {
                name,
                held,
                dataset,
            } => match english {
                true => format!(
                    "the label image {name} samples no grid of the dataset: the label holds {held}, the dataset holds {dataset}"
                ),
                false => format!("标签图像 {name} 对不上数据集的网格：标签持有 {held}，数据集持有 {dataset}"),
            },
            Self::LabelSlip { name, slip } => match english {
                true => format!(
                    "the label image {name} sits {slip:.3} voxels off the grid it samples, so its voxels would not line up with the dataset"
                ),
                false => format!("标签图像 {name} 偏离采样网格 {slip:.3} 个体素，体素无法与数据集对齐"),
            },
            Self::GraphNotSurface => match english {
                true => "a surface graph holds a shape that is not a surface".to_string(),
                false => "表面图中含有不是表面的形状".to_string(),
            },
            Self::GraphNotFilament => match english {
                true => "a filament graph holds a shape that is not a filament".to_string(),
                false => "纤维图中含有不是纤维的形状".to_string(),
            },
            Self::GraphNoIntensity { node } => match english {
                true => format!("the graph carries no intensities for node {node}"),
                false => format!("图中节点 {node} 没有强度值"),
            },
            Self::TileExtent => match english {
                true => "the sampled tile disagrees with its extent".to_string(),
                false => "采样瓦片与其范围不一致".to_string(),
            },
            Self::SuperResolutionFormat { extension } => match english {
                true => format!(
                    "a super-resolution image writes a PNG or an OME-TIFF, not `.{extension}`"
                ),
                false => format!("超分辨率图像写成 PNG 或 OME-TIFF，不是 `.{extension}`"),
            },
            Self::SuperResolutionExtension => match english {
                true => "a super-resolution image names a file extension to write".to_string(),
                false => "超分辨率图像需要文件扩展名".to_string(),
            },
            Self::ComposeEmpty => match english {
                true => "a composed image layers at least one source".to_string(),
                false => "合成图像至少叠放一个来源".to_string(),
            },
            Self::ComposeTiff => match english {
                true => "a composed image writes an OME-TIFF".to_string(),
                false => "合成图像写成 OME-TIFF".to_string(),
            },
            Self::RenderedMapped => match english {
                true => "a rendered stack keeps its mapped pixels".to_string(),
                false => "渲染堆栈保留映射后的像素".to_string(),
            },
            Self::LevelOverlap { level } => match english {
                true => format!(
                    "the region does not overlap resolution level {level} of the dataset"
                ),
                false => format!("区域与数据集分辨率层级 {level} 不相交"),
            },
            Self::NoChannelExport => match english {
                true => "the dataset holds no channel to export".to_string(),
                false => "数据集没有可导出的通道".to_string(),
            },
            Self::NoStoredLevel => match english {
                true => "the dataset holds no stored resolution level".to_string(),
                false => "数据集没有已存储的分辨率层级".to_string(),
            },
            Self::ArchiveExtension { path } => match english {
                true => format!("an archive path ends with .ome.zarr or .ome.tif, not {path}"),
                false => format!("归档路径以 .ome.zarr 或 .ome.tif 结尾，不是 {path}"),
            },
            Self::ExportChannel { channel } => match english {
                true => format!("the export names no channel {channel}"),
                false => format!("导出没有名为 {channel} 的通道"),
            },
            Self::ExportLevel { level } => match english {
                true => format!("the export names no resolution level {level}"),
                false => format!("导出没有名为 {level} 的分辨率层级"),
            },
            Self::VoxelTypes { held, format } => match english {
                true => format!(
                    "the dataset stores the voxel types {held} and {format}, which no export channel unites"
                ),
                false => format!("数据集体素类型为 {held} 与 {format}，没有导出通道能统一"),
            },
            Self::LabelLimit {
                name,
                labels,
                limit,
            } => match english {
                true => format!(
                    "a label image addresses at most {limit} objects, and {name} holds {labels}"
                ),
                false => format!("标签图像最多寻址 {limit} 个对象，{name} 有 {labels} 个"),
            },
            Self::TiffLabels { labels } => match english {
                true => format!(
                    "an OME-TIFF archive carries no object label layer, and this dataset holds {labels}; export it as OME-Zarr to keep them"
                ),
                false => format!(
                    "OME-TIFF 归档无法携带对象标签层，而此数据集有 {labels} 个；导出为 OME-Zarr 以保留"
                ),
            },
            Self::TiffDepth {
                level,
                planes,
                depth,
            } => match english {
                true => format!(
                    "resolution level {level} stores {planes} planes where level 0 stores {depth}, and an OME-TIFF keeps one depth for every level; export it as OME-Zarr to keep the whole pyramid"
                ),
                false => format!(
                    "分辨率层级 {level} 存 {planes} 个平面而层级 0 存 {depth} 个，OME-TIFF 要求每层深度一致；导出为 OME-Zarr 以保留完整金字塔"
                ),
            },
            Self::MeshNoSet => match english {
                true => "the mesh export names no object set".to_string(),
                false => "网格导出没有指定对象集".to_string(),
            },
            Self::MeshFrame { name, time } => match english {
                true => format!("{name} holds no frame {time}"),
                false => format!("{name} 没有第 {time} 帧"),
            },
            Self::LabelLevel => match english {
                true => "the label image names a level the dataset does not hold".to_string(),
                false => "标签图像指定的层级不存在于数据集".to_string(),
            },
            Self::LabelFrameEmpty { time } => match english {
                true => format!("the object set holds no objects at frame {time}"),
                false => format!("对象集在第 {time} 帧没有对象"),
            },
            Self::CacheLabels => match english {
                true => "the cached surface labels are not unique positive object ids".to_string(),
                false => "缓存表面的标签不是唯一的正对象编号".to_string(),
            },
            Self::CacheChannels => match english {
                true => "the cached surface measures another set of channels".to_string(),
                false => "缓存表面量测的是另一组通道".to_string(),
            },
            Self::CacheMeasure => match english {
                true => "the cached surface does not agree with its measurements".to_string(),
                false => "缓存表面与其量测不一致".to_string(),
            },
            Self::NoMeasurementPoint => match english {
                true => "the scene holds no measurement point to tabulate".to_string(),
                false => "场景中没有可制表的测量点".to_string(),
            },
            Self::OperatorHalo { name } => match english {
                true => format!(
                    "the operator channel {name} needs a halo wider than its volume"
                ),
                false => format!("算子通道 {name} 需要的晕圈比其体数据还宽"),
            },
            Self::ThresholdValue { name } => match english {
                true => format!("the threshold channel {name} needs a finite threshold"),
                false => format!("阈值通道 {name} 需要有限阈值"),
            },
            Self::MedianRadius { name } => match english {
                true => format!("the median channel {name} needs a radius inside its volume"),
                false => format!("中值通道 {name} 的半径超出体数据范围"),
            },
            Self::MorphologyRadius { name } => match english {
                true => format!(
                    "the morphology channel {name} needs a radius inside its volume and halo limit"
                ),
                false => format!("形态学通道 {name} 的半径超出体数据或晕圈限制"),
            },
            Self::EnhanceSigma { name } => match english {
                true => format!(
                    "the enhancement channel {name} needs a sigma inside its volume and halo limit"
                ),
                false => format!("增强通道 {name} 的尺度超出体数据或晕圈限制"),
            },
            Self::ManualLabelKind { name } => match english {
                true => format!("the object set {name} does not carry manual labels"),
                false => format!("对象集 {name} 不支持手工标签"),
            },
            Self::ManualLabelName => match english {
                true => "a manual label needs a name".to_string(),
                false => "手工标签需要名称".to_string(),
            },
            Self::ManualLabelDuplicate { name } => match english {
                true => format!("the object set already carries the label {name}"),
                false => format!("该对象集已有标签 {name}"),
            },
            Self::ManualLabelLimit { limit } => match english {
                true => format!("an object set carries at most {limit} manual labels"),
                false => format!("一个对象集最多有 {limit} 个手工标签"),
            },
            Self::ManualLabelColumn { name } => match english {
                true => format!("the object set {name} has no manual label column"),
                false => format!("对象集 {name} 尚无手工标签列"),
            },
            Self::ManualLabelObject { time, object } => match english {
                true => format!("frame {time} holds no object {object} to label"),
                false => format!("第 {time} 帧没有可标注的对象 {object}"),
            },
            Self::ManualLabelCode { code } => match english {
                true => format!("the manual label code {code} names no listed label"),
                false => format!("手工标签编号 {code} 不在标签列表中"),
            },
            Self::ComponentsPresence { name } => match english {
                true => format!("connected components need a presence channel, not {name}"),
                false => format!("连通域需要存在语义的二值通道，而不是 {name}"),
            },
            Self::NotOperator { name } => match english {
                true => format!("{name} is not an operator channel"),
                false => format!("{name} 不是算子通道"),
            },
            Self::OperatorReadsDataset { name } => match english {
                true => format!("the operator channel {name} reads a channel of the dataset"),
                false => format!("算子通道 {name} 读取了数据集的通道"),
            },
            Self::RestoreStored => match english {
                true => "a restored channel restores a stored channel".to_string(),
                false => "复原通道只能复原已存储的通道".to_string(),
            },
            Self::RestoreIntensity => match english {
                true => "the restored channel carries no intensity range".to_string(),
                false => "复原通道没有强度范围".to_string(),
            },
            Self::RatioChannels => match english {
                true => "a ratio channel divides two distinct channels of the dataset".to_string(),
                false => "比值通道只能除数据集的两个不同通道".to_string(),
            },
            Self::LinearEmpty => match english {
                true => "a linear channel sums the channels it names".to_string(),
                false => "线性通道求和它指定的通道".to_string(),
            },
            Self::LinearChannels => match english {
                true => "a linear channel sums channels of the dataset".to_string(),
                false => "线性通道求和数据集的通道".to_string(),
            },
            Self::DerivedLevel { level } => match english {
                true => format!("the derived channel has no resolution level {level}"),
                false => format!("派生通道没有分辨率层级 {level}"),
            },
            Self::StoredChannels { stored, channel } => match english {
                true => format!(
                    "the dataset holds {stored} stored channels and no channel {channel}"
                ),
                false => format!("数据集有 {stored} 个存储通道，没有通道 {channel}"),
            },
            Self::RegionOutside => match english {
                true => "the requested region lies outside the volume".to_string(),
                false => "请求的区域超出体数据范围".to_string(),
            },
            Self::BleachStored => match english {
                true => "a bleach correction normalizes a stored channel".to_string(),
                false => "漂白校正只能归一化已存储的通道".to_string(),
            },
            Self::MaskedEmpty { set, mask } => match english {
                true => format!("the set {set} is masked by {mask}, which detected no objects"),
                false => format!("对象集 {set} 被 {mask} 掩膜，而 {mask} 没有检测到对象"),
            },
            Self::CellNoNucleus { name } => match english {
                true => format!("the cells {name} grow from no nucleus object set"),
                false => format!("细胞 {name} 没有可生长的核对象集"),
            },
            Self::TrackImport => match english {
                true => "imported tracks belong to a single dataset and cannot be batched"
                    .to_string(),
                false => "导入的轨迹属于单个数据集，无法批处理".to_string(),
            },
            Self::NoLabelImageNamed => match english {
                true => "the object set names no label image".to_string(),
                false => "对象集没有指定标签图像".to_string(),
            },
            Self::LocalizationEmpty { name } => match english {
                true => format!("the localization table of {name} holds no localization"),
                false => format!("{name} 的定位表没有定位点"),
            },
            Self::LocalizationDetectEmpty { name } => match english {
                true => format!("detecting {name} found no localization in the image frames"),
                false => format!("{name} 的图像帧中没有检测到定位点"),
            },
            Self::PhotonMissing { name } => match english {
                true => format!(
                    "the localization table of {name} carries no photon count to filter"
                ),
                false => format!("{name} 的定位表没有可过滤的光子数"),
            },
            Self::NoLocalizationTable { name } => match english {
                true => format!("{name} carries no localization table to render"),
                false => format!("{name} 没有可渲染的定位表"),
            },
            Self::CompositionMissing { key } => match english {
                true => format!("the composition names the missing object set {key}"),
                false => format!("合成指定了缺失的对象集 {key}"),
            },
            Self::CompositionTable { key } => match english {
                true => format!("the composition names {key}, which carries no localization table"),
                false => format!("合成指定的 {key} 没有定位表"),
            },
            Self::ClusterLeft { name } => match english {
                true => format!("{name} left the scene before it clustered"),
                false => format!("{name} 在聚类前离开了场景"),
            },
            Self::MoleculeNone { name } => match english {
                true => format!("the localizations of {name} produced no molecule"),
                false => format!("{name} 的定位点没有聚出任何分子"),
            },
            Self::NoEdits { name } => match english {
                true => format!("{name} carries no edits"),
                false => format!("{name} 没有编辑"),
            },
            Self::ObjectsNone { name } => match english {
                true => format!("{name} detected no objects"),
                false => format!("{name} 没有检测到对象"),
            },
            Self::LabelObjects { name } => match english {
                true => format!("{name} holds no objects to label"),
                false => format!("{name} 没有可标记的对象"),
            },
            Self::LabelHidden { name } => match english {
                true => format!("{name} hides every object it labels"),
                false => format!("{name} 隐藏了它标记的所有对象"),
            },
            Self::LabelLocal => match english {
                true => "label images are written into local OME-Zarr datasets".to_string(),
                false => "标签图像写入本地 OME-Zarr 数据集".to_string(),
            },
            Self::LabelAddress { limit } => match english {
                true => format!("a label image addresses at most {limit} objects"),
                false => format!("标签图像最多寻址 {limit} 个对象"),
            },
            Self::ColocNoResult { first, second } => match english {
                true => format!("the colocalization of {first} with {second} produced no result"),
                false => format!("{first} 与 {second} 的共定位没有结果"),
            },
            Self::ObjectColocNone { name } => match english {
                true => format!("{name} detected no objects to colocalize"),
                false => format!("{name} 没有检测到可共定位的对象"),
            },
            Self::ObjectColocNoResult { name } => match english {
                true => format!("the object colocalization of {name} produced no result"),
                false => format!("{name} 的对象共定位没有结果"),
            },
            Self::LeftScene { name } => match english {
                true => format!("the object set {name} left the scene"),
                false => format!("对象集 {name} 离开了场景"),
            },
            Self::SetLeft => match english {
                true => "the object set left the scene".to_string(),
                false => "对象集离开了场景".to_string(),
            },
            Self::TableUngrouped { set } => match english {
                true => format!("the object set {set} cannot be grouped that way"),
                false => format!("对象集 {set} 无法按该方式分组"),
            },
            Self::PoseMissing => match english {
                true => "an export holds at least one pose".to_string(),
                false => "导出至少需要一个位姿".to_string(),
            },
            Self::ExportResidency {
                width,
                height,
                bricks,
                level,
                capacity,
            } => match english {
                true => format!(
                    "a {width} × {height} export shows {bricks} bricks at the coarsest level {level} and the residency holds {capacity}; lower the export width or zoom in"
                ),
                false => format!(
                    "{width} × {height} 的导出在最粗层级 {level} 需要 {bricks} 块砖，驻留只能容纳 {capacity} 块；请降低导出宽度或放大画面"
                ),
            },
            Self::ImageOneFrame => match english {
                true => "an image export renders exactly one frame".to_string(),
                false => "图像导出只渲染一帧".to_string(),
            },
            Self::LineageOneFrame => match english {
                true => "a lineage page highlights exactly one frame".to_string(),
                false => "谱系页面只高亮一帧".to_string(),
            },
            Self::LineageBackdrop => match english {
                true => "a lineage page paints its own backdrop".to_string(),
                false => "谱系页面绘制自己的背景".to_string(),
            },
            Self::ChartOneFrame => match english {
                true => "a statistics chart names exactly one frame".to_string(),
                false => "统计图表只指定一帧".to_string(),
            },
            Self::ChartBackdrop => match english {
                true => "a statistics chart paints its own backdrop".to_string(),
                false => "统计图表绘制自己的背景".to_string(),
            },
            Self::OutputSize { width, height } => match english {
                true => format!(
                    "an export at {width} × {height} lies outside its supported size; keep both edges between 64 and 16384 pixels"
                ),
                false => format!(
                    "{width} × {height} 的导出尺寸超出支持范围；两条边请保持在 64 到 16384 像素之间"
                ),
            },
            Self::TextureMemory {
                width,
                height,
                gibibytes,
            } => match english {
                true => format!(
                    "a sixteen bit still at {width} × {height} needs more than {gibibytes} GiB of texture memory; lower the export width"
                ),
                false => format!(
                    "{width} × {height} 的十六位静帧需要超过 {gibibytes} GiB 纹理内存；请降低导出宽度"
                ),
            },
            Self::StillFormat { path } => match english {
                true => format!("a still image is saved as PNG or OME-TIFF, not `{path}`"),
                false => format!("静帧保存为 PNG 或 OME-TIFF，不是 `{path}`"),
            },
            Self::ReadbackEightBit => match english {
                true => "an export reads back an eight bit colour target".to_string(),
                false => "导出回读的是八位颜色目标".to_string(),
            },
            Self::ReadbackMemory {
                width,
                height,
                mebibytes,
                limit,
            } => match english {
                true => format!(
                    "a {width} × {height} export reads {mebibytes} MiB back at a time and this device holds at most {limit} MiB per buffer; lower the export size"
                ),
                false => format!(
                    "{width} × {height} 的导出每次回读 {mebibytes} MiB，此设备每缓冲最多 {limit} MiB；请降低导出尺寸"
                ),
            },
            Self::VectorNoRenderer => match english {
                true => "a vector page is written without a renderer".to_string(),
                false => "写出矢量页面时没有渲染器".to_string(),
            },
            Self::VectorOneFrame => match english {
                true => "a vector figure renders exactly one frame".to_string(),
                false => "矢量图只渲染一帧".to_string(),
            },
            Self::PixelLimit {
                width,
                height,
                limit,
            } => match english {
                true => format!(
                    "a {width} × {height} export exceeds the {limit} pixel limit of this device"
                ),
                false => format!("{width} × {height} 的导出超过此设备 {limit} 像素的上限"),
            },
            Self::SurfaceLayers {
                frame,
                drawn,
                carried,
                dropped,
            } => match english {
                true => format!(
                    "frame {frame} of the export draws {drawn} of the {carried} surface layers its scene carries and drops {dropped} of them; the surface budget cannot hold the layers this frame promises"
                ),
                false => format!(
                    "导出第 {frame} 帧只画出场景 {carried} 个表面层中的 {drawn} 个，丢弃了 {dropped} 个；表面预算装不下这一帧承诺的层数"
                ),
            },
            Self::LevelResidency {
                level,
                frame,
                needed,
            } => match english {
                true => format!(
                    "the export reached level {level} while frame {frame} needs level {needed}; the residency cannot hold the detail this export promises"
                ),
                false => format!(
                    "导出到达层级 {level}，而第 {frame} 帧需要层级 {needed}；驻留装不下这一帧承诺的细节"
                ),
            },
            Self::StreamResolve => match english {
                true => "the export could not resolve the volume being streamed".to_string(),
                false => "导出无法解析正在流式传输的体数据".to_string(),
            },
            Self::SampleCount { drawn, promised } => match english {
                true => format!(
                    "the export drew {drawn} of the {promised} samples its frame promises"
                ),
                false => format!("导出只画出该帧承诺的 {promised} 个采样中的 {drawn} 个"),
            },
            Self::ReadbackStalled => match english {
                true => "the export readback ring stalled".to_string(),
                false => "导出回读环停滞".to_string(),
            },
            Self::BlackFrame => match english {
                true => {
                    "the captured frame is entirely black: the graphics driver returned an empty frame"
                        .to_string()
                }
                false => "抓取的帧全黑：图形驱动返回了空帧".to_string(),
            },
            Self::LevelAddress { level, first } => match english {
                true => format!(
                    "an export at this size needs level {level} but the renderer addresses levels {first} and coarser"
                ),
                false => format!(
                    "此尺寸的导出需要层级 {level}，而渲染器只能寻址层级 {first} 及更粗"
                ),
            },
            Self::TextureBudget {
                width,
                height,
                own,
                consumers,
                allowance,
            } => match english {
                true => format!(
                    "a {width} × {height} export holds {own:.1} MiB of its own textures, the other consumers hold {consumers:.1} MiB and the device allowance holds {allowance:.1} MiB; lower the export size"
                ),
                false => format!(
                    "{width} × {height} 的导出自身占用 {own:.1} MiB 纹理，其他消费方占用 {consumers:.1} MiB，设备配额为 {allowance:.1} MiB；请降低导出尺寸"
                ),
            },
            Self::LineageSetMissing => match english {
                true => "the lineage names an object set the scene does not hold".to_string(),
                false => "谱系指定的对象集不在场景中".to_string(),
            },
            Self::LineageNone { name } => match english {
                true => format!("{name} holds no tracked lineage"),
                false => format!("{name} 没有已追踪的谱系"),
            },
            Self::LineageFrame { name, frames } => match english {
                true => format!("the lineage of {name} names a frame outside the {frames} frames"),
                false => format!("{name} 的谱系指定的帧超出 {frames} 帧范围"),
            },
            Self::LineagePoints {
                tracks,
                wide,
                tall,
                width,
                height,
            } => match english {
                true => format!(
                    "a lineage of {tracks} tracks spans {wide} × {tall} points, not {width} × {height}"
                ),
                false => format!(
                    "{tracks} 条轨迹的谱系覆盖 {wide} × {tall} 个点，不是 {width} × {height}"
                ),
            },
            Self::TruncationShow {
                level,
                shown,
                total,
            } => match english {
                true => format!(
                    "an export at level {level} shows {shown} bricks and the residency holds {total} of them; lower the export width or zoom in"
                ),
                false => format!(
                    "层级 {level} 的导出显示 {shown} 块砖，驻留只能容纳 {total} 块；请降低导出宽度或放大画面"
                ),
            },
            Self::TruncationWait {
                level,
                waiting,
                total,
            } => match english {
                true => format!(
                    "an export at level {level} waits for {waiting} of the {total} bricks it shows; lower the export width or zoom in"
                ),
                false => format!(
                    "层级 {level} 的导出还在等待 {total} 块显示砖中的 {waiting} 块；请降低导出宽度或放大画面"
                ),
            },
            Self::TimeStillOnly => match english {
                true => "--time names one frame, so it only applies to a still image, a figure or a lineage".to_string(),
                false => "--time 指定单帧，只适用于静态图像、插图或谱系图".to_string(),
            },
            Self::LineageNoCamera => match english {
                true => "--view names a camera, which a lineage page does not read".to_string(),
                false => "--view 指定相机，谱系图不读取相机".to_string(),
            },
            Self::LineageNoTransparency => match english {
                true => "--transparent applies to a rendered image, not a lineage page".to_string(),
                false => "--transparent 适用于渲染图像，不适用于谱系图".to_string(),
            },
            Self::LineageNoHeight => match english {
                true => "a lineage page sizes itself to its tracks, so --height does not apply".to_string(),
                false => "谱系图按轨迹自定高度，--height 不适用".to_string(),
            },
            Self::SequenceFolderExists { path } => match english {
                true => format!("{path} already exists, and a frame sequence writes a new folder"),
                false => format!("{path} 已存在，帧序列需要写入新文件夹"),
            },
            Self::DatasetNoFrames => match english {
                true => "the dataset holds no frame to render".to_string(),
                false => "数据集没有可渲染的帧".to_string(),
            },
            Self::LineagePageFormat => match english {
                true => "a lineage page is saved as SVG or PDF".to_string(),
                false => "谱系图保存为 SVG 或 PDF".to_string(),
            },
            Self::RenderFormat { extension } => match english {
                true => format!(
                    "a render writes PNG, OME-TIFF, SVG, PDF, MP4, MOV or a frame folder, not `.{extension}`"
                ),
                false => format!(
                    "渲染输出为 PNG、OME-TIFF、SVG、PDF、MP4、MOV 或帧文件夹，不是 `.{extension}`"
                ),
            },
            Self::InputMissing { path } => match english {
                true => format!("{path} does not exist"),
                false => format!("{path} 不存在"),
            },
            Self::OpenTimeout { path, seconds } => match english {
                true => format!("{path} did not open within {seconds} seconds"),
                false => format!("{path} 未在 {seconds} 秒内打开"),
            },
            Self::NoViewNamed { path, view } => match english {
                true => format!("{path} holds no view named `{view}`"),
                false => format!("{path} 没有名为 `{view}` 的视图"),
            },
            Self::NoObjectSetNamed { path, set } => match english {
                true => format!("{path} holds no object set named `{set}`"),
                false => format!("{path} 没有名为 `{set}` 的对象集"),
            },
            Self::NoTrackedLineage { name } => match english {
                true => format!("`{name}` holds no tracked lineage"),
                false => format!("`{name}` 没有已追踪的谱系"),
            },
            Self::ChannelsOpening { path } => match english {
                true => format!("{path} has not finished opening its channels"),
                false => format!("{path} 尚未完成打开其通道"),
            },
            Self::CouldNotOpen { path } => match english {
                true => format!("{path} could not be opened"),
                false => format!("无法打开 {path}"),
            },
            Self::CurationRemovedFrames => match english {
                true => "the manual removals cover another set of frames".to_string(),
                false => "手动移除覆盖的是另一组帧".to_string(),
            },
            Self::CurationHiddenFrames => match english {
                true => "the hidden objects cover another set of frames".to_string(),
                false => "隐藏对象覆盖的是另一组帧".to_string(),
            },
            Self::TrackEditFrame { frame, frames } => match english {
                true => format!("a track edit names the frame {frame} of {frames}"),
                false => format!("轨迹编辑指定的第 {frame} 帧超出 {frames} 帧范围"),
            },
            Self::JoinTimeAxis => match english {
                true => "a track join follows the time axis".to_string(),
                false => "轨迹连接必须沿时间轴方向".to_string(),
            },
            Self::DivisionTimeAxis => match english {
                true => "a division follows the time axis".to_string(),
                false => "分裂必须沿时间轴方向".to_string(),
            },
            Self::DivisionTwoDaughters => match english {
                true => "a division names two daughter tracks".to_string(),
                false => "分裂需要指定两条子轨迹".to_string(),
            },
            Self::ReparentTimeAxis => match english {
                true => "a parent track ends before its daughter starts".to_string(),
                false => "父轨迹必须在子轨迹开始前结束".to_string(),
            },
            Self::MergeTimeAxis => match english {
                true => "a merge follows the time axis".to_string(),
                false => "合并必须沿时间轴方向".to_string(),
            },
            Self::MergeTwoParents => match english {
                true => "a merge names two parent tracks".to_string(),
                false => "合并需要指定两条父轨迹".to_string(),
            },
            Self::FrameMergeKind => match english {
                true => "an object frame merges into a frame of its own kind".to_string(),
                false => "对象帧只能合并到同类型的帧".to_string(),
            },
            Self::SetMergeItself => match english {
                true => "an object set merges into another object set".to_string(),
                false => "对象集只能合并到另一个对象集".to_string(),
            },
            Self::MergeSourceMissing => match english {
                true => "the absorbed object set is missing from the scene".to_string(),
                false => "被吸收的对象集不在场景中".to_string(),
            },
            Self::MergeTargetMissing => match english {
                true => "the merged object set is missing from the scene".to_string(),
                false => "被合并的对象集不在场景中".to_string(),
            },
            Self::SetMergeKind => match english {
                true => "an object set merges into a set of its own kind".to_string(),
                false => "对象集只能合并到同类型的对象集".to_string(),
            },
            Self::MergeFiltered => match english {
                true => "an object set that other object sets filter from cannot be merged"
                    .to_string(),
                false => "被其他对象集过滤的对象集不能合并".to_string(),
            },
            Self::MergeDerived => match english {
                true => "an object set derived from the merged object set cannot be merged into it"
                    .to_string(),
                false => "从被合并对象集派生的对象集不能合并进它".to_string(),
            },
            Self::MergeSeeded => match english {
                true => "an object set seeded by the merged object set cannot absorb it"
                    .to_string(),
                false => "以被合并对象集为种子的对象集不能吸收它".to_string(),
            },
            Self::MergeSeedCycle => match english {
                true => "the merge would close a cycle of seed sources".to_string(),
                false => "合并会形成种子来源的循环".to_string(),
            },
            Self::SetFramesMismatch { name } => match english {
                true => format!("the object set {name} covers another set of frames"),
                false => format!("对象集 {name} 覆盖的是另一组帧"),
            },
            Self::SetAlignmentMismatch { name } => match english {
                true => format!("the object set {name} stands in another frame"),
                false => format!("对象集 {name} 处于另一个坐标系"),
            },
            Self::SetResolutionMismatch { name } => match english {
                true => format!("the object set {name} detects another resolution"),
                false => format!("对象集 {name} 检测的是另一种分辨率"),
            },
            Self::CellNucleusMissing { name } => match english {
                true => format!(
                    "the cell object set {name} names no nucleus set the scene still holds"
                ),
                false => format!("细胞对象集 {name} 指定的核对象集不在场景中"),
            },
            Self::CellNucleusFrame { name, time } => match english {
                true => format!(
                    "the cell object set {name} grows from a nucleus set that holds no frame {time}"
                ),
                false => format!("细胞对象集 {name} 生长的核对象集没有第 {time} 帧"),
            },
            Self::CellNucleusIndex {
                name,
                nucleus,
                cell,
                time,
                held,
            } => match english {
                true => format!(
                    "the cell object set {name} names the nucleus {nucleus} of cell {cell} at frame {time}, and the set it grew from holds {held} other nuclei"
                ),
                false => format!(
                    "细胞对象集 {name} 引用了第 {time} 帧细胞 {cell} 的核 {nucleus}，而其生长的核对象集只持有另外 {held} 个核"
                ),
            },
            Self::NucleusLeft { nucleus, cell } => match english {
                true => format!(
                    "the nucleus {nucleus} of cell {cell} left the object set it grew from"
                ),
                false => format!("细胞 {cell} 的核 {nucleus} 离开了其生长的对象集"),
            },
            Self::ChannelLimit { base, limit } => match english {
                true => format!("the dataset holds {base} channels and grana displays at most {limit}"),
                false => format!("数据集有 {base} 个通道，grana 最多显示 {limit} 个"),
            },
            Self::DerivedOutsideDataset => match english {
                true => "a derived channel lies outside the dataset".to_string(),
                false => "派生通道超出数据集范围".to_string(),
            },
            Self::DerivedNameMismatch { derived, channel } => match english {
                true => format!(
                    "the derived channel {derived} does not match the dataset channel {channel}"
                ),
                false => format!("派生通道 {derived} 与数据集通道 {channel} 不一致"),
            },
            Self::DerivedNameRepeat { name } => match english {
                true => format!("the derived channel {name} repeats a channel name"),
                false => format!("派生通道 {name} 重复了通道名"),
            },
            Self::DerivedReadsForward { name } => match english {
                true => format!("the derived channel {name} reads a channel that follows it"),
                false => format!("派生通道 {name} 读取了排在它之后的通道"),
            },
            Self::RatioReadsForward { name } => match english {
                true => format!("the ratio channel {name} divides a channel that follows it"),
                false => format!("比值通道 {name} 除了排在它之后的通道"),
            },
            Self::RatioSelfDivide { name } => match english {
                true => format!("the ratio channel {name} divides two distinct channels"),
                false => format!("比值通道 {name} 只能除两个不同的通道"),
            },
            Self::MaskSetMissing { name } => match english {
                true => format!(
                    "the mask channel {name} names an object set that left the scene"
                ),
                false => format!("掩膜通道 {name} 指定的对象集已离开场景"),
            },
            Self::DistanceSetMissing { name } => match english {
                true => format!(
                    "the distance channel {name} names an object set that left the scene"
                ),
                false => format!("距离通道 {name} 指定的对象集已离开场景"),
            },
            Self::DistanceSource { name } => match english {
                true => format!(
                    "the distance channel {name} derives from a channel that carries no label or mask"
                ),
                false => format!("距离通道 {name} 的来源通道不携带标签或掩膜"),
            },
            Self::DistanceRange { name } => match english {
                true => format!(
                    "the distance channel {name} caps its range outside the volume"
                ),
                false => format!("距离通道 {name} 的距离上限超出体积范围"),
            },
            Self::DerivedReadsMissing { name } => match english {
                true => format!(
                    "the derived channel {name} reads a channel the dataset does not hold"
                ),
                false => format!("派生通道 {name} 读取了数据集没有的通道"),
            },
            Self::DerivedOperandMissing { name, operand } => match english {
                true => format!(
                    "the derived channel {name} reads the channel {operand} the dataset does not hold"
                ),
                false => format!("派生通道 {name} 读取了数据集没有的通道 {operand}"),
            },
            Self::MaskChannelDataset => match english {
                true => "a mask channel masks a channel of the dataset".to_string(),
                false => "掩膜通道只能掩膜数据集的通道".to_string(),
            },
            Self::MaskSetAbsent => match english {
                true => "the masked object set is missing from the scene".to_string(),
                false => "被掩膜的对象集不在场景中".to_string(),
            },
            Self::MaskNoObjects { name } => match english {
                true => format!("{name} detected no objects to mask"),
                false => format!("{name} 没有可掩膜的检测对象"),
            },
            Self::MaskAlready { object, channel } => match english {
                true => format!("{object} already masks {channel}"),
                false => format!("{object} 已经掩膜了 {channel}"),
            },
            Self::MaskChannelBinds => match english {
                true => "a mask channel binds the objects it masks".to_string(),
                false => "掩膜通道必须绑定其掩膜的对象".to_string(),
            },
            Self::DerivedReadsDataset => match english {
                true => "a derived channel reads a channel of the dataset".to_string(),
                false => "派生通道只能读取数据集的通道".to_string(),
            },
            Self::RatioReadsDataset => match english {
                true => "a ratio channel divides a channel of the dataset".to_string(),
                false => "比值通道只能除数据集的通道".to_string(),
            },
            Self::RatioDistinct => match english {
                true => "a ratio channel divides two distinct channels".to_string(),
                false => "比值通道只能除两个不同的通道".to_string(),
            },
            Self::DerivedHeld { name } => match english {
                true => format!("the scene already holds {name}"),
                false => format!("场景已持有 {name}"),
            },
            Self::RemoveDerivedOnly => match english {
                true => "only a derived channel can be removed".to_string(),
                false => "只有派生通道可以移除".to_string(),
            },
            Self::DerivedReadByDerived => match english {
                true => "a derived channel reads this derived channel".to_string(),
                false => "有派生通道读取了这个派生通道".to_string(),
            },
            Self::DerivedMeasured => match english {
                true => "an object set measures this derived channel".to_string(),
                false => "有对象集在量测这个派生通道".to_string(),
            },
            Self::DerivedAligned => match english {
                true => "the drift correction aligns this derived channel".to_string(),
                false => "漂移校正正在对齐这个派生通道".to_string(),
            },
            Self::OperatorDerivedOnly => match english {
                true => "only a derived channel is an operator".to_string(),
                false => "只有派生通道是算子".to_string(),
            },
            Self::DerivedMissing => match english {
                true => "the derived channel is missing from the scene".to_string(),
                false => "派生通道不在场景中".to_string(),
            },
            Self::OperatorIntensity { name } => match english {
                true => format!("the operator channel {name} declares a positive intensity span"),
                false => format!("算子通道 {name} 需要正的强度范围"),
            },
            Self::OperatorKind { name } => match english {
                true => format!("{name} is not the kind of operator this change edits"),
                false => format!("{name} 不是此更改所编辑的算子类型"),
            },
            Self::DerivedMasksMerge => match english {
                true => "a mask channel derives from the merged object set".to_string(),
                false => "掩膜通道派生自被合并的对象集".to_string(),
            },
            Self::DeleteFrameMissing { time } => match english {
                true => format!("the deleted objects name the frame {time} of no picture"),
                false => format!("被删除对象指定的第 {time} 帧没有图像"),
            },
            Self::DeleteObjectMissing { time, object } => match english {
                true => format!("the frame {time} holds no object {object} of the set"),
                false => format!("第 {time} 帧没有对象集中的对象 {object}"),
            },
            Self::KeepCountMismatch {
                time,
                held,
                named,
            } => match english {
                true => format!("the frame {time} holds {held} objects and {named} are named"),
                false => format!("第 {time} 帧有 {held} 个对象，却指定了 {named} 个"),
            },
            Self::ObjectRetain { time, detail } => match english {
                true => format!("the objects of frame {time} cannot be dropped: {detail}"),
                false => format!("第 {time} 帧的对象无法移除：{detail}"),
            },
            Self::EditRetain { time, detail } => match english {
                true => format!(
                    "the edits of frame {time} cannot drop the objects they hide: {detail}"
                ),
                false => format!("第 {time} 帧的编辑无法移除其隐藏的对象：{detail}"),
            },
            Self::CellRescale => match english {
                true => {
                    "a cell frame is rescaled with the nucleus statistics of the set it grew from"
                        .to_string()
                }
                false => "细胞帧需要用其生长对象集的核统计来重缩放".to_string(),
            },
            Self::FilterSourceLeft { name } => match english {
                true => format!("{name} filters an object set that left the scene"),
                false => format!("{name} 过滤的对象集已离开场景"),
            },
            Self::FilterKeepsNone { derived, source } => match english {
                true => format!("the filter of {derived} keeps no object of {source}"),
                false => format!("{derived} 的过滤器没有保留 {source} 的任何对象"),
            },
            Self::BooleanSameSource => match english {
                true => "a boolean operation combines one object set with itself".to_string(),
                false => "布尔运算不能把同一对象集与自身组合".to_string(),
            },
            Self::BooleanKind { name } => match english {
                true => format!("the boolean union combines {name} of another object kind"),
                false => format!("布尔并集的对象 {name} 类型不同"),
            },
            Self::BooleanChannels { name } => match english {
                true => format!("the boolean union combines {name} measured in another channel set"),
                false => format!("布尔并集的对象 {name} 测量的通道不同"),
            },
            Self::BooleanSourceLeft { name } => match english {
                true => format!("{name} combines an object set that left the scene"),
                false => format!("{name} 组合的对象集已离开场景"),
            },
            Self::RecalibrationBlocked { work } => match english {
                true => format!(
                    "the voxel size cannot change while the scene holds {work}; delete it first"
                ),
                false => format!("场景持有 {work} 时无法更改体素大小；请先删除"),
            },
            Self::RecalibrationScaling { blocked } => {
                let detail = blocked
                    .iter()
                    .map(|fault| fault.text(language))
                    .collect::<Vec<_>>()
                    .join(", ");
                match english {
                    true => format!(
                        "a per-axis voxel size cannot carry {detail}; change the axes together, or discard the results"
                    ),
                    false => format!("逐轴不同的体素大小无法承载 {detail}；请同时更改各轴，或丢弃结果"),
                }
            }
            Self::RescaleScalarLength => match english {
                true => "a derived channel with a scalar smoothing or background length".to_string(),
                false => "带有标量平滑或背景长度的派生通道".to_string(),
            },
            Self::RescaleMaskRadius => match english {
                true => "an analysis mask with a positive radius".to_string(),
                false => "半径为正的分析掩膜".to_string(),
            },
            Self::RescaleSurfaceRadius => match english {
                true => "a surface object set with a positive opening or closing radius".to_string(),
                false => "开运算或闭运算半径为正的表面对象集".to_string(),
            },
            Self::RescaleFilamentLength => match english {
                true => "a filament object set whose length filter is a scalar length".to_string(),
                false => "长度过滤为标量长度的纤维对象集".to_string(),
            },
            Self::RescaleLocalizationLength => match english {
                true => "a localization object set with a scalar precision or cluster radius"
                    .to_string(),
                false => "精度或聚类半径为标量的定位对象集".to_string(),
            },
            Self::RescaleClassifier => match english {
                true => "a pixel classifier with scalar annotations or smoothing".to_string(),
                false => "带标量标注或平滑的像素分类器".to_string(),
            },
            Self::MaskRadiusAxis => match english {
                true => {
                    "the analysis mask radius is one length for every axis, and a per-axis voxel size cannot carry it; set the mask radius to 0 or change the axes together"
                        .to_string()
                }
                false => "分析掩膜半径对各轴是同一长度，逐轴不同的体素大小无法承载；请将掩膜半径设为 0 或同时更改各轴".to_string(),
            },
            Self::RegionRotated => match english {
                true => {
                    "the region is rotated away from the voxel axes and the new voxel size cannot re-express it; align the region to the axes first"
                        .to_string()
                }
                false => "区域相对体素轴有旋转，新的体素大小无法表达它；请先将区域对齐到坐标轴".to_string(),
            },
            Self::MaskRelationLeft { name } => match english {
                true => format!(
                    "the analysis mask relates {name} to an object set that left the scene"
                ),
                false => format!("分析掩膜将 {name} 关联到已离开场景的对象集"),
            },
            Self::MaskRelationMissing {
                source,
                target,
                time,
            } => match english {
                true => format!(
                    "the analysis mask needs the relation of {source} to {target} at frame {time}"
                ),
                false => format!("分析掩膜需要 {source} 与 {target} 在第 {time} 帧的关系"),
            },
            Self::MaskRelationMismatch {
                source,
                target,
                time,
            } => match english {
                true => format!(
                    "the relation of {source} to {target} measures other objects at frame {time} than the frame holds"
                ),
                false => format!(
                    "{source} 与 {target} 的关系在第 {time} 帧量测的对象与该帧持有的不一致"
                ),
            },
            Self::ClassifierFeatures => match english {
                true => "a classifier trains on at least one column".to_string(),
                false => "分类器至少需要一列来训练".to_string(),
            },
            Self::ClassifierFeatureSet => match english {
                true => "a classifier trains on distinct numeric columns of its object set".to_string(),
                false => "分类器只能训练其对象集的不同数值列".to_string(),
            },
            Self::ClassifierMeasurements => match english {
                true => "the object set holds no rows to train on".to_string(),
                false => "对象集没有可训练的行".to_string(),
            },
            Self::ClassifierMeasurement { key } => match english {
                true => format!("the table holds no {key} column"),
                false => format!("量测表没有 {key} 列"),
            },
            Self::ClassifierRows => match english {
                true => "a training row lies outside the measurement table".to_string(),
                false => "训练行超出量测表范围".to_string(),
            },
            Self::ClassifierLabels => match english {
                true => "a labelled classifier needs a manual label column with at least two classes".to_string(),
                false => "按手工标签训练分类器需要至少包含两个类别的手工标签列".to_string(),
            },
            Self::ClassifierSamples {
                minimum,
                classes,
                rows,
            } => match english {
                true => format!(
                    "a classifier needs at least {minimum} finite samples in every class across {classes} classes, and the labels keep {rows} objects"
                ),
                false => format!(
                    "分类器需要 {classes} 个类别各至少 {minimum} 个量测有限的对象，而标签保留了 {rows} 个对象"
                ),
            },
            Self::ClassifierKeepFeatures => match english {
                true => "a classifier keeps at least one column".to_string(),
                false => "分类器至少保留一列".to_string(),
            },
            Self::ClassifierClasses => match english {
                true => "a classifier names at least two distinct non-empty classes".to_string(),
                false => "分类器至少需要两个不同且非空的类别".to_string(),
            },
            Self::ClassifierWeights => match english {
                true => "a classifier keeps one weight per feature and class".to_string(),
                false => "分类器为每个特征和类别保留一个权重".to_string(),
            },
            Self::ClassifierFinite => match english {
                true => "a classifier keeps finite coefficients".to_string(),
                false => "分类器的系数必须有限".to_string(),
            },
            Self::ClassifierPositiveScale => match english {
                true => "a classifier scales its features by positive factors".to_string(),
                false => "分类器以正因子缩放特征".to_string(),
            },
            Self::ClassifierAccuracy => match english {
                true => "a classifier records a finite accuracy".to_string(),
                false => "分类器记录的准确度必须有限".to_string(),
            },
            Self::ClassifierMissing { name } => match english {
                true => format!("the object set {name} has no classifier"),
                false => format!("对象集 {name} 尚无分类器"),
            },
            Self::ClassifierCorrectionObject { object } => match english {
                true => format!("the object set holds no object {object} to correct"),
                false => format!("对象集没有可修正的对象 {object}"),
            },
            Self::ClassifierPreset { detail } => match english {
                true => format!("the classifier preset is malformed: {detail}"),
                false => format!("分类器预设格式错误：{detail}"),
            },
            Self::PixelFeatures => match english {
                true => "a pixel classifier reads at least one feature channel".to_string(),
                false => "像素分类器至少需要一个特征通道".to_string(),
            },
            Self::PixelFeatureRepeat => match english {
                true => "a pixel classifier lists each feature channel once".to_string(),
                false => "像素分类器每个特征通道只能列出一次".to_string(),
            },
            Self::PixelSmoothSigma => match english {
                true => "a smoothed pixel feature blurs by a positive distance".to_string(),
                false => "平滑像素特征需要正模糊距离".to_string(),
            },
            Self::PixelClasses => match english {
                true => "a pixel classifier names at least two distinct non-empty classes".to_string(),
                false => "像素分类器至少需要两个不同且非空的类别".to_string(),
            },
            Self::PixelSamples {
                minimum,
                classes,
                rows,
            } => match english {
                true => format!(
                    "a pixel classifier needs at least {minimum} voxels with finite features in every one of {classes} classes, and the annotations keep {rows} voxels"
                ),
                false => format!(
                    "像素分类器需要 {classes} 个类别各至少 {minimum} 个特征有限的体素，而标注保留了 {rows} 个体素"
                ),
            },
            Self::PixelWeights => match english {
                true => "a pixel classifier keeps one coefficient per feature and class".to_string(),
                false => "像素分类器为每个特征和类别保留一个系数".to_string(),
            },
            Self::PixelFinite => match english {
                true => "a pixel classifier keeps finite coefficients".to_string(),
                false => "像素分类器的系数必须有限".to_string(),
            },
            Self::PixelPositiveScale => match english {
                true => "a pixel classifier scales its features by positive factors".to_string(),
                false => "像素分类器以正因子缩放特征".to_string(),
            },
            Self::PixelAccuracy => match english {
                true => "a pixel classifier records a finite accuracy".to_string(),
                false => "像素分类器记录的准确度必须有限".to_string(),
            },
            Self::PixelStrokeFrame { frame } => match english {
                true => format!("a pixel annotation names frame {frame} of the dataset"),
                false => format!("像素标注指定的帧 {frame} 不在数据集中"),
            },
            Self::PixelStrokeLimit { limit, points } => match english {
                true => format!("a pixel stroke reaches {limit} points and names {points}"),
                false => format!("像素笔画最多允许 {limit} 个点，却指定了 {points} 个"),
            },
            Self::PixelStrokeFinite => match english {
                true => "a pixel stroke paints finite points".to_string(),
                false => "像素笔画绘制的点必须有限".to_string(),
            },
            Self::PixelPreset { detail } => match english {
                true => format!("the pixel classifier preset is malformed: {detail}"),
                false => format!("像素分类器预设无效：{detail}"),
            },
            Self::PixelChannelMissing { name } => match english {
                true => format!("the pixel classifier preset names the missing channel {name}"),
                false => format!("像素分类器预设引用了缺失的通道 {name}"),
            },
            Self::FormulaExpression { detail } => match english {
                true => format!("the formula column is invalid: {detail}"),
                false => format!("公式列无效：{detail}"),
            },
            Self::FormulaKey { key } => match english {
                true => format!("a formula column uses the invalid key {key}"),
                false => format!("公式列使用了无效的列标识 {key}"),
            },
            Self::FormulaDuplicate { key } => match english {
                true => format!("the formula column {key} repeats a column of its object set"),
                false => format!("公式列 {key} 与对象集中的列重名"),
            },
            Self::FormulaMissing { key } => match english {
                true => format!("the formula reads the missing column {key}"),
                false => format!("公式读取了缺失的列 {key}"),
            },
            Self::TableObjectColumn => match english {
                true => "the table needs an object column named object".to_string(),
                false => "表格需要名为 object 的对象列".to_string(),
            },
            Self::TableRows => match english {
                true => "the table holds no rows for this object set".to_string(),
                false => "表格没有该对象集的行".to_string(),
            },
            Self::TableColumns => match english {
                true => "the table holds no columns beside the object column".to_string(),
                false => "表格除对象列外没有其他列".to_string(),
            },
            Self::TableObjectTwice { object } => match english {
                true => format!("the table names the object {object} twice"),
                false => format!("表格重复列出对象 {object}"),
            },
            Self::TableObjectId { row } => match english {
                true => format!("row {row} does not name a positive object id"),
                false => format!("第 {row} 行不是正的对象编号"),
            },
            Self::PluginInUse { name } => match english {
                true => format!("the current analysis uses the plugin {name}"),
                false => format!("当前分析正在使用插件 {name}"),
            },
            Self::PointSamplerChannels { measured, channels } => match english {
                true => format!(
                    "the point sampler measured {measured} channels where the dataset holds {channels}"
                ),
                false => format!("测量点采样器量测了 {measured} 个通道，而数据集有 {channels} 个"),
            },
            Self::FilterColumn { key } => match english {
                true => format!("the derived object set filters the missing column {key}"),
                false => format!("派生对象集过滤的是缺失的列 {key}"),
            },
            Self::LassoColumn { key } => match english {
                true => format!("the derived object set gates the missing column {key}"),
                false => format!("派生对象集套索的是缺失的列 {key}"),
            },
            Self::LassoDegenerate => match english {
                true => "the derived object set gates a degenerate polygon".to_string(),
                false => "派生对象集套索的是退化多边形".to_string(),
            },
            Self::BrushRadius => match english {
                true => "a brush stroke carries a positive radius".to_string(),
                false => "笔刷笔画需要正的半径".to_string(),
            },
            Self::BrushPoints => match english {
                true => "a brush stroke paints at least one point".to_string(),
                false => "笔刷笔画至少绘制一个点".to_string(),
            },
            Self::WandTolerance => match english {
                true => "a wand stroke carries a unit tolerance".to_string(),
                false => "魔棒笔画需要单位容差".to_string(),
            },
            Self::MaskStrokeLimit { limit, points } => match english {
                true => format!("a mask stroke reaches {limit} points and names {points}"),
                false => format!("掩膜笔画上限为 {limit} 个点，却指定了 {points} 个"),
            },
            Self::MaskStrokeFinite => match english {
                true => "a mask stroke paints finite points".to_string(),
                false => "掩膜笔画必须绘制有限点".to_string(),
            },
            Self::MergeAnchors { frame, anchors } => match english {
                true => format!(
                    "a merge of frame {frame} joins at least two objects and names {anchors}"
                ),
                false => format!("第 {frame} 帧的合并至少连接两个对象，却指定了 {anchors} 个"),
            },
            Self::SplitAnchors { frame, anchors } => match english {
                true => format!(
                    "a split of frame {frame} divides one object and names {anchors}"
                ),
                false => format!("第 {frame} 帧的拆分只能分割一个对象，却指定了 {anchors} 个"),
            },
            Self::FrameInterval => match english {
                true => "the frame interval is a positive finite duration".to_string(),
                false => "帧间隔必须是正的有限时长".to_string(),
            },
            Self::TrackInterval => match english {
                true => "the frame interval is a positive duration".to_string(),
                false => "帧间隔必须是正时长".to_string(),
            },
            Self::TrackIdTwice => match english {
                true => "a track id appears twice".to_string(),
                false => "轨迹编号出现了两次".to_string(),
            },
            Self::TrackNoNodes => match english {
                true => "a track holds at least one node".to_string(),
                false => "轨迹至少持有一个节点".to_string(),
            },
            Self::TrackConsecutive => match english {
                true => "track nodes follow consecutive frames".to_string(),
                false => "轨迹节点必须处于连续帧".to_string(),
            },
            Self::DetectionOneTrack => match english {
                true => "every detection belongs to one track".to_string(),
                false => "每个检测必须属于一条轨迹".to_string(),
            },
            Self::TrackLinkTwice => match english {
                true => "a track link appears twice".to_string(),
                false => "轨迹链接出现了两次".to_string(),
            },
            Self::TrackLinkMissing => match english {
                true => "a track link names a missing track".to_string(),
                false => "轨迹链接指定了缺失的轨迹".to_string(),
            },
            Self::TrackChildOrder => match english {
                true => "a child track starts after its parent ends".to_string(),
                false => "子轨迹必须在父轨迹结束后开始".to_string(),
            },
            Self::TrackLinkDegree => match english {
                true => "a track follows at most two tracks and leads to two".to_string(),
                false => "一条轨迹最多连接两条轨迹并分出两条".to_string(),
            },
            Self::TrackDivideMerge => match english {
                true => "a track divides into a merge".to_string(),
                false => "轨迹不能分裂成合并".to_string(),
            },
            Self::TrackLinkKind => match english {
                true => "a track link carries the wrong kind".to_string(),
                false => "轨迹链接的类型不正确".to_string(),
            },
            Self::DetectionTwice => match english {
                true => "a detection appears twice".to_string(),
                false => "检测出现了两次".to_string(),
            },
            Self::LineageFanIn {
                detection,
                frame,
                sources,
            } => match english {
                true => format!(
                    "the detection {detection} of the frame {frame} follows {sources} detections"
                ),
                false => format!("第 {frame} 帧的检测 {detection} 跟随了 {sources} 个检测"),
            },
            Self::LineageFanOut {
                detection,
                frame,
                targets,
            } => match english {
                true => format!(
                    "the detection {detection} of the frame {frame} leads to {targets} detections"
                ),
                false => format!("第 {frame} 帧的检测 {detection} 分出了 {targets} 个检测"),
            },
            Self::LineageCycle => match english {
                true => "the detections of a lineage form a cycle".to_string(),
                false => "谱系的检测形成了循环".to_string(),
            },
            Self::LineageDivideMerge => match english {
                true => "a detection divides into a merge".to_string(),
                false => "检测不能分裂成合并".to_string(),
            },
            Self::LineageLinkKind => match english {
                true => "a lineage link carries a kind its detections do not hold".to_string(),
                false => "谱系链接的类型与其检测不符".to_string(),
            },
            Self::MaskVoxels { voxels, radius } => match english {
                true => format!(
                    "the analysis mask holds {voxels} voxels and cannot grow by {radius} µm"
                ),
                false => format!("分析掩膜有 {voxels} 个体素，无法膨胀 {radius} µm"),
            },
            Self::FilamentRescale => match english {
                true => {
                    "the filament set keeps no centreline to measure its lengths from, so a per-axis voxel size cannot carry it"
                        .to_string()
                }
                false => "纤维集没有中心线来量测长度，逐轴不同的体素大小无法承载它".to_string(),
            },
            Self::ProfileChannels => match english {
                true => "a profile samples at least one channel".to_string(),
                false => "剖面至少采样一个通道".to_string(),
            },
            Self::ProfileVoxelSize => match english {
                true => "the dataset declares a positive voxel size".to_string(),
                false => "数据集的体素大小必须为正".to_string(),
            },
            Self::ProfileOutside => match english {
                true => "a profile segment falls outside the dataset".to_string(),
                false => "剖面线段超出数据集范围".to_string(),
            },
            Self::ProfileNoVoxel => match english {
                true => "a profile segment covers no voxel".to_string(),
                false => "剖面线段没有覆盖任何体素".to_string(),
            },
            Self::RecoveryStore => match english {
                true => "the recovery store is not available".to_string(),
                false => "恢复存储不可用".to_string(),
            },
            Self::RecoverySerialize { detail } => match english {
                true => format!("the recovery does not serialize: {detail}"),
                false => format!("恢复记录无法序列化：{detail}"),
            },
            Self::RecoveryDocument => match english {
                true => "the analysis holds no recoverable document".to_string(),
                false => "分析没有可恢复的文档".to_string(),
            },
            Self::FilterInputNeeded => match english {
                true => "a statistics filter or lasso is needed".to_string(),
                false => "需要统计过滤器或套索".to_string(),
            },
            Self::FilterTimepoint => match english {
                true => "objects cannot be filtered by a timepoint table".to_string(),
                false => "对象不能按时间点表过滤".to_string(),
            },
            Self::ObjectSetBusy => match english {
                true => "the object set is busy with an analysis".to_string(),
                false => "对象集正在分析中".to_string(),
            },
            Self::MeasurementTableMissing => match english {
                true => "the object set holds no measurement table".to_string(),
                false => "对象集没有量测表".to_string(),
            },
            Self::ObjectSetMissing => match english {
                true => "the object set is missing from the scene".to_string(),
                false => "对象集不在场景中".to_string(),
            },
            Self::DatasetNotOpen => match english {
                true => "no dataset is open".to_string(),
                false => "没有打开的数据集".to_string(),
            },
            Self::ObjectTracksMissing => match english {
                true => "the object set carries no tracks".to_string(),
                false => "对象集没有轨迹".to_string(),
            },
            Self::FilterKeepsNoObject => match english {
                true => "the statistics filters keep no object".to_string(),
                false => "统计过滤器没有保留任何对象".to_string(),
            },
            Self::ObjectSetNoFilter => match english {
                true => "the object set holds no statistics filter".to_string(),
                false => "对象集没有统计过滤器".to_string(),
            },
            Self::EditSceneLeft => match english {
                true => "the scene left before its edit started".to_string(),
                false => "场景在编辑开始前已离开".to_string(),
            },
            Self::ObjectSetEditsMissing => match english {
                true => "the object set carries no edits".to_string(),
                false => "对象集没有编辑".to_string(),
            },
            Self::SurfaceEditedSet => match english {
                true => "the object set carries surface edits".to_string(),
                false => "对象集带有表面编辑".to_string(),
            },
            Self::FilamentEditedSet => match english {
                true => "the object set carries filament edits".to_string(),
                false => "对象集带有丝状体编辑".to_string(),
            },
            Self::EditSurfaceTwice => match english {
                true => "the surface edit names one surface twice".to_string(),
                false => "表面编辑重复指定了同一表面".to_string(),
            },
            Self::MergeTwoSurfaces => match english {
                true => "merging needs two distinct surfaces".to_string(),
                false => "合并需要两个不同的表面".to_string(),
            },
            Self::EditNoSurface => match english {
                true => "the object set holds no surface here".to_string(),
                false => "对象集在此没有表面".to_string(),
            },
            Self::SurfaceEditKindOnly => match english {
                true => "only surfaces can be merged or split".to_string(),
                false => "只有表面可以合并或拆分".to_string(),
            },
            Self::SurfaceEditMissing { time, surfaces } => match english {
                true => format!(
                    "the frame {time} holds {surfaces} surfaces but not the one it edits"
                ),
                false => format!("第 {time} 帧有 {surfaces} 个表面，但没有被编辑的那个"),
            },
            Self::FilamentEditKindOnly => match english {
                true => "only a filament set can be trimmed, extended or branched".to_string(),
                false => "只有丝状体对象集可以裁剪、延长或增删分支".to_string(),
            },
            Self::FilamentEditMissing { time, filaments } => match english {
                true => format!(
                    "the frame {time} holds {filaments} filaments but not the one it edits"
                ),
                false => format!("第 {time} 帧有 {filaments} 个丝状体，但没有被编辑的那个"),
            },
            Self::FilamentEditValue { verb } => match english {
                true => format!("the filament {verb} carries a point or radius outside its domain"),
                false => format!("丝状体{verb}携带了超出定义域的点或半径"),
            },
            Self::FilamentEditBranch { verb, frame } => match english {
                true => format!("the filament {verb} of frame {frame} finds no branch at the point"),
                false => format!("第 {frame} 帧的丝状体{verb}在该点找不到分支"),
            },
            Self::FilamentEditEmpty { verb, frame } => match english {
                true => format!("the filament {verb} of frame {frame} leaves no filament behind"),
                false => format!("第 {frame} 帧的丝状体{verb}之后不剩任何丝状体"),
            },
            Self::SpineEditedSet => match english {
                true => "the object set carries spine edits".to_string(),
                false => "对象集带有棘突编辑".to_string(),
            },
            Self::SpineEditKindOnly => match english {
                true => "only a spine set can be edited".to_string(),
                false => "只有棘突对象集可以编辑".to_string(),
            },
            Self::SpineEditMissing { time, spines } => match english {
                true => format!("the frame {time} holds {spines} spines but not the one it edits"),
                false => format!("第 {time} 帧有 {spines} 个棘突，但没有被编辑的那个"),
            },
            Self::SpineEditValue { verb } => match english {
                true => format!("the spine {verb} carries values outside its domain"),
                false => format!("棘突{verb}携带了超出定义域的值"),
            },
            Self::SpineEditEmpty { verb } => match english {
                true => format!("the spine {verb} leaves no spine behind"),
                false => format!("棘突{verb}之后不剩任何棘突"),
            },
            Self::SpineSourceOnly => match english {
                true => "spines are detected from a filament object set".to_string(),
                false => "棘突只能从丝状结构对象集检测".to_string(),
            },
            Self::SpotEditedSet => match english {
                true => "the object set carries spot edits".to_string(),
                false => "对象集带有斑点编辑".to_string(),
            },
            Self::SpotEditKindOnly => match english {
                true => "only a spot set can be edited".to_string(),
                false => "只有斑点对象集可以编辑".to_string(),
            },
            Self::SpotEditMissing { time, spots } => match english {
                true => format!("the frame {time} holds {spots} spots but not the one it edits"),
                false => format!("第 {time} 帧有 {spots} 个斑点，但没有被编辑的那个"),
            },
            Self::SpotEditValue { verb } => match english {
                true => format!("the spot {verb} carries values outside its domain"),
                false => format!("斑点{verb}携带了超出定义域的值"),
            },
            Self::FilterObjectSet => match english {
                true => "choose an object set before filtering objects".to_string(),
                false => "过滤对象前请先选择一个对象集".to_string(),
            },
            Self::FilterColumnIndex => match english {
                true => "the statistics filter names a missing column".to_string(),
                false => "统计过滤器指定了缺失的列".to_string(),
            },
            Self::LassoPolygon => match english {
                true => "the statistics lasso gates a degenerate polygon".to_string(),
                false => "统计套索的是退化多边形".to_string(),
            },
            Self::EditSetLeft => match english {
                true => "the edited object set left the scene".to_string(),
                false => "被编辑的对象集已离开场景".to_string(),
            },
            Self::DatasetBeforePaint => match english {
                true => "open a dataset before painting a mask".to_string(),
                false => "绘制掩膜前请先打开数据集".to_string(),
            },
            Self::EditSurfacesFrame => match english {
                true => "the edited surfaces share no frame".to_string(),
                false => "被编辑的表面不在同一帧".to_string(),
            },
            Self::ExportAlreadyRunning => match english {
                true => "an export is already running".to_string(),
                false => "已有导出在运行".to_string(),
            },
            Self::LabelExportRunning => match english {
                true => "a label export is already running".to_string(),
                false => "标签导出已在运行".to_string(),
            },
            Self::LocalizationSpotExport => match english {
                true => "only a spot object set exports localizations".to_string(),
                false => "只有点对象集才能导出定位点".to_string(),
            },
            Self::LocalizationExtension { path } => match english {
                true => format!(
                    "a Picasso localization table path ends with .hdf5 or .h5, not {path}"
                ),
                false => format!("Picasso 定位表路径须以 .hdf5 或 .h5 结尾，不能是 {path}"),
            },
            Self::LabelDetection => match english {
                true => "the object set is being detected before it is labelled".to_string(),
                false => "对象集正在检测中，之后才能标记".to_string(),
            },
            Self::LabelNoZarr => match english {
                true => "the dataset has no OME-Zarr folder to label".to_string(),
                false => "数据集没有可标记的 OME-Zarr 目录".to_string(),
            },
            Self::GeffObjectsEmpty { name } => match english {
                true => format!("{name} holds no visible object to export"),
                false => format!("{name} 没有可导出的可见对象"),
            },
            Self::GeffSurfaceMissing { object } => match english {
                true => format!("the surface {object} left its frame"),
                false => format!("表面 {object} 已离开其所在帧"),
            },
            Self::GeffCellMissing { object } => match english {
                true => format!("the cell {object} left its frame"),
                false => format!("细胞 {object} 已离开其所在帧"),
            },
            Self::GeffFilamentMissing { object } => match english {
                true => format!("the filament {object} left its frame"),
                false => format!("纤维丝 {object} 已离开其所在帧"),
            },
            Self::GeffMeshAbsent => match english {
                true => "the object frame carries no mesh".to_string(),
                false => "对象帧没有携带网格".to_string(),
            },
            Self::GeffObjectMesh { object } => match english {
                true => format!("the object {object} carries no mesh"),
                false => format!("对象 {object} 没有携带网格"),
            },
            Self::SampleNoTriangle => match english {
                true => "the surface holds no triangle to sample".to_string(),
                false => "表面没有可采样的三角形".to_string(),
            },
            Self::SampleNoEdge => match english {
                true => "the filament holds no edge to sample".to_string(),
                false => "纤维没有可采样的边".to_string(),
            },
            Self::SampleExtent => match english {
                true => "the sampled region disagrees with its extent".to_string(),
                false => "采样区域与其范围不一致".to_string(),
            },
            Self::SampleFiniteExtent => match english {
                true => "the sampled object holds a finite extent".to_string(),
                false => "被采样对象的范围必须有限".to_string(),
            },
            Self::SampleObjectOutside => match english {
                true => "the sampled object lies outside the dataset".to_string(),
                false => "被采样对象超出数据集范围".to_string(),
            },
            Self::SuperresTableAbsent => match english {
                true => "the object set holds no super-resolution image".to_string(),
                false => "对象集没有超分辨率图像".to_string(),
            },
            Self::SuperresSlice { slices, slice } => match english {
                true => format!(
                    "the super-resolution image holds {slices} slices and slice {slice} is past its deepest"
                ),
                false => {
                    format!("超分辨率图像有 {slices} 层切片，第 {slice} 层超出其最深层")
                }
            },
            Self::SuperresComposeTwo => match english {
                true => {
                    "render at least two localization channels before composing their image"
                        .to_string()
                }
                false => "合成图像前请先渲染至少两个定位通道".to_string(),
            },
            Self::LocalizationNoFrames => match english {
                true => "the localization range holds no frame with localizations".to_string(),
                false => "定位范围内的帧没有定位点".to_string(),
            },
            Self::LocalizationTableRender => match english {
                true => "the object set carries no localization table to render".to_string(),
                false => "对象集没有可渲染的定位表".to_string(),
            },
            Self::LocalizationTableExport => match english {
                true => "the object set carries no localization table to export".to_string(),
                false => "对象集没有可导出的定位表".to_string(),
            },
            Self::LocalizationTableCluster => match english {
                true => "the object set carries no localization table to cluster".to_string(),
                false => "对象集没有可聚类的定位表".to_string(),
            },
            Self::SuperresSpotSet => match english {
                true => "a super-resolution image renders a spot object set".to_string(),
                false => "超分辨率图像只能渲染点状对象集".to_string(),
            },
            Self::LocalizationCamera => match english {
                true => "the localization table carries no camera pixel".to_string(),
                false => "定位表没有相机像素".to_string(),
            },
            Self::DatasetStillOpening => match english {
                true => "the dataset is still opening".to_string(),
                false => "数据集仍在打开中".to_string(),
            },
            Self::DatasetBeforeAnalysis => match english {
                true => "open a dataset before analysing it".to_string(),
                false => "分析前请先打开数据集".to_string(),
            },
            Self::MoleculeSpotSet => match english {
                true => "molecules cluster a spot object set".to_string(),
                false => "分子聚类需要点状对象集".to_string(),
            },
            Self::DatasetBeforeCapture => match english {
                true => "open a dataset before capturing its protocol".to_string(),
                false => "捕获协议前请先打开数据集".to_string(),
            },
            Self::DatasetBeforeProtocol => match english {
                true => "open a dataset before applying a protocol".to_string(),
                false => "应用协议前请先打开数据集".to_string(),
            },
            Self::ImarisChannels => match english {
                true => "the Imaris statistics do not measure every channel".to_string(),
                false => "Imaris 统计没有量测每个通道".to_string(),
            },
            Self::DatasetChannels { count, limit } => match english {
                true => format!("the dataset has {count} channels, grana displays at most {limit}"),
                false => format!("数据集有 {count} 个通道，grana 最多显示 {limit} 个"),
            },
            Self::DatasetFingerprint { detail } => match english {
                true => format!("the dataset cannot be fingerprinted: {detail}"),
                false => format!("数据集无法计算指纹：{detail}"),
            },
            Self::ImportsObjects { path, detail } => match english {
                true => format!("the objects of {path} could not be read: {detail}"),
                false => format!("无法读取 {path} 的对象：{detail}"),
            },
            Self::ProjectFormat { path, detail } => match english {
                true => format!("the project `{path}` is invalid: {detail}"),
                false => format!("项目 `{path}` 无效：{detail}"),
            },
            Self::StitchGrid {
                columns,
                rows,
                tiles,
            } => match english {
                true => format!("the {columns} × {rows} grid does not cover {tiles} tiles"),
                false => format!("{columns} × {rows} 网格不能覆盖 {tiles} 个拼块"),
            },
            Self::ImportFramesGeometry => match english {
                true => "the object holds no frame with geometry".to_string(),
                false => "对象没有任何带几何体的帧".to_string(),
            },
            Self::MeshVertexLimit => match english {
                true => "the surface holds more vertices than a mesh addresses".to_string(),
                false => "表面的顶点数超出网格可寻址范围".to_string(),
            },
            Self::SurfaceTriangleVertex => match english {
                true => "a surface triangle names a vertex the file does not hold".to_string(),
                false => "表面三角形引用了文件中不存在的顶点".to_string(),
            },
            Self::ProtocolChannelLimit {
                derived,
                base,
                limit,
            } => match english {
                true => format!(
                    "the protocol derives {derived} channels over the {base} stored channels of a dataset that displays at most {limit}"
                ),
                false => {
                    format!("协议在数据集的 {base} 个存储通道上派生 {derived} 个通道，数据集最多显示 {limit} 个")
                }
            },
            Self::ObjectMixedFrames => match english {
                true => "the object holds mixed frames".to_string(),
                false => "对象混合了不同的帧".to_string(),
            },
            Self::FilamentLength => match english {
                true => "a filament holds no measurable length".to_string(),
                false => "纤维没有可量测的长度".to_string(),
            },
            Self::SurfaceEmpty => match english {
                true => "the surface is empty".to_string(),
                false => "表面为空".to_string(),
            },
            Self::SurfaceEnclosesNoVolume => match english {
                true => "the surface encloses no volume".to_string(),
                false => "表面没有围出体积".to_string(),
            },
            Self::SurfaceExtentDegenerate => match english {
                true => "the surface names a degenerate extent".to_string(),
                false => "表面的范围退化".to_string(),
            },
            Self::ObjectHoldsNoMesh => match english {
                true => "the object set holds no mesh at this frame".to_string(),
                false => "对象集在此帧没有网格".to_string(),
            },
            Self::ObjectsHoldNoMesh { count } => match english {
                true => format!("none of the {count} object sets holds a mesh at this frame"),
                false => format!("{count} 个对象集在此帧都没有网格"),
            },
            Self::MeshExports { detail } => match english {
                true => format!("could not write every mesh: {detail}"),
                false => format!("无法写入每个网格：{detail}"),
            },
            Self::PackageExists { path } => match english {
                true => format!("{path} already exists"),
                false => format!("{path} 已存在"),
            },
            Self::ProtocolRemovedFrame { frame, frames } => match english {
                true => format!("the protocol removes objects from the frame {frame} of {frames}"),
                false => format!("协议从第 {frame} 帧移除对象，超出了 {frames} 帧范围"),
            },
            Self::ProtocolHiddenFrame { frame, frames } => match english {
                true => format!("the protocol hides objects of the frame {frame} of {frames}"),
                false => format!("协议隐藏第 {frame} 帧的对象，超出了 {frames} 帧范围"),
            },
            Self::TrackEditObject { frame, position } => match english {
                true => format!(
                    "the track edit names no object of the frame {frame} near {position:?}"
                ),
                false => format!("轨迹编辑在第 {frame} 帧的 {position:?} 附近没有对象"),
            },
            Self::MaskEditMode { mode } => match english {
                true => format!("the mask edit carries the unknown mode {mode}"),
                false => format!("掩膜编辑带有未知模式 {mode}"),
            },
            Self::DeformLatticeMissing { frame } => match english {
                true => format!("the deformation of frame {frame} names no displacement lattice"),
                false => format!("第 {frame} 帧的形变没有指定位移晶格"),
            },
            Self::DeformLatticeCount {
                frame,
                nodes,
                lattice,
            } => match english {
                true => format!(
                    "frame {frame} holds {nodes} displacement nodes and its lattice holds {lattice}"
                ),
                false => format!("第 {frame} 帧有 {nodes} 个位移节点，而其晶格需要 {lattice} 个"),
            },
            Self::RegistrationLatticeMissing { channel } => match english {
                true => format!(
                    "the deformation of channel {channel} names no displacement lattice"
                ),
                false => format!("通道 {channel} 的形变没有指定位移晶格"),
            },
            Self::RegistrationLatticeCount {
                channel,
                nodes,
                lattice,
            } => match english {
                true => format!(
                    "channel {channel} holds {nodes} displacement nodes and its lattice holds {lattice}"
                ),
                false => format!("通道 {channel} 有 {nodes} 个位移节点，而其晶格需要 {lattice} 个"),
            },
            Self::FiducialBeads {
                minimum,
                reference,
                moving,
            } => match english {
                true => format!(
                    "a fiducial registration reads at least {minimum} beads per channel and the table holds {reference} and {moving}"
                ),
                false => format!(
                    "配准每个通道至少需要 {minimum} 颗微球，表中只有 {reference} 颗与 {moving} 颗"
                ),
            },
            Self::FiducialPairs { pairs, reach } => match english {
                true => format!(
                    "the beads of the two channels share {pairs} positions within {reach:.2} µm to register"
                ),
                false => format!(
                    "两个通道的微球在 {reach:.2} µm 内只共享 {pairs} 个位置，无法配准"
                ),
            },
            Self::FiducialFinite => match english {
                true => "a fiducial registration reads finite bead positions".to_string(),
                false => "配准要求微球位置为有限值".to_string(),
            },
            Self::FiducialField => match english {
                true => "the beads span no field to register".to_string(),
                false => "微球没有张开可配准的视野".to_string(),
            },
            Self::DriftOneFrame => match english {
                true => "the object set holds one frame to align".to_string(),
                false => "对象集只有一帧，无法对齐".to_string(),
            },
            Self::DriftReference {
                frames,
                reference,
            } => match english {
                true => format!(
                    "the object set holds {frames} frames but frame {reference} was requested as the drift reference"
                ),
                false => format!("对象集有 {frames} 帧，却请求第 {reference} 帧作为漂移参考"),
            },
            Self::DriftPoints { points } => match english {
                true => format!("the object set holds {points} localizations, too few to align"),
                false => format!("对象集只有 {points} 个定位点，太少而无法对齐"),
            },
            Self::DriftReferenceEmpty => match english {
                true => "the reference frames hold no localization to pair".to_string(),
                false => "参考帧没有可配对的定位点".to_string(),
            },
            Self::DriftUnresolved {
                solved,
                segments,
                frames,
            } => match english {
                true => format!(
                    "the drift is resolved on {solved} of {segments} segments, too few to interpolate across {frames} frames"
                ),
                false => format!(
                    "{segments} 个分段只有 {solved} 个解出漂移，太少而无法在 {frames} 帧间插值"
                ),
            },
            Self::DriftNonFinite => match english {
                true => "the drift estimate carries a non-finite offset".to_string(),
                false => "漂移估计给出了非有限的偏移".to_string(),
            },
            Self::FilamentSheet => match english {
                true => {
                    "the filament mask holds a sheet, and a sheet carries no thinned line to trace"
                        .to_string()
                }
                false => "纤维掩膜是一个片层，片层没有可追踪的细化线".to_string(),
            },
            Self::FilamentTooDense { object } => match english {
                true => format!(
                    "the filament {object} outruns the cells an implicit body may hold"
                ),
                false => format!("纤维 {object} 超出了隐式体能够容纳的单元数"),
            },
            Self::SeedMiss { seed } => match english {
                true => format!("the seed point {seed} does not mark a solid surface voxel"),
                false => format!("种子点 {seed} 没有标出表面实体素"),
            },
            Self::SeedShared { seed } => match english {
                true => format!("the seed point {seed} marks the voxel of another seed point"),
                false => format!("种子点 {seed} 标出的体素与另一个种子点重复"),
            },
            Self::SurfaceTooLarge => match english {
                true => "the dataset is too large to detect surfaces at any resolution level"
                    .to_string(),
                false => "数据集太大，任何分辨率层级都无法检测表面".to_string(),
            },
            Self::SurfaceMemory {
                volume,
                working,
                budget,
            } => match english {
                true => format!(
                    "the surface detection needs {volume} bytes of volume state and {working} bytes of working set, and its budget holds {budget} bytes"
                ),
                false => format!(
                    "表面检测需要 {volume} 字节的体数据与 {working} 字节的工作集，而预算只有 {budget} 字节"
                ),
            },
            Self::SurfaceTileMemory {
                tile,
                bytes,
                budget,
            } => match english {
                true => format!(
                    "the surface tile {tile} needs {bytes} bytes at its smallest pad, and a worker holds {budget} bytes"
                ),
                false => format!(
                    "表面瓦片 {tile} 在最小填充下需要 {bytes} 字节，而一个工作线程只有 {budget} 字节"
                ),
            },
            Self::SurfaceFragment { bytes, limit } => match english {
                true => {
                    format!("a surface tile grows to {bytes} bytes of fragments beyond the {limit} byte limit")
                }
                false => format!("表面瓦片的片段增长到 {bytes} 字节，超过 {limit} 字节的上限"),
            },
            Self::SeedsShareBasin { first, second } => match english {
                true => format!(
                    "the seed points {first} and {second} share one watershed basin and cannot cut it apart"
                ),
                false => format!("种子点 {first} 与 {second} 落在同一个汇水盆地，无法将其切开"),
            },
            Self::SeedObjectLost { seed } => match english {
                true => format!(
                    "the seed point {seed} no longer marks an object of the detected surface"
                ),
                false => format!("种子点 {seed} 不再标记检测表面的任何对象"),
            },
            Self::SurfaceEditAnchor {
                verb,
                frame,
                anchor,
                anchors,
            } => match english {
                true => format!(
                    "the {verb} of frame {frame} cannot match its anchor {anchor} of {anchors} to an object of the surface set"
                ),
                false => format!(
                    "第 {frame} 帧的{verb}无法将其 {anchors} 个锚点中的第 {anchor} 个匹配到表面集的对象"
                ),
            },
            Self::SurfaceEditCollision { verb, frame } => match english {
                true => format!(
                    "the {verb} of frame {frame} matches two recorded objects to one surface"
                ),
                false => format!("第 {frame} 帧的{verb}把两个记录的对象匹配到了同一个表面"),
            },
            Self::SurfaceNoBasins => match english {
                true => "the surface set names no watershed basins to edit".to_string(),
                false => "表面集没有可编辑的汇水盆地".to_string(),
            },
            Self::SurfaceObject { object } => match english {
                true => format!("the surface set holds no object {object}"),
                false => format!("表面集没有对象 {object}"),
            },
            Self::ObjectBasins => match english {
                true => "the object holds no watershed basins to split".to_string(),
                false => "对象没有可拆分的汇水盆地".to_string(),
            },
            Self::SeededMergeSplit => match english {
                true => "a seeded surface cannot be merged or split".to_string(),
                false => "带种子的表面不能合并或拆分".to_string(),
            },
            Self::SurfaceNoTopology => match english {
                true => "the surface set carries no watershed topology to edit".to_string(),
                false => "表面集没有可编辑的汇水拓扑".to_string(),
            },
            Self::ObjectOneBasin => match english {
                true => "the object is one watershed basin and cannot be split".to_string(),
                false => "对象只有一个汇水盆地，无法拆分".to_string(),
            },
            Self::ObjectNoTriangles { object } => match english {
                true => format!("the edited object {object} carries no surface triangles"),
                false => format!("编辑后的对象 {object} 没有任何表面三角形"),
            },
            Self::External { detail } => detail.clone(),
        }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text(Language::English))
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
