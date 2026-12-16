use crate::Message;
use grana_session::{Kind, SessionView};
use grana_ui::{
    Align, BuildContext, Corners, Edges, Element, Fill, Icon, IconStyle, Length, Level, Role,
    State, TextStyle,
};
struct Status {
    text: String,
    detail: Option<String>,
    busy: bool,
    error: bool,
}

pub(super) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    session: &SessionView<'_>,
) -> Option<Element<'a, Message>> {
    status(session, ctx.language()).map(|status| status_banner(ctx, &status))
}
fn status_banner<'a>(ctx: &mut BuildContext<'_, Message>, status: &Status) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let (bg, fg) = if status.error {
        (palette.error_container(), palette.on_error_container())
    } else {
        (palette.surface_container(), palette.on_surface())
    };
    let mut row = Vec::new();
    if status.busy {
        row.push(crate::view::loading(ctx));
    } else if status.error {
        row.push(grana_ui::widget::icon(
            Icon::Warning,
            16.0,
            fg,
            IconStyle::REGULAR,
        ));
    }
    row.push(
        grana_ui::text(
            status.text.clone(),
            TextStyle::new(theme.font(Level::Label), fg).truncating(),
        )
        .width(Length::Fill),
    );
    if let Some(detail) = &status.detail {
        row.push(grana_ui::text(
            detail.clone(),
            TextStyle::new(theme.font(Level::Monospace), fg.with_alpha(0.8)),
        ));
    }
    let mut surface = theme.surface(Role::Card, State::Rest);
    surface.fill = Fill::Solid(bg);
    surface.corners = Corners::all(theme.metrics.corner_md());
    grana_ui::row()
        .width(Length::Fill)
        .padding(Edges::symmetric(14.0, 10.0))
        .gap(8.0)
        .align(Align::Center)
        .background(surface)
        .children(row)
}

fn status(view: &SessionView<'_>, language: grana_i18n::Language) -> Option<Status> {
    if let Some((label, done, total)) = view.io.document.as_ref() {
        return Some(Status {
            text: label.text(language),
            detail: (*total > 0)
                .then(|| grana_i18n::shell::steps_complete(language, *done, *total)),
            busy: true,
            error: false,
        });
    }
    if let Some(label) = view.io.loading {
        return Some(Status {
            text: grana_i18n::shell::opening(language, label),
            detail: None,
            busy: true,
            error: false,
        });
    }
    if let Some((label, done, total)) = view.io.label.as_ref() {
        return Some(Status {
            text: label.text(language),
            detail: (*total > 0).then(|| grana_i18n::shell::steps_stored(language, *done, *total)),
            busy: true,
            error: false,
        });
    }
    if let Some(failure) = view.io.failure {
        return Some(Status {
            text: failure.to_string(),
            detail: None,
            busy: false,
            error: true,
        });
    }
    if let Some(message) = view.io.message {
        return Some(Status {
            text: message.text(language),
            detail: None,
            busy: false,
            error: message.kind() == Kind::Error,
        });
    }
    None
}
