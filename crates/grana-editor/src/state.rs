use std::collections::{HashMap, HashSet};

use glam::Vec2;
use grana_animation::Timeline;
use grana_display::Camera;
use grana_measure::{MeasureView, Measurement};
use grana_object::ObjectId;
use grana_scene::{Measure, ObjectSet, ObjectSetId, Progress, Scene};
use grana_session::{BatchView, Export, HistoryView, IoView, PlateView, SeriesView};
use grana_ui::Key;
use grana_volume::{Calibration, CalibrationOrigin, Spacing};

use crate::overlay::Overlay;
use crate::panel::Panel;
use crate::prompt::Prompt;
use crate::relation_panel::Body as RelationBody;
use crate::stage::Stage;

#[derive(Clone, Copy, Debug)]
pub struct Playback {
    pub playing: bool,
    pub position: f32,
    pub previewing: bool,
    pub selected: Option<usize>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            playing: false,
            position: 0.0,
            previewing: false,
            selected: None,
        }
    }
}

#[derive(Default)]
pub(crate) struct PlotDrag {
    pub view: Option<MeasureView>,
    pub gate: Option<grana_chart::BrushKind>,
    pub origin: Option<Vec2>,
    pub moved: bool,
    pub vertices: Vec<Vec2>,
}

#[derive(Default)]
pub struct Disclosures {
    open: HashSet<Key>,
}

impl Disclosures {
    pub fn is_open(&self, key: Key) -> bool {
        self.open.contains(&key)
    }

    pub fn toggle(&mut self, key: Key) {
        if !self.open.remove(&key) {
            self.open.insert(key);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationTool {
    Point,
    Distance,
    Roi,
}

impl AnnotationTool {
    pub const ALL: [Self; 3] = [Self::Point, Self::Distance, Self::Roi];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        let (english, chinese) = match self {
            Self::Point => ("Point", "点"),
            Self::Distance => ("Distance", "距离"),
            Self::Roi => ("Region", "区域"),
        };
        match language {
            grana_i18n::Language::English => english,
            grana_i18n::Language::Chinese => chinese,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Point => 0,
            Self::Distance => 1,
            Self::Roi => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskBrushTool {
    Brush,
    Erase,
    Wand,
}

impl MaskBrushTool {
    pub const ALL: [Self; 3] = [Self::Brush, Self::Erase, Self::Wand];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        let (english, chinese) = match self {
            Self::Brush => ("Brush", "画笔"),
            Self::Erase => ("Erase", "橡皮擦"),
            Self::Wand => ("Wand", "魔棒"),
        };
        match language {
            grana_i18n::Language::English => english,
            grana_i18n::Language::Chinese => chinese,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Brush => 0,
            Self::Erase => 1,
            Self::Wand => 2,
        }
    }

    pub fn erase(self) -> bool {
        self == Self::Erase
    }

    pub fn wand(self) -> bool {
        self == Self::Wand
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MaskBrush {
    pub set: ObjectSetId,
    pub tool: MaskBrushTool,
    pub radius: f32,
    pub tolerance: f32,
}

pub use grana_chart::DistributionStyle;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RelationMetric {
    Contact,
    Distance,
    Overlap,
    Center,
}

pub use grana_report::Axis as ComparisonAxis;

impl RelationMetric {
    pub const ALL: [Self; 4] = [Self::Contact, Self::Distance, Self::Overlap, Self::Center];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        let (english, chinese) = match self {
            Self::Contact => ("Contact", "接触"),
            Self::Distance => ("Distance", "距离"),
            Self::Overlap => ("Overlap", "重叠"),
            Self::Center => ("Centre", "中心"),
        };
        match language {
            grana_i18n::Language::English => english,
            grana_i18n::Language::Chinese => chinese,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Contact => 0,
            Self::Distance => 1,
            Self::Overlap => 2,
            Self::Center => 3,
        }
    }

    pub fn unit(self, space: grana_volume::Space) -> grana_measure::Unit {
        match self {
            Self::Contact => grana_measure::Unit::area(space),
            Self::Distance | Self::Center => grana_measure::Unit::length(space),
            Self::Overlap => grana_measure::Unit::Percent,
        }
    }

    pub fn decimals(self) -> usize {
        match self {
            Self::Contact | Self::Distance | Self::Center => 3,
            Self::Overlap => 1,
        }
    }

    pub fn format(self, value: f32, space: grana_volume::Space) -> String {
        grana_figure::value(value, self.unit(space), self.decimals() as u8)
    }

    pub fn value(self, pair: grana_object::RelationPair) -> f32 {
        match self {
            Self::Contact => pair.contact(),
            Self::Distance => pair.distance(),
            Self::Overlap => 100.0 * pair.inside(),
            Self::Center => pair.center(),
        }
    }

    pub fn near(self) -> bool {
        self == Self::Distance
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Update,
    About,
}

impl SettingsTab {
    pub const ALL: [Self; 3] = [Self::General, Self::Update, Self::About];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::General => grana_i18n::settings::general(language),
            Self::Update => grana_i18n::settings::updates(language),
            Self::About => grana_i18n::settings::about(language),
        }
    }

    pub fn symbol(self) -> grana_ui::Icon {
        match self {
            Self::General => grana_ui::Icon::Sliders,
            Self::Update => grana_ui::Icon::Sparkles,
            Self::About => grana_ui::Icon::Info,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExportTab {
    #[default]
    View,
    Objects,
    Tables,
    Project,
}

impl ExportTab {
    pub const ALL: [Self; 4] = [Self::View, Self::Objects, Self::Tables, Self::Project];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::View => grana_i18n::export::view(language),
            Self::Objects => grana_i18n::export::objects(language),
            Self::Tables => grana_i18n::export::tables(language),
            Self::Project => grana_i18n::export::project(language),
        }
    }

    pub fn symbol(self) -> grana_ui::Icon {
        match self {
            Self::View => grana_ui::Icon::Camera,
            Self::Objects => grana_ui::Icon::Cube,
            Self::Tables => grana_ui::Icon::Table,
            Self::Project => grana_ui::Icon::Folder,
        }
    }
}

#[derive(Default)]
pub struct ExportPanel {
    pub open: bool,
    pub tab: ExportTab,
    pub set: Option<ObjectSetId>,
    pub mesh_every: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsRequest {
    RevealData,
    ClearCache,
    OpenRepository,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameTiming {
    pub gpu: Option<GpuFrame>,
    pub pump: f32,
    pub ui: f32,
    pub draw: f32,
}

impl FrameTiming {
    pub fn cpu(&self) -> f32 {
        self.pump + self.ui + self.draw
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuFrame {
    pub prepare: f32,
    pub render: f32,
    pub samples: u32,
    pub converge: f32,
    pub present: f32,
    pub total: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderStatistics {
    pub plans: u64,
    pub waits: u64,
    pub uploads: u64,
    pub superseded: u64,
    pub discarded: u64,
    pub evictions: u64,
    pub prefetched: u64,
    pub prefetch_hits: u64,
    pub atlas: u64,
    pub records: u64,
    pub resident: u64,
    pub times: usize,
    pub payload: u64,
    pub shelf_bytes: u64,
    pub shelf_spilled: u64,
    pub shelf_times: usize,
    pub shelf_hits: u64,
    pub shelf_supplied: u64,
    pub shelf_demand: u64,
    pub shelf_share: u64,
}

const PROFILING_WINDOW: usize = 120;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ProfilingSample {
    pub(crate) atlas: u64,
    pub(crate) resident: u64,
    pub(crate) prefetch_hits: u64,
    pub(crate) waits: u64,
    pub(crate) gpu: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Trend {
    pub(crate) last: f64,
    pub(crate) peak: f64,
    pub(crate) mean: f64,
    pub(crate) window: usize,
}

impl Trend {
    fn of(values: impl Iterator<Item = f64>) -> Option<Self> {
        let mut trend = Self::default();
        let mut sum = 0.0;
        for value in values {
            trend.window += 1;
            trend.last = value;
            trend.peak = trend.peak.max(value);
            sum += value;
        }
        (trend.window > 0).then(|| Self {
            mean: sum / trend.window as f64,
            ..trend
        })
    }
}

pub(crate) struct ProfilingHistory {
    samples: [ProfilingSample; PROFILING_WINDOW],
    next: usize,
    len: usize,
}

impl Default for ProfilingHistory {
    fn default() -> Self {
        Self {
            samples: [ProfilingSample::default(); PROFILING_WINDOW],
            next: 0,
            len: 0,
        }
    }
}

impl ProfilingHistory {
    fn record(&mut self, sample: ProfilingSample) {
        self.samples[self.next] = sample;
        self.next = (self.next + 1) % PROFILING_WINDOW;
        self.len = (self.len + 1).min(PROFILING_WINDOW);
    }

    fn clear(&mut self) {
        self.next = 0;
        self.len = 0;
    }

    fn chronological(&self) -> impl Iterator<Item = ProfilingSample> + '_ {
        let start = (self.next + PROFILING_WINDOW - self.len) % PROFILING_WINDOW;
        (0..self.len).map(move |offset| self.samples[(start + offset) % PROFILING_WINDOW])
    }

    pub(crate) fn latest(&self) -> Option<ProfilingSample> {
        (self.len > 0).then(|| self.samples[(self.next + PROFILING_WINDOW - 1) % PROFILING_WINDOW])
    }

    pub(crate) fn residency(&self) -> Option<Trend> {
        Trend::of(self.chronological().map(|sample| sample.resident as f64))
    }

    pub(crate) fn blocked(&self) -> u64 {
        let mut samples = self.chronological();
        let Some(first) = samples.next() else {
            return 0;
        };
        samples
            .last()
            .map_or(0, |last| last.waits.saturating_sub(first.waits))
    }

    pub(crate) fn prefetch(&self) -> Option<Trend> {
        let mut samples = self.chronological();
        let mut previous = samples.next()?.prefetch_hits;
        Trend::of(samples.map(|sample| {
            let hits = sample.prefetch_hits.saturating_sub(previous);
            previous = sample.prefetch_hits;
            hits as f64
        }))
    }

    pub(crate) fn gpu(&self) -> Option<Trend> {
        Trend::of(
            self.chronological()
                .filter_map(|sample| sample.gpu.map(f64::from)),
        )
    }
}

pub struct Settings {
    pub open: bool,
    pub tab: SettingsTab,
    pub autosave: bool,
    pub profiling: bool,
    pub request: Option<SettingsRequest>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            open: false,
            tab: SettingsTab::default(),
            autosave: true,
            profiling: false,
            request: None,
        }
    }
}

#[derive(Default)]
pub struct StorageView {
    pub data: Option<String>,
    pub cache: Option<u64>,
    pub freed: Option<u64>,
    pub clearing: bool,
    pub measuring: bool,
}

#[derive(Default)]
pub struct SystemView {
    pub adapter: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateFailure {
    Offline,
    Corrupt,
    Signature,
    Storage,
    Installer,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePhase {
    Idle,
    Checking,
    Current,
    Available,
    Downloading,
    Ready,
    Failed(UpdateFailure),
}

impl UpdatePhase {
    pub fn noticed(self) -> bool {
        matches!(
            self,
            Self::Available | Self::Downloading | Self::Ready | Self::Failed(_)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateRequest {
    Check,
    Download,
    Cancel,
    Apply,
    Notes,
    ToggleCheck,
}

#[derive(Clone, Debug)]
pub struct Update {
    pub phase: UpdatePhase,
    pub version: Option<String>,
    pub size: Option<u64>,
    pub notes: Option<String>,
    pub progress: Option<(u64, u64)>,
    pub automatic: bool,
    pub request: Option<UpdateRequest>,
}

impl Default for Update {
    fn default() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            version: None,
            size: None,
            notes: None,
            progress: None,
            automatic: true,
            request: None,
        }
    }
}

pub struct CalibrationSheet {
    pub open: bool,
    pub name: String,
    pub extent: [u32; 3],
    pub spacing: [f32; 3],
    pub reason: Calibration,
    pub origin: CalibrationOrigin,
    pub fields: [String; 3],
    pub hover: Option<usize>,
}

impl CalibrationSheet {
    pub fn of(scene: &Scene) -> Self {
        let spacing = scene.dataset.spacing();
        let extent = scene.dataset.extent();
        Self {
            open: true,
            name: scene.dataset.name().to_string(),
            extent: [extent.x(), extent.y(), extent.z()],
            spacing: [spacing.x(), spacing.y(), spacing.z()],
            reason: scene.dataset.pyramid().calibration(),
            origin: scene.calibration_origin(),
            fields: [spacing.x(), spacing.y(), spacing.z()].map(voxel_text),
            hover: None,
        }
    }

    pub fn after_import(scene: &Scene, authoring: bool) -> Option<Self> {
        let calibration = scene.dataset.pyramid().calibration();
        let attention = matches!(
            calibration,
            Calibration::Uncalibrated | Calibration::Assumed
        );
        (authoring && attention).then(|| Self::of(scene))
    }

    pub fn known(&self) -> [bool; 3] {
        match self.reason {
            Calibration::Recorded | Calibration::Inferred | Calibration::Declared => [true; 3],
            Calibration::Assumed => [true, true, false],
            Calibration::Uncalibrated => [false; 3],
        }
    }
}

pub fn voxel_text(value: f32) -> String {
    let text = format!("{value:.6}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn voxel_value(text: &str) -> Option<f32> {
    text.trim()
        .parse::<f32>()
        .ok()
        .filter(|value| Spacing::EDITABLE.contains(value))
}

pub fn voxel_spacing(fields: &[String; 3]) -> Option<Spacing> {
    let [x, y, z] = fields.clone().map(|text| voxel_value(&text));
    Some(Spacing::new(x?, y?, z?))
}

pub struct Workspace {
    pub panel: Option<Panel>,
    pub last_panel: Panel,
    pub sidebar_hidden: bool,
    pub sidebar_tab: usize,
    pub dock_height: f32,
    pub playback: Playback,
    pub column_widths: HashMap<Key, f32>,
    pub track_set: Option<ObjectSetId>,
    pub join: Option<(u32, ObjectId)>,
    pub divide: Option<(u32, ObjectId)>,
    pub divide_daughters: Vec<(u32, ObjectId)>,
    pub merge: Option<(u32, ObjectId)>,
    pub merge_parents: Vec<(u32, ObjectId)>,
    pub reparent: Option<(u32, ObjectId)>,
    pub seed: Option<ObjectSetId>,
    pub mask: Option<MaskBrush>,
    pub calibration: Option<CalibrationSheet>,
    pub recalibration: Option<Spacing>,
    pub annotation_tool: Option<AnnotationTool>,
    pub annotation_pending: Option<[f32; 3]>,
    pub annotation_drag: Option<(usize, grana_figure::AnnotationPart)>,
    pub renaming: Option<ObjectSetId>,
    pub remote_open: bool,
    pub expanded: HashSet<ObjectSetId>,
    pub disclosures: Disclosures,
    pub psf_threshold: f32,
    pub psf_separation: f32,
    pub classifier: HashMap<ObjectSetId, Vec<Measurement>>,
    pub relation: Option<(ObjectSetId, ObjectSetId, i32)>,
    pub relation_metric: RelationMetric,
    pub relation_filter: f32,
    pub(crate) relation_body: RelationBody,
    pub distribution_style: DistributionStyle,
    pub comparison_metric: Option<String>,
    pub comparison_axis: ComparisonAxis,
    pub comparison_group: Option<String>,
    pub comparison_key: Option<String>,
    pub comparison_open: Option<(String, String)>,
    pub(crate) batch_chart: crate::batch_panel::Chart,
    pub settings: Settings,
    pub export_panel: ExportPanel,
    pub storage: StorageView,
    pub system: SystemView,
    pub update: Update,
    pub prompt: Option<Prompt>,
    pub(crate) prompt_last: Option<Prompt>,
    pub language: grana_i18n::Language,
    pub chrome: crate::chrome::ChromeView,
    pub timing: Option<FrameTiming>,
    pub statistics: Option<RenderStatistics>,
    pub(crate) profiling: ProfilingHistory,
    pub(crate) overlay: Overlay,
    pub(crate) drag: PlotDrag,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            panel: None,
            last_panel: Panel::Statistics,
            sidebar_hidden: false,
            sidebar_tab: 0,
            dock_height: Self::default_height(),
            playback: Playback::default(),
            column_widths: HashMap::new(),
            track_set: None,
            join: None,
            divide: None,
            divide_daughters: Vec::new(),
            merge: None,
            merge_parents: Vec::new(),
            reparent: None,
            seed: None,
            mask: None,
            calibration: None,
            recalibration: None,
            annotation_tool: None,
            annotation_pending: None,
            annotation_drag: None,
            renaming: None,
            remote_open: false,
            expanded: HashSet::new(),
            disclosures: Disclosures::default(),
            psf_threshold: 8.0,
            psf_separation: 1.5,
            classifier: HashMap::new(),
            relation: None,
            relation_metric: RelationMetric::Contact,
            relation_filter: 0.0,
            relation_body: RelationBody::default(),
            distribution_style: DistributionStyle::Box,
            comparison_metric: None,
            comparison_axis: ComparisonAxis::default(),
            comparison_group: None,
            comparison_key: None,
            comparison_open: None,
            batch_chart: crate::batch_panel::Chart::default(),
            settings: Settings::default(),
            export_panel: ExportPanel::default(),
            storage: StorageView::default(),
            system: SystemView::default(),
            update: Update::default(),
            prompt: None,
            prompt_last: None,
            language: grana_i18n::Language::English,
            chrome: crate::chrome::ChromeView::default(),
            timing: None,
            statistics: None,
            profiling: ProfilingHistory::default(),
            overlay: Overlay::default(),
            drag: PlotDrag::default(),
        }
    }
}

impl Workspace {
    pub(crate) fn prepare(&mut self, view: &grana_session::SessionView<'_>, size: Vec2) {
        if let Some(prompt) = self.prompt.as_ref()
            && self.prompt_last.as_ref() != Some(prompt)
        {
            self.prompt_last = Some(prompt.clone());
        }
        if let Some(scene) = view.scene {
            self.overlay.refresh(scene);
        }
        match self.panel {
            Some(Panel::Relations) => {
                if let Some(scene) = view.scene {
                    crate::relation_panel::prepare(
                        scene,
                        &mut self.relation_body,
                        self.relation,
                        self.relation_metric,
                        self.relation_filter,
                        size.x,
                    );
                }
            }
            Some(Panel::Batch) => crate::batch_panel::prepare(
                &mut self.batch_chart,
                view,
                crate::batch_panel::Filter {
                    metric: self.comparison_metric.as_deref(),
                    axis: self.comparison_axis,
                    group: self.comparison_group.as_deref(),
                    key: self.comparison_key.as_deref(),
                    style: self.distribution_style,
                    language: self.language,
                },
            ),
            _ => {}
        }
    }

    pub fn default_height() -> f32 {
        340.0
    }

    pub fn expanded(&self, set: ObjectSetId) -> bool {
        self.expanded.contains(&set)
    }

    pub fn cancel_lineage(&mut self) {
        self.join = None;
        self.divide = None;
        self.divide_daughters.clear();
        self.merge = None;
        self.merge_parents.clear();
        self.reparent = None;
    }

    pub fn reset_document(&mut self) {
        self.cancel_lineage();
        self.track_set = None;
        self.export_panel.set = None;
        self.seed = None;
        self.mask = None;
        self.calibration = None;
        self.recalibration = None;
        self.annotation_tool = None;
        self.annotation_pending = None;
        self.annotation_drag = None;
        self.remote_open = false;
        self.renaming = None;
        self.prompt = None;
        self.expanded.clear();
        self.classifier.clear();
        self.relation = None;
        self.relation_body = RelationBody::default();
        self.drag = PlotDrag::default();
        self.playback = Playback::default();
        self.column_widths.clear();
        self.overlay = Overlay::default();
        self.profiling.clear();
    }

    pub fn record_profiling(&mut self) {
        let Some(statistics) = self.statistics else {
            return;
        };
        let gpu = self
            .timing
            .and_then(|timing| timing.gpu)
            .map(|gpu| gpu.total);
        self.profiling.record(ProfilingSample {
            atlas: statistics.atlas,
            resident: statistics.resident,
            prefetch_hits: statistics.prefetch_hits,
            waits: statistics.waits,
            gpu,
        });
    }

    pub fn clear_profiling(&mut self) {
        self.profiling.clear();
    }

    pub fn classifier_features(&self, set: &ObjectSet) -> Vec<Measurement> {
        self.classifier
            .get(&set.id())
            .cloned()
            .unwrap_or_else(|| set.colorable_measurements())
    }
}

pub struct View<'a> {
    pub access: grana_session::Access,
    pub revision: grana_scene::Revision,
    pub scene: &'a Scene,
    pub measure: &'a Measure,
    pub measuring: bool,
    pub timeline: &'a Timeline,
    pub jobs: &'a [Progress],
    pub localizations: &'a grana_session::Localizations,
    pub io: &'a IoView<'a>,
    pub batch: Option<&'a BatchView<'a>>,
    pub history: HistoryView,
    pub series: &'a SeriesView<'a>,
    pub plate: Option<PlateView<'a>>,
    pub labels: &'a [String],
    pub views: &'a [grana_session::NamedView],
    pub recent: &'a [grana_session::RecentEntry],
    pub import: &'a [grana_session::ImportNote],
    pub camera: &'a Camera,
    pub stage: &'a Stage,
    pub workspace: &'a Workspace,
    pub export: Export,
}

impl<'a> View<'a> {
    pub fn camera(&self) -> &'a Camera {
        self.camera
    }

    pub fn batch_protocol(&self) -> Option<&str> {
        self.batch.and_then(|batch| batch.protocol)
    }

    pub fn batch_datasets(&self) -> &[grana_session::BatchDataset] {
        self.batch.map_or(&[], |batch| batch.datasets)
    }

    pub fn batch_metrics(&self) -> &[grana_session::BatchMetric] {
        self.batch.map_or(&[], |batch| batch.metrics)
    }

    pub fn batch_comparison(&self) -> &[grana_session::BatchComparison] {
        self.batch.map_or(&[], |batch| batch.comparison)
    }

    pub fn batch_significance(&self) -> &[grana_session::BatchSignificance] {
        self.batch.map_or(&[], |batch| batch.significance)
    }

    pub fn batch_interactions(&self) -> &[grana_session::BatchInteraction] {
        self.batch.map_or(&[], |batch| batch.interactions)
    }

    pub fn batch_output(&self) -> Option<&str> {
        self.batch.and_then(|batch| batch.output.as_deref())
    }

    pub fn batch_running(&self) -> bool {
        self.batch.is_some_and(|batch| batch.running)
    }

    pub fn batch_paused(&self) -> bool {
        self.batch.is_some_and(|batch| batch.paused)
    }

    pub fn batch_jobs(&self) -> usize {
        self.batch.map_or(1, |batch| batch.jobs)
    }

    pub fn batch_project(&self) -> bool {
        self.batch.is_some_and(|batch| batch.project)
    }

    pub fn batch_channels(&self) -> bool {
        self.batch.is_some_and(|batch| batch.channels)
    }

    pub fn batch_message(&self) -> Option<&str> {
        self.batch.and_then(|batch| batch.message.as_deref())
    }

    pub fn batch_review(&self) -> Option<usize> {
        self.batch.and_then(|batch| batch.review)
    }

    pub fn batch_review_ready(&self) -> bool {
        self.batch.is_some_and(|batch| batch.review_ready)
    }
}
