use glam::Vec2;
use grana_session::{Command, SessionView};
use grana_ui::{BuildContext, Element, Rect};
use layout::Layout;
pub(crate) use layout::{MARGIN, SIDEBAR_PAD, SIDEBAR_WIDTH, TOOLBAR_HEIGHT};

mod dock;
mod layout;
mod rail;
mod sidebar;

use crate::message::Message;
use crate::panes::Panes;
use crate::state::{View, Workspace};

mod header;
mod stage;
mod timeline;
mod update;

use update::apply;

pub(crate) const FORM_LABEL: f32 = 70.0;
pub(crate) const STAGE_INSET: f32 = 14.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Statistics,
    Tracks,
    Colocalization,
    Relations,
    Annotations,
    Plate,
    Batch,
    Animation,
}

impl Panel {
    pub const ALL: [Panel; 8] = [
        Panel::Statistics,
        Panel::Tracks,
        Panel::Colocalization,
        Panel::Relations,
        Panel::Annotations,
        Panel::Plate,
        Panel::Batch,
        Panel::Animation,
    ];

    fn available(self, view: &SessionView<'_>) -> bool {
        let Some(scene) = view.scene else {
            return false;
        };
        match self {
            Self::Plate => view.plate.is_some(),
            Self::Batch => view.access.author(),
            Self::Tracks => {
                scene.frame_count() > 1 && scene.objects.iter().any(|set| set.kind().trackable())
            }
            Self::Colocalization => scene.coloc.pair().is_some(),
            Self::Relations => scene.objects.iter().any(|set| !set.relations().is_empty()),
            Self::Statistics | Self::Annotations | Self::Animation => true,
        }
    }

    pub fn name(self, language: grana_i18n::Language) -> &'static str {
        match self {
            Self::Statistics => grana_i18n::panel::statistics(language),
            Self::Tracks => grana_i18n::panel::tracks(language),
            Self::Colocalization => grana_i18n::panel::colocalization(language),
            Self::Relations => grana_i18n::panel::relations(language),
            Self::Annotations => grana_i18n::panel::annotations(language),
            Self::Plate => grana_i18n::panel::plate(language),
            Self::Batch => grana_i18n::panel::batch(language),
            Self::Animation => grana_i18n::panel::animation(language),
        }
    }
}

#[derive(Default)]
pub struct Frame {
    pub commands: Vec<Command>,
    pub window: Vec<crate::chrome::WindowAction>,
    pub prompt: Option<crate::prompt::Choice>,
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
            elements.extend(dialogs(&mut ctx, full, workspace, view));
            elements
        };
        ui.present(grana_ui::place(full, elements));
        return frame;
    };
    let panels = Panel::ALL
        .into_iter()
        .filter(|panel| panel.available(view))
        .collect::<Vec<_>>();
    workspace.navigation.reconcile(&panels);
    workspace.prepare(view, ui.size());
    let layout = Layout::new(
        workspace.navigation,
        full.size(),
        scene.frame_count() > 1,
        workspace.chrome.controls,
    );
    panes.layout(layout.safe, scene);
    let focused = panes.focused_pane();
    let state = View {
        access: view.access,
        revision: view.revision,
        scene,
        measure: view.measure,
        measuring: view.measuring,
        timeline: view.timeline,
        jobs: view.jobs,
        localizations: view.localizations,
        io: &view.io,
        batch: view.batch.as_ref(),
        history: view.history,
        series: &view.series,
        plate: view.plate,
        labels: view.labels,
        views: view.views,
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
        let mut elements = view_elements(&mut ctx, &layout, &state, full, panels);
        if workspace.navigation.dialog == crate::Dialog::None
            && workspace.prompt.is_none()
            && view.stitch.is_none()
        {
            elements.extend(stage::toast(&mut ctx, &layout, &state));
        }
        elements.extend(dialogs(&mut ctx, full, workspace, view));
        elements
    };
    ui.present(grana_ui::place(full, elements));
    frame
}

fn view_elements<'a>(
    ctx: &mut BuildContext<'_, Message>,
    layout: &Layout,
    state: &'a View<'a>,
    full: Rect,
    panels: Vec<Panel>,
) -> Vec<Element<'a, Message>> {
    let mut elements = crate::chrome::view(ctx, full, state.workspace.chrome);
    elements.extend(stage::view(ctx, layout, state, full));
    elements.extend(header::view(ctx, layout, state));
    elements.push(rail::view(ctx, layout.rail, state));
    if let (Some(rect), Some(inspector)) = (layout.inspector, state.workspace.navigation.inspector)
    {
        elements.push(sidebar::view(ctx, rect, inspector, state));
    }
    if let Some(rect) = layout.transport {
        elements.push(timeline::transport(ctx, rect, state));
    }
    if let Some(rect) = layout.dock {
        elements.push(dock::view(ctx, rect, state, panels));
    }
    elements.extend(crate::dialog::calibration::view(ctx, full, state));
    elements.extend(crate::dialog::unmix::view(ctx, full, state));
    elements.extend(crate::export_panel::view(ctx, full, state));
    elements
}

fn dialogs<'a>(
    ctx: &mut BuildContext<'_, Message>,
    full: Rect,
    workspace: &'a Workspace,
    view: &SessionView<'_>,
) -> Vec<Element<'a, Message>> {
    let mut elements = crate::dialog::remote::view(
        ctx,
        full,
        workspace.navigation.dialog == crate::Dialog::Remote,
    );
    elements.extend(crate::settings_panel::view(ctx, full, workspace));
    if let Some(stitch) = &view.stitch {
        elements.extend(crate::dialog::stitch::view(ctx, full, stitch));
    }
    elements.extend(crate::prompt::view(ctx, full, workspace));
    elements
}
