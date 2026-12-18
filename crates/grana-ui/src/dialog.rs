use glam::Vec2;

use crate::element::{Axis, Element, Key, Layer, Length, row, text};
use crate::geometry::{Corners, Edges, Rect};
use crate::icon::Icon;
use crate::motion::Motion;
use crate::style::{Fill, State, Surface};
use crate::text::TextStyle;
use crate::theme::{Level, Role, Theme};
use crate::ui::BuildContext;
use crate::widget;

const CLEARANCE: f32 = 24.0;
const SCRIM: f32 = 0.32;
const NAV_HEIGHT: f32 = 46.0;
const NAV_INSET: f32 = 14.0;
const NAV_GAP: f32 = 10.0;
const NAV_ICON: f32 = 20.0;

pub struct Sheet {
    pub rect: Rect,
    pub surface: Surface,
}

pub fn sheet<A>(
    ctx: &mut BuildContext<'_, A>,
    pane: Rect,
    key: Key,
    open: bool,
    size: Vec2,
) -> Option<Sheet> {
    let spatial = ctx.animate(
        key.then("rise").id(),
        if open { 1.0 } else { 0.0 },
        Motion::spatial_default(),
    );
    if !open && spatial <= 0.005 {
        return None;
    }
    let travel = 0.5 * (pane.height() + size.y) + CLEARANCE;
    let center = pane.center() + Vec2::new(0.0, (1.0 - spatial) * travel);
    Some(Sheet {
        rect: Rect::from_center_size(center, size),
        surface: surface(ctx.theme()),
    })
}

pub fn surface(theme: &Theme) -> Surface {
    let mut sheet = theme.surface(Role::Dialog, State::Rest);
    sheet.fill = Fill::Solid(theme.palette.surface_container_low());
    sheet.corners = Corners::all(theme.metrics.corner_xxl());
    sheet
}

pub fn scrim<A>(
    ctx: &BuildContext<'_, A>,
    pane: Rect,
    name: &str,
    open: bool,
    layer: Layer,
    dismiss: Option<A>,
) -> Element<'static, A> {
    let color = ctx.theme().palette.scrim().with_alpha(SCRIM);
    let element = crate::element::canvas(Length::Fill, pane.height())
        .view_static(move |painter, info| {
            painter.rect(info.rect, Corners::ZERO, color);
        })
        .named(name)
        .at(pane)
        .layer(layer);
    match (open, dismiss) {
        (true, Some(message)) => element.press(message),
        (true, None) => element.hit_target(),
        (false, _) => element,
    }
}

pub fn panel<'a, A>(
    rect: Rect,
    name: &str,
    surface: Surface,
    padding: Edges,
    gap: f32,
    children: impl IntoIterator<Item = Element<'a, A>>,
) -> Element<'a, A> {
    Element::column()
        .at(rect)
        .named(name)
        .background(surface)
        .padding(padding)
        .gap(gap)
        .clipped()
        .layer(Layer::Popup)
        .blocks_pointer()
        .modal()
        .children(children)
}

pub fn header<'a, A>(
    theme: &Theme,
    symbol: Icon,
    title: &str,
    detail: Option<&str>,
    close_key: &str,
    close_tooltip: &str,
    close: Option<A>,
) -> Element<'a, A> {
    let title = widget::card_title(theme, symbol, title, detail).width(Length::Fill);
    let close_button =
        widget::icon_button(Icon::Close, 28.0, Role::SurfaceHigh, close_tooltip).named(close_key);
    let close_button = match close {
        Some(action) => close_button.press(action),
        None => close_button,
    };
    row()
        .width(Length::Fill)
        .align(crate::text::Align::Center)
        .children([title, close_button])
}

pub fn title_header<'a, A>(
    theme: &Theme,
    title: &str,
    detail: Option<&str>,
    close_key: &str,
    close_tooltip: &str,
    close_size: f32,
    close: Option<A>,
) -> Element<'a, A> {
    let mut children = vec![
        text(
            title,
            TextStyle::new(theme.font(Level::Display), theme.palette.on_surface()),
        )
        .width(Length::Fill),
    ];
    if let Some(detail) = detail {
        children.push(
            text(
                detail,
                TextStyle::new(theme.font(Level::Label), theme.palette.on_surface_variant())
                    .truncating(),
            )
            .width(Length::Fill),
        );
    }
    let close_button =
        widget::icon_button(Icon::Close, close_size, Role::SurfaceHigh, close_tooltip)
            .named(close_key);
    children.push(match close {
        Some(action) => close_button.press(action),
        None => close_button,
    });
    row()
        .width(Length::Fill)
        .height(Length::Fixed(close_size))
        .align(crate::text::Align::Center)
        .children(children)
}

pub fn nav_item<'a, A>(
    theme: &Theme,
    key: Key,
    symbol: Icon,
    label: &str,
    selected: bool,
    action: Option<A>,
) -> Element<'a, A> {
    let palette = theme.palette;
    let corners = Corners::capsule();
    let color = if selected {
        palette.on_secondary_container()
    } else {
        palette.on_surface_variant()
    };
    let base = if selected {
        Surface::fill(palette.secondary_container()).with_corners(corners)
    } else {
        Surface::NONE
    };
    let hover = Surface::fill(if selected {
        palette
            .secondary_container()
            .lerp(palette.on_secondary_container(), 0.08)
    } else {
        palette.surface_container_high()
    })
    .with_corners(corners);
    let item = row()
        .key(key)
        .width(Length::Fill)
        .height(Length::Fixed(NAV_HEIGHT))
        .padding(Edges::symmetric(NAV_INSET, 0.0))
        .gap(NAV_GAP)
        .align(crate::text::Align::Center)
        .background(base)
        .hover_highlight(hover)
        .cursor(crate::input::Cursor::Pointing)
        .focus_ring(corners)
        .children([
            widget::icon(
                symbol,
                NAV_ICON,
                color,
                if selected {
                    crate::icon::IconStyle::FILLED
                } else {
                    crate::icon::IconStyle::REGULAR
                },
            ),
            text(
                label.to_string(),
                TextStyle::new(theme.font(Level::Title), color),
            ),
        ]);
    match action {
        Some(action) => item.press(action),
        None => item,
    }
}

pub fn scroll_pane<'a, A>(
    key: Key,
    tail: f32,
    gap: f32,
    sections: impl IntoIterator<Item = Element<'a, A>>,
) -> Element<'a, A> {
    Element::column()
        .key(key)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Edges {
            left: 0.0,
            top: 0.0,
            right: tail,
            bottom: 0.0,
        })
        .clipped()
        .scroll(Axis::Column, Length::Fill, None)
        .children([Element::column()
            .width(Length::Fill)
            .gap(gap)
            .children(sections)])
}
