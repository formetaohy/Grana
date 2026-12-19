use crate::Language;
use crate::fault::Fault;
use crate::what::What;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImarisSample {
    pub objects: usize,
    pub lowest: usize,
    pub highest: usize,
    pub coverage: Option<f32>,
    pub unmeasured: usize,
    pub outside: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    Fault(crate::Fault),
    ImarisUnread(Vec<(String, String)>),
    ImarisSampled(ImarisSample),
    ClassifierTrained {
        measurements: usize,
        classes: usize,
        accuracy: f32,
    },
    ClassifierExported(String),
    ClassifierImported(String),
    ClassifierUncertainSelected(usize),
    ClassifierNoUncertain,
    PixelClassifierAdded {
        name: String,
    },
    PixelClassifierNeedsChannel,
    PixelClassifierTrained {
        features: usize,
        classes: usize,
        samples: usize,
        accuracy: f32,
    },
    PixelClassifierExported(String),
    PixelClassifierImported(String),
    PsfExported(String),
    PsfImported(String),
    PluginInstalled {
        name: String,
        version: u32,
    },
    PluginRemoved(String),
    ImportedTable {
        columns: usize,
        objects: usize,
    },
    BatchFolderHoldsNoNewDataset,
    BatchReaderStopped,
    BatchWorkerStopped,
    BatchCancelled,
    BatchPauseBeforeReview,
    BatchSaveBeforeReview(Option<String>),
    BatchReviewedLeft,
    BatchChooseOutput,
    BatchFinishBeforeCorrection,
    BatchPauseBeforeCorrection,
    BatchReviewBeforeCorrection,
    BatchFinishBeforeClearing,
    BatchReviewBeforeClearing,
    BatchNeedProtocol,
    BatchNeedDatasets,
    BatchNeedOutput,
    Context {
        what: What,
        subject: String,
        detail: Box<Notice>,
    },
    ProtocolChannels,
    ExportRunning,
    DatasetOpening,
    AnalysisBusy,
    RegionOutside,
    NoDataset,
    NoPlate,
    NoNamedView,
    NoAnimation,
    AnimationNameRequired,
    LastAnimationKept,
    RatioChannelsMissing,
    NoDetectedObjects,
    MeasureRelationExportingPairs,
    OnlyImportedObjectSetReads,
    OpenDatasetDerivingChannelArithmetic,
    OpenDatasetDerivingRatioChannel,
    OpenDatasetExportingMeasurementPoints,
    ChannelRegistrationAlignsStoredChannel,
    DatasetHoldsOneChannelRegister,
    DatasetHoldsOneFrameAlign,
    DatasetNeedsTwoChannelsColocalize,
    ObjectSetCarriesMaskEdits,
    SelectedChannelsIntensityRangeColocalize,
    StatisticsBeingMeasuredTheyExported,
    StitchedMosaicReadyUnsavedAnalysis,
    TargetObjectSetHoldsObjects,
    DatasetFileOrRemoteSource,
    ViewerShowsRecordedAnalysisSave,
    BleachCorrectionNormalizesStoredChannel,
    BooleanChannelCombinesTwoEarlier,
    BooleanChannelCombinesTwoPresence,
    ThresholdChannelMissing,
    MedianChannelMissing,
    MorphologyChannelMissing,
    EnhanceChannelMissing,
    EnhanceChannelChangedWhileCalibrating,
    OpenDatasetEnhancingChannel,
    ChannelIntensityRangeThreshold,
    DistanceChannelSource,
    DivisionLinksTrackEndTwo,
    LabelExportAlreadyRunning,
    LinearChannelSumsEarlierChannels,
    LinearChannelSumsChannelsNames,
    MaskChannelDerivesObjectSet,
    MergeJoinsTwoEarlierTrack,
    MergedObjectSetCarriesDetection,
    BooleanObjectSetCarriesDetection,
    MergedObjectSetOnlyChanges,
    ParentTrackEndsDaughterStarts,
    PlateMontageAlreadyRunning,
    PointSpreadFunctionCalibrationAlready,
    PointSpreadFunctionCalibratedStored,
    ProjectTransferAlreadyRunning,
    ProtocolReplayBuildsOwnMask,
    ProtocolReplayCalibratesPointSpread,
    ProtocolReplayEditsSurfaces,
    ProtocolReplayKeepsMaskChannels,
    ProtocolReplayKeepsSeedsStaged,
    ProtocolReplayMergesObjectSets,
    ProtocolReplayCombinesObjectSets,
    ProtocolReplayOwnsLabelImages,
    ProtocolReplayPaintsMasks,
    RatioChannelDividesTwoDistinct,
    RestoredChannelRestoresStoredChannel,
    SharePackageNeedsLocalDataset,
    TileFolderHoldsAtLeast,
    TrackJoinsLaterTrackThat,
    ImportedObjectSetMeasuredLabel,
    ObjectSetBeLimitedOwn,
    ObjectSetSeedItself,
    AnotherChannelNeedsLocalizationTable,
    CaptureOrLoadProtocolFirst,
    ChooseDistanceAnnotationSampleProfile,
    ChooseDistanceAnnotationSampleKymograph,
    ChooseMeasurementPointSampleIntensities,
    ChooseObjectSetExportingSpatial,
    ChooseObjectSetExportingStatistics,
    ChooseAtLeastOneMeasurement,
    DetectObjectSetApplyNew,
    DetectObjectSetApplyNew2,
    DetectObjectSetApplyNew3,
    EveryObjectMatchesStatisticsFilters,
    GateObjectsStatisticsFiltersTraining,
    LabelImagesWrittenIntoLocal,
    LocalizationDriftAlignsSpotObject,
    ObjectSetNamesDifferDo,
    OnlyFilamentSetCarriesSholl,
    OnlySurfacesCellsSeedAnother,
    OpenDatasetAnalysing,
    OpenDatasetApplyingProtocol,
    OpenDatasetCalibrating,
    OpenDatasetCorrectingBleaching,
    OpenDatasetExportingSharePackage,
    OpenDatasetExportingShollAnalysis,
    OpenDatasetExportingProvenance,
    OpenDatasetRestoring,
    OpenDatasetSamplingMeasurementPoint,
    OpenDatasetSamplingProfile,
    OpenDatasetSamplingKymograph,
    OpenDatasetSaveView,
    PlaceMeasurementPointExportingThem,
    RenderSuperResolutionImageCurrent,
    SelectObjectSetStatisticsPanel,
    SwitchStatisticsTableObjectsTraining,
    AnalysisCarriesProtocol,
    AnalysisTooLargeAutomaticSnapshot,
    AnalysisStoppedObjectSetKept,
    AnsweredInquiryLongerBelongsSession,
    BackgroundChannelMissing,
    CellsGrowNucleusObjectSet,
    CellsGrowSurfaceNucleusObject,
    ChannelIntensityRangeNormalize,
    ChannelIntensityRangePlugin,
    ChannelIntensityRangeSmooth,
    ChannelRegistrationFinishedAfterLocalizations,
    ChannelRegistrationFinishedWhileDocument,
    ColocalizationFinishedAfterChannelsDrift,
    CurrentViewReadySharePackage,
    CutFinishedAfterGeometryMeasured,
    CutFinishedAfterGeometryOr,
    DatasetDeclaresPositiveFrameInterval,
    DatasetDecodesExportsMeasurementPoints,
    DatasetDoesHoldSceneRun,
    DatasetHoldsStoredResolutionLevel,
    DatasetStillOpeningCanExport,
    DatasetFingerprintPending,
    DatasetReaderStopped,
    DerivedChannelFinishedAfterChannels,
    DriftCorrectionAlignsStoredChannel,
    DriftCorrectionFinishedAfterLocalizations,
    DriftCorrectionFinishedWhileDocument,
    ImportFinishedAfterDriftOr,
    ImportFinishedAfterDriftOr2,
    LinearChannelChangedWhileCalibrating,
    LoadedDatasetCarriesFingerprintProject,
    LoadedDatasetCarriesFingerprintShare,
    LocalizationTableCarriesPhotonCount,
    MaskChannelNeedsObjectSet,
    MeasurementPointLeftSceneSampled,
    MeshExportStoppedFilesWritten,
    NucleusObjectSetHoldsDetected,
    ObjectColocalizationFinishedAfterObjects,
    DistanceProfileFinishedAfterObjects,
    NoDistanceProfile(String),
    NoObjectsToProfile(String),
    ObjectSetBeCopied,
    ObjectSetBeDerived,
    ObjectSetCarriesLocalizationTable,
    ObjectSetDerivesMask,
    ObjectSetHoldsMeasurementTable,
    ObjectSetHoldsObjectsRelate,
    ObjectSetHoldsSurfaceEdits,
    ObjectSetHoldsFilamentEdits,
    ObjectSetHoldsSpotEdits,
    ProtocolReplayEditsFilaments,
    ProtocolReplayEditsSpines,
    ProtocolReplayEditsSpots,
    ObjectSetsBeingDetectedThey,
    PlateSourceRead,
    PointSamplerMeasuredAnotherChannel,
    PointSamplesVoxelDatasetAt,
    ProjectAnalysisDoesFitDataset,
    ProjectFromAnotherDataset,
    ProjectFromAnotherShape,
    WellChangedKeptAnalysis,
    WellChangedResetAnalysis,
    ProtocolAlignsChannelDatasetDoes,
    ProtocolAlignsFrameDatasetDoes,
    ProtocolCouldStartNextStep,
    RatioChannelChangedWhileCalibrating,
    RatioChannelMissing,
    RecordedStateLongerFitsScene,
    RecoveredAnalysisUnsavedCarriesProject,
    RecoveryRecordGone,
    RecoverySnapshotHoldsAnotherDataset,
    RecoverySnapshotGone,
    RelationFinishedAfterObjectsRelated,
    ReviewedSceneBeOpened,
    SceneHoldsObjectsLabel,
    SceneHoldsSurfaceExport,
    SeedSourceAlreadyDerivesObject,
    SeedSourceLeftScene,
    SelectedChannelCarriesLocalizationTable,
    SelectedChannelIntensityRangeAlign,
    SelectedChannelIntensityRangeDetect,
    SmoothedChannelMissing,
    SpatialStatisticsStillBeingComputed,
    StatisticsChosenObjectSetHold,
    StitcherStoppedWroteMosaic,
    SuperResolutionImageFinishedAfter,
    SuperResolutionImageCleared,
    SurfaceEditsDeriveObjectSet,
    FilamentEditsDeriveObjectSet,
    SpotEditsDeriveObjectSet,
    TileFolderCouldBeScanned,
    TrackEndsAtFrameBe,
    TrackStartsLineageParent,
    ProjectRefersMemoryDatasetWhich,
    UnmixingNeedsTwoStoredChannels,
    UnmixingSeparatesTwoDyes,
    UnmixingDyesCarryDistinctNames,
    UnmixingSpectraSpanFiniteChannels,
    UnmixingSpectraStayInseparable,
    UnmixingCopiesStoredChannel,
    OpenDatasetUnmixingChannels,
    ViewerShowsRecordedAnalysisChange,
    WaitRunningAnalysisExportingDataset,
    WaitRunningAnalysisSwitchingWells,
    WaitRunningAnalysisOrExport,
    WaitRunningTransferRecovering,
    WaitRunningTransferSavingAnother,
    MaskedChannelCounts(String),
    CalibratingRestored(String),
    SmoothedChannel(String, String),
    MedianChannel(String, String),
    MorphologyChannel(String, String),
    GradientChannel(String, String),
    TubenessChannel(String, String),
    DogChannel(String, String),
    CalibratingEnhance(String),
    ThresholdChannel(String, String),
    ManualLabel(String),
    BackgroundChannel(String, String),
    PluginChannel(String, String, String),
    PluginChannelMissing,
    PluginTransformed(String, String),
    CalibratingRatio(String),
    CalibratingLinear(String),
    BooleanChannel(String),
    DistanceChannel(String),
    NormalizingBleach(String),
    RestoredChannel(String, String),
    RatioChannel(String, String, String),
    BleachChannel(String, String),
    LinearChannel(String),
    CalibratingUnmix(String),
    UnmixedChannels(usize, String),
    ProvenanceCrate(String),
    VoxelSize(f32, f32, f32),
    VoxelSizeRemeasured(f32, f32, f32, usize),
    FrameInterval(f32),
    StatisticsChanged(String, String),
    WroteFile(String),
    WroteStatistics(String, String),
    StatisticsUnmeasured(String, String),
    WroteMesh(String, String),
    WroteMeshes(usize, String, String),
    NotLocalizationTable(String),
    ExportedGraph(String),
    ExportedTracks(String),
    ExportedLocalizations(String),
    GraphExportFailed(String, Fault),
    TrackExportFailed(String, Fault),
    LocalizationExportFailed(String, Fault),
    WroteLabels(usize, usize, String),
    SharePackageAt(String),
    NoDatasetNamed(String),
    WroteMontage(String),
    ExportedSuperResolution(String),
    ClusteredLocalizations(u64, u32),
    ClusterRadius(f32, u32),
    SurfaceTraceFailed(crate::Fault),
    RowsInterrupted,
    ValuesInterrupted,
    ThumbnailFailed(String),
    SampledProfile(usize, usize, f32, String),
    SampledKymograph {
        frames: usize,
        samples: usize,
        channels: usize,
    },
    MeasuredPoint(u32, String),
    DriftAligned(usize, usize),
    RegisteredChannels(usize, usize, f32),
    CalibratedBeads(usize),
    AnalysisStoppedKept(crate::Fault),
    SeedDetectedNone(String),
    NoObjectsToColocalize(String),
    PairChannelsBeyond(String, usize),
    PaintedStrokes(usize),
    EditedSurfaces(usize),
    EditedFilaments(usize),
    DetectedSpines {
        spines: usize,
        frames: usize,
    },
    EditedSpines(usize),
    EditedSpots(usize),
    NoFilamentForSholl(String),
    NoWellCacheAnalysis(usize),
    NoLabelImage(String),
    LabelEverySetFailed(String),
    RecentListUnsaved(String),
    NotHttpUrl(String),
    RecoverFailed(String, String),
    NotImageOrProject(String),
    NoRecordedAnalysis(String),
    SeriesBeyondCount(usize, usize),
    FieldBeyondCount(usize, usize),
    NotReadableImage(String),
    SeriesLeftWellCache(usize, String),
    SavedAnalysis(String, String),
    VolumeRegionUnread(String),
    SaveBeforeRecovering(String),
    ReplayDrift(String),
    StitchWaitsFor(String),
    WroteDatasetZarr(usize, usize, u32, usize, String),
    WroteDatasetTiff(usize, usize, u32, usize, String),
    WroteDatasetRegionZarr(usize, usize, u32, usize, String),
    WroteDatasetRegionTiff(usize, usize, u32, usize, String),
    WroteSpatialData(usize, usize, usize, usize, String),
}

impl Notice {
    pub fn fault(fault: crate::Fault) -> Self {
        Self::Fault(fault)
    }

    pub fn context(what: What, subject: impl Into<String>, detail: impl Into<Self>) -> Self {
        let subject = subject.into();
        assert!(
            !subject.is_empty(),
            "a failure names the object it concerns"
        );
        Self::Context {
            what,
            subject,
            detail: Box::new(detail.into()),
        }
    }

    pub fn subject(&self) -> Option<&str> {
        match self {
            Self::Context { subject, .. } => Some(subject.as_str()),
            _ => None,
        }
    }

    pub fn text(&self, language: Language) -> String {
        let english = language == Language::English;
        match self {
            Self::Fault(fault) => fault.text(language),
            Self::BatchFolderHoldsNoNewDataset => match english {
                true => "the folder holds no new dataset".to_string(),
                false => "文件夹里没有新数据集".to_string(),
            },
            Self::BatchReaderStopped => match english {
                true => "the batch reader stopped".to_string(),
                false => "批处理读取线程已停止".to_string(),
            },
            Self::BatchWorkerStopped => match english {
                true => "the batch worker stopped".to_string(),
                false => "批处理工作线程已停止".to_string(),
            },
            Self::BatchCancelled => match english {
                true => "the batch was cancelled".to_string(),
                false => "批处理已取消".to_string(),
            },
            Self::BatchPauseBeforeReview => match english {
                true => "pause the batch before reviewing a dataset".to_string(),
                false => "请先暂停批处理再查看数据集".to_string(),
            },
            Self::BatchReviewedLeft => match english {
                true => "the reviewed dataset left the session".to_string(),
                false => "查看过的数据集已离开会话".to_string(),
            },
            Self::BatchChooseOutput => match english {
                true => "choose the batch output folder first".to_string(),
                false => "请先选择批处理的输出文件夹".to_string(),
            },
            Self::BatchFinishBeforeCorrection => match english {
                true => "finish the batch before recording its correction".to_string(),
                false => "请先结束批处理再记录修正".to_string(),
            },
            Self::BatchPauseBeforeCorrection => match english {
                true => "pause the batch before changing its corrections".to_string(),
                false => "请先暂停批处理再修改修正".to_string(),
            },
            Self::BatchReviewBeforeCorrection => match english {
                true => "review a dataset before recording its correction".to_string(),
                false => "请先查看数据集再记录修正".to_string(),
            },
            Self::BatchFinishBeforeClearing => match english {
                true => "finish the batch before clearing its correction".to_string(),
                false => "请先结束批处理再清除修正".to_string(),
            },
            Self::BatchReviewBeforeClearing => match english {
                true => "review a dataset before clearing its correction".to_string(),
                false => "请先查看数据集再清除修正".to_string(),
            },
            Self::BatchNeedProtocol => match english {
                true => "capture or load a protocol first".to_string(),
                false => "请先捕获或载入协议".to_string(),
            },
            Self::BatchNeedDatasets => match english {
                true => "add a folder of datasets first".to_string(),
                false => "请先添加数据集文件夹".to_string(),
            },
            Self::BatchNeedOutput => match english {
                true => "choose an output folder first".to_string(),
                false => "请先选择输出文件夹".to_string(),
            },
            Self::BatchSaveBeforeReview(name) => match (name, english) {
                (Some(name), true) => {
                    format!("save the unsaved analysis of {name} before reviewing another dataset")
                }
                (Some(name), false) => format!("请先保存 {name} 未保存的分析再查看其他数据集"),
                (None, true) => "save the analysis before reviewing another dataset".to_string(),
                (None, false) => "请先保存分析再查看其他数据集".to_string(),
            },
            Self::ClassifierTrained {
                measurements,
                classes,
                accuracy,
            } => match english {
                true => format!(
                    "trained a {classes}-class classifier on {measurements} features · {:.0}% held-out balanced accuracy",
                    f64::from(*accuracy) * 100.0
                ),
                false => format!(
                    "已用 {measurements} 个特征训练 {classes} 类分类器 · 留出平衡准确率 {:.0}%",
                    f64::from(*accuracy) * 100.0
                ),
            },
            Self::ClassifierExported(path) => match english {
                true => format!("exported the object classifier preset to {path}"),
                false => format!("已将对象分类器预设导出到 {path}"),
            },
            Self::ClassifierImported(path) => match english {
                true => format!("imported the object classifier preset from {path}"),
                false => format!("已从 {path} 导入对象分类器预设"),
            },
            Self::ClassifierUncertainSelected(count) => match english {
                true => format!("selected {count} uncertain objects"),
                false => format!("已选中 {count} 个不确定对象"),
            },
            Self::ClassifierNoUncertain => match english {
                true => "the frame holds no uncorrected objects to sample".to_string(),
                false => "此帧没有可采样的未修正对象".to_string(),
            },
            Self::PixelClassifierAdded { name } => match english {
                true => format!("added the pixel classifier {name}"),
                false => format!("已添加像素分类器 {name}"),
            },
            Self::PixelClassifierNeedsChannel => match english {
                true => "choose a scalar channel before adding a pixel classifier".to_string(),
                false => "添加像素分类器前请选择一个标量通道".to_string(),
            },
            Self::PixelClassifierTrained {
                features,
                classes,
                samples,
                accuracy,
            } => match english {
                true => format!(
                    "trained a {classes}-class pixel classifier on {features} features from {samples} voxels · {:.0}% held-out balanced accuracy",
                    f64::from(*accuracy) * 100.0
                ),
                false => format!(
                    "已用 {features} 个特征和 {samples} 个体素训练 {classes} 类像素分类器 · 留出平衡准确率 {:.0}%",
                    f64::from(*accuracy) * 100.0
                ),
            },
            Self::PixelClassifierExported(path) => match english {
                true => format!("exported the pixel classifier preset to {path}"),
                false => format!("已将像素分类器预设导出到 {path}"),
            },
            Self::PixelClassifierImported(path) => match english {
                true => format!("imported the pixel classifier preset from {path}"),
                false => format!("已从 {path} 导入像素分类器预设"),
            },
            Self::PsfExported(path) => match english {
                true => format!("exported the point spread function to {path}"),
                false => format!("已将点扩散函数导出到 {path}"),
            },
            Self::PsfImported(path) => match english {
                true => format!("imported the point spread function from {path}"),
                false => format!("已从 {path} 导入点扩散函数"),
            },
            Self::PluginInstalled { name, version } => match english {
                true => format!("installed the plugin {name} version {version}"),
                false => format!("已安装插件 {name} 版本 {version}"),
            },
            Self::PluginRemoved(name) => match english {
                true => format!("removed the plugin {name}"),
                false => format!("已移除插件 {name}"),
            },
            Self::ImportedTable { columns, objects } => match english {
                true => format!("imported {columns} external columns for {objects} objects"),
                false => format!("已为 {objects} 个对象导入 {columns} 个外部列"),
            },
            Self::ImarisUnread(names) => {
                let list = names
                    .iter()
                    .map(|(name, reason)| format!("{name} ({reason})"))
                    .collect::<Vec<_>>()
                    .join(", ");
                match english {
                    true => format!("the Imaris objects could not be read: {list}"),
                    false => format!("以下 Imaris 对象无法读取：{list}"),
                }
            }
            Self::ImarisSampled(sample) => {
                let mut text = match english {
                    true => format!(
                        "{} Imaris objects held no statistics and were measured from the voxels inside them",
                        sample.objects
                    ),
                    false => format!(
                        "{} 个 Imaris 对象没有统计值，已按对象内部的体素测量",
                        sample.objects
                    ),
                };
                if sample.lowest == sample.highest {
                    text.push_str(&match english {
                        true => format!(" · at level {}", sample.lowest),
                        false => format!(" · 在第 {} 级", sample.lowest),
                    });
                } else {
                    text.push_str(&match english {
                        true => format!(" · at levels {}–{}", sample.lowest, sample.highest),
                        false => format!(" · 在第 {}–{} 级", sample.lowest, sample.highest),
                    });
                }
                if let Some(coverage) = sample.coverage
                    && coverage < 1.0
                {
                    text.push_str(&match english {
                        true => format!(
                            " · each covered {:.0}% of its voxels",
                            f64::from(coverage) * 100.0
                        ),
                        false => format!(
                            " · 每个覆盖了自身 {:.0}% 的体素",
                            f64::from(coverage) * 100.0
                        ),
                    });
                }
                if sample.unmeasured > 0 {
                    text.push_str(&match english {
                        true => format!(
                            " · {} held no voxel inside and were sampled at their centre",
                            sample.unmeasured
                        ),
                        false => format!(
                            " · {} 个对象内部没有体素，已按其中心取样",
                            sample.unmeasured
                        ),
                    });
                }
                if sample.outside > 0.0 {
                    text.push_str(&match english {
                        true => format!(
                            " · up to {:.0}% of an object's bounds lay outside the dataset and stayed unsampled",
                            f64::from(sample.outside) * 100.0
                        ),
                        false => format!(
                            " · 对象边界最多有 {:.0}% 落在数据集外，未取样",
                            f64::from(sample.outside) * 100.0
                        ),
                    });
                }
                text
            }
            Self::Context {
                what,
                subject,
                detail,
            } => match english {
                true => format!(
                    "{} `{subject}` failed: {}",
                    what.verb(language),
                    detail.text(language)
                ),
                false => format!(
                    "{} `{subject}` 失败：{}",
                    what.verb(language),
                    detail.text(language)
                ),
            },
            Self::ProtocolChannels => match english {
                true => "a protocol replay builds its own derived channels".to_string(),
                false => "协议回放会自行生成派生通道".to_string(),
            },
            Self::ExportRunning => match english {
                true => "an export is already running".to_string(),
                false => "已有导出正在进行".to_string(),
            },
            Self::DatasetOpening => match english {
                true => "the dataset is still opening".to_string(),
                false => "数据集仍在打开".to_string(),
            },
            Self::AnalysisBusy => match english {
                true => "the object set is busy with an analysis".to_string(),
                false => "对象集正在分析中".to_string(),
            },
            Self::RegionOutside => match english {
                true => "the region does not overlap the dataset".to_string(),
                false => "区域与数据集不相交".to_string(),
            },
            Self::NoDataset => match english {
                true => "no dataset is open".to_string(),
                false => "没有打开的数据集".to_string(),
            },
            Self::NoPlate => match english {
                true => "no plate is open".to_string(),
                false => "没有打开的孔板".to_string(),
            },
            Self::NoNamedView => match english {
                true => "the document holds no such named view".to_string(),
                false => "文档中没有该命名视图".to_string(),
            },
            Self::NoAnimation => match english {
                true => "the document holds no such animation".to_string(),
                false => "文档中没有该动画".to_string(),
            },
            Self::AnimationNameRequired => match english {
                true => "name the animation before saving it".to_string(),
                false => "保存动画前请先为它命名".to_string(),
            },
            Self::LastAnimationKept => match english {
                true => "the last animation stays in the document".to_string(),
                false => "文档至少保留一套动画".to_string(),
            },
            Self::RatioChannelsMissing => match english {
                true => "the ratio channels are missing".to_string(),
                false => "缺少比值通道".to_string(),
            },
            Self::NoDetectedObjects => match english {
                true => "the analysis mask holds no detected objects".to_string(),
                false => "分析掩膜中没有检测到对象".to_string(),
            },
            Self::MeasureRelationExportingPairs => match english {
                true => "measure the relation before exporting its pairs".to_string(),
                false => "导出配对前先测量关系".to_string(),
            },
            Self::OnlyImportedObjectSetReads => match english {
                true => "only an imported object set reads a label image or a track file".to_string(),
                false => "只有导入的对象集能读取标签图像或轨迹文件".to_string(),
            },
            Self::OpenDatasetDerivingChannelArithmetic => match english {
                true => "open a dataset before deriving a channel arithmetic".to_string(),
                false => "派生通道运算前先打开数据集".to_string(),
            },
            Self::OpenDatasetDerivingRatioChannel => match english {
                true => "open a dataset before deriving a ratio channel".to_string(),
                false => "派生比值通道前先打开数据集".to_string(),
            },
            Self::OpenDatasetExportingMeasurementPoints => match english {
                true => "open a dataset before exporting its measurement points".to_string(),
                false => "导出测量点前先打开数据集".to_string(),
            },
            Self::ChannelRegistrationAlignsStoredChannel => match english {
                true => "the channel registration aligns a stored channel".to_string(),
                false => "通道配准只对齐已存储通道".to_string(),
            },
            Self::DatasetHoldsOneChannelRegister => match english {
                true => "the dataset holds one channel to register".to_string(),
                false => "数据集只有一个通道，无需配准".to_string(),
            },
            Self::DatasetHoldsOneFrameAlign => match english {
                true => "the dataset holds one frame to align".to_string(),
                false => "数据集只有一帧，无需对齐".to_string(),
            },
            Self::DatasetNeedsTwoChannelsColocalize => match english {
                true => "the dataset needs two channels to colocalize".to_string(),
                false => "共定位需要两个通道".to_string(),
            },
            Self::ObjectSetCarriesMaskEdits => match english {
                true => "the object set carries no mask edits".to_string(),
                false => "对象集没有掩膜编辑".to_string(),
            },
            Self::SelectedChannelsIntensityRangeColocalize => match english {
                true => "the selected channels have no intensity range to colocalize".to_string(),
                false => "所选通道没有可共定位的强度范围".to_string(),
            },
            Self::StatisticsBeingMeasuredTheyExported => match english {
                true => "the statistics are being measured before they are exported".to_string(),
                false => "统计仍在测量".to_string(),
            },
            Self::StitchedMosaicReadyUnsavedAnalysis => match english {
                true => "the stitched mosaic is ready, and the unsaved analysis stays open until it is saved".to_string(),
                false => "拼接已完成，未保存的分析在保存前保持打开".to_string(),
            },
            Self::TargetObjectSetHoldsObjects => match english {
                true => "the target object set holds no objects to relate to".to_string(),
                false => "目标对象集没有可关联的对象".to_string(),
            },
            Self::DatasetFileOrRemoteSource => match english {
                true => "this dataset has no file or remote source to record in a project".to_string(),
                false => "该数据集没有可写入工程的文件或远程来源".to_string(),
            },
            Self::ViewerShowsRecordedAnalysisSave => match english {
                true => "this viewer shows a recorded analysis and cannot save it".to_string(),
                false => "该视图显示的是记录的分析，无法保存".to_string(),
            },
            Self::BleachCorrectionNormalizesStoredChannel => match english {
                true => "a bleach correction normalizes a stored channel".to_string(),
                false => "光漂白校正只归一化已存储通道".to_string(),
            },
            Self::BooleanChannelCombinesTwoEarlier => match english {
                true => "a boolean channel combines two earlier presence channels of the dataset".to_string(),
                false => "布尔通道合并数据集的两个已有存在通道".to_string(),
            },
            Self::DistanceChannelSource => match english {
                true => "a distance channel derives from a label or mask channel".to_string(),
                false => "距离通道只能从标签或掩膜通道派生".to_string(),
            },
            Self::BooleanChannelCombinesTwoPresence => match english {
                true => "a boolean channel combines two presence channels of the dataset".to_string(),
                false => "布尔通道合并数据集的两个存在通道".to_string(),
            },
            Self::ThresholdChannelMissing => match english {
                true => "the channel to threshold is missing".to_string(),
                false => "缺少待阈值化的通道".to_string(),
            },
            Self::MedianChannelMissing => match english {
                true => "the channel to filter with a median is missing".to_string(),
                false => "缺少待中值滤波的通道".to_string(),
            },
            Self::MorphologyChannelMissing => match english {
                true => "the channel to shape morphologically is missing".to_string(),
                false => "缺少待形态学处理的通道".to_string(),
            },
            Self::EnhanceChannelMissing => match english {
                true => "the channel to enhance is missing".to_string(),
                false => "缺少待增强的通道".to_string(),
            },
            Self::EnhanceChannelChangedWhileCalibrating => match english {
                true => "the enhancement channel changed while its range was calibrating".to_string(),
                false => "增强通道在标定范围期间已发生变化".to_string(),
            },
            Self::OpenDatasetEnhancingChannel => match english {
                true => "open a dataset before deriving an enhancement channel".to_string(),
                false => "派生增强通道前先打开数据集".to_string(),
            },
            Self::ChannelIntensityRangeThreshold => match english {
                true => "the channel has no intensity range to threshold".to_string(),
                false => "该通道没有可阈值化的强度范围".to_string(),
            },
            Self::DivisionLinksTrackEndTwo => match english {
                true => "a division links a track end to two later lineage starts".to_string(),
                false => "分裂把轨迹末端连到两个后续谱系起点".to_string(),
            },
            Self::LabelExportAlreadyRunning => match english {
                true => "a label export is already running".to_string(),
                false => "已有标签导出正在进行".to_string(),
            },
            Self::UnmixingNeedsTwoStoredChannels => match english {
                true => "unmixing channels needs a dataset of at least two stored channels".to_string(),
                false => "解混通道需要数据集至少有两个采集通道".to_string(),
            },
            Self::UnmixingSeparatesTwoDyes => match english {
                true => "unmixing channels separates at least two dyes".to_string(),
                false => "解混通道至少分离两种染料".to_string(),
            },
            Self::UnmixingDyesCarryDistinctNames => match english {
                true => "the dyes of an unmixing carry distinct non-empty names".to_string(),
                false => "解混的染料必须名字各不相同且非空".to_string(),
            },
            Self::UnmixingSpectraSpanFiniteChannels => match english {
                true => "every dye spectrum spans every acquisition channel with finite weights".to_string(),
                false => "每种染料的光谱必须覆盖全部采集通道且系数有限".to_string(),
            },
            Self::UnmixingSpectraStayInseparable => match english {
                true => "the dye spectra cannot be told apart".to_string(),
                false => "这些染料光谱无法相互区分".to_string(),
            },
            Self::UnmixingCopiesStoredChannel => match english {
                true => "an unmixing that copies a stored channel separates nothing".to_string(),
                false => "解混结果与采集通道相同意味着没有分离任何串色".to_string(),
            },
            Self::OpenDatasetUnmixingChannels => match english {
                true => "open a dataset before unmixing its channels".to_string(),
                false => "解混通道前先打开数据集".to_string(),
            },
            Self::LinearChannelSumsEarlierChannels => match english {
                true => "a linear channel sums earlier channels of the dataset and differs from them".to_string(),
                false => "线性通道累加数据集的已有通道，且与它们不同".to_string(),
            },
            Self::LinearChannelSumsChannelsNames => match english {
                true => "a linear channel sums the channels it names and differs from them".to_string(),
                false => "线性通道累加所指通道，且与它们不同".to_string(),
            },
            Self::MaskChannelDerivesObjectSet => match english {
                true => "a mask channel derives from this object set".to_string(),
                false => "掩膜通道由该对象集派生".to_string(),
            },
            Self::MergeJoinsTwoEarlierTrack => match english {
                true => "a merge joins two earlier track ends to a later lineage start".to_string(),
                false => "合并把两个较早的轨迹末端连到一个后续谱系起点".to_string(),
            },
            Self::MergedObjectSetCarriesDetection => match english {
                true => "a merged object set carries no detection to run".to_string(),
                false => "合并的对象集没有可运行的检测".to_string(),
            },
            Self::BooleanObjectSetCarriesDetection => match english {
                true => "a boolean object set carries no detection to run".to_string(),
                false => "布尔对象集没有可运行的检测".to_string(),
            },
            Self::MergedObjectSetOnlyChanges => match english {
                true => "a merged object set only changes its cut filters".to_string(),
                false => "合并的对象集只改变其剪切过滤器".to_string(),
            },
            Self::ParentTrackEndsDaughterStarts => match english {
                true => "a parent track ends before its daughter starts".to_string(),
                false => "母轨迹在子轨迹开始前结束".to_string(),
            },
            Self::PlateMontageAlreadyRunning => match english {
                true => "a plate montage is already running".to_string(),
                false => "已有孔板拼图正在进行".to_string(),
            },
            Self::PointSpreadFunctionCalibrationAlready => match english {
                true => "a point spread function calibration is already running".to_string(),
                false => "已有 PSF 标定正在进行".to_string(),
            },
            Self::PointSpreadFunctionCalibratedStored => match english {
                true => "a point spread function is calibrated from a stored channel".to_string(),
                false => "PSF 从已存储通道标定".to_string(),
            },
            Self::ProjectTransferAlreadyRunning => match english {
                true => "a project transfer is already running".to_string(),
                false => "已有工程传输正在进行".to_string(),
            },
            Self::ProtocolReplayBuildsOwnMask => match english {
                true => "a protocol replay builds its own mask channels".to_string(),
                false => "协议回放会自行生成掩膜通道".to_string(),
            },
            Self::ProtocolReplayCalibratesPointSpread => match english {
                true => "a protocol replay calibrates the point spread function it records".to_string(),
                false => "协议回放会标定它记录的 PSF".to_string(),
            },
            Self::ProtocolReplayEditsSurfaces => match english {
                true => "a protocol replay edits no surfaces".to_string(),
                false => "协议回放不编辑表面".to_string(),
            },
            Self::ProtocolReplayKeepsMaskChannels => match english {
                true => "a protocol replay keeps the mask channels it staged".to_string(),
                false => "协议回放保留它准备的掩膜通道".to_string(),
            },
            Self::ProtocolReplayKeepsSeedsStaged => match english {
                true => "a protocol replay keeps the seeds it staged".to_string(),
                false => "协议回放保留它准备的种子".to_string(),
            },
            Self::ProtocolReplayMergesObjectSets => match english {
                true => "a protocol replay merges no object sets".to_string(),
                false => "协议回放不合并对象集".to_string(),
            },
            Self::ProtocolReplayCombinesObjectSets => match english {
                true => "a protocol replay combines no object sets by hand".to_string(),
                false => "协议回放不手工组合对象集".to_string(),
            },
            Self::ProtocolReplayOwnsLabelImages => match english {
                true => "a protocol replay owns the label images it exports".to_string(),
                false => "协议回放自行管理它导出的标签图像".to_string(),
            },
            Self::ProtocolReplayPaintsMasks => match english {
                true => "a protocol replay paints no masks".to_string(),
                false => "协议回放不绘制掩膜".to_string(),
            },
            Self::RatioChannelDividesTwoDistinct => match english {
                true => "a ratio channel divides two distinct channels".to_string(),
                false => "比值通道相除两个不同通道".to_string(),
            },
            Self::RestoredChannelRestoresStoredChannel => match english {
                true => "a restored channel restores a stored channel".to_string(),
                false => "复原通道复原已存储通道".to_string(),
            },
            Self::SharePackageNeedsLocalDataset => match english {
                true => "a share package needs a local dataset; a remote or in-memory dataset cannot be packaged".to_string(),
                false => "分享包需要本地数据集；远程或内存中的数据集无法打包".to_string(),
            },
            Self::TileFolderHoldsAtLeast => match english {
                true => "a tile folder holds at least two images".to_string(),
                false => "瓦片文件夹至少需要两张图像".to_string(),
            },
            Self::TrackJoinsLaterTrackThat => match english {
                true => "a track joins a later track that starts a lineage".to_string(),
                false => "轨迹连接到开始谱系的后续轨迹".to_string(),
            },
            Self::ImportedObjectSetMeasuredLabel => match english {
                true => "an imported object set is measured from its label image".to_string(),
                false => "导入的对象集从其标签图像测量".to_string(),
            },
            Self::ObjectSetBeLimitedOwn => match english {
                true => "an object set cannot be limited to its own objects".to_string(),
                false => "对象集不能限制在自身对象内".to_string(),
            },
            Self::ObjectSetSeedItself => match english {
                true => "an object set cannot seed from itself".to_string(),
                false => "对象集不能以自身为种子".to_string(),
            },
            Self::AnotherChannelNeedsLocalizationTable => match english {
                true => "another channel needs a localization table to register".to_string(),
                false => "另一个通道需要定位表才能配准".to_string(),
            },
            Self::CaptureOrLoadProtocolFirst => match english {
                true => "capture or load a protocol first".to_string(),
                false => "先采集或载入协议".to_string(),
            },
            Self::ChooseDistanceAnnotationSampleProfile => match english {
                true => "choose a distance annotation to sample a profile".to_string(),
                false => "选择距离标注才能采样轮廓".to_string(),
            },
            Self::ChooseDistanceAnnotationSampleKymograph => match english {
                true => "choose a distance annotation to sample a kymograph".to_string(),
                false => "选择距离标注才能采样时空图".to_string(),
            },
            Self::ChooseMeasurementPointSampleIntensities => match english {
                true => "choose a measurement point to sample its intensities".to_string(),
                false => "选择测量点才能采样其强度".to_string(),
            },
            Self::ChooseObjectSetExportingSpatial => match english {
                true => "choose an object set before exporting its spatial statistics".to_string(),
                false => "导出空间统计前先选择对象集".to_string(),
            },
            Self::ChooseObjectSetExportingStatistics => match english {
                true => "choose an object set before exporting statistics".to_string(),
                false => "导出统计前先选择对象集".to_string(),
            },
            Self::ChooseAtLeastOneMeasurement => match english {
                true => "choose at least one feature to train the classifier".to_string(),
                false => "至少选择一个特征才能训练分类器".to_string(),
            },
            Self::DetectObjectSetApplyNew => match english {
                true => "detect the object set to apply the new detection settings".to_string(),
                false => "检测对象集后才能应用新的检测设置".to_string(),
            },
            Self::DetectObjectSetApplyNew2 => match english {
                true => "detect the object set to apply the new segmentation settings".to_string(),
                false => "检测对象集后才能应用新的分割设置".to_string(),
            },
            Self::DetectObjectSetApplyNew3 => match english {
                true => "detect the object set to apply the new surface settings".to_string(),
                false => "检测对象集后才能应用新的表面设置".to_string(),
            },
            Self::EveryObjectMatchesStatisticsFilters => match english {
                true => "every object matches the statistics filters".to_string(),
                false => "所有对象都满足统计过滤器".to_string(),
            },
            Self::GateObjectsStatisticsFiltersTraining => match english {
                true => "gate the objects with statistics filters before training".to_string(),
                false => "先用统计过滤器筛选对象再训练".to_string(),
            },
            Self::LabelImagesWrittenIntoLocal => match english {
                true => "label images are written into local OME-Zarr datasets".to_string(),
                false => "标签图像写入本地 OME-Zarr 数据集".to_string(),
            },
            Self::LocalizationDriftAlignsSpotObject => match english {
                true => "localization drift aligns a spot object set".to_string(),
                false => "定位漂移只对齐点状对象集".to_string(),
            },
            Self::ObjectSetNamesDifferDo => match english {
                true => "object set names differ and do not collide as file names".to_string(),
                false => "对象集名称互不相同，作为文件名也不冲突".to_string(),
            },
            Self::OnlyFilamentSetCarriesSholl => match english {
                true => "only a filament set carries a Sholl analysis".to_string(),
                false => "只有纤维对象集有 Sholl 分析".to_string(),
            },
            Self::OnlySurfacesCellsSeedAnother => match english {
                true => "only surfaces and cells seed from another object set".to_string(),
                false => "只有表面与细胞能从别的对象集取种子".to_string(),
            },
            Self::OpenDatasetAnalysing => match english {
                true => "open a dataset before analysing it".to_string(),
                false => "分析前先打开数据集".to_string(),
            },
            Self::OpenDatasetApplyingProtocol => match english {
                true => "open a dataset before applying a protocol".to_string(),
                false => "应用协议前先打开数据集".to_string(),
            },
            Self::OpenDatasetCalibrating => match english {
                true => "open a dataset before calibrating it".to_string(),
                false => "标定前先打开数据集".to_string(),
            },
            Self::OpenDatasetCorrectingBleaching => match english {
                true => "open a dataset before correcting its bleaching".to_string(),
                false => "校正光漂白前先打开数据集".to_string(),
            },
            Self::OpenDatasetExportingSharePackage => match english {
                true => "open a dataset before exporting a share package".to_string(),
                false => "导出分享包前先打开数据集".to_string(),
            },
            Self::OpenDatasetExportingShollAnalysis => match english {
                true => "open a dataset before exporting its Sholl analysis".to_string(),
                false => "导出 Sholl 分析前先打开数据集".to_string(),
            },
            Self::OpenDatasetExportingProvenance => match english {
                true => "open a dataset before exporting its provenance".to_string(),
                false => "导出溯源前先打开数据集".to_string(),
            },
            Self::OpenDatasetRestoring => match english {
                true => "open a dataset before restoring it".to_string(),
                false => "复原前先打开数据集".to_string(),
            },
            Self::OpenDatasetSamplingMeasurementPoint => match english {
                true => "open a dataset before sampling a measurement point".to_string(),
                false => "采样测量点前先打开数据集".to_string(),
            },
            Self::OpenDatasetSamplingProfile => match english {
                true => "open a dataset before sampling a profile".to_string(),
                false => "采样轮廓前先打开数据集".to_string(),
            },
            Self::OpenDatasetSamplingKymograph => match english {
                true => "open a dataset before sampling a kymograph".to_string(),
                false => "采样时空图前先打开数据集".to_string(),
            },
            Self::OpenDatasetSaveView => match english {
                true => "open a dataset to save its view".to_string(),
                false => "保存视图前先打开数据集".to_string(),
            },
            Self::PlaceMeasurementPointExportingThem => match english {
                true => "place a measurement point before exporting them".to_string(),
                false => "导出测量点前先放置测量点".to_string(),
            },
            Self::RenderSuperResolutionImageCurrent => match english {
                true => "render a super-resolution image of the current parameters before estimating the cluster parameters".to_string(),
                false => "先用当前参数渲染超分辨率图像，再估计簇参数".to_string(),
            },
            Self::SelectObjectSetStatisticsPanel => match english {
                true => "select the object set in the statistics panel before training".to_string(),
                false => "先在统计面板选择对象集再训练".to_string(),
            },
            Self::SwitchStatisticsTableObjectsTraining => match english {
                true => "switch the statistics table to objects before training".to_string(),
                false => "先把统计表切到对象再训练".to_string(),
            },
            Self::AnalysisCarriesProtocol => match english {
                true => "the analysis carries no protocol".to_string(),
                false => "该分析没有协议".to_string(),
            },
            Self::AnalysisTooLargeAutomaticSnapshot => match english {
                true => "the analysis is too large for an automatic snapshot, so save the project before closing".to_string(),
                false => "分析过大，无法自动快照，请在关闭前保存工程".to_string(),
            },
            Self::AnalysisStoppedObjectSetKept => match english {
                true => "the analysis stopped and the object set kept the geometry, curation and tracks it held before it".to_string(),
                false => "分析中断，对象集保留分析前的几何、整理与轨迹".to_string(),
            },
            Self::AnsweredInquiryLongerBelongsSession => match english {
                true => "the answered inquiry no longer belongs to the session".to_string(),
                false => "已回答的询问不再属于该会话".to_string(),
            },
            Self::BackgroundChannelMissing => match english {
                true => "the background channel is missing".to_string(),
                false => "缺少背景通道".to_string(),
            },
            Self::CellsGrowNucleusObjectSet => match english {
                true => "the cells grow from a nucleus object set".to_string(),
                false => "细胞从核对象集生长".to_string(),
            },
            Self::CellsGrowSurfaceNucleusObject => match english {
                true => "the cells grow from a surface nucleus object set".to_string(),
                false => "细胞从表面核对象集生长".to_string(),
            },
            Self::ChannelIntensityRangeNormalize => match english {
                true => "the channel has no intensity range to normalize".to_string(),
                false => "该通道没有可归一化的强度范围".to_string(),
            },
            Self::ChannelIntensityRangeSmooth => match english {
                true => "the channel has no intensity range to smooth".to_string(),
                false => "该通道没有可平滑的强度范围".to_string(),
            },
            Self::ChannelIntensityRangePlugin => match english {
                true => "the channel has no intensity range for the plugin".to_string(),
                false => "该通道没有可交给插件的强度范围".to_string(),
            },
            Self::ChannelRegistrationFinishedAfterLocalizations => match english {
                true => "the channel registration finished after the localizations or channels it aligned changed, so its result was discarded".to_string(),
                false => "通道配准完成时，它对齐的定位点或通道已变化，结果被丢弃".to_string(),
            },
            Self::ChannelRegistrationFinishedWhileDocument => match english {
                true => "the channel registration finished while the document was loading, so its result was discarded".to_string(),
                false => "通道配准完成时文档已切换，结果被丢弃".to_string(),
            },
            Self::ColocalizationFinishedAfterChannelsDrift => match english {
                true => "the colocalization finished after the channels, drift, pair or mask it measured changed, so its result was discarded".to_string(),
                false => "共定位完成时，它测量的通道、漂移、配对或掩膜已变化，结果被丢弃".to_string(),
            },
            Self::CurrentViewReadySharePackage => match english {
                true => "the current view is not ready for a share package".to_string(),
                false => "当前视图尚未就绪，无法生成分享包".to_string(),
            },
            Self::CutFinishedAfterGeometryMeasured => match english {
                true => "the cut finished after the geometry it measured changed, so its result was discarded".to_string(),
                false => "剪切完成时，它测量的几何已变化，结果被丢弃".to_string(),
            },
            Self::CutFinishedAfterGeometryOr => match english {
                true => "the cut finished after the geometry or parameters it measured changed, so it restarted".to_string(),
                false => "剪切完成时，它测量的几何或参数已变化，已重新开始".to_string(),
            },
            Self::DatasetDeclaresPositiveFrameInterval => match english {
                true => "the dataset declares no positive frame interval to export".to_string(),
                false => "数据集没有正的帧间隔，无法导出".to_string(),
            },
            Self::DatasetDecodesExportsMeasurementPoints => match english {
                true => "the dataset decodes before it exports its measurement points".to_string(),
                false => "数据集解码完成后才能导出测量点".to_string(),
            },
            Self::DatasetDoesHoldSceneRun => match english {
                true => "the dataset does not hold the scene the run recorded".to_string(),
                false => "数据集没有该运行记录的场景".to_string(),
            },
            Self::DatasetHoldsStoredResolutionLevel => match english {
                true => "the dataset holds no stored resolution level".to_string(),
                false => "数据集没有已存储的分辨率层级".to_string(),
            },
            Self::DatasetStillOpeningCanExport => match english {
                true => "the dataset is still opening before it can export".to_string(),
                false => "数据集仍在打开，无法导出".to_string(),
            },
            Self::DatasetFingerprintPending => match english {
                true => "the dataset fingerprint is not ready yet".to_string(),
                false => "数据集指纹尚未就绪".to_string(),
            },
            Self::DatasetReaderStopped => match english {
                true => "the dataset reader stopped".to_string(),
                false => "数据集读取已停止".to_string(),
            },
            Self::DerivedChannelFinishedAfterChannels => match english {
                true => "the derived channel finished after the channels it measured changed, so its range was discarded".to_string(),
                false => "派生通道完成时，它测量的通道已变化，量程被丢弃".to_string(),
            },
            Self::DriftCorrectionAlignsStoredChannel => match english {
                true => "the drift correction aligns a stored channel".to_string(),
                false => "漂移校正只对齐已存储通道".to_string(),
            },
            Self::DriftCorrectionFinishedAfterLocalizations => match english {
                true => "the drift correction finished after the localizations or image it aligned changed, so its result was discarded".to_string(),
                false => "漂移校正完成时，它对齐的定位点或图像已变化，结果被丢弃".to_string(),
            },
            Self::DriftCorrectionFinishedWhileDocument => match english {
                true => "the drift correction finished while the document was loading, so its result was discarded".to_string(),
                false => "漂移校正完成时文档已切换，结果被丢弃".to_string(),
            },
            Self::ImportFinishedAfterDriftOr => match english {
                true => "the import finished after the drift or registration it applied changed, so it restarted".to_string(),
                false => "导入完成时，它应用的漂移或配准已变化，已重新开始".to_string(),
            },
            Self::ImportFinishedAfterDriftOr2 => match english {
                true => "the import finished after the drift or registration it applied changed, so it was discarded and cannot restart while the dataset is busy".to_string(),
                false => "导入完成时，它应用的漂移或配准已变化，结果被丢弃，数据集忙时无法重启".to_string(),
            },
            Self::LinearChannelChangedWhileCalibrating => match english {
                true => "the linear channel changed while it was calibrating".to_string(),
                false => "线性通道在标定过程中变化".to_string(),
            },
            Self::LoadedDatasetCarriesFingerprintProject => match english {
                true => "the loaded dataset carries no fingerprint for a project".to_string(),
                false => "已载入的数据集没有可写入工程的指纹".to_string(),
            },
            Self::LoadedDatasetCarriesFingerprintShare => match english {
                true => "the loaded dataset carries no fingerprint for a share package".to_string(),
                false => "已载入的数据集没有可写入分享包的指纹".to_string(),
            },
            Self::LocalizationTableCarriesPhotonCount => match english {
                true => "the localization table carries no photon count to filter".to_string(),
                false => "定位表没有可过滤的光子数".to_string(),
            },
            Self::MaskChannelNeedsObjectSet => match english {
                true => "the mask channel needs its object set detected".to_string(),
                false => "掩膜通道需要先检测它的对象集".to_string(),
            },
            Self::MeasurementPointLeftSceneSampled => match english {
                true => "the measurement point left the scene before it sampled".to_string(),
                false => "测量点在采样前离开了场景".to_string(),
            },
            Self::MeshExportStoppedFilesWritten => match english {
                true => "the mesh export stopped before the files were written".to_string(),
                false => "网格导出在写文件前停止".to_string(),
            },
            Self::NucleusObjectSetHoldsDetected => match english {
                true => "the nucleus object set holds no detected objects".to_string(),
                false => "核对象集没有检测到对象".to_string(),
            },
            Self::ObjectColocalizationFinishedAfterObjects => match english {
                true => "the object colocalization finished after the objects or channels it measured changed, so its result was discarded".to_string(),
                false => "对象共定位完成时，它测量的对象或通道已变化，结果被丢弃".to_string(),
            },
            Self::DistanceProfileFinishedAfterObjects => match english {
                true => "the distance profile finished after the objects or channels it measured changed, so its result was discarded".to_string(),
                false => "距离剖面完成时，它测量的对象或通道已变化，结果被丢弃".to_string(),
            },
            Self::NoDistanceProfile(name) => match english {
                true => format!("{name} holds no distance profile to export"),
                false => format!("{name} 没有可导出的距离剖面"),
            },
            Self::NoObjectsToProfile(name) => match english {
                true => format!("{name} holds no objects to profile"),
                false => format!("{name} 没有可计算剖面的对象"),
            },
            Self::ObjectSetBeCopied => match english {
                true => "the object set cannot be copied".to_string(),
                false => "对象集无法复制".to_string(),
            },
            Self::ObjectSetBeDerived => match english {
                true => "the object set cannot be derived".to_string(),
                false => "对象集无法派生".to_string(),
            },
            Self::ObjectSetCarriesLocalizationTable => match english {
                true => "the object set carries no localization table to align".to_string(),
                false => "对象集没有可对齐的定位表".to_string(),
            },
            Self::ObjectSetDerivesMask => match english {
                true => "the object set derives no mask".to_string(),
                false => "对象集没有派生掩膜".to_string(),
            },
            Self::ObjectSetHoldsMeasurementTable => match english {
                true => "the object set holds no measurement table".to_string(),
                false => "对象集没有测量表".to_string(),
            },
            Self::ObjectSetHoldsObjectsRelate => match english {
                true => "the object set holds no objects to relate from".to_string(),
                false => "对象集没有可关联的对象".to_string(),
            },
            Self::ObjectSetHoldsSurfaceEdits => match english {
                true => "the object set holds no surface edits".to_string(),
                false => "对象集没有表面编辑".to_string(),
            },
            Self::ObjectSetHoldsFilamentEdits => match english {
                true => "the object set holds no filament edits".to_string(),
                false => "对象集没有丝状体编辑".to_string(),
            },
            Self::ObjectSetHoldsSpotEdits => match english {
                true => "the object set holds no spot edits".to_string(),
                false => "对象集没有斑点编辑".to_string(),
            },
            Self::ProtocolReplayEditsSpines => match english {
                true => "a protocol replay owns the spine edits of its object sets".to_string(),
                false => "协议回放会重建棘突对象集，不能在此编辑棘突".to_string(),
            },
            Self::ProtocolReplayEditsFilaments => match english {
                true => "the protocol replay edits the filaments".to_string(),
                false => "协议回放正在编辑丝状体".to_string(),
            },
            Self::ProtocolReplayEditsSpots => match english {
                true => "a protocol replay owns the spot edits of its object sets".to_string(),
                false => "协议回放会重建斑点对象集，不能在此编辑斑点".to_string(),
            },
            Self::ObjectSetsBeingDetectedThey => match english {
                true => "the object sets are being detected before they relate".to_string(),
                false => "对象集正在检测，之后才能关联".to_string(),
            },
            Self::PlateSourceRead => match english {
                true => "the plate has no source to read".to_string(),
                false => "孔板没有可读取的来源".to_string(),
            },
            Self::PointSamplerMeasuredAnotherChannel => match english {
                true => "the point sampler measured another channel layout than the dataset holds".to_string(),
                false => "点采样测量的通道布局与数据集不符".to_string(),
            },
            Self::PointSamplesVoxelDatasetAt => match english {
                true => "the point samples no voxel of the dataset at this frame".to_string(),
                false => "该帧的测量点没有采到数据集体素".to_string(),
            },
            Self::ProjectFromAnotherDataset => match english {
                true => "the project was saved from a different dataset".to_string(),
                false => "该工程来自另一个数据集".to_string(),
            },
            Self::ProjectFromAnotherShape => match english {
                true => "the project was saved from a dataset with a different shape, channels or duration".to_string(),
                false => "该工程来自一个形状、通道或时长不同的数据集".to_string(),
            },
            Self::WellChangedKeptAnalysis => match english {
                true => "the well changed since it was last open, so its unsaved analysis was set aside to save or discard".to_string(),
                false => "该孔自上次打开后已改变，未保存的分析被搁置待保存或丢弃".to_string(),
            },
            Self::WellChangedResetAnalysis => match english {
                true => "the well changed since it was last open, so its analysis was reset".to_string(),
                false => "该孔自上次打开后已改变，分析被重置".to_string(),
            },
            Self::ProjectAnalysisDoesFitDataset => match english {
                true => "the project analysis does not fit this dataset, so it opens without its recorded state".to_string(),
                false => "工程分析与该数据集不符，打开时不带记录状态".to_string(),
            },
            Self::ProtocolAlignsChannelDatasetDoes => match english {
                true => "the protocol aligns a channel the dataset does not hold".to_string(),
                false => "协议对齐的通道不在数据集中".to_string(),
            },
            Self::ProtocolAlignsFrameDatasetDoes => match english {
                true => "the protocol aligns to a frame the dataset does not hold".to_string(),
                false => "协议对齐的帧不在数据集中".to_string(),
            },
            Self::ProtocolCouldStartNextStep => match english {
                true => "the protocol could not start its next step".to_string(),
                false => "协议无法开始下一步".to_string(),
            },
            Self::RatioChannelChangedWhileCalibrating => match english {
                true => "the ratio channel changed while it was calibrating".to_string(),
                false => "比值通道在标定过程中变化".to_string(),
            },
            Self::RatioChannelMissing => match english {
                true => "the ratio channel is missing".to_string(),
                false => "缺少比值通道".to_string(),
            },
            Self::RecordedStateLongerFitsScene => match english {
                true => "the recorded state no longer fits this scene, so it was not restored".to_string(),
                false => "记录的状态已不适合该场景，未复原".to_string(),
            },
            Self::RecoveredAnalysisUnsavedCarriesProject => match english {
                true => "the recovered analysis is unsaved and carries no project path".to_string(),
                false => "复原的分析尚未保存，也没有工程路径".to_string(),
            },
            Self::RecoveryRecordGone => match english {
                true => "the recovery record is gone".to_string(),
                false => "恢复记录已不在".to_string(),
            },
            Self::RecoverySnapshotHoldsAnotherDataset => match english {
                true => "the recovery snapshot holds another dataset or shape, so it was discarded".to_string(),
                false => "恢复快照属于别的数据集或形状，已丢弃".to_string(),
            },
            Self::RecoverySnapshotGone => match english {
                true => "the recovery snapshot is gone".to_string(),
                false => "恢复快照已不在".to_string(),
            },
            Self::RelationFinishedAfterObjectsRelated => match english {
                true => "the relation finished after the objects it related changed, so its result was discarded".to_string(),
                false => "关系完成时，它关联的对象已变化，结果被丢弃".to_string(),
            },
            Self::ReviewedSceneBeOpened => match english {
                true => "the reviewed scene cannot be opened".to_string(),
                false => "复核的场景无法打开".to_string(),
            },
            Self::SceneHoldsObjectsLabel => match english {
                true => "the scene holds no objects to label".to_string(),
                false => "场景没有可标注的对象".to_string(),
            },
            Self::SceneHoldsSurfaceExport => match english {
                true => "the scene holds no object set to export".to_string(),
                false => "场景没有可导出的对象集".to_string(),
            },
            Self::SeedSourceAlreadyDerivesObject => match english {
                true => "the seed source already derives from the object set".to_string(),
                false => "种子来源已经派生自该对象集".to_string(),
            },
            Self::SeedSourceLeftScene => match english {
                true => "the seed source left the scene".to_string(),
                false => "种子来源离开了场景".to_string(),
            },
            Self::SelectedChannelCarriesLocalizationTable => match english {
                true => "the selected channel carries no localization table to register from".to_string(),
                false => "所选通道没有可配准的定位表".to_string(),
            },
            Self::SelectedChannelIntensityRangeAlign => match english {
                true => "the selected channel has no intensity range to align".to_string(),
                false => "所选通道没有可对齐的强度范围".to_string(),
            },
            Self::SelectedChannelIntensityRangeDetect => match english {
                true => "the selected channel has no intensity range to detect".to_string(),
                false => "所选通道没有可检测的强度范围".to_string(),
            },
            Self::SmoothedChannelMissing => match english {
                true => "the smoothed channel is missing".to_string(),
                false => "缺少平滑通道".to_string(),
            },
            Self::SpatialStatisticsStillBeingComputed => match english {
                true => "the spatial statistics are still being computed before they are exported".to_string(),
                false => "空间统计仍在计算".to_string(),
            },
            Self::StatisticsChosenObjectSetHold => match english {
                true => "the statistics of the chosen object set hold no table to export".to_string(),
                false => "所选对象集的统计没有可导出的表".to_string(),
            },
            Self::StitcherStoppedWroteMosaic => match english {
                true => "the stitcher stopped before it wrote the mosaic".to_string(),
                false => "拼接在写出图像前停止".to_string(),
            },
            Self::SuperResolutionImageFinishedAfter => match english {
                true => "the super-resolution image finished after the localizations, parameters or region it rendered changed, so it was discarded".to_string(),
                false => "超分辨率图像完成时，它渲染的定位点、参数或区域已变化，结果被丢弃".to_string(),
            },
            Self::SuperResolutionImageCleared => match english {
                true => "the super-resolution image is cleared".to_string(),
                false => "超分辨率图像已清除".to_string(),
            },
            Self::SurfaceEditsDeriveObjectSet => match english {
                true => "the surface edits derive no object set".to_string(),
                false => "表面编辑没有派生对象集".to_string(),
            },
            Self::FilamentEditsDeriveObjectSet => match english {
                true => "the filament edits derive no object set".to_string(),
                false => "丝状体编辑没有派生对象集".to_string(),
            },
            Self::SpotEditsDeriveObjectSet => match english {
                true => "the spot edits derive no object set".to_string(),
                false => "斑点编辑没有派生对象集".to_string(),
            },
            Self::TileFolderCouldBeScanned => match english {
                true => "the tile folder could not be scanned".to_string(),
                false => "瓦片文件夹无法扫描".to_string(),
            },
            Self::TrackEndsAtFrameBe => match english {
                true => "the track ends at this frame and cannot be cut".to_string(),
                false => "轨迹在该帧结束，无法剪切".to_string(),
            },
            Self::TrackStartsLineageParent => match english {
                true => "the track starts a lineage and has no parent".to_string(),
                false => "轨迹是谱系起点，没有母轨迹".to_string(),
            },
            Self::ProjectRefersMemoryDatasetWhich => match english {
                true => "this project refers to an in-memory dataset, which the file does not contain".to_string(),
                false => "该工程指向内存中的数据集，文件里没有它".to_string(),
            },
            Self::ViewerShowsRecordedAnalysisChange => match english {
                true => "this viewer shows a recorded analysis and cannot change it".to_string(),
                false => "该视图显示的是记录的分析，无法修改".to_string(),
            },
            Self::WaitRunningAnalysisExportingDataset => match english {
                true => "wait for the running analysis before exporting the dataset".to_string(),
                false => "导出数据集前等待分析结束".to_string(),
            },
            Self::WaitRunningAnalysisSwitchingWells => match english {
                true => "wait for the running analysis before switching wells".to_string(),
                false => "切换孔之前等待分析结束".to_string(),
            },
            Self::WaitRunningAnalysisOrExport => match english {
                true => "wait for the running analysis or export before changing the voxel size".to_string(),
                false => "改变体素尺寸前等待分析或导出结束".to_string(),
            },
            Self::WaitRunningTransferRecovering => match english {
                true => "wait for the running transfer before recovering".to_string(),
                false => "恢复前等待传输结束".to_string(),
            },
            Self::WaitRunningTransferSavingAnother => match english {
                true => "wait for the running transfer before saving another field".to_string(),
                false => "保存另一个视野前等待传输结束".to_string(),
            },
            Self::MaskedChannelCounts(name) => match english {
                true => format!("masked channel {name} counts the signal inside the objects"),
                false => format!("掩膜通道 {name} 统计对象内的信号"),
            },
            Self::CalibratingRestored(name) => match english {
                true => format!("calibrating restored channel {name}"),
                false => format!("正在标定复原通道 {name}"),
            },
            Self::SmoothedChannel(name, source) => match english {
                true => format!("smoothed channel {name} smooths {source}"),
                false => format!("平滑通道 {name} 平滑 {source}"),
            },
            Self::MedianChannel(name, source) => match english {
                true => format!("median channel {name} filters {source}"),
                false => format!("中值通道 {name} 滤波 {source}"),
            },
            Self::MorphologyChannel(name, source) => match english {
                true => format!("morphology channel {name} shapes {source}"),
                false => format!("形态学通道 {name} 处理 {source}"),
            },
            Self::GradientChannel(name, source) => match english {
                true => format!("gradient channel {name} measures the gradient of {source}"),
                false => format!("梯度通道 {name} 计算 {source} 的梯度"),
            },
            Self::TubenessChannel(name, source) => match english {
                true => format!("tubeness channel {name} enhances the tubes of {source}"),
                false => format!("管状增强通道 {name} 增强 {source} 的管状结构"),
            },
            Self::DogChannel(name, source) => match english {
                true => format!("difference of gaussians channel {name} enhances the blobs of {source}"),
                false => format!("高斯差分通道 {name} 增强 {source} 的斑点结构"),
            },
            Self::CalibratingEnhance(name) => match english {
                true => format!("calibrating enhancement channel {name}"),
                false => format!("正在标定增强通道 {name}"),
            },
            Self::ThresholdChannel(name, source) => match english {
                true => format!("threshold channel {name} thresholds {source}"),
                false => format!("阈值通道 {name} 阈值化 {source}"),
            },
            Self::ManualLabel(name) => match english {
                true => format!("added the manual label {name}"),
                false => format!("已添加手工标签 {name}"),
            },
            Self::BackgroundChannel(name, source) => match english {
                true => format!("background channel {name} removes the background of {source}"),
                false => format!("背景通道 {name} 去除 {source} 的背景"),
            },
            Self::PluginChannel(name, source, plugin) => match english {
                true => format!("plugin channel {name} processes {source} with {plugin}"),
                false => format!("插件通道 {name} 用 {plugin} 处理 {source}"),
            },
            Self::PluginChannelMissing => match english {
                true => "the channel the plugin processes is missing".to_string(),
                false => "待处理的通道不存在".to_string(),
            },
            Self::PluginTransformed(name, plugin) => match english {
                true => format!("object set {name} is transformed by {plugin}"),
                false => format!("对象集 {name} 由插件 {plugin} 变换"),
            },
            Self::CalibratingRatio(name) => match english {
                true => format!("calibrating ratio channel {name}"),
                false => format!("正在标定比值通道 {name}"),
            },
            Self::CalibratingLinear(name) => match english {
                true => format!("calibrating linear channel {name}"),
                false => format!("正在标定线性通道 {name}"),
            },
            Self::BooleanChannel(name) => match english {
                true => format!("boolean channel {name} combines its channels"),
                false => format!("布尔通道 {name} 合并其通道"),
            },
            Self::DistanceChannel(name) => match english {
                true => format!("distance channel {name} measures its distance field"),
                false => format!("距离通道 {name} 生成其距离场"),
            },
            Self::NormalizingBleach(source) => match english {
                true => format!("normalizing the bleaching of {source}"),
                false => format!("正在归一化 {source} 的光漂白"),
            },
            Self::RestoredChannel(name, fundus) => match english {
                true => format!("restored channel {name} deconvolves {fundus}"),
                false => format!("复原通道 {name} 对 {fundus} 去卷积"),
            },
            Self::RatioChannel(name, up, down) => match english {
                true => format!("ratio channel {name} divides {up} by {down}"),
                false => format!("比值通道 {name} 用 {up} 除以 {down}"),
            },
            Self::BleachChannel(name, fundus) => match english {
                true => format!("bleach channel {name} normalizes {fundus}"),
                false => format!("漂白通道 {name} 归一化 {fundus}"),
            },
            Self::LinearChannel(name) => match english {
                true => format!("linear channel {name} combines its channels"),
                false => format!("线性通道 {name} 合并其通道"),
            },
            Self::CalibratingUnmix(name) => match english {
                true => format!("calibrating the unmixed channels {name}"),
                false => format!("正在标定解混通道 {name}"),
            },
            Self::UnmixedChannels(count, names) => match english {
                true => format!("unmixing separated {count} dyes into the channels {names}"),
                false => format!("解混已把 {count} 种染料分离为通道 {names}"),
            },
            Self::ProvenanceCrate(path) => match english {
                true => format!("the provenance crate is at {path}"),
                false => format!("溯源包位于 {path}"),
            },
            Self::VoxelSize(x, y, z) => match english {
                true => format!("voxel size {x:.4} × {y:.4} × {z:.4} µm"),
                false => format!("体素 {x:.4} × {y:.4} × {z:.4} µm"),
            },
            Self::VoxelSizeRemeasured(x, y, z, count) => match english {
                true => format!(
                    "voxel size {x:.4} × {y:.4} × {z:.4} µm · {count} relation measurements are re-running"
                ),
                false => format!("体素 {x:.4} × {y:.4} × {z:.4} µm · {count} 项关系测量正在重算"),
            },
            Self::FrameInterval(seconds) => match english {
                true => format!("frame interval {seconds:.4} s"),
                false => format!("帧间隔 {seconds:.4} s"),
            },
            Self::StatisticsChanged(name, path) => match english {
                true => format!("the statistics of {name} changed before they were measured, so {path} was not written"),
                false => format!("{name} 的统计在测量前已变化，未写出 {path}"),
            },
            Self::WroteFile(path) => match english {
                true => format!("wrote {path}"),
                false => format!("已写入 {path}"),
            },
            Self::WroteStatistics(name, path) => match english {
                true => format!("wrote {name} statistics to {path}"),
                false => format!("已写出 {name} 的统计到 {path}"),
            },
            Self::StatisticsUnmeasured(name, path) => match english {
                true => format!("the statistics of {name} were not measured, so {path} was not written"),
                false => format!("{name} 的统计尚未测量，未写出 {path}"),
            },
            Self::WroteMesh(format, path) => match english {
                true => format!("wrote the {format} mesh to {path}"),
                false => format!("已写出 {format} 网格到 {path}"),
            },
            Self::WroteMeshes(count, format, folder) => match english {
                true => format!("wrote {count} {format} meshes to {folder}"),
                false => format!("已写出 {count} 个 {format} 网格到 {folder}"),
            },
            Self::NotLocalizationTable(path) => match english {
                true => format!("{path} is not a localization table"),
                false => format!("{path} 不是定位表"),
            },
            Self::ExportedGraph(path) => match english {
                true => format!("exported the graph to {path}"),
                false => format!("已导出图到 {path}"),
            },
            Self::ExportedTracks(path) => match english {
                true => format!("exported the tracks to {path}"),
                false => format!("已导出轨迹到 {path}"),
            },
            Self::ExportedLocalizations(path) => match english {
                true => format!("exported the localizations to {path}"),
                false => format!("已导出定位点到 {path}"),
            },
            Self::GraphExportFailed(path, fault) => match english {
                true => format!(
                    "failed to export the graph to {path}: {}",
                    fault.text(language)
                ),
                false => format!("导出图到 {path} 失败：{}", fault.text(language)),
            },
            Self::TrackExportFailed(path, fault) => match english {
                true => format!(
                    "failed to export the tracks to {path}: {}",
                    fault.text(language)
                ),
                false => format!("导出轨迹到 {path} 失败：{}", fault.text(language)),
            },
            Self::LocalizationExportFailed(path, fault) => match english {
                true => format!(
                    "failed to export the localizations to {path}: {}",
                    fault.text(language)
                ),
                false => format!("导出定位点到 {path} 失败：{}", fault.text(language)),
            },
            Self::WroteLabels(labels, frames, path) => match english {
                true => format!("wrote {labels} labels over {frames} frames to {path}"),
                false => format!("已写出 {labels} 个标签、{frames} 帧到 {path}"),
            },
            Self::SharePackageAt(path) => match english {
                true => format!("the share package is at {path}"),
                false => format!("分享包位于 {path}"),
            },
            Self::NoDatasetNamed(source) => match english {
                true => format!("{source} does not name a dataset"),
                false => format!("{source} 未指向数据集"),
            },
            Self::WroteMontage(path) => match english {
                true => format!("wrote the plate montage to {path}"),
                false => format!("已写出孔板拼图到 {path}"),
            },
            Self::ExportedSuperResolution(path) => match english {
                true => format!("exported the super-resolution image to {path}"),
                false => format!("已导出超分辨率图像到 {path}"),
            },
            Self::ClusteredLocalizations(points, molecules) => match english {
                true => format!("clustered {points} localizations into {molecules} molecules"),
                false => format!("已把 {points} 个定位点聚成 {molecules} 个分子"),
            },
            Self::ClusterRadius(radius, dark) => match english {
                true => format!("estimated a cluster radius of {radius:.1} nm over {dark} dark frames"),
                false => format!("估计簇半径 {radius:.1} nm，来自 {dark} 个暗帧"),
            },
            Self::SurfaceTraceFailed(fault) => match english {
                true => format!(
                    "the surface of a channel could not be traced: {}",
                    fault.text(Language::English)
                ),
                false => format!("通道表面追踪失败：{}", fault.text(Language::Chinese)),
            },
            Self::RowsInterrupted => match english {
                true => "the statistics rows stopped before they arrived".to_string(),
                false => "统计行在到达前中断".to_string(),
            },
            Self::ValuesInterrupted => match english {
                true => "the column values stopped before they arrived".to_string(),
                false => "列值在到达前中断".to_string(),
            },
            Self::ThumbnailFailed(detail) => match english {
                true => format!("a plate thumbnail could not be read: {detail}"),
                false => format!("孔板缩略图无法读取：{detail}"),
            },
            Self::SampledProfile(samples, channels, length, unit) => match english {
                true => format!("sampled {samples} points of {channels} channels along {length:.2} {unit}"),
                false => format!("已沿 {length:.2} {unit} 采样 {channels} 个通道的 {samples} 个点"),
            },
            Self::SampledKymograph {
                frames,
                samples,
                channels,
            } => match english {
                true => format!(
                    "sampled {frames} frames of {samples} points across {channels} channels"
                ),
                false => format!("已采样 {frames} 帧、{channels} 个通道的 {samples} 个点"),
            },
            Self::MeasuredPoint(frame, means) => match english {
                true => format!("F{frame} · {means}"),
                false => format!("第 {frame} 帧 · {means}"),
            },
            Self::DriftAligned(segments, fallback) => match english {
                true => format!("the drift correction aligned {segments} segments and filled {fallback} of them from the resampled reference"),
                false => format!("漂移校正对齐了 {segments} 段，其中 {fallback} 段取自重采样参考"),
            },
            Self::RegisteredChannels(channels, pairs, residual) => match english {
                true => format!("registered {channels} channels from {pairs} bead pairs · residual {residual:.0} nm"),
                false => format!("由 {pairs} 对微球配准了 {channels} 个通道 · 残差 {residual:.0} nm"),
            },
            Self::CalibratedBeads(beads) => match english {
                true => format!("a measured point spread function was calibrated from {beads} beads"),
                false => format!("已用 {beads} 个微球标定实测 PSF"),
            },
            Self::AnalysisStoppedKept(fault) => match english {
                true => format!("{}; the object set kept the geometry, curation and tracks it held before the analysis", fault.text(Language::English)),
                false => format!("{}；对象集保留了分析前的几何、整理与轨迹", fault.text(Language::Chinese)),
            },
            Self::SeedDetectedNone(name) => match english {
                true => format!("the seed source {name} detected no objects"),
                false => format!("种子来源 {name} 没有检测到对象"),
            },
            Self::NoObjectsToColocalize(name) => match english {
                true => format!("{name} holds no objects to colocalize"),
                false => format!("{name} 没有可共定位的对象"),
            },
            Self::PairChannelsBeyond(name, measured) => match english {
                true => format!("{name} measured {measured} channels and the pair names channels beyond them"),
                false => format!("{name} 测量了 {measured} 个通道，而配对指名的通道在此之外"),
            },
            Self::PaintedStrokes(painted) => match english {
                true => format!("painted {painted} mask strokes into a derived object set"),
                false => format!("已在派生对象集上绘制 {painted} 笔掩膜"),
            },
            Self::EditedSurfaces(edited) => match english {
                true => format!("edited the surfaces of {edited} frames into a derived object set"),
                false => format!("已把 {edited} 帧的表面编辑写进派生对象集"),
            },
            Self::EditedFilaments(edited) => match english {
                true => format!("edited the filaments of {edited} frames into a derived object set"),
                false => format!("已把 {edited} 帧的丝状体编辑写进派生对象集"),
            },
            Self::DetectedSpines { spines, frames } => match english {
                true => format!("detected {spines} spines in {frames} frames into an object set"),
                false => format!("已在 {frames} 帧中检测到 {spines} 个棘突并生成对象集"),
            },
            Self::EditedSpines(edited) => match english {
                true => format!("applied {edited} spine edits into the spine object set"),
                false => format!("已把 {edited} 次棘突编辑写入棘突对象集"),
            },
            Self::EditedSpots(edited) => match english {
                true => format!("applied {edited} spot edits into the spot object set"),
                false => format!("已把 {edited} 次斑点编辑写入斑点对象集"),
            },
            Self::NoFilamentForSholl(name) => match english {
                true => format!("{name} holds no filament to analyse with Sholl"),
                false => format!("{name} 没有可用 Sholl 分析的纤维"),
            },
            Self::NoWellCacheAnalysis(series) => match english {
                true => format!("the well cache holds no analysis of series {series}"),
                false => format!("孔缓存没有序列 {series} 的分析"),
            },
            Self::NoLabelImage(label) => match english {
                true => format!("the dataset holds no label image named {label}"),
                false => format!("数据集没有名为 {label} 的标签图像"),
            },
            Self::LabelEverySetFailed(detail) => match english {
                true => format!("could not label every object set: {detail}"),
                false => format!("无法标注每个对象集：{detail}"),
            },
            Self::RecentListUnsaved(error) => match english {
                true => format!("the list of recent datasets could not be saved: {error}"),
                false => format!("最近数据集列表无法保存：{error}"),
            },
            Self::NotHttpUrl(url) => match english {
                true => format!("`{url}` is not an http, https or s3 url"),
                false => format!("`{url}` 不是 http、https 或 s3 地址"),
            },
            Self::RecoverFailed(path, error) => match english {
                true => format!("failed to recover {path}: {error}"),
                false => format!("恢复 {path} 失败：{error}"),
            },
            Self::NotImageOrProject(path) => match english {
                true => format!("{path} is neither a supported image nor a grana project"),
                false => format!("{path} 既不是支持的图像，也不是 grana 工程"),
            },
            Self::NoRecordedAnalysis(path) => match english {
                true => format!("{path} holds no recorded analysis"),
                false => format!("{path} 没有记录的分析"),
            },
            Self::SeriesBeyondCount(series, index) => match english {
                true => format!("the dataset holds {series} series of images and series {index} was requested"),
                false => format!("数据集有 {series} 个序列，请求的是序列 {index}"),
            },
            Self::FieldBeyondCount(fields, index) => match english {
                true => format!("the plate holds {fields} fields of view and field {index} was requested"),
                false => format!("孔板有 {fields} 个视野，请求的是视野 {index}"),
            },
            Self::NotReadableImage(path) => match english {
                true => format!("{path} is not a readable image"),
                false => format!("{path} 不是可读的图像"),
            },
            Self::SeriesLeftWellCache(series, path) => match english {
                true => format!("the analysis of series {series} left the well cache before its project was written to {path}"),
                false => format!("序列 {series} 的分析在工程写出到 {path} 之前离开了孔缓存"),
            },
            Self::SavedAnalysis(name, path) => match english {
                true => format!("saved the analysis of {name} to {path}"),
                false => format!("已把 {name} 的分析保存到 {path}"),
            },
            Self::VolumeRegionUnread(detail) => match english {
                true => format!("a volume region could not be read: {detail}"),
                false => format!("体区域读取失败：{detail}"),
            },
            Self::SaveBeforeRecovering(name) => match english {
                true => format!("save the unsaved analysis of {name} before recovering"),
                false => format!("恢复前先保存 {name} 未保存的分析"),
            },
            Self::ReplayDrift(drift) => match english {
                true => format!("the replay departs from the recorded run: {drift}"),
                false => format!("回放偏离了记录的运行：{drift}"),
            },
            Self::StitchWaitsFor(name) => match english {
                true => format!("stitched mosaic is ready, and opening it waits for the unsaved analysis of {name}"),
                false => format!("拼接已完成，打开它需要先处理 {name} 的未保存分析"),
            },
            Self::WroteDatasetZarr(channels, labels, frames, levels, path) => match english {
                true => format!("wrote {channels} channels and {labels} labels over {frames} frames at {levels} resolutions to an OME-Zarr image {path}"),
                false => format!("已写出 {channels} 个通道、{labels} 个标签、{frames} 帧、{levels} 级分辨率到 OME-Zarr 图像 {path}"),
            },
            Self::WroteDatasetTiff(channels, labels, frames, levels, path) => match english {
                true => format!("wrote {channels} channels and {labels} labels over {frames} frames at {levels} resolutions to an OME-TIFF archive {path}"),
                false => format!("已写出 {channels} 个通道、{labels} 个标签、{frames} 帧、{levels} 级分辨率到 OME-TIFF 归档 {path}"),
            },
            Self::WroteDatasetRegionZarr(channels, labels, frames, levels, path) => match english {
                true => format!("wrote {channels} channels and {labels} labels over {frames} frames at {levels} resolutions inside the region to an OME-Zarr image {path}"),
                false => format!("已把区域内 {channels} 个通道、{labels} 个标签、{frames} 帧、{levels} 级分辨率写出到 OME-Zarr 图像 {path}"),
            },
            Self::WroteDatasetRegionTiff(channels, labels, frames, levels, path) => match english {
                true => format!("wrote {channels} channels and {labels} labels over {frames} frames at {levels} resolutions inside the region to an OME-TIFF archive {path}"),
                false => format!("已把区域内 {channels} 个通道、{labels} 个标签、{frames} 帧、{levels} 级分辨率写出到 OME-TIFF 归档 {path}"),
            },
            Self::WroteSpatialData(channels, labels, geometries, tables, path) => match english {
                true => format!("wrote {channels} channels, {labels} labels, {geometries} geometries and {tables} tables to a SpatialData store {path}"),
                false => format!("已写出 {channels} 个通道、{labels} 个标签、{geometries} 个几何与 {tables} 个测量表到 SpatialData 存储 {path}"),
            },
        }
    }
}
