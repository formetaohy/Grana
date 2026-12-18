mod data;
mod object;
mod project;
mod view;

use glam::Vec2;
use grana_session::Command;
use grana_ui::{Align, BuildContext, Edges, Element, Icon, Key, Layer, Length, Rect, Role};

use crate::message::Message;
use crate::state::{ExportTab, View, Workspace};

const WIDTH: f32 = 900.0;
const HEIGHT: f32 = 560.0;
const GUTTER: f32 = 24.0;
const PADDING: f32 = 28.0;
const HEADER_GAP: f32 = 18.0;
const CLOSE: f32 = 40.0;
const RAIL_WIDTH: f32 = 172.0;
const RAIL_ITEM_GAP: f32 = 4.0;
const PANE_GAP: f32 = 24.0;
const PANE_TAIL: f32 = 8.0;
const SECTION_GAP: f32 = 14.0;
const LABEL_WIDTH: f32 = 84.0;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    full: Rect,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let open = state.workspace.export_panel.open;
    let size = Vec2::new(
        WIDTH.min((full.width() - 2.0 * GUTTER).max(1.0)),
        HEIGHT.min((full.height() - 2.0 * GUTTER).max(1.0)),
    );
    let Some(sheet) = grana_ui::dialog::sheet(ctx, full, Key::new("export.dialog"), open, size)
    else {
        return Vec::new();
    };
    let scrim = grana_ui::dialog::scrim(
        ctx,
        full,
        "export.scrim",
        open,
        Layer::Popup,
        Some(Message::SetExportPanel(None)),
    );
    let header = grana_ui::dialog::title_header(
        ctx.theme(),
        grana_i18n::export::title(ctx.language()),
        None,
        "export.close",
        grana_i18n::export::close(ctx.language()),
        CLOSE,
        open.then_some(Message::SetExportPanel(None)),
    );
    let navigation = navigation(ctx, state.workspace, open);
    let content = content(ctx, state, open);
    let body = grana_ui::row()
        .width(Length::Fill)
        .height(Length::Fill)
        .gap(PANE_GAP)
        .children([navigation, content]);
    let mut rows = vec![header, body];
    if let Some(status) = status(ctx, state, open) {
        rows.push(status);
    }
    let dialog = grana_ui::dialog::panel(
        sheet.rect,
        "export.sheet",
        sheet.surface,
        Edges::all(PADDING),
        HEADER_GAP,
        rows,
    );
    vec![scrim, dialog]
}

fn navigation<'a>(
    ctx: &BuildContext<'_, Message>,
    workspace: &Workspace,
    open: bool,
) -> Element<'a, Message> {
    let items = ExportTab::ALL
        .into_iter()
        .enumerate()
        .map(|(index, tab)| {
            grana_ui::dialog::nav_item(
                ctx.theme(),
                Key::index("export.tab", index),
                tab.symbol(),
                tab.name(ctx.language()),
                tab == workspace.export_panel.tab,
                open.then_some(Message::SetExportPanel(Some(tab))),
            )
        })
        .collect::<Vec<_>>();
    grana_ui::column()
        .width(Length::Fixed(RAIL_WIDTH))
        .height(Length::Fill)
        .gap(RAIL_ITEM_GAP)
        .children(items)
}

fn content<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    open: bool,
) -> Element<'a, Message> {
    match state.workspace.export_panel.tab {
        ExportTab::View => pane("export.scroll.view", None, view::sections(ctx, state, open)),
        ExportTab::Objects => object::view(ctx, state, open),
        ExportTab::Data => pane("export.scroll.data", None, data::sections(ctx, state, open)),
        ExportTab::Project => pane(
            "export.scroll.project",
            None,
            project::sections(ctx, state, open),
        ),
    }
}

fn status<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    open: bool,
) -> Option<Element<'a, Message>> {
    let language = ctx.language();
    let (fraction, text, cancel) = if let Some((frame, total)) = state.io.exporting {
        (
            frame as f32 / total.max(1) as f32,
            grana_i18n::export::exporting_frames(language, frame, total),
            true,
        )
    } else if let Some(mesh) = state.io.mesh {
        let fraction = if mesh.total > 0 {
            mesh.done as f32 / mesh.total as f32
        } else {
            0.0
        };
        (
            fraction,
            grana_i18n::task::Label::Meshes.text(language),
            false,
        )
    } else if let Some((label, done, total)) = state.io.label.as_ref() {
        let fraction = if *total > 0 {
            *done as f32 / *total as f32
        } else {
            0.0
        };
        let text = if *total > 0 {
            format!("{} · {done}/{total}", label.text(language))
        } else {
            label.text(language)
        };
        (fraction, text, false)
    } else {
        return None;
    };
    let mut children = vec![
        ctx.progress(fraction, 220.0),
        ctx.caption(&text).width(Length::Fill),
    ];
    if cancel {
        let button = ctx
            .button_enabled(
                grana_i18n::common::cancel(language),
                Role::SurfaceHigh,
                Length::Fixed(84.0),
                open,
            )
            .named("export.cancel");
        children.push(if open {
            button.press(Message::Command(Command::CancelExport))
        } else {
            button
        });
    }
    Some(
        grana_ui::row()
            .named("export.status")
            .width(Length::Fill)
            .gap(12.0)
            .align(Align::Center)
            .children(children),
    )
}

pub(super) fn pane<'a>(
    key: &str,
    lead: Option<Element<'a, Message>>,
    sections: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let scroll = grana_ui::dialog::scroll_pane(Key::new(key), PANE_TAIL, SECTION_GAP, sections);
    match lead {
        Some(lead) => grana_ui::column()
            .width(Length::Fill)
            .height(Length::Fill)
            .gap(12.0)
            .children([lead, scroll]),
        None => scroll,
    }
}

pub(super) fn card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    symbol: Icon,
    title: &str,
    detail: Option<&str>,
    children: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut rows = vec![
        ctx.card_title(symbol, title, detail)
            .named(&format!("{key}.title")),
    ];
    rows.extend(children);
    ctx.card(Role::Card, Edges::all(16.0), 12.0, rows)
        .named(key)
}

pub(super) fn form_row<'a>(
    ctx: &BuildContext<'_, Message>,
    label: &str,
    content: Element<'a, Message>,
) -> Element<'a, Message> {
    ctx.form_row(LABEL_WIDTH, label, content)
}

pub(super) fn combo<'a>(
    ctx: &BuildContext<'_, Message>,
    key: &str,
    selected: usize,
    labels: &[String],
    message: impl Fn(usize) -> Message + 'static,
) -> Element<'a, Message> {
    ctx.combo(
        Key::new(key),
        Length::Fill,
        280.0,
        labels,
        selected,
        message,
    )
}

pub(super) fn action_group<'a>(
    ctx: &BuildContext<'_, Message>,
    key: &str,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    ctx.button_group(actions).named(key).width(Length::Fill)
}

pub(super) fn action<'a>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    label: &str,
    role: Role,
    enabled: bool,
    message: Message,
) -> Element<'a, Message> {
    let button = ctx
        .button_enabled(label, role, Length::Fill, enabled)
        .named(key);
    match enabled {
        true => button.press(message),
        false => button,
    }
}
