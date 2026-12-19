use glam::Vec2;
use grana_ui::{
    Align, Axis, BuildContext, Corners, Cursor, Element, Icon, IconStyle, Key, Layout as UiLayout,
    Length, Level, Rect, Role, State, TextStyle, icon,
};

use crate::message::Message;
use crate::panel::{DATA_PADDING, Layout};
use crate::state::{DataTab, Task, View};

const GRIP: f32 = 10.0;
const HEADER: f32 = 32.0;
const HEADER_TOP: f32 = 12.0;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    layout: &Layout,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    if state.workspace.task != Task::Analyze {
        return Vec::new();
    }
    if let Some(rect) = layout.data_handle {
        return vec![handle(ctx, rect, state)];
    }
    let Some(rect) = layout.data else {
        return Vec::new();
    };
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let grip = Rect::from_min_max(rect.min, Vec2::new(rect.max.x, rect.min.y + GRIP));
    let grip_element = grana_ui::canvas(Length::Fill, GRIP)
        .view_static(move |painter, info| {
            let engaged = info.hover.max(info.press);
            painter.rect(
                Rect::from_center_size(
                    Vec2::new(info.rect.center().x, info.rect.min.y + 5.0),
                    Vec2::new(36.0 + 14.0 * engaged, 4.0),
                ),
                Corners::capsule(),
                palette
                    .surface_container_highest()
                    .lerp(palette.outline(), engaged),
            );
        })
        .at(grip)
        .cursor(Cursor::ResizeVertical)
        .on_drag(Axis::Column, |delta| Some(Message::SetDataHeight(-delta)));
    let tabs = DataTab::ALL;
    let labels = tabs.map(|tab| tab.name(language));
    let tabs_width = ctx.tabs_width(&labels);
    let tabs_rect = Rect::from_min_size(
        Vec2::new(rect.min.x + DATA_PADDING, rect.min.y + HEADER_TOP),
        Vec2::new(tabs_width, HEADER),
    );
    let tab_element = crate::view::tabs(
        ctx,
        "data.tabs",
        &labels,
        state.workspace.data_tab.index(),
        move |index| Message::ShowData(tabs[index]),
    )
    .at(tabs_rect);
    let close = Rect::from_center_size(
        Vec2::new(rect.max.x - DATA_PADDING - 15.0, tabs_rect.center().y),
        Vec2::splat(30.0),
    );
    let close_element = crate::view::icon_button(
        ctx,
        "data.close",
        Icon::Close,
        30.0,
        Role::SurfaceHigh,
        grana_i18n::workspace::close_data(language),
        Message::SetDataOpen(false),
    )
    .at(close);
    let content = Rect::from_min_max(
        Vec2::new(rect.min.x + DATA_PADDING, tabs_rect.max.y + 10.0),
        Vec2::new(rect.max.x - DATA_PADDING, rect.max.y - 12.0),
    );
    let mut children = vec![grip_element, tab_element, close_element];
    match state.workspace.data_tab {
        DataTab::Statistics => {
            children.extend(crate::measure_panel::view(ctx, state, content));
        }
        DataTab::Tracks => {
            children.extend(crate::track_panel::view(ctx, state, content));
        }
        DataTab::Colocalization => {
            let body = grana_ui::column()
                .gap(8.0)
                .children([crate::coloc_panel::view(ctx, state)]);
            children.push(
                grana_ui::widget::scroll_list(
                    Key::new("data.scroll.coloc"),
                    Length::Fill,
                    None,
                    0.0,
                    [body],
                )
                .at(content),
            );
        }
        DataTab::Relations => {
            children.push(
                grana_ui::widget::scroll_list(
                    Key::new("data.scroll.relations"),
                    Length::Fill,
                    None,
                    0.0,
                    [crate::relation_panel::view(ctx, state)],
                )
                .at(content),
            );
        }
    }
    let surface = theme
        .surface(Role::Sheet, State::Rest)
        .with_corners(Corners::top(theme.metrics.corner_lg()));
    vec![
        Element::new(UiLayout::column())
            .named("data.panel")
            .at(rect)
            .background(surface)
            .children(children),
    ]
}

fn handle<'a>(
    ctx: &mut BuildContext<'_, Message>,
    rect: Rect,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let label = format!(
        "{} · {}",
        grana_i18n::workspace::data(language),
        state.workspace.data_tab.name(language)
    );
    let corners = Corners::top(theme.metrics.corner_lg());
    let font = theme.font(Level::Label);
    grana_ui::canvas(Length::Fill, rect.height())
        .view(label.clone(), move |label, painter, info| {
            let frame = info.rect;
            let fill = palette
                .surface_container_low()
                .lerp(palette.surface_container_high(), info.hover);
            painter.rect(frame, corners, fill);
            painter.rect(
                Rect::from_center_size(
                    Vec2::new(frame.center().x, frame.min.y + 6.0),
                    Vec2::new(36.0, 4.0),
                ),
                Corners::capsule(),
                palette.surface_container_highest(),
            );
            let style = TextStyle::new(font, palette.on_surface_variant()).aligned(Align::Center);
            let text_width = painter
                .measure(label, TextStyle::new(font, palette.on_surface_variant()))
                .x;
            painter.text_in(
                Rect::from_min_max(
                    Vec2::new(frame.min.x, frame.min.y + 9.0),
                    Vec2::new(frame.max.x, frame.max.y - 2.0),
                ),
                label,
                style,
                Align::Center,
            );
            icon::paint(
                Icon::ChevronUp,
                painter,
                Vec2::new(
                    frame.center().x + text_width * 0.5 + 16.0,
                    frame.min.y + 20.0,
                ),
                14.0,
                palette.on_surface_variant(),
                IconStyle::REGULAR,
            );
        })
        .named("data.handle")
        .at(rect)
        .tooltip(grana_i18n::workspace::open_data(language))
        .cursor(Cursor::Pointing)
        .press(Message::SetDataOpen(true))
}
