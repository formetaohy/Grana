use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::Basis;

const DIRECTION_THRESHOLD: f32 = 0.5;

pub const ORIENTATION_KEY: &str = "grana-orientation";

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Convention {
    #[default]
    Neurological,
    Radiological,
}

impl Convention {
    pub const ALL: [Self; 2] = [Self::Neurological, Self::Radiological];

    pub fn name(self) -> &'static str {
        match self {
            Self::Neurological => "neurological",
            Self::Radiological => "radiological",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|held| held.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewKind {
    Slice,
    Volume,
}

impl ViewKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Slice => "slice",
            Self::Volume => "volume",
        }
    }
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anatomical {
    direction: Vec3,
    negative: &'static str,
    positive: &'static str,
}

impl Anatomical {
    pub fn direction(self) -> Vec3 {
        self.direction
    }

    pub fn negative(self) -> &'static str {
        self.negative
    }

    pub fn positive(self) -> &'static str {
        self.positive
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Anatomy {
    axes: [Option<Anatomical>; 3],
}

impl Anatomy {
    pub fn of(basis: Basis, orientations: [Option<Orientation>; 3]) -> Self {
        let axes = [0, 1, 2].map(|axis| {
            let orientation = orientations[axis]?;
            let column = Vec3::from(basis.column(axis));
            let length = column.length();
            (length > 0.0).then(|| Anatomical {
                direction: column / length,
                negative: orientation.source_label(),
                positive: orientation.target_label(),
            })
        });
        Self { axes }
    }

    pub fn is_empty(self) -> bool {
        self.axes.iter().all(Option::is_none)
    }

    pub fn axes(self) -> impl Iterator<Item = Anatomical> {
        self.axes.into_iter().flatten()
    }

    pub fn screen_directions(self, right: Vec3, up: Vec3) -> Directions {
        let mut directions = Directions::default();
        let horizontal = self.axes.iter().flatten().max_by(|left, right_axis| {
            left.direction
                .dot(right)
                .abs()
                .total_cmp(&right_axis.direction.dot(right).abs())
        });
        if let Some(axis) = horizontal {
            let dot = axis.direction.dot(right);
            if dot.abs() >= DIRECTION_THRESHOLD {
                let (negative, positive) = if dot > 0.0 {
                    (axis.negative, axis.positive)
                } else {
                    (axis.positive, axis.negative)
                };
                directions.left = Some(negative);
                directions.right = Some(positive);
            }
        }
        let vertical = self.axes.iter().flatten().max_by(|left, right_axis| {
            left.direction
                .dot(up)
                .abs()
                .total_cmp(&right_axis.direction.dot(up).abs())
        });
        if let Some(axis) = vertical {
            let dot = axis.direction.dot(up);
            if dot.abs() >= DIRECTION_THRESHOLD {
                let (negative, positive) = if dot > 0.0 {
                    (axis.negative, axis.positive)
                } else {
                    (axis.positive, axis.negative)
                };
                directions.down = Some(negative);
                directions.up = Some(positive);
            }
        }
        directions
    }

    pub fn encode(self) -> String {
        self.axes
            .iter()
            .enumerate()
            .filter_map(|(axis, held)| {
                held.map(|held| format!("{axis}:{}/{}", held.negative, held.positive))
            })
            .collect::<Vec<_>>()
            .join(",")
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayOrientation {
    convention: Convention,
    kind: ViewKind,
    anatomy: Anatomy,
    directions: Directions,
}

impl DisplayOrientation {
    pub fn new(
        convention: Convention,
        kind: ViewKind,
        anatomy: Anatomy,
        right: Vec3,
        up: Vec3,
    ) -> Self {
        Self {
            convention,
            kind,
            anatomy,
            directions: anatomy.screen_directions(right, up),
        }
    }

    pub fn convention(self) -> Convention {
        self.convention
    }

    pub fn directions(self) -> Directions {
        self.directions
    }

    pub fn encode(self) -> String {
        let mut parts = vec![
            format!("convention={}", self.convention.name()),
            format!("view={}", self.kind.name()),
        ];
        let anatomy = self.anatomy.encode();
        if !anatomy.is_empty() {
            parts.push(format!("axes={anatomy}"));
        }
        if let Some(label) = self.directions.left {
            parts.push(format!("left={label}"));
        }
        if let Some(label) = self.directions.right {
            parts.push(format!("right={label}"));
        }
        if let Some(label) = self.directions.up {
            parts.push(format!("up={label}"));
        }
        if let Some(label) = self.directions.down {
            parts.push(format!("down={label}"));
        }
        parts.join("; ")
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

    pub fn reversed(self) -> Self {
        let source = self.source();
        let target = self.target();
        Self::ALL
            .into_iter()
            .find(|held| held.source() == target && held.target() == source)
            .expect("an anatomical orientation has its reverse")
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

    pub fn lateral(self) -> bool {
        self.vector().x.abs() > DIRECTION_THRESHOLD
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
