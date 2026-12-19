use std::collections::{HashMap, HashSet};

use glam::Vec2;
use grana_animation::Timeline;
use grana_display::Camera;
use grana_measure::MeasureView;
use grana_object::{ObjectAnchor, ObjectId};
use grana_scene::{AnnotationId, Measure, ObjectSet, ObjectSetId, Progress, Scene};
use grana_session::{BatchView, Export, HistoryView, IoView, PlateView, SeriesView};
use grana_ui::Key;
use grana_volume::{Calibration, CalibrationOrigin, Spacing};

use crate::overlay::Overlay;
use crate::panel::DATA_DEFAULT;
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
    pub(crate) fn is_open(&self, key: Key) -> bool {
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
    Angle,
    Polyline,
    Contour,
    Text,
    Roi,
}

impl AnnotationTool {
    pub const ALL: [Self; 7] = [
        Self::Point,
        Self::Distance,
        Self::Angle,
        Self::Polyline,
        Self::Contour,
        Self::Text,
        Self::Roi,
    ];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::Point => grana_i18n::annotation::point_tool(language),
            Self::Distance => grana_i18n::annotation::distance_tool(language),
            Self::Angle => grana_i18n::annotation::angle_tool(language),
            Self::Polyline => grana_i18n::annotation::polyline_tool(language),
            Self::Contour => grana_i18n::annotation::contour_tool(language),
            Self::Text => grana_i18n::annotation::text_tool(language),
            Self::Roi => grana_i18n::annotation::region_tool(language),
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Point => 0,
            Self::Distance => 1,
            Self::Angle => 2,
            Self::Polyline => 3,
            Self::Contour => 4,
            Self::Text => 5,
            Self::Roi => 6,
        }
    }

    pub fn path(self) -> bool {
        matches!(self, Self::Polyline | Self::Contour)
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
        match self {
            Self::Brush => grana_i18n::annotation::brush_tool(language),
            Self::Erase => grana_i18n::annotation::erase_tool(language),
            Self::Wand => grana_i18n::annotation::wand_tool(language),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelBrushClass {
    Class(u32),
    Erase,
}

impl PixelBrushClass {
    pub fn stroke(self) -> grana_scene::PixelStrokeClass {
        match self {
            Self::Class(class) => grana_scene::PixelStrokeClass::Class(class),
            Self::Erase => grana_scene::PixelStrokeClass::Erase,
        }
    }

    pub fn index(self, classes: usize) -> usize {
        match self {
            Self::Class(class) => class as usize,
            Self::Erase => classes,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PixelBrush {
    pub channel: usize,
    pub class: PixelBrushClass,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilamentTool {
    TrimRoot,
    TrimBranch,
    Extend,
    AddBranch,
    RemoveBranch,
    Draw,
}

impl FilamentTool {
    pub const ALL: [Self; 6] = [
        Self::TrimRoot,
        Self::TrimBranch,
        Self::Extend,
        Self::AddBranch,
        Self::RemoveBranch,
        Self::Draw,
    ];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::TrimRoot => grana_i18n::object::trim_root(language),
            Self::TrimBranch => grana_i18n::object::trim_branch(language),
            Self::Extend => grana_i18n::object::extend(language),
            Self::AddBranch => grana_i18n::object::add_branch(language),
            Self::RemoveBranch => grana_i18n::object::remove_branch(language),
            Self::Draw => grana_i18n::object::filament_draw(language),
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::TrimRoot => 0,
            Self::TrimBranch => 1,
            Self::Extend => 2,
            Self::AddBranch => 3,
            Self::RemoveBranch => 4,
            Self::Draw => 5,
        }
    }

    pub fn drawing(self) -> bool {
        self == Self::Draw
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FilamentHover {
    pub object: Option<usize>,
    pub branch: Option<usize>,
    pub point: Option<[f32; 3]>,
    pub radius: Option<f32>,
    pub target: Option<[f32; 3]>,
}

#[derive(Clone, Copy, Debug)]
pub struct SpineEditor {
    pub set: ObjectSetId,
    pub base: Option<([f32; 3], f32)>,
    pub target: Option<[f32; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotTool {
    Add,
    Move,
}

impl SpotTool {
    pub const ALL: [Self; 2] = [Self::Add, Self::Move];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::Add => grana_i18n::object::spot_tool_add(language),
            Self::Move => grana_i18n::object::spot_tool_move(language),
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Add => 0,
            Self::Move => 1,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SpotEditor {
    pub set: ObjectSetId,
    pub tool: SpotTool,
    pub radius: f32,
    pub anchor: Option<ObjectAnchor>,
}

impl SpotEditor {
    pub fn new(set: ObjectSetId, radius: f32) -> Self {
        Self {
            set,
            tool: SpotTool::Add,
            radius,
            anchor: None,
        }
    }
}

impl SpineEditor {
    pub fn new(set: ObjectSetId) -> Self {
        Self {
            set,
            base: None,
            target: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FilamentEditor {
    pub set: ObjectSetId,
    pub tool: FilamentTool,
    pub object: Option<usize>,
    pub pending: Option<([f32; 3], f32)>,
    pub hover: Option<FilamentHover>,
    pub radius: f32,
}

impl FilamentEditor {
    pub fn new(set: ObjectSetId, object: Option<usize>) -> Self {
        Self {
            set,
            tool: FilamentTool::TrimBranch,
            object,
            pending: None,
            hover: None,
            radius: 1.0,
        }
    }

    pub fn cancel_pending(&mut self) {
        self.pending = None;
    }
}

pub use grana_measure::RelationMetric;

pub(crate) use grana_chart::DistributionStyle;

pub(crate) use grana_report::Axis as ComparisonAxis;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Remote,
    Plugins,
    Update,
    About,
}

impl SettingsTab {
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Remote,
        Self::Plugins,
        Self::Update,
        Self::About,
    ];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::General => grana_i18n::settings::general(language),
            Self::Remote => grana_i18n::settings::remote(language),
            Self::Plugins => grana_i18n::settings::plugins(language),
            Self::Update => grana_i18n::settings::updates(language),
            Self::About => grana_i18n::settings::about(language),
        }
    }

    pub fn symbol(self) -> grana_ui::Icon {
        match self {
            Self::General => grana_ui::Icon::Sliders,
            Self::Remote => grana_ui::Icon::Globe,
            Self::Plugins => grana_ui::Icon::Cube,
            Self::Update => grana_ui::Icon::Sparkles,
            Self::About => grana_ui::Icon::Info,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteSettings {
    pub endpoint: String,
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    pub session_token: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteField {
    Endpoint,
    Region,
    AccessKey,
    SecretKey,
    SessionToken,
}

impl RemoteField {
    pub const ALL: [Self; 5] = [
        Self::Endpoint,
        Self::Region,
        Self::AccessKey,
        Self::SecretKey,
        Self::SessionToken,
    ];

    pub fn value(self, settings: &RemoteSettings) -> &str {
        match self {
            Self::Endpoint => &settings.endpoint,
            Self::Region => &settings.region,
            Self::AccessKey => &settings.access_key,
            Self::SecretKey => &settings.secret_key,
            Self::SessionToken => &settings.session_token,
        }
    }

    pub fn set(self, settings: &mut RemoteSettings, value: String) {
        match self {
            Self::Endpoint => settings.endpoint = value,
            Self::Region => settings.region = value,
            Self::AccessKey => settings.access_key = value,
            Self::SecretKey => settings.secret_key = value,
            Self::SessionToken => settings.session_token = value,
        }
    }

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::Endpoint => grana_i18n::settings::endpoint(language),
            Self::Region => grana_i18n::settings::region(language),
            Self::AccessKey => grana_i18n::settings::access_key(language),
            Self::SecretKey => grana_i18n::settings::secret_key(language),
            Self::SessionToken => grana_i18n::settings::session_token(language),
        }
    }

    pub fn symbol(self) -> grana_ui::Icon {
        match self {
            Self::Endpoint => grana_ui::Icon::Globe,
            Self::Region => grana_ui::Icon::Layers,
            Self::AccessKey => grana_ui::Icon::Lock,
            Self::SecretKey => grana_ui::Icon::Lock,
            Self::SessionToken => grana_ui::Icon::Lock,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExportTab {
    #[default]
    View,
    Objects,
    Data,
    Project,
}

impl ExportTab {
    pub const ALL: [Self; 4] = [Self::View, Self::Objects, Self::Data, Self::Project];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::View => grana_i18n::export::view(language),
            Self::Objects => grana_i18n::export::objects(language),
            Self::Data => grana_i18n::export::data(language),
            Self::Project => grana_i18n::export::project(language),
        }
    }

    pub fn symbol(self) -> grana_ui::Icon {
        match self {
            Self::View => grana_ui::Icon::Camera,
            Self::Objects => grana_ui::Icon::Cube,
            Self::Data => grana_ui::Icon::Table,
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

pub struct Settings {
    pub open: bool,
    pub tab: SettingsTab,
    pub autosave: bool,
    pub budget: u64,
    pub budget_limit: u64,
    pub request: Option<SettingsRequest>,
    pub remote: RemoteSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            open: false,
            tab: SettingsTab::default(),
            autosave: true,
            budget: 0,
            budget_limit: 0,
            request: None,
            remote: RemoteSettings::default(),
        }
    }
}

impl Settings {
    pub fn budget(&self) -> Option<u64> {
        (self.budget > 0).then_some(self.budget)
    }

    pub fn set_budget(&mut self, budget: Option<u64>) {
        self.budget = budget.unwrap_or(0);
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
    pub(crate) fn noticed(self) -> bool {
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
    pub frames: u32,
    pub spacing: [f32; 3],
    pub interval: f32,
    pub reason: Calibration,
    pub origin: CalibrationOrigin,
    pub fields: [String; 3],
    pub interval_field: String,
    pub hover: Option<usize>,
}

impl CalibrationSheet {
    pub fn of(scene: &Scene) -> Self {
        let spacing = scene.dataset.spacing();
        let extent = scene.dataset.extent();
        let interval = scene.dataset.frame_interval();
        Self {
            open: true,
            name: scene.dataset.name().to_string(),
            extent: [extent.x(), extent.y(), extent.z()],
            frames: scene.dataset.frame_count(),
            spacing: [spacing.x(), spacing.y(), spacing.z()],
            interval,
            reason: scene.dataset.pyramid().calibration(),
            origin: scene.calibration_origin(),
            fields: [spacing.x(), spacing.y(), spacing.z()].map(voxel_text),
            interval_field: voxel_text(interval),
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

pub struct UnmixRow {
    pub name: String,
    pub fields: Vec<String>,
}

pub struct UnmixSheet {
    pub open: bool,
    pub dyes: Vec<UnmixRow>,
}

pub struct FormulaSheet {
    pub open: bool,
    pub set: ObjectSetId,
    pub label: String,
    pub key: String,
    pub expression: String,
}

impl FormulaSheet {
    pub fn of(set: ObjectSetId) -> Self {
        Self {
            open: true,
            set,
            label: String::new(),
            key: String::new(),
            expression: String::new(),
        }
    }
}

impl UnmixSheet {
    pub fn of(scene: &Scene, language: grana_i18n::Language) -> Self {
        let base = scene.base_channels();
        let dyes = (0..base)
            .map(|row| UnmixRow {
                name: grana_i18n::inspector::dye_name(language, row + 1),
                fields: (0..base)
                    .map(|channel| {
                        if channel == row {
                            "1".to_string()
                        } else {
                            "0".to_string()
                        }
                    })
                    .collect(),
            })
            .collect();
        Self { open: true, dyes }
    }

    pub fn push_dye(&mut self, channels: usize, language: grana_i18n::Language) {
        self.dyes.push(UnmixRow {
            name: grana_i18n::inspector::dye_name(language, self.dyes.len() + 1),
            fields: vec!["0".to_string(); channels],
        });
    }
}

pub(crate) fn voxel_text(value: f32) -> String {
    let text = format!("{value:.6}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn voxel_value(text: &str) -> Option<f32> {
    text.trim()
        .parse::<f32>()
        .ok()
        .filter(|value| Spacing::EDITABLE.contains(value))
}

pub(crate) fn voxel_spacing(fields: &[String; 3]) -> Option<Spacing> {
    let [x, y, z] = fields.clone().map(|text| voxel_value(&text));
    Some(Spacing::new(x?, y?, z?))
}

pub(crate) fn interval_value(text: &str) -> Option<f32> {
    text.trim()
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite() && *value > 0.0)
}

#[derive(Clone, Copy, Debug)]
pub struct Recalibration {
    pub spacing: Spacing,
    pub interval: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    View,
    Analyze,
    Edit,
    Compose,
    Batch,
}

impl Task {
    pub const ALL: [Task; 5] = [
        Task::View,
        Task::Analyze,
        Task::Edit,
        Task::Compose,
        Task::Batch,
    ];

    pub fn available(self, authoring: bool) -> bool {
        authoring || !matches!(self, Self::Edit | Self::Batch)
    }

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::View => grana_i18n::workspace::view(language),
            Self::Analyze => grana_i18n::workspace::analyze(language),
            Self::Edit => grana_i18n::workspace::edit(language),
            Self::Compose => grana_i18n::workspace::compose(language),
            Self::Batch => grana_i18n::workspace::batch(language),
        }
    }

    pub fn icon(self) -> grana_ui::Icon {
        match self {
            Self::View => grana_ui::Icon::Cube,
            Self::Analyze => grana_ui::Icon::Chart,
            Self::Edit => grana_ui::Icon::Pencil,
            Self::Compose => grana_ui::Icon::Grid,
            Self::Batch => grana_ui::Icon::Layers,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::View => 0,
            Self::Analyze => 1,
            Self::Edit => 2,
            Self::Compose => 3,
            Self::Batch => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataTab {
    Statistics,
    Tracks,
    Colocalization,
    Relations,
}

impl DataTab {
    pub const ALL: [DataTab; 4] = [
        DataTab::Statistics,
        DataTab::Tracks,
        DataTab::Colocalization,
        DataTab::Relations,
    ];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::Statistics => grana_i18n::panel::statistics(language),
            Self::Tracks => grana_i18n::panel::tracks(language),
            Self::Colocalization => grana_i18n::panel::colocalization(language),
            Self::Relations => grana_i18n::panel::relations(language),
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Statistics => 0,
            Self::Tracks => 1,
            Self::Colocalization => 2,
            Self::Relations => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposeTab {
    Figure,
    Animation,
}

impl ComposeTab {
    pub const ALL: [ComposeTab; 2] = [ComposeTab::Figure, ComposeTab::Animation];

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::Figure => grana_i18n::panel::figure(language),
            Self::Animation => grana_i18n::panel::animation(language),
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Figure => 0,
            Self::Animation => 1,
        }
    }
}

pub struct Workspace {
    pub task: Task,
    pub sidebar_hidden: bool,
    pub immersive: bool,
    pub data_tab: DataTab,
    pub data_open: bool,
    pub data_height: f32,
    pub data_width: f32,
    pub compose_tab: ComposeTab,
    pub plate_open: bool,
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
    pub pixel: Option<PixelBrush>,
    pub filament: Option<FilamentEditor>,
    pub filament_branch: Option<(ObjectSetId, ObjectId, usize)>,
    pub filament_draft: Vec<[f32; 3]>,
    pub filament_attach: Option<(ObjectAnchor, [f32; 3])>,
    pub spine: Option<SpineEditor>,
    pub spot: Option<SpotEditor>,
    pub calibration: Option<CalibrationSheet>,
    pub unmix: Option<UnmixSheet>,
    pub formula: Option<FormulaSheet>,
    pub recalibration: Option<Recalibration>,
    pub annotation_tool: Option<AnnotationTool>,
    pub annotation_pending: Option<[f32; 3]>,
    pub annotation_extra: Option<[f32; 3]>,
    pub annotation_draft: Vec<[f32; 3]>,
    pub annotation_drag: Option<(AnnotationId, grana_figure::AnnotationPart)>,
    pub renaming: Option<ObjectSetId>,
    pub remote_open: bool,
    pub batch_remote_open: bool,
    pub expanded: HashSet<ObjectSetId>,
    pub disclosures: Disclosures,
    pub psf_threshold: f32,
    pub psf_separation: f32,
    pub plugin_params: HashMap<(String, grana_plugin_api::Capability), Vec<f32>>,
    pub boolean: HashMap<ObjectSetId, ObjectSetId>,
    pub classifier: HashMap<ObjectSetId, Vec<String>>,
    pub label_name: HashMap<ObjectSetId, String>,
    pub pixel_class_name: HashMap<usize, String>,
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
    pub update: Update,
    pub prompt: Option<Prompt>,
    pub(crate) prompt_last: Option<Prompt>,
    pub language: grana_i18n::Language,
    pub chrome: crate::chrome::ChromeView,
    pub(crate) overlay: Overlay,
    pub(crate) drag: PlotDrag,
    pub preview: Option<(ObjectSetId, grana_measure::Observation)>,
    pub flight: Option<(usize, grana_display::Flight, std::time::Instant)>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            task: Task::View,
            sidebar_hidden: false,
            immersive: false,
            data_tab: DataTab::Statistics,
            data_open: true,
            data_height: DATA_DEFAULT,
            data_width: 0.0,
            compose_tab: ComposeTab::Figure,
            plate_open: false,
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
            pixel: None,
            filament: None,
            filament_branch: None,
            filament_draft: Vec::new(),
            filament_attach: None,
            spine: None,
            spot: None,
            calibration: None,
            unmix: None,
            formula: None,
            recalibration: None,
            annotation_tool: None,
            annotation_pending: None,
            annotation_extra: None,
            annotation_draft: Vec::new(),
            annotation_drag: None,
            renaming: None,
            remote_open: false,
            batch_remote_open: false,
            expanded: HashSet::new(),
            disclosures: Disclosures::default(),
            psf_threshold: 8.0,
            psf_separation: 1.5,
            plugin_params: HashMap::new(),
            boolean: HashMap::new(),
            classifier: HashMap::new(),
            label_name: HashMap::new(),
            pixel_class_name: HashMap::new(),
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
            update: Update::default(),
            prompt: None,
            prompt_last: None,
            language: grana_i18n::Language::English,
            chrome: crate::chrome::ChromeView::default(),
            overlay: Overlay::default(),
            drag: PlotDrag::default(),
            preview: None,
            flight: None,
        }
    }
}

impl Workspace {
    pub fn plugin_values(
        &self,
        entry: &grana_plugin_host::Entry,
        capability: grana_plugin_api::Capability,
    ) -> Vec<f32> {
        let declared = entry.parameters(capability);
        let mut values = entry.defaults(capability);
        if let Some(stored) = self
            .plugin_params
            .get(&(entry.name().to_string(), capability))
        {
            for ((slot, held), parameter) in values.iter_mut().zip(stored).zip(declared) {
                *slot = parameter.clamp(*held);
            }
        }
        values
    }

    pub(crate) fn prepare(&mut self, view: &grana_session::SessionView<'_>, size: Vec2) {
        if let Some(prompt) = self.prompt.as_ref()
            && self.prompt_last.as_ref() != Some(prompt)
        {
            self.prompt_last = Some(prompt.clone());
        }
        if let Some(scene) = view.scene {
            self.overlay.refresh(scene, self.language);
        }
        if self.plate_open && view.plate.is_none() {
            self.plate_open = false;
        }
        if !self.task.available(view.access.author()) {
            self.task = Task::View;
        }
        self.immersive &= self.viewport_active();
        self.data_width = (size.x
            - if self.sidebar_hidden {
                0.0
            } else {
                crate::panel::SIDEBAR_SPACE
            }
            - crate::panel::DATA_PADDING * 2.0)
            .max(320.0);
        if self.task == Task::Analyze
            && self.data_open
            && self.data_tab == DataTab::Relations
            && let Some(scene) = view.scene
        {
            crate::relation_panel::prepare(
                scene,
                &mut self.relation_body,
                self.relation,
                self.relation_metric,
                self.relation_filter,
                self.data_width,
            );
        }
        if self.task == Task::Batch {
            crate::batch_panel::prepare(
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
            );
        }
    }

    pub fn viewport_active(&self) -> bool {
        match self.task {
            Task::View => !self.plate_open,
            Task::Analyze | Task::Edit => true,
            Task::Compose => self.compose_tab == ComposeTab::Animation,
            Task::Batch => false,
        }
    }

    pub(crate) fn show_data(&mut self, tab: DataTab) {
        if self.task != Task::Analyze {
            self.leave_task();
        }
        self.task = Task::Analyze;
        self.data_tab = tab;
        self.data_open = true;
    }

    pub fn switch_task(&mut self, task: Task) {
        if self.task == task {
            return;
        }
        self.leave_task();
        self.task = task;
    }

    fn leave_task(&mut self) {
        self.immersive = false;
        match self.task {
            Task::Edit => self.clear_tools(),
            Task::Analyze => {
                self.seed = None;
                self.cancel_lineage();
            }
            Task::View | Task::Compose | Task::Batch => {}
        }
    }

    pub(crate) fn clear_tools(&mut self) {
        self.annotation_tool = None;
        self.annotation_pending = None;
        self.annotation_extra = None;
        self.annotation_draft.clear();
        self.mask = None;
        self.pixel = None;
        self.filament = None;
        self.filament_branch = None;
        self.filament_draft.clear();
        self.filament_attach = None;
        self.spine = None;
        self.spot = None;
    }

    pub fn expanded(&self, set: ObjectSetId) -> bool {
        self.expanded.contains(&set)
    }

    pub(crate) fn cancel_lineage(&mut self) {
        self.join = None;
        self.divide = None;
        self.divide_daughters.clear();
        self.merge = None;
        self.merge_parents.clear();
        self.reparent = None;
    }

    pub fn reset_document(&mut self) {
        self.immersive = false;
        self.cancel_lineage();
        self.task = Task::View;
        self.plate_open = false;
        self.data_tab = DataTab::Statistics;
        self.data_open = true;
        self.compose_tab = ComposeTab::Figure;
        self.track_set = None;
        self.export_panel.set = None;
        self.export_panel.mesh_every = false;
        self.seed = None;
        self.mask = None;
        self.pixel = None;
        self.filament = None;
        self.filament_branch = None;
        self.spine = None;
        self.spot = None;
        self.calibration = None;
        self.unmix = None;
        self.formula = None;
        self.recalibration = None;
        self.annotation_tool = None;
        self.annotation_pending = None;
        self.annotation_extra = None;
        self.annotation_draft.clear();
        self.annotation_drag = None;
        self.remote_open = false;
        self.batch_remote_open = false;
        self.renaming = None;
        self.prompt = None;
        self.expanded.clear();
        self.classifier.clear();
        self.label_name.clear();
        self.pixel_class_name.clear();
        self.boolean.clear();
        self.relation = None;
        self.relation_body = RelationBody::default();
        self.drag = PlotDrag::default();
        self.playback = Playback::default();
        self.column_widths.clear();
        self.overlay = Overlay::default();
        self.preview = None;
        self.flight = None;
    }

    pub(crate) fn classifier_features(&self, scene: &Scene, set: &ObjectSet) -> Vec<String> {
        if let Some(features) = self.classifier.get(&set.id()) {
            return features.clone();
        }
        if let Some(classifier) = set.classifier() {
            return classifier.features().to_vec();
        }
        scene
            .object_columns(set.id())
            .unwrap_or_default()
            .into_iter()
            .filter(|column| {
                !matches!(column.key(), "frame" | "time_s" | "object" | "track")
                    && !column.is_categorical()
                    && !grana_measure::is_classifier_key(column.key())
            })
            .map(|column| column.key().to_string())
            .collect()
    }
}

pub struct View<'a> {
    pub access: grana_session::Access,
    pub revision: grana_scene::Revision,
    pub scene: &'a Scene,
    pub measure: &'a Measure,
    pub measuring: bool,
    pub timeline: &'a Timeline,
    pub animations: &'a grana_animation::Animations,
    pub jobs: &'a [Progress],
    pub localizations: &'a grana_session::Localizations,
    pub io: &'a IoView<'a>,
    pub batch: Option<&'a BatchView<'a>>,
    pub history: HistoryView,
    pub series: &'a SeriesView<'a>,
    pub plate: Option<PlateView<'a>>,
    pub labels: &'a [String],
    pub views: &'a [grana_session::NamedView],
    pub figure: &'a grana_board::Figure,
    pub recent: &'a [grana_session::RecentEntry],
    pub import: &'a [grana_session::ImportNote],
    pub camera: &'a Camera,
    pub stage: &'a Stage,
    pub panes: &'a crate::panes::Panes,
    pub workspace: &'a Workspace,
    pub export: Export,
}

impl<'a> View<'a> {
    pub fn camera(&self) -> &'a Camera {
        self.camera
    }

    pub(crate) fn batch_protocol(&self) -> Option<&str> {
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

    pub fn batch_movies(&self) -> bool {
        self.batch.is_some_and(|batch| batch.movies)
    }

    pub fn batch_sequences(&self) -> bool {
        self.batch.is_some_and(|batch| batch.sequences)
    }

    pub fn batch_message(&self) -> Option<&grana_i18n::notice::Notice> {
        self.batch.and_then(|batch| batch.message.as_ref())
    }

    pub fn batch_review(&self) -> Option<usize> {
        self.batch.and_then(|batch| batch.review)
    }

    pub(crate) fn batch_review_ready(&self) -> bool {
        self.batch.is_some_and(|batch| batch.review_ready)
    }

    pub fn batch_sweep_sets(&self) -> &[grana_session::SweepSetView] {
        self.batch.map_or(&[], |batch| &batch.sweep_sets)
    }

    pub fn batch_sweep(&self) -> &[Option<String>] {
        self.batch.map_or(&[], |batch| &batch.sweep)
    }

    pub fn batch_workflow(&self) -> &[grana_session::WorkflowStep] {
        self.batch.map_or(&[], |batch| &batch.workflow)
    }
}
