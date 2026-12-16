use glam::Vec2;
use grana_session::{Command, RecentEntry, RecentKind, SessionView};
use grana_ui::{
    Align, Axis, BuildContext, Corners, Cursor, Edges, Element, Icon, IconStyle, Key, Layer,
    Length, Level, Rect, Role, TextStyle, TypeStyle, icon,
};

use crate::{Message, SettingsTab, Workspace};

mod cover;
mod recovery;
mod status;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    view: &SessionView<'_>,
    workspace: &Workspace,
    full: Rect,
) -> Vec<Element<'a, Message>> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let size = (full.size() - Vec2::new(112.0, 144.0)).min(Vec2::new(1040.0, 588.0));
    let area = Rect::from_center_size(full.center(), size);
    let split = area.min.x + size.x * 0.465;
    let artwork = Rect::from_min_max(area.min, Vec2::new(split, area.max.y));
    let background = grana_ui::canvas(Length::Fill, full.height())
        .view_static(move |painter, info| {
            painter.rect(info.rect, Corners::ZERO, palette.surface_dim());
        })
        .at(full)
        .layer(Layer::Content);
    let mut elements = vec![background, cover::view(ctx, artwork)];
    let update = workspace.update.phase.noticed();
    let settings = crate::view::icon_button(
        ctx,
        "home.settings",
        if update {
            Icon::Sparkles
        } else {
            Icon::Sliders
        },
        38.0,
        if update {
            Role::TertiaryContainer
        } else {
            Role::SurfaceHigh
        },
        grana_i18n::header::settings(language),
        Message::SetSettings(if update {
            SettingsTab::Update
        } else {
            workspace.settings.tab
        }),
    );
    elements.push(settings.at(Rect::from_center_size(
        Vec2::new(36.0, 33.0),
        Vec2::splat(38.0),
    )));
    let mut content = Vec::new();
    if let Some(status) = status::view(ctx, view) {
        content.push(status);
    }
    if let Some(recovery) = view.recovery.as_ref() {
        content.push(recovery::view(ctx, recovery));
    }
    content.push(open(ctx, view.access.author(), view.io.loading.is_none()));
    if !view.recent.is_empty() {
        let mut rows = vec![grana_ui::text(
            grana_i18n::shell::recent(language),
            TextStyle::new(theme.font(Level::Headline), palette.on_surface()),
        )];
        for (index, entry) in view.recent.iter().enumerate() {
            rows.push(recent(ctx, entry, index, view.recent.len()));
        }
        content.push(grana_ui::column().gap(4.0).children(rows));
    }
    let top = if view.recent.is_empty() && view.recovery.is_none() {
        area.center().y - 120.0
    } else {
        area.min.y
    };
    let body = Rect::from_min_max(Vec2::new(split + 32.0, top), area.max);
    let pane = grana_ui::column()
        .at(body)
        .named("home.actions")
        .scroll(Axis::Column, Length::Fill, None)
        .clipped()
        .children([grana_ui::column()
            .padding(Edges::symmetric(8.0, 6.0))
            .gap(24.0)
            .children(content)]);
    elements.push(pane);
    elements
}

fn open<'a>(
    ctx: &mut BuildContext<'_, Message>,
    author: bool,
    enabled: bool,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let heading = grana_ui::text(
        grana_i18n::shell::source(language),
        TextStyle::new(TypeStyle::new(28.0, 620.0, 36.0), palette.on_surface()),
    );
    let label = grana_i18n::shell::open_anything(language);
    let primary = grana_ui::canvas(Length::Fill, 66.0)
        .view((label, enabled), move |_, painter, info| {
            let rect = info.rect;
            let center = rect.center().y;
            let tint = palette.on_primary();
            let fill = palette.primary().lerp(
                tint,
                if enabled {
                    0.09 * info.hover + 0.1 * info.press
                } else {
                    0.5
                },
            );
            painter.rect(rect, Corners::all(28.0 - 14.0 * info.press), fill);
            icon::paint(
                Icon::Layers,
                painter,
                Vec2::new(rect.min.x + 34.0, center),
                25.0,
                tint,
                IconStyle::REGULAR,
            );
            painter.text_in(
                Rect::from_min_max(
                    rect.min + Vec2::new(60.0, 0.0),
                    rect.max - Vec2::new(100.0, 0.0),
                ),
                label,
                TextStyle::new(theme.font(Level::Headline), tint).truncating(),
                Align::Center,
            );
            let shortcut =
                Rect::from_center_size(Vec2::new(rect.max.x - 58.0, center), Vec2::new(72.0, 30.0));
            painter.rect(shortcut, Corners::capsule(), tint.with_alpha(0.11));
            painter.text_in(
                shortcut,
                "Ctrl + O",
                TextStyle::new(theme.font(Level::Label), tint).aligned(Align::Center),
                Align::Center,
            );
        })
        .named("home.open")
        .press(Message::Command(Command::OpenAny))
        .cursor(Cursor::Pointing)
        .focus_ring(Corners::all(28.0))
        .enabled(enabled);
    let mut sources = vec![
        (
            Icon::Folder,
            grana_i18n::shell::folder(language),
            Message::Command(Command::OpenDataset),
        ),
        (
            Icon::Globe,
            grana_i18n::shell::remote(language),
            Message::BeginRemote,
        ),
    ];
    if author {
        sources.push((
            Icon::Grid,
            grana_i18n::shell::stitch(language),
            Message::Command(Command::OpenTiles),
        ));
    }
    let count = sources.len();
    let tiles = sources
        .into_iter()
        .enumerate()
        .map(|(index, (symbol, label, message))| {
            let corners = Corners::group_horizontal(index, count, 26.0, 8.0, false);
            grana_ui::canvas(Length::Fill, 92.0)
                .view((symbol, label, count, enabled), move |_, painter, info| {
                    let rect = info.rect;
                    let color = if enabled {
                        palette.on_surface()
                    } else {
                        palette.outline()
                    };
                    painter.rect(
                        rect,
                        corners.lerp(Corners::all(22.0), info.hover),
                        palette
                            .surface_container()
                            .lerp(palette.secondary_container(), info.hover),
                    );
                    icon::paint(
                        symbol,
                        painter,
                        rect.center() - Vec2::Y * 12.0,
                        26.0,
                        palette.primary(),
                        IconStyle::REGULAR,
                    );
                    painter.text_in(
                        Rect::from_center_size(
                            rect.center() + Vec2::Y * 17.0,
                            Vec2::new(rect.width(), 22.0),
                        ),
                        label,
                        TextStyle::new(theme.font(Level::Title), color).aligned(Align::Center),
                        Align::Center,
                    );
                })
                .key(Key::index("home.source", index))
                .press(message)
                .focus_ring(corners)
                .cursor(Cursor::Pointing)
                .enabled(enabled)
        });
    grana_ui::column().gap(16.0).children([
        heading,
        primary,
        grana_ui::row().gap(5.0).children(tiles),
    ])
}

fn recent<'a>(
    ctx: &mut BuildContext<'_, Message>,
    entry: &RecentEntry,
    index: usize,
    count: usize,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let title = entry.name().to_owned();
    let path = entry.path().map_or_else(
        || entry.url().expect("remote entries have URLs").to_owned(),
        |path| path.display().to_string(),
    );
    let (symbol, tint) = match entry.kind() {
        RecentKind::Image => (Icon::Cube, palette.primary()),
        RecentKind::Project => (Icon::Folder, palette.tertiary()),
        RecentKind::Remote => (Icon::Globe, palette.warning()),
    };
    let corners = Corners::group_vertical(index, count, 22.0, 6.0, false);
    grana_ui::canvas(Length::Fill, 60.0)
        .tooltip(&path)
        .view(
            (title.clone(), path.clone(), symbol, corners),
            move |_, painter, info| {
                let rect = info.rect;
                let center = rect.center().y;
                painter.rect(
                    rect,
                    corners.lerp(Corners::all(20.0), info.hover),
                    palette
                        .surface_container_low()
                        .lerp(palette.secondary_container(), info.hover),
                );
                let badge =
                    Rect::from_center_size(Vec2::new(rect.min.x + 30.0, center), Vec2::splat(36.0));
                painter.rect(badge, Corners::capsule(), tint.with_alpha(0.11));
                icon::paint(
                    symbol,
                    painter,
                    badge.center(),
                    20.0,
                    tint,
                    IconStyle::REGULAR,
                );
                let line = |y| {
                    Rect::from_min_size(
                        Vec2::new(rect.min.x + 60.0, y),
                        Vec2::new(rect.width() - 100.0, 20.0),
                    )
                };
                painter.text_in(
                    line(center - 20.0),
                    &title,
                    TextStyle::new(theme.font(Level::Title), palette.on_surface()).truncating(),
                    Align::Center,
                );
                painter.text_in(
                    line(center),
                    &path,
                    TextStyle::new(theme.font(Level::Caption), palette.on_surface_variant())
                        .truncating(),
                    Align::Center,
                );
                icon::paint(
                    Icon::ChevronRight,
                    painter,
                    Vec2::new(rect.max.x - 20.0, center),
                    20.0,
                    palette.outline(),
                    IconStyle::REGULAR,
                );
            },
        )
        .key(Key::index("home.recent", index))
        .press(Message::Command(Command::OpenRecent(index)))
        .focus_ring(corners)
        .cursor(Cursor::Pointing)
}
