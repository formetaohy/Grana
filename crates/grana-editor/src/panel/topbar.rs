use glam::Vec2;
use grana_session::Command;
use grana_ui::{
    Align, BuildContext, Color, Corners, Edges, Element, Icon, IconStyle, Key, Length, Level, Rect,
    Role, State, TextStyle, icon,
};

use crate::message::Message;
use crate::panel::{PILL_GAP, PILL_HEIGHT, PILL_PAD, TOP_INSET};
use crate::state::{Task, View};
use crate::view::menu;

const ITEM_GAP: f32 = 4.0;
const TITLE_LEFT: f32 = 23.0;
const TITLE_TAIL: f32 = 6.0;
const DIRTY_TAIL: f32 = 16.0;
const DIRTY_DOT: f32 = 6.0;
const TABS_HEIGHT: f32 = 32.0;
const TAB_PILL_PAD: f32 = 6.0;
const BUTTON: f32 = 34.0;
const LEAD_MINIMUM: f32 = 110.0;
const CONTROLS_GAP: f32 = 2.0;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    full: Rect,
) -> Vec<Element<'a, Message>> {
    let theme = *ctx.theme();
    let language = ctx.language();
    let surface = theme.surface(Role::FloatingToolbar, State::Rest);
    let tasks = tasks(state.access.author());
    let labels = tasks
        .iter()
        .map(|task| task.name(language))
        .collect::<Vec<_>>();
    let tabs_width = ctx.tabs_width(&labels);
    let tabs_pill = Rect::from_min_size(
        Vec2::new(
            full.center().x - (tabs_width + 2.0 * TAB_PILL_PAD) * 0.5,
            full.min.y + TOP_INSET,
        ),
        Vec2::new(tabs_width + 2.0 * TAB_PILL_PAD, PILL_HEIGHT),
    );
    let tabs_rect = Rect::from_min_size(
        Vec2::new(
            tabs_pill.min.x + TAB_PILL_PAD,
            tabs_pill.min.y + (PILL_HEIGHT - TABS_HEIGHT) * 0.5,
        ),
        Vec2::new(tabs_width, TABS_HEIGHT),
    );
    let indicator = status_indicator(ctx, state);
    let project = project(state, language);
    let indicator_width = if indicator.is_some() {
        ITEM_GAP + BUTTON
    } else {
        0.0
    };
    let fixed =
        2.0 * PILL_PAD + BUTTON + ITEM_GAP + theme.metrics.group_gap() + BUTTON + indicator_width;
    let max_lead = (tabs_pill.min.x - PILL_GAP - TOP_INSET - fixed).max(LEAD_MINIMUM);
    let lead = lead_width(ctx, &project, max_lead);
    let left_pill = Rect::from_min_size(
        Vec2::new(full.min.x + TOP_INSET, full.min.y + TOP_INSET),
        Vec2::new(fixed + lead, PILL_HEIGHT),
    );
    let hidden = state.workspace.sidebar_hidden;
    let toggle = crate::view::icon_button(
        ctx,
        "sidebar.toggle",
        Icon::Sidebar,
        BUTTON,
        if hidden {
            Role::SurfaceHigh
        } else {
            Role::Tonal
        },
        if hidden {
            grana_i18n::header::show_sidebar(language)
        } else {
            grana_i18n::header::hide_sidebar(language)
        },
        Message::ToggleSidebar,
    )
    .shaped(Corners::capsule());
    let split = project_split(ctx, &project, lead);
    let mut left_children = vec![toggle, split];
    if let Some(indicator) = indicator {
        left_children.push(indicator);
    }
    let left = grana_ui::row()
        .at(left_pill)
        .padding(Edges::all(PILL_PAD))
        .gap(ITEM_GAP)
        .align(Align::Center)
        .height(Length::Fill)
        .background(surface)
        .children(left_children)
        .named("topbar.navigation");
    let center = Element::column()
        .at(tabs_pill)
        .background(surface)
        .named("topbar.tasks");
    let active = tasks
        .iter()
        .position(|task| *task == state.workspace.task)
        .unwrap_or(0);
    let tab_element = crate::view::tabs(ctx, "task.tabs", &labels, active, move |index| {
        Message::SetTask(tasks[index])
    })
    .at(tabs_rect);
    let mut elements = vec![left, center, tab_element];
    if let Some(fraction) = progress(state) {
        let width = 160.0_f32.min(tabs_pill.width());
        let rect = Rect::from_min_size(
            Vec2::new(tabs_pill.center().x - width * 0.5, tabs_pill.max.y + 3.0),
            Vec2::new(width, 3.0),
        );
        let track = theme.palette.surface_container_highest();
        let accent = theme.palette.primary();
        elements.push(
            grana_ui::canvas(Length::Fill, 3.0)
                .view(fraction.to_bits(), move |_, painter, info| {
                    painter.rect(info.rect, Corners::capsule(), track);
                    painter.rect(
                        Rect::from_min_size(
                            info.rect.min,
                            Vec2::new((info.rect.width() * fraction).max(2.0), info.rect.height()),
                        ),
                        Corners::capsule(),
                        accent,
                    );
                })
                .at(rect)
                .named("topbar.progress"),
        );
    }
    let chrome = state.workspace.chrome;
    if chrome.controls {
        let controls_width = 2.0 * PILL_PAD
            + if chrome.close_only {
                BUTTON
            } else {
                3.0 * crate::chrome::CONTROL_SIZE + 2.0 * CONTROLS_GAP
            };
        let pill = Rect::from_min_size(
            Vec2::new(
                full.max.x - TOP_INSET - controls_width,
                full.min.y + TOP_INSET,
            ),
            Vec2::new(controls_width, PILL_HEIGHT),
        );
        let inner = if chrome.close_only {
            crate::chrome::close_button(ctx, BUTTON)
        } else {
            crate::chrome::inline_controls(ctx, chrome.maximized)
        };
        elements.push(
            grana_ui::row()
                .at(pill)
                .padding(Edges::all(PILL_PAD))
                .gap(CONTROLS_GAP)
                .align(Align::Center)
                .height(Length::Fill)
                .background(surface)
                .children([inner])
                .named("window.controls"),
        );
    }
    elements.push(project_menu(ctx, state));
    elements
}

fn progress(state: &View<'_>) -> Option<f32> {
    let (done, total) = state
        .io
        .document
        .as_ref()
        .map(|(_, done, total)| (*done, *total))
        .or_else(|| {
            state
                .io
                .label
                .as_ref()
                .map(|(_, done, total)| (*done, *total))
        })?;
    (total > 0).then(|| (done as f32 / total as f32).clamp(0.0, 1.0))
}

fn tasks(authoring: bool) -> Vec<Task> {
    Task::ALL
        .into_iter()
        .filter(|task| task.available(authoring))
        .collect()
}

struct Project {
    name: String,
    dirty: bool,
    read_only: bool,
    author: bool,
}

fn project(state: &View<'_>, language: grana_i18n::Language) -> Project {
    Project {
        name: state
            .io
            .name
            .clone()
            .unwrap_or_else(|| grana_i18n::common::untitled(language).to_string()),
        dirty: state.io.dirty && state.access.author(),
        read_only: state.access.viewer(),
        author: state.access.author(),
    }
}

fn lead_width(ctx: &mut BuildContext<'_, Message>, project: &Project, max: f32) -> f32 {
    let full = ctx.measure(
        &project.name,
        TextStyle::new(ctx.theme().font(Level::Label), Color::WHITE),
    );
    let tail = if project.dirty {
        DIRTY_TAIL
    } else {
        TITLE_TAIL
    };
    (TITLE_LEFT + full.x + tail + 14.0).clamp(LEAD_MINIMUM, max.max(LEAD_MINIMUM))
}

fn project_split<'a>(
    ctx: &mut BuildContext<'_, Message>,
    project: &Project,
    lead_width: f32,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let inner = theme.metrics.corner_xs();
    let project_font = theme.font(Level::Label);
    let dirty = project.dirty;
    let full = ctx
        .measure(&project.name, TextStyle::new(project_font, Color::WHITE))
        .x;
    let tail = if dirty { DIRTY_TAIL } else { TITLE_TAIL };
    let measured = lead_width - TITLE_LEFT - tail;
    let menu_key = Key::new("project.menu");
    let open = ctx.popup_open(menu_key);
    let title = project.name.clone();
    let language = ctx.language();
    let tooltip: Option<String> = if project.read_only {
        Some(grana_i18n::app::read_only_detail(language).to_string())
    } else {
        (full > measured).then(|| project.name.clone())
    };
    let mark = if project.read_only {
        Icon::Lock
    } else {
        Icon::Cube
    };
    let lead_element = grana_ui::canvas(Length::Fixed(lead_width), BUTTON)
        .view(
            (title.clone(), dirty, full.to_bits()),
            move |_, painter, info| {
                let frame = info.rect;
                let corners = Corners::split_leading(inner)
                    .resolved(frame.size())
                    .lerp(Corners::all(theme.metrics.corner_sm()), info.press);
                let fill = palette
                    .surface_container_high()
                    .lerp(palette.surface_container_highest(), info.hover)
                    .lerp(palette.on_surface(), 0.08 * info.press);
                painter.rect(frame, corners, fill);
                icon::paint(
                    mark,
                    painter,
                    Vec2::new(frame.min.x + 13.5, frame.center().y),
                    15.0,
                    palette.primary(),
                    IconStyle::REGULAR,
                );
                let title_left = frame.min.x + TITLE_LEFT;
                let width = (frame.max.x - tail - title_left).max(8.0);
                painter.text_in(
                    Rect::from_min_max(
                        Vec2::new(title_left, frame.min.y),
                        Vec2::new(title_left + width, frame.max.y),
                    ),
                    &title,
                    TextStyle::new(project_font, palette.on_surface()).truncating(),
                    Align::Center,
                );
                if dirty {
                    painter.rect(
                        Rect::from_center_size(
                            Vec2::new(
                                (title_left + full.min(width) + 7.0).min(frame.max.x - 9.0),
                                frame.center().y,
                            ),
                            Vec2::splat(DIRTY_DOT),
                        ),
                        Corners::capsule(),
                        palette.tertiary(),
                    );
                }
            },
        )
        .named("project.save")
        .focus_ring(Corners::capsule());
    let lead_element = if project.author {
        lead_element.press(Message::Command(Command::SaveProject))
    } else {
        lead_element
    };
    let lead = match tooltip {
        Some(tooltip) => lead_element.tooltip(&tooltip),
        None => lead_element,
    };
    let trail_corners = if open {
        Corners::capsule()
    } else {
        Corners::split_trailing(inner)
    };
    let trail_icon = if open {
        Icon::ChevronUp
    } else {
        Icon::ChevronDown
    };
    let trail = grana_ui::widget::icon_button(
        trail_icon,
        BUTTON,
        if open { Role::Tonal } else { Role::SurfaceHigh },
        "",
    )
    .shaped(trail_corners)
    .key(menu_key)
    .press(Message::Noop);
    grana_ui::row()
        .gap(theme.metrics.group_gap())
        .align(Align::Center)
        .children([lead, trail])
}

fn status_indicator<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    if let Some(network) = state.io.network {
        let language = ctx.language();
        let palette = ctx.theme().palette;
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
        let fill = palette.surface_container_high();
        let tint = palette.on_surface_variant();
        return Some(
            grana_ui::canvas(Length::Fixed(BUTTON), BUTTON)
                .view_static(move |painter, info| {
                    painter.rect(info.rect, Corners::capsule(), fill);
                    icon::paint(
                        Icon::Globe,
                        painter,
                        info.rect.center(),
                        16.0,
                        tint,
                        IconStyle::REGULAR,
                    );
                })
                .named("topbar.transfer")
                .tooltip(&format!("{label} · {detail}")),
        );
    }
    let pending = state.io.pending > 0 || !state.jobs.is_empty();
    pending.then(|| {
        grana_ui::row()
            .width(Length::Fixed(BUTTON))
            .height(Length::Fixed(BUTTON))
            .align(Align::Center)
            .justify(Align::Center)
            .children([crate::view::loading(ctx)])
            .named("topbar.busy")
    })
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
        command_row(ctx, "open.image"),
        command_row(ctx, "open.folder"),
        command_row(ctx, "open.remote"),
        command_row(ctx, "open.project"),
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
