use glam::Vec2;

use crate::color::Color;
use crate::element::{Axis, CanvasInfo, Element, Key, Layout, Length, Size, text};
use crate::geometry::{Corners, Edges, Rect};
use crate::icon::{self, Icon, IconStyle};
use crate::paint::Painter;
use crate::style::{Fill, State, Surface};
use crate::text::{Align, TextStyle};
use crate::theme::{Level, Role, Theme};

const HEADING_HEIGHT: f32 = 24.0;

pub fn card<'a, A>(
    theme: &Theme,
    role: Role,
    padding: Edges,
    gap: f32,
    children: impl IntoIterator<Item = Element<'a, A>>,
) -> Element<'a, A> {
    Element::column()
        .padding(padding)
        .gap(gap)
        .background(theme.surface(role, State::Rest))
        .children(children)
}

pub fn group_surface(theme: &Theme, slot: (usize, usize), active: bool) -> Surface {
    let corners = Corners::group_vertical(
        slot.0,
        slot.1,
        theme.metrics.corner_lg,
        theme.metrics.corner_xs,
        active,
    );
    theme
        .surface(
            if active {
                Role::CardElevated
            } else {
                Role::Card
            },
            State::Rest,
        )
        .with_corners(corners)
}

pub fn group_card<'a, A>(
    theme: &Theme,
    slot: (usize, usize),
    active: bool,
    padding: Edges,
    gap: f32,
    children: impl IntoIterator<Item = Element<'a, A>>,
) -> Element<'a, A> {
    let base = group_surface(theme, slot, active);
    let hover = Surface {
        fill: Fill::Solid(if active {
            theme.palette.surface_container_highest
        } else {
            theme.palette.surface_container_high
        }),
        ..base
    };
    Element::column()
        .padding(padding)
        .gap(gap)
        .background(base)
        .hover_highlight(hover)
        .children(children)
}

pub fn card_title<'a, A>(
    theme: &Theme,
    symbol: Icon,
    title: &str,
    detail: Option<&str>,
) -> Element<'a, A> {
    heading(Heading {
        symbol: Some(symbol),
        title: title.to_string(),
        detail: detail.map(str::to_string),
        title_style: TextStyle::new(theme.font(Level::Title), theme.palette.on_surface)
            .truncating(),
        detail_style: TextStyle::new(theme.font(Level::Caption), theme.palette.on_surface_variant)
            .aligned(Align::Center)
            .truncating(),
        accent: theme.palette.primary,
        pill: theme.palette.surface_container_high,
        pill_height: 20.0,
        inset: 22.0,
    })
}

pub fn section_header<'a, A>(theme: &Theme, title: &str, detail: Option<&str>) -> Element<'a, A> {
    heading(Heading {
        symbol: None,
        title: title.to_uppercase(),
        detail: detail.map(str::to_string),
        title_style: TextStyle::new(
            theme.font(Level::Overline),
            theme.palette.on_surface_variant,
        )
        .truncating(),
        detail_style: TextStyle::new(theme.font(Level::Caption), theme.palette.on_surface_variant)
            .aligned(Align::Center),
        accent: theme.palette.primary,
        pill: theme.palette.surface_container_high,
        pill_height: 19.0,
        inset: 4.0,
    })
}

pub fn form_row<'a, A>(
    theme: &Theme,
    width: f32,
    label: &str,
    content: Element<'a, A>,
) -> Element<'a, A> {
    let style = TextStyle::new(theme.label_font(), theme.palette.on_surface_variant).truncating();
    Element::row()
        .width(Length::Fill)
        .align(Align::Center)
        .children([text(label, style).width(Length::Fixed(width)), content])
}

pub fn empty_state<'a, A>(theme: &Theme, symbol: Icon, title: &str) -> Element<'a, A> {
    let palette = theme.palette;
    let art = Element::column()
        .width(Length::Fixed(44.0))
        .height(Length::Fixed(44.0))
        .align(Align::Center)
        .justify(Align::Center)
        .background(Surface::fill(palette.secondary_container).with_corners(Corners::all(14.0)))
        .children([super::icon::icon(
            symbol,
            22.0,
            palette.on_secondary_container,
            IconStyle::REGULAR,
        )]);
    let card = Element::column()
        .width(Length::Maximum(360.0))
        .padding(Edges::symmetric(24.0, 20.0))
        .gap(10.0)
        .align(Align::Center)
        .background(
            Surface::fill(palette.surface_container)
                .with_corners(Corners::all(theme.metrics.corner_lg)),
        )
        .children([
            art,
            text(
                title,
                TextStyle::new(theme.font(Level::Title), palette.on_surface_variant)
                    .aligned(Align::Center),
            ),
        ]);
    Element::column()
        .width(Length::Fill)
        .align(Align::Center)
        .children([card])
}

#[derive(Clone)]
struct Heading {
    symbol: Option<Icon>,
    title: String,
    detail: Option<String>,
    title_style: TextStyle,
    detail_style: TextStyle,
    accent: Color,
    pill: Color,
    pill_height: f32,
    inset: f32,
}

impl std::hash::Hash for Heading {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.symbol.hash(state);
        self.title.hash(state);
        self.detail.hash(state);
        self.title_style.hash(state);
        self.detail_style.hash(state);
        self.accent.hash(state);
        self.pill.hash(state);
        self.pill_height.to_bits().hash(state);
        self.inset.to_bits().hash(state);
    }
}

fn heading<'a, A>(props: Heading) -> Element<'a, A> {
    Element::new(Layout {
        size: Size::new(Length::Fill, Length::Fixed(HEADING_HEIGHT)),
        ..Layout::column()
    })
    .view(props, paint_heading)
}

fn paint_heading(props: &Heading, painter: &mut Painter, info: CanvasInfo<'_>) {
    let rect = info.rect;
    if let Some(symbol) = props.symbol {
        icon::paint(
            symbol,
            painter,
            Vec2::new(rect.min.x + 9.0, rect.center().y),
            16.0,
            props.accent,
            IconStyle::REGULAR,
        );
    }
    let detail = props
        .detail
        .as_ref()
        .map(|detail| (detail, painter.measure(detail, props.detail_style).x + 14.0));
    let right = match &detail {
        Some((_, width)) => rect.max.x - width - 8.0,
        None => rect.max.x,
    };
    painter.text_in(
        Rect::from_min_max(
            Vec2::new(rect.min.x + props.inset, rect.min.y),
            Vec2::new(right.max(rect.min.x + props.inset), rect.max.y),
        ),
        &props.title,
        props.title_style,
        Align::Center,
    );
    if let Some((detail, width)) = detail {
        let pill = Rect::from_min_size(
            Vec2::new(
                rect.max.x - width,
                rect.center().y - props.pill_height * 0.5,
            ),
            Vec2::new(width, props.pill_height),
        );
        painter.rect(pill, Corners::capsule(), props.pill);
        painter.text_in(pill, detail, props.detail_style, Align::Center);
    }
}

pub fn field_label<'a, A>(theme: &Theme, label: &str) -> Element<'a, A> {
    text(
        label,
        TextStyle::new(theme.label_font(), theme.palette.on_surface_variant()),
    )
}

pub fn progress_row<'a, A>(theme: &Theme, label: &str) -> Element<'a, A> {
    crate::element::row()
        .gap(8.0)
        .align(Align::Center)
        .children([
            super::loading::loading(theme.metrics.spinner),
            super::label::caption(theme, label),
        ])
}

pub fn task_progress<'a, A>(
    theme: &Theme,
    label: &str,
    fraction: f32,
    width: f32,
) -> Element<'a, A> {
    Element::column().width(Length::Fill).gap(6.0).children([
        progress_row(theme, label),
        super::slider::progress(fraction, width),
    ])
}

pub fn list_tile<'a, A>(
    theme: &Theme,
    symbol: Icon,
    title: &str,
    detail: Option<&str>,
    trailing: impl IntoIterator<Item = Element<'a, A>>,
    enabled: bool,
) -> Element<'a, A> {
    const HEIGHT: f32 = 56.0;
    const INSET: f32 = 14.0;
    const GAP: f32 = 12.0;
    const SYMBOL: f32 = 20.0;
    const LINES_GAP: f32 = 1.0;
    let palette = theme.palette;
    let title_color = if enabled {
        palette.on_surface()
    } else {
        palette.on_surface().with_alpha(0.38)
    };
    let detail_color = if enabled {
        palette.outline()
    } else {
        palette.outline().with_alpha(0.38)
    };
    let icon_color = if enabled {
        palette.on_surface_variant()
    } else {
        palette.on_surface_variant().with_alpha(0.38)
    };
    let mut lines =
        vec![text(title, TextStyle::new(theme.font(Level::Body), title_color)).width(Length::Fill)];
    if let Some(detail) = detail {
        lines.push(
            text(
                detail,
                TextStyle::new(theme.font(Level::Monospace), detail_color).truncating(),
            )
            .width(Length::Fill),
        );
    }
    let mut children = vec![
        super::icon::icon(symbol, SYMBOL, icon_color, IconStyle::REGULAR),
        Element::column()
            .width(Length::Fill)
            .gap(LINES_GAP)
            .children(lines),
    ];
    children.extend(trailing);
    crate::element::row()
        .width(Length::Fill)
        .height(Length::Fixed(HEIGHT))
        .padding(Edges::symmetric(INSET, 0.0))
        .gap(GAP)
        .align(Align::Center)
        .children(children)
}

pub fn disclosure<'a, A>(theme: &Theme, title: &str, angle: f32) -> Element<'a, A> {
    let palette = theme.palette;
    let font = theme.font(Level::Label);
    let label = title.to_string();
    let corners = Corners::all(theme.metrics.corner_sm);
    Element::new(Layout {
        size: Size::new(Length::Fill, Length::Fixed(26.0)),
        ..Layout::row()
    })
    .view((label.clone(), angle.to_bits()), move |_, painter, info| {
        let rect = info.rect;
        if info.hover > 0.01 {
            painter.rect(
                rect.expand(2.0),
                corners,
                palette.on_surface().with_alpha(0.08 * info.hover),
            );
        }
        painter.text_in(
            Rect::from_min_max(rect.min, Vec2::new(rect.max.x - 22.0, rect.max.y)),
            &label,
            TextStyle::new(
                font,
                palette
                    .on_surface_variant()
                    .lerp(palette.on_surface(), info.hover),
            ),
            Align::Center,
        );
        icon::chevron(
            painter,
            Vec2::new(rect.max.x - 9.0, rect.center().y),
            16.0,
            std::f32::consts::FRAC_PI_2 * angle,
            palette.outline().lerp(palette.on_surface(), info.hover),
            IconStyle::REGULAR,
        );
    })
}

pub fn scroll_list<'a, A>(
    key: Key,
    height: Length,
    content: Option<f32>,
    gap: f32,
    rows: impl IntoIterator<Item = Element<'a, A>>,
) -> Element<'a, A> {
    Element::new(Layout::column())
        .key(key)
        .gap(gap)
        .scroll(Axis::Column, height, content)
        .clipped()
        .children(rows)
}

pub fn combo<'a, A>(
    theme: &Theme,
    key: Key,
    width: Length,
    popup_width: f32,
    labels: &[String],
    selected: usize,
    message: impl Fn(usize) -> A + 'static,
) -> Element<'a, A> {
    let theme = *theme;
    let shown = labels.get(selected).cloned().unwrap_or_default();
    let height = theme.metrics.control_height;
    let label_font = theme.font(Level::Label);
    let text = theme.palette.on_surface;
    let chevron = theme.palette.on_surface_variant;
    let anchor = Element::new(Layout {
        size: Size::new(width, Length::Fixed(height)),
        ..Layout::row()
    })
    .view(shown, move |value: &String, painter, info| {
        let look = theme
            .surface(Role::Field, State::Rest)
            .lerp(theme.surface(Role::Field, State::Hover), info.hover);
        painter.outlined(info.rect, look.corners, look.fill, look.border);
        painter.text_in(
            Rect::from_min_max(
                Vec2::new(info.rect.min.x + 10.0, info.rect.min.y),
                Vec2::new(info.rect.max.x - 24.0, info.rect.max.y),
            ),
            value,
            TextStyle::new(label_font, text).truncating(),
            Align::Center,
        );
        icon::chevron(
            painter,
            Vec2::new(info.rect.max.x - 12.0, info.rect.center().y),
            16.0,
            std::f32::consts::FRAC_PI_2,
            chevron,
            IconStyle::REGULAR,
        );
    })
    .key(key)
    .hit_target()
    .cursor(crate::input::Cursor::Pointing)
    .focus_ring(Corners::all(theme.metrics.corner_sm));
    let key_name = key.id();
    let mut rows = Vec::with_capacity(labels.len());
    for (index, label) in labels.iter().enumerate() {
        rows.push(
            super::menu_row(&theme, label, index == selected)
                .key(Key::index(key_name.to_string(), index))
                .press(message(index)),
        );
    }
    let popup = crate::popover::popup(key, popup_width.max(120.0), rows);
    Element::column().width(width).children([anchor, popup])
}
