use crate::{Message, SettingsTab, Workspace};
use grana_ui::{BuildContext, Element, Rect};

mod about;
mod general;
mod row;
mod update;

use crate::dialog::pages::{Pages, Tab};

pub fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    full: Rect,
    workspace: &Workspace,
) -> Vec<Element<'a, Message>> {
    let open = workspace.navigation.dialog == crate::Dialog::Settings;
    let selected = workspace.settings.tab;
    let language = ctx.language();
    Pages {
        key: "settings",
        title: grana_i18n::settings::title(language),
        close: grana_i18n::settings::close(language),
        open,
        tabs: SettingsTab::ALL.map(|tab| Tab {
            symbol: tab.symbol(),
            name: tab.name(language),
            selected: tab == selected,
            action: Message::SetSettings(tab),
        }),
    }
    .view(ctx, full, |ctx| match selected {
        SettingsTab::General => general::view(ctx, workspace, open),
        SettingsTab::Update => update::view(ctx, workspace, open),
        SettingsTab::About => about::view(ctx, workspace, open),
    })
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
