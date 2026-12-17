use glam::Vec2;
use grana_object::ObjectId;
use grana_scene::ObjectSetId;
use grana_session::Command;
use grana_ui::Key;

use crate::chrome::WindowAction;
use crate::panel::Panel;
use crate::state::AnnotationTool;

#[derive(Clone, Copy, Debug)]
pub struct PlotEvent {
    pub phase: grana_ui::Phase,
    pub position: Vec2,
    pub frame: [f32; 2],
    pub shift: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateAction {
    Check,
    Download,
    Cancel,
    Apply,
    Notes,
    ToggleCheck,
}

#[derive(Clone)]
pub enum Message {
    Noop,
    Copy(String),
    Command(Command),
    Update(UpdateAction),
    SetPanel(Option<Panel>),
    SetSidebarTab(usize),
    ToggleSidebar,
    SetDockHeight(f32),
    SetColumnWidth {
        column: Key,
        width: f32,
    },
    ToggleOpen(Key),
    ExpandObject {
        set: ObjectSetId,
        open: bool,
    },
    BeginRename(ObjectSetId),
    EndRename,
    RenameObject {
        set: ObjectSetId,
        name: String,
    },
    SetPlaying(bool),
    SetLanguage(grana_i18n::Language),
    SetAutosave(bool),
    SetBudget(u64),
    SettingsAction(crate::state::SettingsRequest),
    SetSettings(Option<crate::state::SettingsTab>),
    SetExportPanel(Option<crate::state::ExportTab>),
    SetExportSet(ObjectSetId),
    SetExportMeshEvery(bool),
    SetPreviewing(bool),
    SetPlaybackPosition(f32),
    SetPlaybackSelected(Option<usize>),
    SetTrackSet(Option<ObjectSetId>),
    SetJoin(Option<(u32, ObjectId)>),
    SetDivide(Option<(u32, ObjectId)>),
    PickDivide {
        set: ObjectSetId,
        daughter: (u32, ObjectId),
    },
    SetMerge(Option<(u32, ObjectId)>),
    PickMerge {
        set: ObjectSetId,
        parent: (u32, ObjectId),
    },
    SetReparent(Option<(u32, ObjectId)>),
    PickReparent {
        set: ObjectSetId,
        parent: (u32, ObjectId),
    },
    CancelLineage,
    ExportLineage(ObjectSetId),
    SetSeed(Option<ObjectSetId>),
    ArmMask(ObjectSetId),
    DisarmMask,
    SetMaskTool(usize),
    SetMaskRadius(f32),
    SetMaskTolerance(f32),
    ArmPixel {
        channel: usize,
    },
    DisarmPixel,
    SetPixelClass(usize),
    SetPixelRadius(f32),
    SetAnnotationTool(Option<AnnotationTool>),
    ArmFilament(ObjectSetId),
    DisarmFilament,
    SetFilamentTool(usize),
    SelectFilamentBranch {
        set: ObjectSetId,
        object: ObjectId,
        branch: usize,
    },
    CancelFilamentPending,
    ArmSpine(ObjectSetId),
    DisarmSpine,
    SetRelation {
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
    },
    OpenRelation {
        source: ObjectSetId,
        target: ObjectSetId,
        shift: i32,
    },
    SetRelationMetric(usize),
    SetRelationFilter(f32),
    SetDistributionStyle(usize),
    SetComparisonMetric(String),
    SetComparisonAxis(usize),
    SetComparisonGroup(Option<String>),
    SetComparisonKey(Option<String>),
    ToggleComparisonDetail(usize),
    SelectPair {
        source: ObjectSetId,
        target: ObjectSetId,
        objects: (ObjectId, ObjectId),
    },
    SetClassifierFeatures {
        set: ObjectSetId,
        features: Vec<grana_measure::Measurement>,
    },
    FitView,
    ToggleGallery,
    Plot(PlotEvent),
    Locate(usize),
    Preview(Option<(ObjectSetId, grana_measure::Observation)>),
    ClearGates,
    SetExport(grana_session::Export),
    BeginRemote,
    CancelRemote,
    OpenRemote(String),
    SetCameraProjection(usize),
    ToggleSlice(bool),
    SetSliceAxis(usize),
    SetSliceDepth(f32),
    SetAperture(f32),
    SetFocus(f32),
    FocusCamera,
    SetPsfThreshold(f32),
    SetPsfSeparation(f32),
    SetPluginParameter {
        plugin: String,
        capability: grana_plugin_api::Capability,
        index: usize,
        value: f32,
    },
    Region {
        axis: usize,
        side: usize,
        delta: f32,
    },
    SetVoxelField {
        axis: usize,
        text: String,
    },
    CalibrationHover {
        axis: usize,
        inside: bool,
    },
    BeginCalibration,
    ApplyCalibration,
    DismissCalibration,
    BeginUnmix,
    CancelUnmix,
    ApplyUnmix,
    SetUnmixDyeName {
        dye: usize,
        text: String,
    },
    SetUnmixCoefficient {
        dye: usize,
        channel: usize,
        text: String,
    },
    AddUnmixDye,
    RemoveUnmixDye(usize),
    ResolvePrompt(crate::prompt::Choice),
    DismissModal,
    Window(WindowAction),
}
