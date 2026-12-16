use crate::Message;
use grana_session::{Command, RecoveryView};
use grana_ui::{
    Align, BuildContext, Corners, Edges, Element, Fill, Icon, Length, Level, Role, State, TextStyle,
};
pub(super) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    recovery: &RecoveryView<'_>,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let headline = grana_i18n::shell::unsaved_analysis(language, recovery.name);
    let saved = ago(language, recovery.age);
    let detail = grana_i18n::shell::saved_detail(language, &recovery.detail, &saved);
    let mut surface = theme.surface(Role::Card, State::Rest);
    surface.fill = Fill::Solid(palette.tertiary_container());
    let inner = theme.metrics.corner_xs();
    let gap = theme.metrics.group_gap();
    grana_ui::column()
        .padding(Edges::all(12.0))
        .gap(8.0)
        .background(surface)
        .children([
            grana_ui::row()
                .width(Length::Fill)
                .align(Align::Center)
                .children([
                    grana_ui::text(
                        headline,
                        TextStyle::new(theme.font(Level::Title), palette.on_tertiary_container())
                            .truncating(),
                    )
                    .width(Length::Fill),
                    grana_ui::text(
                        detail,
                        TextStyle::new(
                            theme.font(Level::Caption),
                            palette.on_tertiary_container().with_alpha(0.78),
                        )
                        .truncating(),
                    ),
                ]),
            grana_ui::row().gap(gap).children([
                grana_ui::widget::action_button(
                    &theme,
                    Icon::Undo,
                    grana_i18n::shell::recover(language),
                    Role::Filled,
                )
                .shaped(Corners::split_leading(inner))
                .width(Length::Fill)
                .named("shell.recover")
                .press(Message::Command(Command::RecoverAnalysis)),
                grana_ui::widget::action_button(
                    &theme,
                    Icon::Trash,
                    grana_i18n::shell::discard(language),
                    Role::SurfaceHigh,
                )
                .shaped(Corners::split_trailing(inner))
                .width(Length::Fill)
                .named("shell.discard")
                .press(Message::Command(Command::DiscardAnalysis)),
            ]),
        ])
}

fn ago(language: grana_i18n::Language, seconds: u64) -> String {
    match seconds {
        0..=59 => grana_i18n::shell::moments_ago(language).to_string(),
        60..=119 => grana_i18n::shell::minute_ago(language).to_string(),
        120..=3599 => grana_i18n::shell::minutes_ago(language, seconds / 60),
        3600..=7199 => grana_i18n::shell::hour_ago(language).to_string(),
        7200..=86399 => grana_i18n::shell::hours_ago(language, seconds / 3600),
        86400..=172799 => grana_i18n::shell::day_ago(language).to_string(),
        _ => grana_i18n::shell::days_ago(language, seconds / 86400),
    }
}
