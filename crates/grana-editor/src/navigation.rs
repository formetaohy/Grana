use grana_ui::Icon;

use crate::panel::Panel;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Inspector {
    Channels,
    Scene,
    Objects,
}

impl Inspector {
    pub(crate) const ALL: [Self; 3] = [Self::Channels, Self::Scene, Self::Objects];

    pub(crate) fn label(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::Channels => grana_i18n::inspector::channels(language),
            Self::Scene => grana_i18n::panel::view_tab(language),
            Self::Objects => grana_i18n::panel::objects_tab(language),
        }
    }

    pub(crate) fn icon(self) -> Icon {
        match self {
            Self::Channels => Icon::Channel,
            Self::Scene => Icon::Cube,
            Self::Objects => Icon::Layers,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Analysis {
    Open(Panel),
    Closed(Panel),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dialog {
    #[default]
    None,
    Settings,
    Export,
    Remote,
    Calibration,
    Unmix,
}

#[derive(Clone, Copy, Debug)]
pub struct Navigation {
    pub(crate) inspector: Option<Inspector>,
    analysis: Analysis,
    pub(crate) height: f32,
    pub dialog: Dialog,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            inspector: Some(Inspector::Channels),
            analysis: Analysis::Closed(Panel::Statistics),
            height: 340.0,
            dialog: Dialog::None,
        }
    }
}

impl Navigation {
    pub(crate) fn reconcile(&mut self, panels: &[Panel]) {
        if !panels.contains(&self.destination()) {
            self.analysis = match self.analysis {
                Analysis::Closed(_) => Analysis::Closed(Panel::Statistics),
                Analysis::Open(_) => Analysis::Open(Panel::Statistics),
            };
        }
    }

    pub(crate) fn document(mut self) -> Self {
        self.dialog = Dialog::None;
        if self.panel() == Some(Panel::Plate) {
            self.analysis = Analysis::Closed(Panel::Statistics);
            self.height = Self::default().height;
        }
        self
    }

    pub fn panel(self) -> Option<Panel> {
        match self.analysis {
            Analysis::Open(panel) => Some(panel),
            Analysis::Closed(_) => None,
        }
    }

    pub(crate) fn destination(self) -> Panel {
        match self.analysis {
            Analysis::Open(panel) | Analysis::Closed(panel) => panel,
        }
    }

    pub(crate) fn select(&mut self, panel: Option<Panel>) {
        self.analysis = match panel {
            Some(panel) => Analysis::Open(panel),
            None => Analysis::Closed(self.destination()),
        };
    }

    pub fn browse_plate(&mut self) {
        if self.panel().is_none() {
            self.select(Some(Panel::Plate));
            self.height = self.height.max(600.0);
        }
    }
}
