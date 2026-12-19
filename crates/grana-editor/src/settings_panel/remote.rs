use grana_ui::{BuildContext, Element, Length, Level, TextStyle};

use super::row;
use crate::message::Message;
use crate::state::{RemoteField, Workspace};

pub(super) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    workspace: &Workspace,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let theme = *ctx.theme();
    let palette = theme.palette;
    let mut rows = Vec::new();
    for field in RemoteField::ALL {
        let value = field.value(&workspace.settings.remote).to_string();
        let input = grana_ui::widget::text_field(
            &value,
            TextStyle::new(theme.font(Level::Body), palette.on_surface()),
            240.0,
            false,
        )
        .key(grana_ui::Key::new(format!("settings.remote.{field:?}")))
        .select_all()
        .enabled(open)
        .on_commit(move |text: &str| Message::SetRemoteField {
            field,
            value: text.to_string(),
        });
        rows.push(
            row::control(ctx, field.symbol(), field.name(language), input, open)
                .named(&format!("settings.remote.{field:?}.row")),
        );
    }
    vec![
        grana_ui::text(
            grana_i18n::settings::remote_hint(language),
            TextStyle::new(theme.font(Level::Caption), palette.on_surface_variant()).wrapping(),
        )
        .width(Length::Fill),
        row::section(
            ctx,
            Some(grana_i18n::settings::remote_account(language)),
            rows,
        ),
    ]
}
