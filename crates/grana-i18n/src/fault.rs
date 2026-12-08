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
    TimelineEmpty {
        path: String,
    },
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
    NoFrameDetected {
        set: String,
    },
    SortColumn {
        set: String,
        column: String,
    },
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
    NoKeyframeFilm,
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
            Self::TimelineEmpty { path } => match english {
                true => format!("the timeline of {path} holds no keyframe to film"),
                false => format!("{path} 的时间线没有可拍摄的关键帧"),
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
                true => "only surfaces carry an editable mask".to_string(),
                false => "只有表面带有可编辑的掩膜".to_string(),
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
            Self::NoFrameDetected { set } => match english {
                true => format!("the set {set} detected no frame"),
                false => format!("对象集 {set} 没有检测到任何帧"),
            },
            Self::SortColumn { set, column } => match english {
                true => format!("the statistics of {set} sort by the missing column {column}"),
                false => format!("{set} 的统计按缺失的列 {column} 排序"),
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
            Self::NoKeyframeFilm => match english {
                true => "the timeline holds no keyframe to film".to_string(),
                false => "时间线没有可拍摄的关键帧".to_string(),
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

impl From<Fault> for String {
    fn from(fault: Fault) -> Self {
        fault.to_string()
    }
}
