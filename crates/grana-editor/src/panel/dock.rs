use crate::{Message, Panel, View};
use glam::Vec2;
use grana_ui::{
    Axis, BuildContext, Corners, Element, Icon, Layout as UiLayout, Length, Rect, Role, State,
};

const DOCK_HEADER: f32 = 40.0;

pub(super) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    rect: Rect,
    state: &'a View<'a>,
    panels: Vec<Panel>,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let grip = Rect::from_min_max(rect.min, Vec2::new(rect.max.x, rect.min.y + 10.0));
    let grip_element = grana_ui::canvas(Length::Fill, 10.0)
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
        .cursor(grana_ui::Cursor::ResizeVertical)
        .on_drag(Axis::Column, |delta| Some(Message::SetDockHeight(-delta)));
    let header = Rect::from_min_size(
        rect.min + Vec2::new(14.0, 10.0),
        Vec2::new(rect.width() - 28.0, DOCK_HEADER),
    );
    let close = Rect::from_center_size(
        Vec2::new(header.max.x - 15.0, header.center().y),
        Vec2::splat(30.0),
    );
    let tabs_rect = Rect::from_min_max(header.min, Vec2::new(close.min.x - 10.0, header.max.y));
    let labels = panels
        .iter()
        .map(|panel| panel.name(ctx.language()))
        .collect::<Vec<_>>();
    let panel = state.workspace.navigation.destination();
    let active = panels
        .iter()
        .position(|candidate| *candidate == panel)
        .expect("the visible analysis belongs to this dataset");
    let tabs = crate::view::tabs(ctx, "dock.tabs", &labels, active, move |index| {
        Message::SetPanel(Some(panels[index]))
    })
    .at(Rect::from_min_size(
        Vec2::new(tabs_rect.min.x, header.center().y - 16.0),
        Vec2::new(tabs_rect.width(), 32.0),
    ));
    let close_element = crate::view::icon_button(
        ctx,
        "dock.close",
        Icon::Close,
        30.0,
        Role::SurfaceHigh,
        grana_i18n::panel::close_panel(ctx.language()),
        Message::SetPanel(None),
    )
    .at(close);
    let content = Rect::from_min_max(
        Vec2::new(rect.min.x + 14.0, header.max.y + 8.0),
        Vec2::new(rect.max.x - 14.0, rect.max.y - 12.0),
    );
    let mut children = vec![grip_element, tabs, close_element];
    match panel {
        Panel::Statistics => children.push(clipped(
            content,
            crate::measure_panel::view(ctx, state, content),
        )),
        Panel::Tracks => children.push(clipped(
            content,
            crate::track_panel::view(ctx, state, content),
        )),
        panel => {
            let body = match panel {
                Panel::Colocalization => crate::coloc_panel::view(ctx, state),
                Panel::Relations => crate::relation_panel::view(ctx, state),
                Panel::Annotations => crate::annotation_panel::view(ctx, state),
                Panel::Plate => crate::plate_panel::view(ctx, state, content.width()),
                Panel::Batch => crate::batch_panel::view(ctx, state),
                Panel::Animation => crate::animation_panel::view(ctx, state),
                Panel::Statistics | Panel::Tracks => {
                    unreachable!("statistics and tracks manage their own layout")
                }
            };
            children.push(
                Element::new(UiLayout::column())
                    .key(grana_ui::Key::index("dock.scroll", panel as usize))
                    .at(content)
                    .scroll(Axis::Column, Length::Fill, None)
                    .clipped()
                    .children([body]),
            );
        }
    }
    let surface = theme.surface(Role::Sheet, State::Rest);
    Element::new(UiLayout::column())
        .named("dock")
        .at(rect)
        .background(surface)
        .children(children)
}

fn clipped<'a>(rect: Rect, children: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(UiLayout::column())
        .at(rect)
        .clipped()
        .children(children)
}
