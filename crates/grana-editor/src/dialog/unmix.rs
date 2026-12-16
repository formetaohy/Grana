use crate::Message;
use crate::View;
use glam::Vec2;
use grana_ui::{
    Align, BuildContext, Color, Corners, Edges, Element, Icon, Key, Layer, Length, Level, Rect,
    Role, TextStyle,
};

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    stage: Rect,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    const NAME_WIDTH: f32 = 140.0;
    const COEFFICIENT_WIDTH: f32 = 52.0;
    const REMOVE_WIDTH: f32 = 30.0;
    const CELL_GAP: f32 = 6.0;
    const ROW_GAP: f32 = 8.0;
    let sheet = state.workspace.unmix.as_ref();
    let open = state.workspace.navigation.dialog == crate::Dialog::Unmix;
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let authoring = state.access.author();
    let base = state.scene.base_channels();
    let matrix =
        NAME_WIDTH + REMOVE_WIDTH + base as f32 * COEFFICIENT_WIDTH + (base + 1) as f32 * CELL_GAP;
    let width = (matrix + 40.0).clamp(360.0, (stage.width() - 64.0).max(360.0));
    let rows_count = sheet.map_or(2, |sheet| sheet.dyes.len());
    let content = rows_count as f32 * theme.metrics.control_height()
        + rows_count.saturating_sub(1) as f32 * ROW_GAP;
    let listed = content.min(232.0);
    let height = 40.0 + 22.0 + 22.0 + listed + 44.0 + 92.0;
    let Some(frame) = crate::dialog::sheet(
        ctx,
        stage,
        Key::new("unmix.dialog"),
        open,
        Vec2::new(width, height),
    ) else {
        return Vec::new();
    };
    let Some(sheet) = sheet else {
        return Vec::new();
    };
    let rect = frame.rect;
    let backdrop = crate::dialog::scrim(
        ctx,
        stage,
        "unmix.scrim",
        open,
        Layer::Popup,
        Some(Message::CancelUnmix),
    );
    let head = grana_ui::row()
        .width(Length::Fill)
        .align(Align::Center)
        .children([
            crate::view::card_title(
                ctx,
                Icon::Channel,
                grana_i18n::inspector::unmix_channels(language),
                None,
            )
            .width(Length::Fill),
            crate::view::icon_button(
                ctx,
                "unmix.close",
                Icon::Close,
                28.0,
                Role::SurfaceHigh,
                grana_i18n::common::close(language),
                Message::CancelUnmix,
            ),
        ]);
    let font = theme.font(Level::Caption);
    let mut headings = Vec::with_capacity(base + 2);
    headings.push(
        grana_ui::canvas(Length::Fixed(NAME_WIDTH), 16.0).view_static(move |painter, info| {
            painter.text_in(
                info.rect,
                grana_i18n::inspector::dye(language),
                TextStyle::new(font, palette.on_surface_variant()),
                Align::Center,
            );
        }),
    );
    for channel in 0..base {
        let info = &state.scene.dataset.channels()[channel];
        let tint = Color::from_rgb_f32(info.tint());
        let dot = grana_ui::canvas(Length::Fixed(COEFFICIENT_WIDTH), 16.0)
            .view(tint, move |_, painter, info| {
                let rect = Rect::from_center_size(info.rect.center(), Vec2::splat(8.0));
                painter.rect(rect, Corners::capsule(), tint);
            })
            .key(Key::index("unmix.head", channel))
            .tooltip(info.name());
        headings.push(dot);
    }
    headings.push(grana_ui::canvas(Length::Fixed(REMOVE_WIDTH), 16.0).view_static(|_, _| {}));
    let header = grana_ui::row()
        .gap(CELL_GAP)
        .align(Align::Center)
        .children(headings);
    let mut rows = Vec::with_capacity(sheet.dyes.len());
    let mut valid = (2..=base).contains(&sheet.dyes.len());
    for (dye, row) in sheet.dyes.iter().enumerate() {
        let mut cells = Vec::with_capacity(base + 2);
        let name_valid = sheet.valid_name(dye);
        valid &= name_valid;
        let name = grana_ui::widget::text_field(
            &row.name,
            TextStyle::new(theme.font(Level::Body), palette.on_surface()),
            NAME_WIDTH,
            false,
        )
        .key(Key::index("unmix.dye", dye))
        .select_all()
        .enabled(authoring)
        .error(!name_valid)
        .on_commit(move |text: &str| Message::SetUnmixDyeName {
            dye,
            text: text.to_string(),
        });
        cells.push(name);
        for (channel, text) in row.fields.iter().enumerate() {
            let parsed = crate::state::UnmixSheet::coefficient(text);
            valid &= parsed.is_some();
            let field = grana_ui::widget::text_field(
                text,
                TextStyle::new(theme.font(Level::Monospace), palette.on_surface()),
                COEFFICIENT_WIDTH,
                false,
            )
            .key(Key::new(format!("unmix.weight.{dye}.{channel}")))
            .select_all()
            .enabled(authoring)
            .error(parsed.is_none())
            .on_commit(move |text: &str| Message::SetUnmixCoefficient {
                dye,
                channel,
                text: text.to_string(),
            });
            cells.push(field);
        }
        let remove = crate::view::icon_button(
            ctx,
            &format!("unmix.remove.{dye}"),
            Icon::Trash,
            28.0,
            Role::SurfaceHigh,
            grana_i18n::inspector::remove_dye(language),
            Message::RemoveUnmixDye(dye),
        )
        .enabled(authoring && sheet.dyes.len() > 2);
        cells.push(remove);
        rows.push(
            grana_ui::row()
                .gap(CELL_GAP)
                .align(Align::Center)
                .children(cells),
        );
    }
    let body = grana_ui::column()
        .gap(ROW_GAP)
        .children(rows)
        .key(Key::new("unmix.rows"))
        .scroll(grana_ui::Axis::Column, Length::Fixed(listed), Some(content))
        .clipped();
    let matrix = grana_ui::row()
        .height(Length::Fixed(listed + ROW_GAP + 26.0))
        .scroll(grana_ui::Axis::Row, Length::Fill, Some(matrix))
        .clipped()
        .named("unmix.matrix")
        .children([grana_ui::column()
            .width(Length::Fixed(matrix))
            .gap(ROW_GAP)
            .children([header, body])]);
    let footer = grana_ui::row()
        .gap(CELL_GAP)
        .align(Align::Center)
        .children([
            crate::view::button_with(
                ctx,
                grana_i18n::inspector::add_dye(language),
                Role::SurfaceHigh,
                Length::Fixed(110.0),
            )
            .named("unmix.add")
            .press(Message::AddUnmixDye)
            .enabled(authoring && sheet.dyes.len() < base),
            crate::view::button_with(
                ctx,
                grana_i18n::common::cancel(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("unmix.dismiss")
            .press(Message::CancelUnmix),
            crate::view::button_with(
                ctx,
                grana_i18n::common::apply(language),
                Role::Filled,
                Length::Fill,
            )
            .named("unmix.apply")
            .press(Message::ApplyUnmix)
            .enabled(valid && authoring),
        ]);
    let detail = state.scene.dataset.name().to_string();
    let sheet_element = grana_ui::column()
        .padding(Edges::all(20.0))
        .gap(12.0)
        .background(frame.surface)
        .clipped()
        .children([head, crate::view::caption(ctx, &detail), matrix, footer])
        .at(rect)
        .layer(Layer::Popup)
        .blocks_pointer()
        .modal();
    vec![backdrop, sheet_element]
}
