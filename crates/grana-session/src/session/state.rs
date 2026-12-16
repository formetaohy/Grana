use super::*;

pub(crate) struct Document {
    pub(super) scene: Option<Scene>,
    pub(super) measure: Measure,
    pub(super) history: History,
    pub(super) views: Vec<NamedView>,
    pub(super) panes: Vec<Pane>,
    pub(super) view: Option<ViewState>,
    pub(super) current_view: Option<ViewState>,
    pub(super) timeline: Timeline,
    pub(super) export: Export,
    pub(super) coloc_thresholds: Option<(ColocPair, ColocThresholds)>,
    pub(super) mask_stamps: Vec<u64>,
    pub(super) project: Option<PathBuf>,
    pub(super) baseline: Option<u64>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            scene: None,
            measure: Measure::new(),
            history: History::default(),
            views: Vec::new(),
            panes: Vec::new(),
            view: None,
            current_view: None,
            timeline: Timeline::new(30, 1.0),
            export: Export::NATIVE,
            coloc_thresholds: None,
            mask_stamps: Vec::new(),
            project: None,
            baseline: None,
        }
    }
}

impl Document {
    pub(super) fn hash(&self) -> Option<u64> {
        let scene = self.scene.as_ref()?;
        let views = self
            .views
            .iter()
            .fold(0u64, |hash, view| hash.rotate_left(7) ^ view.document());
        let panes = self
            .panes
            .iter()
            .fold(0u64, |hash, pane| hash.rotate_left(7) ^ pane.document());
        Some(
            scene.document_hash()
                ^ self.measure.state_hash()
                ^ self.timeline.document()
                ^ views
                ^ panes
                ^ self.export.document(),
        )
    }
}
