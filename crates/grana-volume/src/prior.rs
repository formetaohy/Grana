use crate::Ramp;

const TRANSMITTED: [&str; 14] = [
    "transmitted",
    "transillumination",
    "brightfield",
    "bright field",
    "bright-field",
    "phase",
    "dic",
    "differential interference",
    "darkfield",
    "dark field",
    "oblique",
    "hoffman",
    "modulation contrast",
    "polariz",
];

const FLUORESCENCE: [&str; 9] = [
    "fluorescence",
    "epifluorescence",
    "epi-fluorescence",
    "tirf",
    "light sheet",
    "lightsheet",
    "spim",
    "multiphoton",
    "multi-photon",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Illumination {
    Fluorescence,
    Transmitted,
}

impl Illumination {
    pub fn of(label: &str) -> Option<Self> {
        let label = label.trim().to_ascii_lowercase();
        let transmitted = TRANSMITTED.iter().any(|word| label.contains(word));
        let fluorescence = FLUORESCENCE.iter().any(|word| label.contains(word));
        match (transmitted, fluorescence) {
            (true, false) => Some(Self::Transmitted),
            (false, true) => Some(Self::Fluorescence),
            _ => None,
        }
    }

    pub fn of_fields(fields: [Option<&str>; 3]) -> Option<Self> {
        fields.into_iter().flatten().find_map(Self::of)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Fluorescence => "fluorescence",
            Self::Transmitted => "transmitted",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    Metadata,
    Census(Ramp),
    Assumed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prior {
    illumination: Option<Illumination>,
    evidence: Evidence,
}

impl Prior {
    pub fn metadata(illumination: Illumination) -> Self {
        Self {
            illumination: Some(illumination),
            evidence: Evidence::Metadata,
        }
    }

    pub fn census(ramp: Ramp) -> Self {
        Self {
            illumination: None,
            evidence: Evidence::Census(ramp),
        }
    }

    pub fn assumed() -> Self {
        Self {
            illumination: None,
            evidence: Evidence::Assumed,
        }
    }

    pub fn ramp(self) -> Ramp {
        match (self.illumination, self.evidence) {
            (Some(Illumination::Fluorescence), _) => Ramp::Ascending,
            (Some(Illumination::Transmitted), _) => Ramp::Descending,
            (None, Evidence::Census(ramp)) => ramp,
            (None, _) => Ramp::Ascending,
        }
    }

    pub fn illumination(self) -> Option<Illumination> {
        self.illumination
    }

    pub fn evidence(self) -> Evidence {
        self.evidence
    }
}
