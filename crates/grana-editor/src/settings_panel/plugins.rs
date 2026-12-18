use grana_session::Command;
use grana_ui::{BuildContext, Element, Icon, Length, Role};

use super::row;
use crate::message::Message;
use crate::state::Workspace;

pub(super) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    _workspace: &Workspace,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let registry = grana_plugin_host::Registry::installed();
    let mut sections = Vec::new();
    let install = row::action(
        ctx,
        Icon::Folder,
        grana_i18n::settings::install_plugin(language),
        None,
        Icon::ChevronRight,
        Message::Command(Command::InstallPlugin),
        open,
    )
    .named("settings.plugin.install");
    sections.push(row::section(ctx, None, vec![install]));
    let mut rows = Vec::new();
    for entry in registry.entries() {
        let name = entry.name().to_string();
        let detail = format!(
            "{} {}",
            grana_i18n::settings::version(language),
            entry.version()
        );
        let remove = ctx
            .button_width(
                grana_i18n::settings::remove_plugin(language),
                Role::Error,
                Length::Fixed(82.0),
            )
            .named(&format!("settings.plugin.remove.{name}"))
            .enabled(open)
            .press(Message::Command(Command::RemovePlugin {
                name: name.clone(),
            }));
        rows.push(
            row::button(ctx, Icon::Cube, &name, Some(&detail), remove, open)
                .named(&format!("settings.plugin.{name}")),
        );
    }
    if rows.is_empty() {
        rows.push(row::value(
            ctx,
            Icon::Cube,
            grana_i18n::settings::no_plugins(language),
            "",
        ));
    }
    sections.push(row::section(
        ctx,
        Some(grana_i18n::settings::installed_plugins(language)),
        rows,
    ));
    let failures = registry.failures();
    if !failures.is_empty() {
        let rows = failures
            .iter()
            .enumerate()
            .map(|(index, failure)| {
                row::value(
                    ctx,
                    Icon::Warning,
                    grana_i18n::settings::plugin_failures(language),
                    failure,
                )
                .named(&format!("settings.plugin.failure.{index}"))
            })
            .collect::<Vec<_>>();
        sections.push(row::section(ctx, None, rows));
    }
    sections
}
