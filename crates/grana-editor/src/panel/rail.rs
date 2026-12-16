use glam::Vec2;
use grana_session::Command;
use grana_ui::{
    Align, BuildContext, Corners, Cursor, Element, Icon, IconStyle, Key, Length, Level, Motion,
    Rect, Role, TextStyle, icon,
};

use crate::{Inspector, Message, SettingsTab, View};

pub(super) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    rail: Rect,
    state: &View<'_>,
) -> Element<'a, Message> {
    let nav = state.workspace.navigation;
    let language = ctx.language();
    let mut items = vec![
        crate::view::icon_button(
            ctx,
            "rail.open",
            Icon::Folder,
            52.0,
            Role::PrimaryContainer,
            grana_i18n::app::open_anything(language),
            Message::Command(Command::OpenAny),
        )
        .shaped(Corners::all(18.0))
        .at(Rect::from_center_size(
            Vec2::new(rail.center().x, rail.min.y + 28.0),
            Vec2::splat(52.0),
        )),
    ];
    let mut top = rail.min.y + 80.0;
    for (index, inspector) in Inspector::ALL.into_iter().enumerate() {
        let item = destination(
            ctx,
            index,
            inspector.icon(),
            inspector.label(language),
            nav.inspector == Some(inspector),
            Message::Inspect(inspector),
        );
        items.push(item.at(slot(rail, top)));
        top += 76.0;
    }
    let active = nav.panel().is_some();
    items.push(
        destination(
            ctx,
            3,
            Icon::Chart,
            grana_i18n::header::analysis(language),
            active,
            Message::SetPanel((!active).then(|| nav.destination())),
        )
        .at(slot(rail, top)),
    );
    let update = state.workspace.update.phase.noticed();
    let tab = if update {
        SettingsTab::Update
    } else {
        state.workspace.settings.tab
    };
    items.push(
        destination(
            ctx,
            4,
            if update {
                Icon::Sparkles
            } else {
                Icon::Sliders
            },
            grana_i18n::header::settings(language),
            update,
            Message::SetSettings(tab),
        )
        .at(slot(rail, rail.max.y - 68.0)),
    );
    grana_ui::column().named("rail").at(rail).children(items)
}

fn slot(rail: Rect, top: f32) -> Rect {
    Rect::from_min_size(
        Vec2::new(rail.min.x + 4.0, top),
        Vec2::new(rail.width() - 8.0, 62.0),
    )
}

fn destination<'a>(
    ctx: &mut BuildContext<'_, Message>,
    index: usize,
    symbol: Icon,
    label: &'static str,
    selected: bool,
    message: Message,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let key = Key::index("rail.destination", index);
    let active = ctx.animate(
        key.then("selection").id(),
        if selected { 1.0 } else { 0.0 },
        Motion::spatial_fast(),
    );
    let palette = theme.palette;
    let font = theme.font(Level::Label);
    grana_ui::canvas(Length::Fill, 62.0)
        .view(
            (symbol, label, active.to_bits()),
            move |_, painter, info| {
                let center = Vec2::new(info.rect.center().x, info.rect.min.y + 19.0);
                let indicator = Rect::from_center_size(
                    center,
                    Vec2::new(40.0 + 18.0 * active + 7.0 * info.hover, 36.0),
                );
                let ink = palette.on_surface_variant().lerp(palette.primary(), active);
                let fill = palette
                    .secondary_container()
                    .lerp(palette.primary(), 0.09 * info.hover);
                painter.rect(
                    indicator,
                    Corners::all(18.0 - 7.0 * info.press),
                    fill.with_alpha((active + info.hover * 0.4).min(1.0)),
                );
                icon::paint(symbol, painter, center, 23.0, ink, IconStyle::REGULAR);
                let caption = Rect::from_min_max(
                    Vec2::new(info.rect.min.x, indicator.max.y + 2.0),
                    info.rect.max,
                );
                painter.text_in(
                    caption,
                    label,
                    TextStyle::new(font, ink).aligned(Align::Center),
                    Align::Center,
                );
            },
        )
        .key(key)
        .press(message)
        .focus_ring(Corners::all(18.0))
        .cursor(Cursor::Pointing)
}
