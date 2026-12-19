use glam::Vec3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Orientation {
    LeftToRight,
    RightToLeft,
    AnteriorToPosterior,
    PosteriorToAnterior,
    InferiorToSuperior,
    SuperiorToInferior,
    DorsalToVentral,
    VentralToDorsal,
    DorsalToPalmar,
    PalmarToDorsal,
    DorsalToPlantar,
    PlantarToDorsal,
    RostralToCaudal,
    CaudalToRostral,
    CranialToCaudal,
    CaudalToCranial,
    ProximalToDistal,
    DistalToProximal,
    SuperficialToDeep,
    DeepToSuperficial,
    ApicalToBasal,
    BasalToApical,
    ApexToBase,
    BaseToApex,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Directions {
    pub left: Option<&'static str>,
    pub right: Option<&'static str>,
    pub up: Option<&'static str>,
    pub down: Option<&'static str>,
}

impl Directions {
    pub fn is_empty(self) -> bool {
        self.left.is_none() && self.right.is_none() && self.up.is_none() && self.down.is_none()
    }
}

impl Orientation {
    pub const ALL: [Self; 24] = [
        Self::LeftToRight,
        Self::RightToLeft,
        Self::AnteriorToPosterior,
        Self::PosteriorToAnterior,
        Self::InferiorToSuperior,
        Self::SuperiorToInferior,
        Self::DorsalToVentral,
        Self::VentralToDorsal,
        Self::DorsalToPalmar,
        Self::PalmarToDorsal,
        Self::DorsalToPlantar,
        Self::PlantarToDorsal,
        Self::RostralToCaudal,
        Self::CaudalToRostral,
        Self::CranialToCaudal,
        Self::CaudalToCranial,
        Self::ProximalToDistal,
        Self::DistalToProximal,
        Self::SuperficialToDeep,
        Self::DeepToSuperficial,
        Self::ApicalToBasal,
        Self::BasalToApical,
        Self::ApexToBase,
        Self::BaseToApex,
    ];

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|held| held.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::LeftToRight => "left-to-right",
            Self::RightToLeft => "right-to-left",
            Self::AnteriorToPosterior => "anterior-to-posterior",
            Self::PosteriorToAnterior => "posterior-to-anterior",
            Self::InferiorToSuperior => "inferior-to-superior",
            Self::SuperiorToInferior => "superior-to-inferior",
            Self::DorsalToVentral => "dorsal-to-ventral",
            Self::VentralToDorsal => "ventral-to-dorsal",
            Self::DorsalToPalmar => "dorsal-to-palmar",
            Self::PalmarToDorsal => "palmar-to-dorsal",
            Self::DorsalToPlantar => "dorsal-to-plantar",
            Self::PlantarToDorsal => "plantar-to-dorsal",
            Self::RostralToCaudal => "rostral-to-caudal",
            Self::CaudalToRostral => "caudal-to-rostral",
            Self::CranialToCaudal => "cranial-to-caudal",
            Self::CaudalToCranial => "caudal-to-cranial",
            Self::ProximalToDistal => "proximal-to-distal",
            Self::DistalToProximal => "distal-to-proximal",
            Self::SuperficialToDeep => "superficial-to-deep",
            Self::DeepToSuperficial => "deep-to-superficial",
            Self::ApicalToBasal => "apical-to-basal",
            Self::BasalToApical => "basal-to-apical",
            Self::ApexToBase => "apex-to-base",
            Self::BaseToApex => "base-to-apex",
        }
    }

    pub fn source(self) -> &'static str {
        self.name()
            .split_once("-to-")
            .expect("an orientation names a source and target")
            .0
    }

    pub fn target(self) -> &'static str {
        self.name()
            .split_once("-to-")
            .expect("an orientation names a source and target")
            .1
    }

    pub fn source_label(self) -> &'static str {
        abbreviation(self.source())
    }

    pub fn target_label(self) -> &'static str {
        abbreviation(self.target())
    }

    pub fn vector(self) -> Vec3 {
        match self.target() {
            "right" => Vec3::X,
            "left" => -Vec3::X,
            "anterior" | "rostral" | "cranial" | "proximal" => Vec3::Y,
            "posterior" | "caudal" | "distal" => -Vec3::Y,
            "superior" | "dorsal" | "superficial" | "apical" | "apex" => Vec3::Z,
            "inferior" | "ventral" | "palmar" | "plantar" | "deep" | "basal" | "base" => -Vec3::Z,
            other => panic!("the orientation target `{other}` has no anatomical vector"),
        }
    }
}

fn abbreviation(word: &str) -> &'static str {
    match word {
        "left" => "L",
        "right" => "R",
        "anterior" => "A",
        "posterior" => "P",
        "inferior" => "I",
        "superior" => "S",
        "dorsal" => "D",
        "ventral" => "V",
        "palmar" => "Pal",
        "plantar" => "Plt",
        "rostral" => "Ro",
        "caudal" => "Ca",
        "cranial" => "Cr",
        "proximal" => "Prox",
        "distal" => "Dist",
        "superficial" => "Sup",
        "deep" => "Deep",
        "apical" => "Ap",
        "basal" => "Ba",
        "apex" => "Apx",
        "base" => "Base",
        other => panic!("the anatomical term `{other}` has no abbreviation"),
    }
}
