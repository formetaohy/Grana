use glam::Vec2;
use grana_ui::{Align, BuildContext, Edges, Element, Icon, Rect, Role, State};

use crate::message::Message;
use crate::panel::TOP_BAND;

const SHELL_MARGIN: f32 = 12.0;
const SHELL_TOOLBAR: f32 = 42.0;
const SHELL_CONTROL: f32 = 30.0;
const SHELL_PADDING: f32 = 6.0;
const SHELL_GAP: f32 = 2.0;

pub(crate) const CONTROL_SIZE: f32 = 34.0;
const CONTROL_GAP: f32 = 2.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChromeView {
    pub maximized: bool,
    pub controls: bool,
    pub close_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAction {
    Minimize,
    Maximize,
    Close,
}

pub fn title_band(size: Vec2) -> Rect {
    Rect::from_min_size(Vec2::ZERO, Vec2::new(size.x, TOP_BAND))
}

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    full: Rect,
    chrome: ChromeView,
) -> Vec<Element<'a, Message>> {
    let mut elements = vec![
        Element::column()
            .at(title_band(full.size()))
            .named("window.title")
            .blocks_pointer(),
    ];
    if chrome.controls && !chrome.close_only {
        elements.push(shell_controls(ctx, full, chrome.maximized));
    }
    elements
}

pub(crate) fn close_button<'a>(
    ctx: &mut BuildContext<'_, Message>,
    size: f32,
) -> Element<'a, Message> {
    grana_ui::widget::icon_button(
        Icon::Close,
        size,
        Role::Standard,
        grana_i18n::header::close_window(ctx.language()),
    )
    .named("window.close")
    .press(Message::Window(WindowAction::Close))
}

fn shell_controls<'a>(
    ctx: &mut BuildContext<'_, Message>,
    full: Rect,
    maximized: bool,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let width = SHELL_CONTROL * 3.0 + SHELL_GAP * 2.0 + SHELL_PADDING * 2.0;
    let rect = Rect::from_min_size(
        Vec2::new(full.max.x - SHELL_MARGIN - width, full.min.y + SHELL_MARGIN),
        Vec2::new(width, SHELL_TOOLBAR),
    );
    let surface = theme.surface(Role::FloatingToolbar, State::Rest);
    grana_ui::row()
        .at(rect)
        .padding(Edges::all(SHELL_PADDING))
        .gap(SHELL_GAP)
        .align(Align::Center)
        .background(surface)
        .children(window_buttons(ctx, maximized, SHELL_CONTROL))
        .named("window.controls")
}

pub(crate) fn inline_controls<'a>(
    ctx: &mut BuildContext<'_, Message>,
    maximized: bool,
) -> Element<'a, Message> {
    grana_ui::row()
        .gap(CONTROL_GAP)
        .align(Align::Center)
        .children(window_buttons(ctx, maximized, CONTROL_SIZE))
        .named("window.buttons")
}

fn window_buttons<'a>(
    ctx: &BuildContext<'_, Message>,
    maximized: bool,
    size: f32,
) -> [Element<'a, Message>; 3] {
    let language = ctx.language();
    let symbol = if maximized {
        Icon::WindowRestore
    } else {
        Icon::WindowMaximize
    };
    let maximize = if maximized {
        grana_i18n::header::restore_window(language)
    } else {
        grana_i18n::header::maximize_window(language)
    };
    [
        grana_ui::widget::icon_button(
            Icon::WindowMinimize,
            size,
            Role::Standard,
            grana_i18n::header::minimize_window(language),
        )
        .named("window.minimize")
        .press(Message::Window(WindowAction::Minimize)),
        grana_ui::widget::icon_button(symbol, size, Role::Standard, maximize)
            .named("window.maximize")
            .press(Message::Window(WindowAction::Maximize)),
        grana_ui::widget::icon_button(
            Icon::Close,
            size,
            Role::Standard,
            grana_i18n::header::close_window(language),
        )
        .named("window.close")
        .press(Message::Window(WindowAction::Close)),
    ]
}
