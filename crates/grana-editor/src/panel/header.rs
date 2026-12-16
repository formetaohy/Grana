use glam::Vec2;
use grana_session::Command;
use grana_ui::{
    Align, BuildContext, Corners, Cursor, Edges, Element, Icon, IconStyle, Key, Length, Level,
    Rect, Role, State, TextStyle, icon,
};

use crate::message::Message;
use crate::panel::Layout;
use crate::state::View;
use crate::view::menu;

pub(super) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    layout: &Layout,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let theme = *ctx.theme();
    let brand = grana_ui::canvas(Length::Fixed(60.0), 44.0).view_static(|painter, info| {
        grana_brand::paint(
            painter,
            Rect::from_center_size(info.rect.center(), Vec2::splat(40.0)),
        );
    });
    let mut start = vec![brand, project(ctx, state)];
    if state.access.author() {
        start.push(crate::view::icon_button(
            ctx,
            "project.save",
            Icon::Save,
            36.0,
            Role::Standard,
            grana_i18n::export::save_project(language),
            Message::Command(Command::SaveProject),
        ));
    }
    let project = grana_ui::row()
        .named("project")
        .at(layout.project)
        .gap(10.0)
        .align(Align::Center)
        .children(start);
    let current = state.panes.mode();
    let modes = crate::Mode::ALL;
    let labels = [
        "3D",
        grana_i18n::panel::slice(language),
        if state.scene.dataset.extent().z() == 1 {
            grana_i18n::panel::pair(language)
        } else {
            grana_i18n::panel::gallery(language)
        },
    ];
    let selector =
        crate::view::segmented_fill(ctx, "view.mode", &labels, current as usize, move |index| {
            Message::SetMode(modes[index])
        });
    let fit = crate::view::icon_button(
        ctx,
        "view.fit",
        Icon::Fit,
        36.0,
        Role::Standard,
        grana_i18n::header::frame_volume(language),
        Message::FitView,
    );
    let tools = grana_ui::row()
        .named("view.tools")
        .at(layout.tools)
        .align(Align::Center)
        .padding(Edges::symmetric(6.0, 4.0))
        .gap(6.0)
        .background(theme.surface(Role::Sheet, State::Rest))
        .shaped(Corners::capsule())
        .children([selector, fit]);
    let mut end = Vec::new();
    if state.io.pending > 0 || !state.jobs.is_empty() {
        end.push(crate::view::loading(ctx));
    }
    if state.access.author() {
        let undo = state.history.undo.map_or_else(
            || grana_i18n::header::nothing_to_undo(language).to_owned(),
            |action| {
                grana_i18n::header::undo_action(language, crate::text::action(language, action))
            },
        );
        let redo = state.history.redo.map_or_else(
            || grana_i18n::header::nothing_to_redo(language).to_owned(),
            |action| {
                grana_i18n::header::redo_action(language, crate::text::action(language, action))
            },
        );
        end.push(
            crate::view::icon_button(
                ctx,
                "undo",
                Icon::Undo,
                34.0,
                Role::Standard,
                &undo,
                Message::Command(Command::Undo),
            )
            .enabled(state.history.undo.is_some()),
        );
        end.push(
            crate::view::icon_button(
                ctx,
                "redo",
                Icon::Redo,
                34.0,
                Role::Standard,
                &redo,
                Message::Command(Command::Redo),
            )
            .enabled(state.history.redo.is_some()),
        );
    }
    end.push(
        grana_ui::widget::action_button(
            &theme,
            Icon::Export,
            grana_i18n::export::title(language),
            Role::Filled,
        )
        .named("header.export")
        .height(Length::Fixed(38.0))
        .width(Length::Fixed(102.0))
        .press(Message::SetExportPanel(state.workspace.export_panel.tab)),
    );
    let actions = grana_ui::row()
        .named("header.actions")
        .at(layout.actions)
        .justify(Align::End)
        .align(Align::Center)
        .gap(6.0)
        .children(end);
    let mut elements = vec![project, tools, actions, project_menu(ctx, state)];
    if let Some(transfer) = transfer(ctx, state) {
        let room = layout.actions.min.x - layout.tools.max.x - 12.0;
        let origin = if room >= 132.0 {
            Vec2::new(layout.tools.max.x + 6.0, layout.tools.min.y + 6.0)
        } else {
            layout.safe.min + Vec2::new(12.0, 56.0)
        };
        elements.push(
            transfer
                .at(Rect::from_min_size(
                    origin,
                    Vec2::new(room.max(132.0), 34.0),
                ))
                .clipped(),
        );
    }
    elements
}

fn project<'a>(ctx: &mut BuildContext<'_, Message>, state: &View<'_>) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let key = Key::new("project.menu");
    let expanded = ctx.popup_open(key);
    let name = state
        .io
        .name
        .as_deref()
        .unwrap_or_else(|| grana_i18n::common::untitled(ctx.language()))
        .to_owned();
    let dirty = state.io.dirty && state.access.author();
    let tooltip = name.clone();
    grana_ui::canvas(Length::Fill, 38.0)
        .view((name.clone(), dirty, expanded), move |_, painter, info| {
            let rect = info.rect;
            let center = rect.center().y;
            painter.rect(
                rect,
                Corners::all(16.0),
                palette.surface_container_low().lerp(
                    palette.secondary_container(),
                    if expanded { 1.0 } else { info.hover },
                ),
            );
            let inner = Rect::from_min_max(
                rect.min + Vec2::new(16.0, 0.0),
                rect.max - Vec2::new(if dirty { 54.0 } else { 36.0 }, 0.0),
            );
            painter.text_in(
                inner,
                &name,
                TextStyle::new(theme.font(Level::Title), palette.on_surface()).truncating(),
                Align::Center,
            );
            if dirty {
                painter.rect(
                    Rect::from_center_size(Vec2::new(rect.max.x - 42.0, center), Vec2::splat(7.0)),
                    Corners::capsule(),
                    palette.warning(),
                );
            }
            icon::paint(
                if expanded {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                },
                painter,
                Vec2::new(rect.max.x - 19.0, center),
                20.0,
                palette.on_surface_variant(),
                IconStyle::REGULAR,
            );
        })
        .key(key)
        .press(Message::Noop)
        .focus_ring(Corners::all(16.0))
        .cursor(Cursor::Pointing)
        .tooltip(&tooltip)
}

fn transfer<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &View<'a>,
) -> Option<Element<'a, Message>> {
    let network = state.io.network?;
    let language = ctx.language();
    let theme = *ctx.theme();
    let fetched = bytes(network.fetched as f64);
    let resumed = bytes(network.resumed as f64);
    let rate = network.rate.map_or_else(
        || fetched.clone(),
        |rate| format!("{}/s", bytes(rate as f64)),
    );
    let label = if network.resumed > 0 {
        grana_i18n::header::network_transfer(language, &rate, &resumed)
    } else {
        rate
    };
    let detail = grana_i18n::header::network_detail(language, &fetched, &resumed);
    let palette = theme.palette;
    Some(
        grana_ui::row()
            .named("header.transfer")
            .gap(6.0)
            .padding(Edges::symmetric(10.0, 0.0))
            .height(Length::Fixed(theme.metrics.control_height()))
            .align(Align::Center)
            .background(theme.surface(Role::SurfaceHigh, State::Rest))
            .shaped(Corners::capsule())
            .tooltip(&detail)
            .children([
                grana_ui::widget::icon(
                    Icon::Globe,
                    15.0,
                    palette.on_surface_variant(),
                    IconStyle::REGULAR,
                ),
                grana_ui::text(
                    label,
                    TextStyle::new(theme.font(Level::Caption), palette.on_surface_variant()),
                ),
            ]),
    )
}

fn bytes(value: f64) -> String {
    const SCALE: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = value.max(0.0);
    let mut index = 0;
    while value >= 1024.0 && index + 1 < SCALE.len() {
        value /= 1024.0;
        index += 1;
    }
    if index == 0 {
        format!("{value:.0} {}", SCALE[index])
    } else {
        format!("{value:.1} {}", SCALE[index])
    }
}

fn project_menu<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let key = Key::new("project.menu");
    if !ctx.popup_open(key) {
        return grana_ui::popover::popup(key, 240.0, std::iter::empty());
    }
    let mut rows = vec![
        command_row(ctx, "open.any"),
        command_row(ctx, "open.folder"),
        command_row(ctx, "open.remote"),
    ];
    if state.access.author() {
        rows.push(command_row(ctx, "open.tiles"));
        rows.push(command_row(ctx, "package.open"));
    }
    if !state.recent.is_empty() {
        rows.push(grana_ui::spacer(6.0));
        for (index, entry) in state.recent.iter().take(crate::RECENT_LIMIT).enumerate() {
            rows.push(crate::view::action_menu_message(
                ctx,
                &format!("project.recent.{index}"),
                match entry.kind() {
                    grana_session::RecentKind::Image => Icon::Cube,
                    grana_session::RecentKind::Project => Icon::Folder,
                    grana_session::RecentKind::Remote => Icon::Globe,
                },
                entry.name(),
                None,
                Message::Command(Command::OpenRecent(index)),
            ));
        }
    }
    if state.access.author() {
        rows.push(grana_ui::spacer(6.0));
        rows.push(command_row(ctx, "save.project"));
        rows.push(command_row(ctx, "save.as"));
    }
    menu(ctx, key, 240.0, rows)
}

fn command_row<'a>(ctx: &mut BuildContext<'_, Message>, id: &str) -> Element<'a, Message> {
    let spec = crate::command::spec(id).expect("a menu names a registered command");
    let shortcut = spec.shortcut.map(|shortcut| shortcut.label());
    crate::view::action_menu_message(
        ctx,
        id,
        spec.symbol,
        crate::text::command(ctx.language(), id),
        shortcut.as_deref(),
        spec.action.message(),
    )
}
