use grana_base::fault::Fault;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum What {
    Detecting,
    Measuring,
    Replaying,
}

impl What {
    fn verb(self) -> &'static str {
        match self {
            Self::Detecting => "detecting",
            Self::Measuring => "measuring",
            Self::Replaying => "replaying",
        }
    }
}

pub(crate) enum Notice {
    Fault(Fault),
    Context {
        what: What,
        subject: String,
        detail: Box<Notice>,
    },
    MaskChannelNeedsObjectSet,
    SeedDetectedNone(String),
    ObjectSetBeLimitedOwn,
    NoDetectedObjects,
    SelectedChannelIntensityRangeDetect,
    RegionOutside,
    CellsGrowNucleusObjectSet,
    NucleusObjectSetHoldsDetected,
    OnlyImportedObjectSetReads,
    LocalizationTableCarriesPhotonCount,
    TargetObjectSetHoldsObjects,
    DatasetNeedsTwoChannelsColocalize,
    SelectedChannelsIntensityRangeColocalize,
    NoObjectsToColocalize(String),
    PairChannelsBeyond(String, usize),
    NoObjectsToProfile(String),
    DatasetHoldsOneFrameAlign,
    ProtocolAlignsChannelDatasetDoes,
    DriftCorrectionAlignsStoredChannel,
    ProtocolAlignsFrameDatasetDoes,
    SelectedChannelIntensityRangeAlign,
    LocalizationDriftAlignsSpotObject,
    ObjectSetCarriesLocalizationTable,
    DatasetHoldsOneChannelRegister,
    ChannelRegistrationAlignsStoredChannel,
    SelectedChannelCarriesLocalizationTable,
    AnotherChannelNeedsLocalizationTable,
    PointSpreadFunctionCalibratedStored,
}

impl Notice {
    pub(crate) fn fault(fault: Fault) -> Self {
        Self::Fault(fault)
    }

    pub(crate) fn context(what: What, subject: impl Into<String>, detail: impl Into<Self>) -> Self {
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

    pub(crate) fn text(&self) -> String {
        match self {
            Self::Fault(fault) => fault.text(),
            Self::Context {
                what,
                subject,
                detail,
            } => format!("{} `{subject}` failed: {}", what.verb(), detail.text()),
            Self::MaskChannelNeedsObjectSet => {
                "the mask channel needs its object set detected".to_string()
            }
            Self::SeedDetectedNone(name) => format!("the seed source {name} detected no objects"),
            Self::ObjectSetBeLimitedOwn => {
                "an object set cannot be limited to its own objects".to_string()
            }
            Self::NoDetectedObjects => "the analysis mask holds no detected objects".to_string(),
            Self::SelectedChannelIntensityRangeDetect => {
                "the selected channel has no intensity range to detect".to_string()
            }
            Self::RegionOutside => "the region does not overlap the dataset".to_string(),
            Self::CellsGrowNucleusObjectSet => {
                "the cells grow from a nucleus object set".to_string()
            }
            Self::NucleusObjectSetHoldsDetected => {
                "the nucleus object set holds no detected objects".to_string()
            }
            Self::OnlyImportedObjectSetReads => {
                "only an imported object set reads a label image or a track file".to_string()
            }
            Self::LocalizationTableCarriesPhotonCount => {
                "the localization table carries no photon count to filter".to_string()
            }
            Self::TargetObjectSetHoldsObjects => {
                "the target object set holds no objects to relate to".to_string()
            }
            Self::DatasetNeedsTwoChannelsColocalize => {
                "the dataset needs two channels to colocalize".to_string()
            }
            Self::SelectedChannelsIntensityRangeColocalize => {
                "the selected channels have no intensity range to colocalize".to_string()
            }
            Self::NoObjectsToColocalize(name) => format!("{name} holds no objects to colocalize"),
            Self::PairChannelsBeyond(name, measured) => format!(
                "{name} measured {measured} channels and the pair names channels beyond them"
            ),
            Self::NoObjectsToProfile(name) => format!("{name} holds no objects to profile"),
            Self::DatasetHoldsOneFrameAlign => "the dataset holds one frame to align".to_string(),
            Self::ProtocolAlignsChannelDatasetDoes => {
                "the protocol aligns a channel the dataset does not hold".to_string()
            }
            Self::DriftCorrectionAlignsStoredChannel => {
                "the drift correction aligns a stored channel".to_string()
            }
            Self::ProtocolAlignsFrameDatasetDoes => {
                "the protocol aligns to a frame the dataset does not hold".to_string()
            }
            Self::SelectedChannelIntensityRangeAlign => {
                "the selected channel has no intensity range to align".to_string()
            }
            Self::LocalizationDriftAlignsSpotObject => {
                "localization drift aligns a spot object set".to_string()
            }
            Self::ObjectSetCarriesLocalizationTable => {
                "the object set carries no localization table to align".to_string()
            }
            Self::DatasetHoldsOneChannelRegister => {
                "the dataset holds one channel to register".to_string()
            }
            Self::ChannelRegistrationAlignsStoredChannel => {
                "the channel registration aligns a stored channel".to_string()
            }
            Self::SelectedChannelCarriesLocalizationTable => {
                "the selected channel carries no localization table to register from".to_string()
            }
            Self::AnotherChannelNeedsLocalizationTable => {
                "another channel needs a localization table to register".to_string()
            }
            Self::PointSpreadFunctionCalibratedStored => {
                "a point spread function is calibrated from a stored channel".to_string()
            }
        }
    }
}
