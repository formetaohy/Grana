use glam::Vec2;
use grana_session::{Command, SessionView};
use grana_ui::{BuildContext, Corners, Element, Key, Length, Motion, Rect};

use crate::message::Message;
use crate::panes::Panes;
use crate::state::{ComposeTab, Task, View, Workspace};

mod data;
mod rail;
mod sidebar;
mod stage;
mod timeline;
mod topbar;
mod update;

pub(crate) use stage::remote;
pub use update::apply;

pub(crate) const MARGIN: f32 = 12.0;
pub(crate) const FORM_LABEL: f32 = 70.0;

pub(crate) const TOP_INSET: f32 = 12.0;
pub(crate) const TOOLBAR_HEIGHT: f32 = 42.0;
pub(crate) const TOOLBAR_PAD: f32 = 4.0;
pub(crate) const TOOLBAR_GAP: f32 = 8.0;
pub(crate) const TOP_BAND: f32 = TOP_INSET + TOOLBAR_HEIGHT;
pub(crate) const TOP_AREA: f32 = TOP_BAND + TOOLBAR_GAP;
pub(crate) const SIDEBAR_WIDTH: f32 = 336.0;
pub(crate) const SIDEBAR_SPACE: f32 = MARGIN + SIDEBAR_WIDTH + TOOLBAR_GAP;
pub(crate) const SIDEBAR_PAD: f32 = 12.0;
pub(crate) const TRANSPORT_HEIGHT: f32 = 50.0;
pub(crate) const DATA_DEFAULT: f32 = 320.0;
pub(crate) const DATA_MINIMUM: f32 = 200.0;
pub(crate) const DATA_PADDING: f32 = 14.0;
pub(crate) const DATA_HANDLE: f32 = 32.0;
pub(crate) const STAGE_INSET: f32 = 12.0;
pub(crate) const VIEW_RAIL_WIDTH: f32 = 44.0;
pub(crate) const VIEW_RAIL_BUTTON: f32 = 36.0;
pub(crate) const VIEW_RAIL_GAP: f32 = 2.0;
pub(crate) const VIEW_RAIL_GROUP_GAP: f32 = 8.0;
pub(crate) const VIEW_RAIL_PADDING: f32 = 4.0;
pub(crate) const VIEW_RAIL_GLOBAL: usize = 4;
pub(crate) const VIEW_RAIL_VIEW: usize = 3;

pub(crate) fn view_rail_height(viewport: bool) -> f32 {
    let items = VIEW_RAIL_GLOBAL + if viewport { VIEW_RAIL_VIEW } else { 0 };
    let groups = if viewport { 3 } else { 2 };
    2.0 * VIEW_RAIL_PADDING
        + items as f32 * VIEW_RAIL_BUTTON
        + (items - 1) as f32 * VIEW_RAIL_GAP
        + (groups - 1) as f32 * (VIEW_RAIL_GROUP_GAP - VIEW_RAIL_GAP)
}

pub(crate) fn data_limit(size: Vec2) -> f32 {
    (size.y - TOP_AREA - view_rail_height(true) - MARGIN * 2.0 - TRANSPORT_HEIGHT).max(DATA_MINIMUM)
}

#[derive(Default)]
pub struct Frame {
    pub commands: Vec<Command>,
    pub window: Vec<crate::chrome::WindowAction>,
    pub prompt: Option<crate::prompt::Choice>,
    pub startup: Option<Vec2>,
}

pub fn build(
    ui: &mut grana_ui::Ui<Message>,
    actions: Vec<Message>,
    view: &SessionView<'_>,
    panes: &mut Panes,
    workspace: &mut Workspace,
) -> Frame {
    let mut frame = Frame::default();
    apply(ui, actions, view, panes, workspace, &mut frame);
    ui.set_language(workspace.language);
    let full = Rect::from_min_size(Vec2::ZERO, ui.size());
    let Some(scene) = view.scene else {
        panes.assign(full);
        let elements = {
            let mut ctx = ui.build();
            let mut elements = crate::chrome::view(&mut ctx, full, workspace.chrome);
            elements.extend(crate::shell::view(&mut ctx, view, workspace, full));
            elements.extend(crate::settings_panel::view(&mut ctx, full, workspace));
            elements
        };
        ui.present(grana_ui::place(full, elements));
        let settings_visible = workspace.settings.open || ui.bounds("settings.sheet").is_some();
        let size = if settings_visible {
            crate::settings_panel::WINDOW_SIZE
        } else {
            ui.bounds("shell.panel")
                .map_or(crate::shell::STARTUP_SIZE, |panel| {
                    crate::shell::window_size(panel.size())
                })
        };
        frame.startup = Some(size);
        return frame;
    };
    workspace.prepare(view, ui.size());
    if workspace.task == Task::Analyze
        && workspace.data_open
        && workspace.data_tab == crate::state::DataTab::Statistics
        && view.measure.set().is_none()
        && view.access.author()
        && let Some(set) = update::default_measure_set(scene)
    {
        frame.commands.push(Command::SetMeasureSet(Some(set)));
    }
    let frames = scene.frame_count() as usize;
    let layout = {
        let mut ctx = ui.build();
        Layout::new(&mut ctx, workspace, frames, full)
    };
    let area = if panes.gallery() {
        layout.scene.shrink(STAGE_INSET)
    } else {
        layout.scene
    };
    panes.assign(area);
    let focused = panes.focused_pane();
    let state = View {
        access: view.access,
        revision: view.revision,
        scene,
        measure: view.measure,
        measuring: view.measuring,
        timeline: view.timeline,
        animations: view.animations,
        jobs: view.jobs,
        localizations: view.localizations,
        io: &view.io,
        batch: view.batch.as_ref(),
        history: view.history,
        series: &view.series,
        plate: view.plate,
        labels: view.labels,
        views: view.views,
        figure: view.figure,
        recent: view.recent,
        import: view.import,
        camera: focused.camera(),
        stage: focused.stage(),
        panes: &*panes,
        workspace: &*workspace,
        export: view.export,
    };
    let elements = {
        let mut ctx = ui.build();
        view_elements(&mut ctx, &layout, &state, full)
    };
    ui.present(grana_ui::place(full, elements));
    frame
}

fn view_elements<'a>(
    ctx: &mut BuildContext<'_, Message>,
    layout: &Layout,
    state: &'a View<'a>,
    full: Rect,
) -> Vec<Element<'a, Message>> {
    let mut elements = stage::view(ctx, layout, state, full);
    if elements.is_empty() {
        elements.push(backdrop(ctx, full));
    }
    match (state.workspace.task, state.workspace.compose_tab) {
        (Task::View, _) if state.workspace.plate_open => {
            elements.push(crate::plate_panel::stage(ctx, state, layout.scene));
        }
        (Task::Compose, ComposeTab::Figure) => {
            elements.push(crate::figure_panel::stage(ctx, state, layout.scene));
        }
        (Task::Batch, _) => {
            elements.push(crate::batch_panel::stage(ctx, state, layout.scene));
        }
        _ => {}
    }
    elements.extend(data::view(ctx, layout, state));
    if layout.sidebar_visible {
        elements.push(sidebar::view(ctx, layout, state));
    }
    elements.extend(rail::view(ctx, layout, state));
    if let Some(rect) = layout.transport {
        elements.push(timeline::transport(ctx, rect, state));
    }
    elements.extend(stage::toast(ctx, layout, state));
    if !state.workspace.immersive {
        elements.extend(topbar::view(ctx, state, full));
    }
    elements.extend(crate::panel::remote(ctx, full, state.workspace.remote_open));
    elements.extend(stage::remote_batch(
        ctx,
        full,
        state.workspace.batch_remote_open,
    ));
    elements.extend(stage::calibration(ctx, full, state));
    elements.extend(stage::unmix(ctx, full, state));
    elements.extend(crate::formula::view(ctx, full, state));
    elements.extend(crate::settings_panel::view(ctx, full, state.workspace));
    elements.extend(crate::export_panel::view(ctx, full, state));
    elements.extend(crate::prompt::view(ctx, full, state.workspace));
    elements
}

fn backdrop<'a>(ctx: &BuildContext<'_, Message>, full: Rect) -> Element<'a, Message> {
    let color = ctx.theme().palette.surface_dim();
    grana_ui::canvas(Length::Fill, full.height())
        .view_static(move |painter, info| {
            painter.rect(info.rect, Corners::ZERO, color);
        })
        .named("backdrop")
        .at(full)
        .blocks_pointer()
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub sidebar: Rect,
    pub scene: Rect,
    pub rail: Rect,
    pub transport: Option<Rect>,
    pub data: Option<Rect>,
    pub data_handle: Option<Rect>,
    pub sidebar_visible: bool,
}

impl Layout {
    fn new(
        ctx: &mut BuildContext<'_, Message>,
        workspace: &Workspace,
        frames: usize,
        full: Rect,
    ) -> Self {
        let sidebar_open = !workspace.sidebar_hidden && !workspace.immersive;
        let sidebar_t = ctx.animate(
            Key::new("sidebar.open").id(),
            if sidebar_open { 1.0 } else { 0.0 },
            Motion::spatial_default(),
        );
        let sidebar_visible = sidebar_t > 0.005;
        let sidebar_slide = (1.0 - sidebar_t) * (SIDEBAR_WIDTH + MARGIN);
        let sidebar = Rect::from_min_max(
            Vec2::new(full.min.x + MARGIN - sidebar_slide, full.min.y + TOP_AREA),
            Vec2::new(
                full.min.x + MARGIN + SIDEBAR_WIDTH - sidebar_slide,
                full.max.y - MARGIN,
            ),
        );
        let column_left = if sidebar_open { SIDEBAR_SPACE } else { 0.0 };
        let top = if workspace.immersive { 0.0 } else { TOP_AREA };
        let column = Rect::from_min_max(Vec2::new(column_left, full.min.y + top), full.max);
        let mut data = None;
        let mut data_handle = None;
        let mut scene_bottom = column.max.y;
        if workspace.task == Task::Analyze && !workspace.immersive {
            if workspace.data_open {
                let height = workspace
                    .data_height
                    .clamp(DATA_MINIMUM, data_limit(full.size()));
                let rect =
                    Rect::from_min_max(Vec2::new(column.min.x, column.max.y - height), column.max);
                scene_bottom = rect.min.y;
                data = Some(rect);
            } else {
                let rect = Rect::from_min_max(
                    Vec2::new(column.min.x, column.max.y - DATA_HANDLE),
                    column.max,
                );
                scene_bottom = rect.min.y;
                data_handle = Some(rect);
            }
        }
        let viewport = workspace.viewport_active();
        let transport = (frames > 1 && viewport && !workspace.immersive).then(|| {
            let inset = if sidebar_open { 0.0 } else { MARGIN };
            let bottom = scene_bottom - MARGIN;
            Rect::from_min_max(
                Vec2::new(column.min.x + inset, bottom - TRANSPORT_HEIGHT),
                Vec2::new(column.max.x - MARGIN, bottom),
            )
        });
        let scene = Rect::from_min_max(
            column.min,
            Vec2::new(
                column.max.x,
                transport.map_or(scene_bottom, |rect| rect.min.y),
            ),
        );
        let rail = Rect::from_min_size(
            Vec2::new(
                scene.max.x - MARGIN - VIEW_RAIL_WIDTH,
                scene.min.y.max(MARGIN),
            ),
            Vec2::new(VIEW_RAIL_WIDTH, view_rail_height(viewport)),
        );
        Self {
            sidebar,
            scene,
            rail,
            transport,
            data,
            data_handle,
            sidebar_visible,
        }
    }
}
