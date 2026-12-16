mod animation_panel;
mod annotation_panel;
mod batch_panel;
mod chart;
mod chrome;
mod coloc_panel;
mod coloring;
mod command;
mod dialog;
mod export_panel;
mod fitting;
mod inspector;
mod measure_panel;
mod message;
mod navigation;
mod object_panel;
mod overlay;
mod panel;
mod panes;
mod plate_panel;
mod playback;
mod plot;
pub mod prompt;
mod relation_panel;
pub mod settings_panel;
mod shell;
mod stage;
mod state;
mod text;
mod tool;
mod track_panel;
mod transfer;
mod view;
pub use grana_ui::widget;

pub use chart::{comparison_page, page as chart_page};
pub use chrome::{ChromeView, WindowAction, title_band};
pub use command::shortcut;
pub use fitting::{
    crosshair_lines, enter_slice, fit_camera, ortho_slices, place_slice_at, section_frames,
    slice_step,
};
pub use grana_chart::Page as ChartPage;
pub use message::{Message, PlotEvent, UpdateAction};
pub use navigation::{Dialog, Inspector, Navigation};
pub use panel::{Frame, Panel, build};
pub use panes::{Mode, Pane, Panes};
pub use playback::Playback;
pub use prompt::{Choice as PromptChoice, Prompt};
pub use stage::{CrossDrag, GrabDrag, Intent, Interaction, PaintDrag, Stage, ToolDrag};
pub use state::{
    AnnotationTool, CalibrationSheet, Disclosures, ExportTab, MaskBrush, MaskBrushTool,
    RelationMetric, Settings, SettingsRequest, SettingsTab, StorageView, Update, UpdateFailure,
    UpdatePhase, UpdateRequest, View, Workspace,
};
pub use tool::Tool;

pub(crate) const RECENT_LIMIT: usize = 5;
