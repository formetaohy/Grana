mod animation_panel;
mod annotation_panel;
mod batch_panel;
mod chart;
mod chrome;
mod coloc_panel;
mod coloring;
mod command;
mod distance;
mod edit_panel;
mod export_panel;
mod figure_panel;
mod fitting;
mod formula;
mod inspector;
mod measure_panel;
mod message;
mod object_panel;
mod overlay;
mod panel;
mod panes;
mod plate_panel;
mod plot;
pub mod prompt;
mod relation_panel;
pub mod settings_panel;
mod shell;
mod stage;
mod state;
mod text;
mod track_panel;
mod transfer;
mod view;
pub use grana_ui::widget;

pub use chart::{
    comparison_page, distance_profile_page, figure_chart, morph_profile_page, page as chart_page,
};
pub use chrome::{ChromeView, WindowAction, title_band};
pub use command::shortcut;
pub use fitting::{
    crosshair_lines, enter_slice, fit_camera, ortho_slices, place_slice_at, section_frames,
    slice_step,
};
pub use grana_chart::Page as ChartPage;
pub use message::{Message, PlotEvent, UpdateAction};
pub use panel::{Frame, apply, build};
pub use panes::{Pane, Panes};
pub use prompt::{Choice as PromptChoice, Prompt};
pub use shell::STARTUP_SIZE;
pub use stage::{CrossDrag, GrabDrag, Intent, Interaction, PaintDrag, Stage, ToolDrag};
pub use state::{
    AnnotationTool, CalibrationSheet, ComposeTab, DataTab, Disclosures, ExportTab, FilamentEditor,
    FilamentHover, FilamentTool, MaskBrush, MaskBrushTool, PixelBrush, PixelBrushClass, Playback,
    RelationMetric, RemoteField, RemoteSettings, Settings, SettingsRequest, SettingsTab,
    SpineEditor, SpotEditor, SpotTool, StorageView, Task, Update, UpdateFailure, UpdatePhase,
    UpdateRequest, View, Workspace,
};

pub(crate) const RECENT_LIMIT: usize = 5;
