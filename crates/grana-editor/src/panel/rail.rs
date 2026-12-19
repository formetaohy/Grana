use grana_session::Command;
use grana_ui::{Align, BuildContext, Edges, Element, Icon, Role, State};

use crate::message::Message;
use crate::panel::{
    Layout, VIEW_RAIL_BUTTON, VIEW_RAIL_GAP, VIEW_RAIL_GROUP_GAP, VIEW_RAIL_PADDING,
};
use crate::state::View;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    layout: &Layout,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let viewport = state.workspace.viewport_active();
    if state.workspace.immersive {
        return vec![
            crate::view::icon_button(
                ctx,
                "rail.restore",
                Icon::EyeOff,
                VIEW_RAIL_BUTTON,
                Role::SurfaceHigh,
                grana_i18n::header::restore_tools(language),
                Message::ToggleImmersion,
            )
            .at(grana_ui::Rect::from_min_size(
                layout.rail.min,
                grana_ui::Vec2::splat(VIEW_RAIL_BUTTON),
            )),
        ];
    }
    let history = history_group(ctx, state);
    let mut children = vec![history];
    children.push(grana_ui::spacer(VIEW_RAIL_GROUP_GAP - VIEW_RAIL_GAP));
    children.push(export_button(ctx, state));
    children.push(settings_button(ctx, state));
    if viewport {
        children.push(grana_ui::spacer(VIEW_RAIL_GROUP_GAP - VIEW_RAIL_GAP));
        children.push(fit_button(ctx, language));
        children.push(gallery_button(ctx, state, language));
        children.push(crate::view::icon_button(
            ctx,
            "rail.immerse",
            Icon::Eye,
            VIEW_RAIL_BUTTON,
            Role::Standard,
            grana_i18n::header::immerse(language),
            Message::ToggleImmersion,
        ));
    }
    let surface = ctx.theme().surface(Role::FloatingToolbar, State::Rest);
    vec![
        grana_ui::column()
            .named("rail")
            .at(layout.rail)
            .padding(Edges::all(VIEW_RAIL_PADDING))
            .gap(VIEW_RAIL_GAP)
            .align(Align::Center)
            .background(surface)
            .children(children),
    ]
}

fn history_group<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let language = ctx.language();
    let undo = state.history.undo;
    let redo = state.history.redo;
    let undo_tooltip = undo.map_or_else(
        || grana_i18n::header::nothing_to_undo(language).to_string(),
        |action| grana_i18n::header::undo_action(language, crate::text::action(language, action)),
    );
    let redo_tooltip = redo.map_or_else(
        || grana_i18n::header::nothing_to_redo(language).to_string(),
        |action| grana_i18n::header::redo_action(language, crate::text::action(language, action)),
    );
    grana_ui::column()
        .gap(VIEW_RAIL_GAP)
        .align(Align::Center)
        .children([
            grana_ui::widget::icon_button(
                Icon::Undo,
                VIEW_RAIL_BUTTON,
                Role::Standard,
                &undo_tooltip,
            )
            .named("rail.undo")
            .enabled(undo.is_some())
            .press(Message::Command(Command::Undo)),
            grana_ui::widget::icon_button(
                Icon::Redo,
                VIEW_RAIL_BUTTON,
                Role::Standard,
                &redo_tooltip,
            )
            .named("rail.redo")
            .enabled(redo.is_some())
            .press(Message::Command(Command::Redo)),
        ])
}

fn export_button<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let open = state.workspace.export_panel.open;
    let role = if open { Role::Tonal } else { Role::Standard };
    let message = if open {
        Message::SetExportPanel(None)
    } else {
        Message::SetExportPanel(Some(state.workspace.export_panel.tab))
    };
    let label = grana_i18n::export::title(ctx.language());
    crate::view::icon_button(
        ctx,
        "rail.export",
        Icon::Export,
        VIEW_RAIL_BUTTON,
        role,
        label,
        message,
    )
}

fn settings_button<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let language = ctx.language();
    let open = state.workspace.settings.open;
    let role = if open { Role::Tonal } else { Role::Standard };
    let message = if open {
        Message::SetSettings(None)
    } else {
        Message::SetSettings(Some(state.workspace.settings.tab))
    };
    crate::view::icon_button(
        ctx,
        "rail.settings",
        Icon::Sliders,
        VIEW_RAIL_BUTTON,
        role,
        grana_i18n::header::settings(language),
        message,
    )
}

fn fit_button<'a>(
    ctx: &mut BuildContext<'_, Message>,
    language: grana_i18n::Language,
) -> Element<'a, Message> {
    crate::view::icon_button(
        ctx,
        "rail.fit",
        Icon::Fit,
        VIEW_RAIL_BUTTON,
        Role::Standard,
        grana_i18n::header::frame_volume(language),
        Message::FitView,
    )
}

fn gallery_button<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    language: grana_i18n::Language,
) -> Element<'a, Message> {
    let gallery = state.panes.gallery();
    crate::view::icon_button(
        ctx,
        "rail.gallery",
        Icon::Grid,
        VIEW_RAIL_BUTTON,
        if gallery { Role::Tonal } else { Role::Standard },
        grana_i18n::header::gallery(language),
        Message::ToggleGallery,
    )
}
