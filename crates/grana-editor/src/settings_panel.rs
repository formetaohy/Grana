use glam::Vec2;
use grana_ui::{BuildContext, Edges, Element, Key, Layer, Length, Rect};

use crate::message::Message;
use crate::state::{SettingsTab, Workspace};

mod about;
mod general;
mod plugins;
mod remote;
mod row;
mod update;

const WIDTH: f32 = 920.0;
const HEIGHT: f32 = 560.0;
const GUTTER: f32 = 24.0;
const PADDING: f32 = 32.0;
const HEADER_GAP: f32 = 24.0;
const CLOSE: f32 = 40.0;
const RAIL_WIDTH: f32 = 220.0;
const RAIL_ITEM_GAP: f32 = 4.0;
const PANE_GAP: f32 = 28.0;
const PANE_TAIL: f32 = 8.0;
const SECTION_GAP: f32 = 24.0;

pub(crate) const WINDOW_SIZE: Vec2 = Vec2::new(WIDTH + 2.0 * GUTTER, HEIGHT + 2.0 * GUTTER);

pub fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    full: Rect,
    workspace: &Workspace,
) -> Vec<Element<'a, Message>> {
    let open = workspace.settings.open;
    let size = Vec2::new(
        WIDTH.min((full.width() - 2.0 * GUTTER).max(1.0)),
        HEIGHT.min((full.height() - 2.0 * GUTTER).max(1.0)),
    );
    let Some(sheet) = grana_ui::dialog::sheet(ctx, full, Key::new("settings.dialog"), open, size)
    else {
        return Vec::new();
    };
    let scrim = grana_ui::dialog::scrim(
        ctx,
        full,
        "settings.scrim",
        open,
        Layer::Popup,
        Some(Message::SetSettings(None)),
    );
    let header = grana_ui::dialog::title_header(
        ctx.theme(),
        grana_i18n::settings::title(ctx.language()),
        None,
        "settings.close",
        grana_i18n::settings::close(ctx.language()),
        CLOSE,
        open.then_some(Message::SetSettings(None)),
    );
    let body = grana_ui::row()
        .width(Length::Fill)
        .height(Length::Fill)
        .gap(PANE_GAP)
        .children([
            navigation(ctx, workspace, open),
            content(ctx, workspace, open),
        ]);
    let dialog = grana_ui::dialog::panel(
        sheet.rect,
        "settings.sheet",
        sheet.surface,
        Edges::all(PADDING),
        HEADER_GAP,
        [header, body],
    );
    vec![scrim, dialog]
}

fn navigation<'a>(
    ctx: &BuildContext<'_, Message>,
    workspace: &Workspace,
    open: bool,
) -> Element<'a, Message> {
    let items = SettingsTab::ALL
        .into_iter()
        .enumerate()
        .map(|(index, tab)| {
            grana_ui::dialog::nav_item(
                ctx.theme(),
                Key::index("settings.tab", index),
                tab.symbol(),
                tab.name(ctx.language()),
                tab == workspace.settings.tab,
                open.then_some(Message::SetSettings(Some(tab))),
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
    workspace: &Workspace,
    open: bool,
) -> Element<'a, Message> {
    let sections = match workspace.settings.tab {
        SettingsTab::General => general::view(ctx, workspace, open),
        SettingsTab::Remote => remote::view(ctx, workspace, open),
        SettingsTab::Plugins => plugins::view(ctx, workspace, open),
        SettingsTab::Update => update::view(ctx, workspace, open),
        SettingsTab::About => about::view(ctx, workspace, open),
    };
    let scroll = match workspace.settings.tab {
        SettingsTab::General => "settings.scroll.general",
        SettingsTab::Remote => "settings.scroll.remote",
        SettingsTab::Plugins => "settings.scroll.plugins",
        SettingsTab::Update => "settings.scroll.update",
        SettingsTab::About => "settings.scroll.about",
    };
    grana_ui::dialog::scroll_pane(Key::new(scroll), PANE_TAIL, SECTION_GAP, sections)
}

pub(super) fn bytes(value: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = value as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
