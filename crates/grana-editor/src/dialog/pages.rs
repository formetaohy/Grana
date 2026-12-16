use glam::Vec2;
use grana_ui::{
    Align, Axis, BuildContext, Corners, Cursor, Edges, Element, Icon, IconStyle, Key, Layer,
    Length, Level, Rect, Role, Surface, TextStyle,
};

use crate::Message;

pub(crate) struct Tab {
    pub symbol: Icon,
    pub name: &'static str,
    pub selected: bool,
    pub action: Message,
}

pub(crate) struct Pages<const N: usize> {
    pub key: &'static str,
    pub title: &'static str,
    pub close: &'static str,
    pub tabs: [Tab; N],
    pub open: bool,
}

impl<const N: usize> Pages<N> {
    pub(crate) fn view<'a>(
        self,
        ctx: &mut BuildContext<'_, Message>,
        full: Rect,
        sections: impl FnOnce(&mut BuildContext<'_, Message>) -> Vec<Element<'a, Message>>,
    ) -> Vec<Element<'a, Message>> {
        let key = Key::new(self.key);
        let size = (full.size() - Vec2::splat(48.0)).min(Vec2::new(912.0, 616.0));
        let Some(sheet) = super::sheet(ctx, full, key.then("dialog"), self.open, size) else {
            return Vec::new();
        };
        let theme = *ctx.theme();
        let scrim = super::scrim(
            ctx,
            full,
            &format!("{}.scrim", self.key),
            self.open,
            Layer::Popup,
            Some(Message::DismissModal),
        );
        let title = ctx
            .text(
                self.title,
                TextStyle::new(theme.font(Level::Display), theme.palette.on_surface()),
            )
            .width(Length::Fill);
        let close = ctx
            .icon_button(Icon::Close, 40.0, Role::SurfaceHigh, self.close)
            .key(key.then("close"))
            .enabled(self.open)
            .press(Message::DismissModal);
        let header = grana_ui::row()
            .height(Length::Fixed(40.0))
            .align(Align::Center)
            .children([title, close]);
        let selected = self
            .tabs
            .iter()
            .position(|tab| tab.selected)
            .expect("a sheet has an active tab");
        let rail = grana_ui::column()
            .width(Length::Fixed(200.0))
            .gap(4.0)
            .children(self.tabs.into_iter().enumerate().map(|(index, tab)| {
                let corners = Corners::capsule();
                let palette = theme.palette;
                let (ink, base, hover, style) = if tab.selected {
                    (
                        palette.on_secondary_container(),
                        Surface::fill(palette.secondary_container()).with_corners(corners),
                        palette
                            .secondary_container()
                            .lerp(palette.on_secondary_container(), 0.08),
                        IconStyle::FILLED,
                    )
                } else {
                    (
                        palette.on_surface_variant(),
                        Surface::NONE,
                        palette.surface_container_high(),
                        IconStyle::REGULAR,
                    )
                };
                grana_ui::row()
                    .key(Key::index(self.key, index))
                    .width(Length::Fill)
                    .height(Length::Fixed(50.0))
                    .padding(Edges::symmetric(16.0, 0.0))
                    .gap(12.0)
                    .align(Align::Center)
                    .background(base)
                    .hover_highlight(Surface::fill(hover).with_corners(corners))
                    .cursor(Cursor::Pointing)
                    .focus_ring(corners)
                    .enabled(self.open)
                    .press(tab.action)
                    .children([
                        ctx.icon(tab.symbol, 22.0, ink, style),
                        ctx.text(tab.name, TextStyle::new(theme.font(Level::Title), ink)),
                    ])
            }));
        let content = grana_ui::column()
            .key(Key::index(self.key, selected).then("content"))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Edges {
                right: 8.0,
                ..Edges::ZERO
            })
            .clipped()
            .scroll(Axis::Column, Length::Fill, None)
            .children([grana_ui::column().gap(16.0).children(sections(ctx))]);
        let body = grana_ui::row()
            .width(Length::Fill)
            .height(Length::Fill)
            .gap(24.0)
            .children([rail, content]);
        let dialog = grana_ui::column()
            .at(sheet.rect)
            .named(&format!("{}.sheet", self.key))
            .background(
                Surface::fill(theme.palette.surface_container_low())
                    .with_corners(Corners::all(32.0)),
            )
            .padding(Edges::all(26.0))
            .gap(20.0)
            .clipped()
            .layer(Layer::Popup)
            .blocks_pointer()
            .modal()
            .children([header, body]);
        vec![scrim, dialog]
    }
}
