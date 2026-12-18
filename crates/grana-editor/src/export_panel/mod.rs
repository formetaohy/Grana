mod data;
mod object;
mod project;
mod view;

use glam::Vec2;
use grana_session::Command;
use grana_ui::{
    Align, Axis, BuildContext, Corners, Cursor, Edges, Element, Fill, Icon, IconStyle, Key, Layer,
    Length, Level, Rect, Role, State, Surface, TextStyle,
};

use crate::message::Message;
use crate::state::{ExportTab, View, Workspace};

const WIDTH: f32 = 900.0;
const HEIGHT: f32 = 560.0;
const GUTTER: f32 = 24.0;
const PADDING: f32 = 28.0;
const HEADER_GAP: f32 = 18.0;
const CLOSE: f32 = 40.0;
const RAIL_WIDTH: f32 = 172.0;
const RAIL_ITEM: f32 = 46.0;
const RAIL_INSET: f32 = 14.0;
const RAIL_GAP: f32 = 10.0;
const RAIL_ICON: f32 = 20.0;
const RAIL_ITEM_GAP: f32 = 4.0;
const PANE_GAP: f32 = 24.0;
const PANE_TAIL: f32 = 8.0;
const SECTION_GAP: f32 = 14.0;
const SHEET_RADIUS: f32 = 28.0;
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
    let Some(sheet) = crate::dialog::sheet(ctx, full, Key::new("export.dialog"), open, size) else {
        return Vec::new();
    };
    let theme = *ctx.theme();
    let scrim = crate::dialog::scrim(
        ctx,
        full,
        "export.scrim",
        open,
        Layer::Popup,
        Some(Message::SetExportPanel(None)),
    );
    let header = header(ctx, open);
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
    let mut surface = theme.surface(Role::Dialog, State::Rest);
    surface.fill = Fill::Solid(theme.palette.surface_container_low());
    surface.corners = Corners::all(SHEET_RADIUS);
    let dialog = grana_ui::column()
        .at(sheet.rect)
        .named("export.sheet")
        .background(surface)
        .padding(Edges::all(PADDING))
        .gap(HEADER_GAP)
        .clipped()
        .layer(Layer::Popup)
        .blocks_pointer()
        .modal()
        .children(rows);
    vec![scrim, dialog]
}

fn header<'a>(ctx: &mut BuildContext<'_, Message>, open: bool) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let title = ctx
        .text(
            grana_i18n::export::title(ctx.language()),
            TextStyle::new(theme.font(Level::Display), theme.palette.on_surface()),
        )
        .width(Length::Fill);
    let close = ctx
        .icon_button(
            Icon::Close,
            CLOSE,
            Role::SurfaceHigh,
            grana_i18n::export::close(ctx.language()),
        )
        .named("export.close");
    let close = if open {
        close.press(Message::SetExportPanel(None))
    } else {
        close
    };
    grana_ui::row()
        .width(Length::Fill)
        .height(Length::Fixed(CLOSE))
        .align(Align::Center)
        .children([title, close])
}

fn navigation<'a>(
    ctx: &mut BuildContext<'_, Message>,
    workspace: &Workspace,
    open: bool,
) -> Element<'a, Message> {
    let items = ExportTab::ALL
        .into_iter()
        .enumerate()
        .map(|(index, tab)| nav_item(ctx, index, tab, tab == workspace.export_panel.tab, open))
        .collect::<Vec<_>>();
    grana_ui::column()
        .width(Length::Fixed(RAIL_WIDTH))
        .height(Length::Fill)
        .gap(RAIL_ITEM_GAP)
        .children(items)
}

fn nav_item<'a>(
    ctx: &mut BuildContext<'_, Message>,
    index: usize,
    tab: ExportTab,
    selected: bool,
    open: bool,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let corners = Corners::capsule();
    let color = if selected {
        palette.on_secondary_container()
    } else {
        palette.on_surface_variant()
    };
    let base = if selected {
        Surface::fill(palette.secondary_container()).with_corners(corners)
    } else {
        Surface::NONE
    };
    let hover = Surface::fill(if selected {
        palette
            .secondary_container()
            .lerp(palette.on_secondary_container(), 0.08)
    } else {
        palette.surface_container_high()
    })
    .with_corners(corners);
    let item = grana_ui::row()
        .key(Key::index("export.tab", index))
        .width(Length::Fill)
        .height(Length::Fixed(RAIL_ITEM))
        .padding(Edges::symmetric(RAIL_INSET, 0.0))
        .gap(RAIL_GAP)
        .align(Align::Center)
        .background(base)
        .hover_highlight(hover)
        .cursor(Cursor::Pointing)
        .focus_ring(corners)
        .children([
            ctx.icon(
                tab.symbol(),
                RAIL_ICON,
                color,
                if selected {
                    IconStyle::FILLED
                } else {
                    IconStyle::REGULAR
                },
            ),
            ctx.text(
                tab.name(ctx.language()),
                TextStyle::new(theme.font(Level::Title), color),
            ),
        ]);
    if open {
        item.press(Message::SetExportPanel(Some(tab)))
    } else {
        item
    }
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
    let scroll = grana_ui::column()
        .key(Key::new(key))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Edges {
            left: 0.0,
            top: 0.0,
            right: PANE_TAIL,
            bottom: 0.0,
        })
        .clipped()
        .scroll(Axis::Column, Length::Fill, None)
        .children([grana_ui::column()
            .width(Length::Fill)
            .gap(SECTION_GAP)
            .children(sections)]);
    let mut column = grana_ui::column()
        .width(Length::Fill)
        .height(Length::Fill)
        .gap(12.0);
    column = match lead {
        Some(lead) => column.children([lead, scroll]),
        None => column.children([scroll]),
    };
    column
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
    let theme = *ctx.theme();
    grana_ui::widget::combo(
        &theme,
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
    let theme = *ctx.theme();
    grana_ui::widget::button_group(&theme, actions)
        .named(key)
        .width(Length::Fill)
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
