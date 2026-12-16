use crate::Message;
use glam::Vec2;
use grana_ui::{
    Align, BuildContext, Edges, Element, Icon, Key, Layer, Length, Level, Rect, Role, TextStyle,
};

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    stage: Rect,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let width = (stage.width() - 32.0).clamp(260.0, 540.0);
    let height = 128.0;
    let Some(sheet) = crate::dialog::sheet(
        ctx,
        stage,
        Key::new("remote.dialog"),
        open,
        Vec2::new(width, height),
    ) else {
        return Vec::new();
    };
    let backdrop = crate::dialog::scrim(
        ctx,
        stage,
        "remote.scrim",
        open,
        Layer::Popup,
        Some(Message::CancelRemote),
    );
    let head = grana_ui::row()
        .width(Length::Fill)
        .align(Align::Center)
        .children([
            crate::view::card_title(
                ctx,
                Icon::Globe,
                grana_i18n::annotation::open_remote(language),
                None,
            )
            .width(Length::Fill),
            crate::view::icon_button(
                ctx,
                "remote.close",
                Icon::Close,
                28.0,
                Role::SurfaceHigh,
                grana_i18n::common::cancel(language),
                Message::CancelRemote,
            ),
        ]);
    let field = grana_ui::widget::text_field(
        "",
        TextStyle::new(theme.font(Level::Body), palette.on_surface()),
        (sheet.rect.width() - 32.0).max(160.0),
        false,
    )
    .named("remote.url")
    .editing(open)
    .on_submit(|text: &str| Message::OpenRemote(text.to_string()))
    .on_cancel(|| Message::CancelRemote);
    let sheet_element = grana_ui::column()
        .padding(Edges::all(16.0))
        .gap(10.0)
        .background(sheet.surface)
        .clipped()
        .children([head, field])
        .at(sheet.rect)
        .layer(Layer::Popup)
        .blocks_pointer()
        .modal();
    vec![backdrop, sheet_element]
}
