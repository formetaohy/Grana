use serde::{Deserialize, Serialize};

pub const MAX_COLUMNS: u8 = 4;

pub const MAX_PANELS: usize = 24;

const MAX_TEXT: usize = 4096;

const HASH_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

const HASH_PRIME: u64 = 0x0000_0100_0000_01b3;

fn default_columns() -> u8 {
    2
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Figure {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default = "default_columns")]
    pub columns: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panels: Vec<Panel>,
    #[serde(default)]
    pub scale: Scale,
    #[serde(default)]
    pub legend: Legend,
}

impl Default for Figure {
    fn default() -> Self {
        Self {
            title: String::new(),
            columns: default_columns(),
            panels: Vec::new(),
            scale: Scale::default(),
            legend: Legend::default(),
        }
    }
}

impl Figure {
    pub fn is_empty(&self) -> bool {
        self.panels.is_empty() && self.title.trim().is_empty()
    }

    pub fn valid(&self) -> bool {
        (1..=MAX_COLUMNS).contains(&self.columns)
            && self.panels.len() <= MAX_PANELS
            && self.title.chars().count() <= MAX_TEXT
            && self.scale.valid()
            && self.panels.iter().all(Panel::valid)
    }

    pub fn view_panels(&self) -> impl Iterator<Item = &str> {
        self.panels.iter().filter_map(|panel| match &panel.kind {
            PanelKind::View { view } => Some(view.as_str()),
            PanelKind::Plot | PanelKind::Comparison { .. } | PanelKind::Note { .. } => None,
        })
    }

    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        let mut mix = |value: u64| {
            hash = (hash ^ value).wrapping_mul(HASH_PRIME);
        };
        for byte in self.title.bytes() {
            mix(u64::from(byte));
        }
        mix(0xff);
        mix(u64::from(self.columns));
        mix(self.panels.len() as u64);
        for panel in &self.panels {
            for byte in panel.title.bytes() {
                mix(u64::from(byte));
            }
            mix(0xfe);
            panel.kind.hash(&mut mix);
        }
        mix(u64::from(self.scale.enabled));
        match self.scale.length {
            Some(length) => {
                mix(1);
                mix(u64::from(length.to_bits()));
            }
            None => mix(0),
        }
        mix(u64::from(self.legend.enabled));
        hash
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scale {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f32>,
}

impl Default for Scale {
    fn default() -> Self {
        Self {
            enabled: true,
            length: None,
        }
    }
}

impl Scale {
    fn valid(&self) -> bool {
        self.length
            .is_none_or(|length| length.is_finite() && length > 0.0 && length <= 1.0e7)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Legend {
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for Legend {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub kind: PanelKind,
}

impl Panel {
    fn valid(&self) -> bool {
        if self.title.chars().count() > MAX_TEXT {
            return false;
        }
        match &self.kind {
            PanelKind::View { view } => {
                !view.trim().is_empty() && !view.starts_with(' ') && !view.ends_with(' ')
            }
            PanelKind::Plot => true,
            PanelKind::Comparison {
                metric, group, key, ..
            } => {
                metric
                    .as_ref()
                    .is_none_or(|value| value.chars().count() <= MAX_TEXT)
                    && group
                        .as_ref()
                        .is_none_or(|value| value.chars().count() <= MAX_TEXT)
                    && key
                        .as_ref()
                        .is_none_or(|value| value.chars().count() <= MAX_TEXT)
            }
            PanelKind::Note { text } => text.chars().count() <= MAX_TEXT,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    #[default]
    Conditions,
    Frames,
}

impl Axis {
    pub const ALL: [Self; 2] = [Self::Conditions, Self::Frames];

    pub fn index(self) -> usize {
        match self {
            Self::Conditions => 0,
            Self::Frames => 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PanelKind {
    View {
        view: String,
    },
    Plot,
    Comparison {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metric: Option<String>,
        #[serde(default)]
        axis: Axis,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    Note {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
    },
}

impl PanelKind {
    fn hash(&self, mix: &mut impl FnMut(u64)) {
        match self {
            Self::View { view } => {
                mix(0);
                mix(view.len() as u64);
                for byte in view.bytes() {
                    mix(u64::from(byte));
                }
            }
            Self::Plot => mix(1),
            Self::Comparison {
                metric,
                axis,
                group,
                key,
            } => {
                mix(2);
                mix(axis.index() as u64);
                for value in [metric, group, key] {
                    match value {
                        Some(text) => {
                            mix(1);
                            mix(text.len() as u64);
                            for byte in text.bytes() {
                                mix(u64::from(byte));
                            }
                        }
                        None => mix(0),
                    }
                }
            }
            Self::Note { text } => {
                mix(3);
                mix(text.len() as u64);
                for byte in text.bytes() {
                    mix(u64::from(byte));
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegendItem {
    pub title: String,
    pub kind: LegendKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LegendKind {
    Swatches {
        colors: Vec<[f32; 3]>,
    },
    Categories {
        entries: Vec<(String, [f32; 3])>,
    },
    Ramp {
        colors: Vec<[f32; 3]>,
        low: String,
        high: String,
    },
}
