use crate::Message;
use grana_session::Command;
use grana_ui::{Align, BuildContext, Edges, Element, Icon, Key, Layer, Length, Rect, Role};
const STITCH_GAP: f32 = 10.0;
pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    full: Rect,
    stitch: &grana_session::StitchView,
) -> Vec<Element<'a, Message>> {
    let backdrop = super::scrim(ctx, full, "stitch.scrim", true, Layer::Popup, None);
    let mut popups = Vec::new();
    let controls = form(ctx, stitch, &mut popups);
    let panel = grana_ui::column()
        .width(Length::Fixed(460.0))
        .padding(Edges::all(18.0))
        .gap(14.0)
        .background(ctx.theme().surface(Role::Dialog, grana_ui::State::Rest))
        .children([
            crate::view::caption(ctx, &stitch.folder).tooltip(&stitch.folder),
            controls,
        ]);
    let modal = grana_ui::column()
        .at(full)
        .align(Align::Center)
        .justify(Align::Center)
        .layer(Layer::Popup)
        .blocks_pointer()
        .modal()
        .children(std::iter::once(panel).chain(popups));
    vec![backdrop, modal]
}

fn form<'a>(
    ctx: &mut BuildContext<'_, Message>,
    stitch: &grana_session::StitchView,
    popups: &mut Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let language = ctx.language();
    let grid_key = Key::new("shell.stitch.grid");
    let channel_key = Key::new("shell.stitch.channel");
    let detail = if stitch.scanning {
        grana_i18n::shell::scanning_tiles(language).to_string()
    } else if stitch.running {
        grana_i18n::shell::stitching(language, stitch.tiles)
    } else {
        grana_i18n::shell::tile_count(language, stitch.tiles)
    };
    let mut children = vec![crate::view::card_title(
        ctx,
        Icon::Grid,
        grana_i18n::shell::tiles(language),
        Some(&detail),
    )];
    let rows = grids(stitch.tiles);
    if rows.len() > 1 {
        let label = format!("{} × {}", stitch.rows, stitch.columns);
        let button = crate::view::button_with(ctx, &label, Role::SurfaceHigh, Length::Fill)
            .key(grid_key)
            .enabled(!stitch.running)
            .press(Message::Noop);
        children.push(crate::view::form_row(
            ctx,
            grana_i18n::shell::grid(language),
            button,
        ));
        let entries = rows
            .into_iter()
            .map(|(rows, columns)| {
                let label = format!("{rows} × {columns}");
                let checked = rows == stitch.rows && columns == stitch.columns;
                crate::view::menu_row(
                    ctx,
                    &format!("shell.stitch.grid.{rows}.{columns}"),
                    &label,
                    checked,
                    Some(Message::Command(Command::SetStitchGrid { rows, columns })),
                )
            })
            .collect::<Vec<_>>();
        popups.push(crate::view::menu(ctx, grid_key, 140.0, entries));
    }
    if stitch.channels.len() > 1 {
        let label = stitch
            .channels
            .get(stitch.channel)
            .cloned()
            .unwrap_or_default();
        let button = crate::view::button_with(ctx, &label, Role::SurfaceHigh, Length::Fill)
            .key(channel_key)
            .enabled(!stitch.running)
            .press(Message::Noop);
        children.push(crate::view::form_row(
            ctx,
            grana_i18n::shell::channel(language),
            button,
        ));
        let entries = stitch
            .channels
            .iter()
            .enumerate()
            .map(|(index, name)| {
                crate::view::menu_row(
                    ctx,
                    &format!("shell.stitch.channel.{index}"),
                    name,
                    index == stitch.channel,
                    Some(Message::Command(Command::SetStitchChannel(index))),
                )
            })
            .collect::<Vec<_>>();
        popups.push(crate::view::menu(ctx, channel_key, 176.0, entries));
    }
    if stitch.series_count > 1 {
        let series_key = Key::new("shell.stitch.series");
        let label = format!("{} / {}", stitch.series + 1, stitch.series_count);
        let button = crate::view::button_with(ctx, &label, Role::SurfaceHigh, Length::Fill)
            .key(series_key)
            .enabled(!stitch.running)
            .press(Message::Noop);
        children.push(crate::view::form_row(
            ctx,
            grana_i18n::shell::series(language),
            button,
        ));
        let entries = (0..stitch.series_count)
            .map(|index| {
                let label = format!("{} / {}", index + 1, stitch.series_count);
                crate::view::menu_row(
                    ctx,
                    &format!("shell.stitch.series.{index}"),
                    &label,
                    index == stitch.series,
                    Some(Message::Command(Command::SetStitchSeries(index))),
                )
            })
            .collect::<Vec<_>>();
        popups.push(crate::view::menu(ctx, series_key, 140.0, entries));
    }
    let label = if stitch.scanning {
        grana_i18n::shell::scanning_tiles(language).to_string()
    } else if stitch.running {
        grana_i18n::shell::stitching(language, stitch.tiles)
    } else {
        grana_i18n::shell::stitch(language).to_string()
    };
    let mut row = Vec::new();
    if stitch.running || stitch.scanning {
        row.push(crate::view::loading(ctx));
    }
    row.push(
        crate::view::button_with(ctx, &label, Role::Filled, Length::Fill)
            .named("shell.stitch.confirm")
            .enabled(!stitch.running && !stitch.scanning)
            .press(Message::Command(Command::ConfirmStitch)),
    );
    row.push(crate::view::icon_button(
        ctx,
        "shell.stitch.close",
        Icon::Close,
        30.0,
        Role::SurfaceHigh,
        "",
        Message::Command(Command::CancelStitch),
    ));
    children.push(grana_ui::row().gap(6.0).align(Align::Center).children(row));
    crate::view::card(ctx, STITCH_GAP, children)
}

fn grids(tiles: usize) -> Vec<(usize, usize)> {
    let mut rows = Vec::new();
    for row in 1..=tiles {
        if tiles.is_multiple_of(row) {
            rows.push((row, tiles / row));
        }
    }
    rows
}
