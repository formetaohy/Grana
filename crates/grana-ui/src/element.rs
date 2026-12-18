use std::hash::{Hash, Hasher};

use glam::Vec2;

pub(crate) use crate::content::{Content, ContentKind};
use crate::geometry::{Corners, Edges, Rect};
use crate::input::{Button, Cursor, Modifiers};
use crate::paint::Painter;
use crate::style::Surface;
use crate::text::{Align, TextStyle};
use crate::theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(pub u64);

impl Key {
    pub const NONE: Self = Self(0);

    pub fn new(name: impl AsRef<str>) -> Self {
        Self(hash(name.as_ref().as_bytes()))
    }

    pub fn index(name: impl AsRef<str>, index: usize) -> Self {
        Self(mix(hash(name.as_ref().as_bytes()), index as u64))
    }

    pub fn then(self, name: &str) -> Self {
        Self(mix(self.0, hash(name.as_bytes())))
    }

    pub fn with(self, value: u64) -> Self {
        Self(mix(self.0, value))
    }

    pub(crate) fn structural(index: usize) -> Self {
        Self(mix(0x9e37_79b9_7f4a_7c15, index as u64))
    }

    pub fn id(self) -> u64 {
        self.0
    }
}

fn hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn mix(left: u64, right: u64) -> u64 {
    let mut hash = left ^ right.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
    hash ^= hash >> 33;
    hash
}

struct FnvHasher(u64);

impl std::hash::Hasher for FnvHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut hash = self.0;
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.0 = hash;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    Auto,
    Fill,
    Fixed(f32),
    Minimum(f32),
    Maximum(f32),
}

impl Length {
    pub fn resolve(self, available: f32) -> f32 {
        match self {
            Self::Auto | Self::Fill => available,
            Self::Fixed(value) => value,
            Self::Minimum(minimum) => available.max(minimum),
            Self::Maximum(maximum) => available.min(maximum),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub width: Length,
    pub height: Length,
}

impl Size {
    pub(crate) const AUTO: Self = Self::new(Length::Auto, Length::Auto);

    pub const fn new(width: Length, height: Length) -> Self {
        Self { width, height }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub(crate) flow: Flow,
    pub size: Size,
    pub padding: Edges,
    pub gap: f32,
    pub align: Align,
    pub justify: Align,
    pub wrap: bool,
    pub clip: bool,
}

impl Layout {
    pub fn column() -> Self {
        Self {
            flow: Flow::Column,
            size: Size::new(Length::Fill, Length::Auto),
            padding: Edges::ZERO,
            gap: 0.0,
            align: Align::Start,
            justify: Align::Start,
            wrap: false,
            clip: false,
        }
    }

    pub fn row() -> Self {
        Self {
            flow: Flow::Row,
            size: Size::AUTO,
            ..Self::column()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Scroll {
    pub axis: Axis,
    pub length: Length,
    pub content: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Popup {
    pub anchor: Key,
    pub width: f32,
    pub(crate) persistent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Hover,
    Up,
    Leave,
    Cancel,
}

#[derive(Clone, Copy, Debug)]
pub struct Pointer {
    pub position: Vec2,
    pub delta: Vec2,
    pub phase: Phase,
    pub button: Button,
    pub modifiers: Modifiers,
    pub rect: Rect,
}

pub struct CanvasInfo<'a> {
    pub rect: Rect,
    pub theme: &'a Theme,
    pub hover: f32,
    pub press: f32,
    pub engaged: f32,
    pub time: f32,
    pub pointer: Vec2,
    pub inside: bool,
}

pub(crate) type CanvasPaint<'a> = Box<dyn Fn(&mut Painter, CanvasInfo<'_>) + 'a>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CanvasKind {
    #[default]
    None,
    Static,
    Props(u64),
}

pub(crate) struct Canvas<'a> {
    pub kind: CanvasKind,
    pub paint: CanvasPaint<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Content,
    Chrome,
    Popup,
    Hud,
}

impl Layer {
    pub const ALL: [Layer; 4] = [Self::Content, Self::Chrome, Self::Popup, Self::Hud];

    pub(crate) fn index(self) -> usize {
        match self {
            Self::Content => 0,
            Self::Chrome => 1,
            Self::Popup => 2,
            Self::Hud => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Dirty {
    pub geometry: bool,
    pub paint: bool,
    pub focus: bool,
    pub fields: bool,
    pub(crate) popup: bool,
    pub hits: bool,
    pub animate: bool,
    pub modal: bool,
}

impl Dirty {
    pub(crate) const NONE: Self = Self {
        geometry: false,
        paint: false,
        focus: false,
        fields: false,
        popup: false,
        hits: false,
        animate: false,
        modal: false,
    };

    pub(crate) const GEOMETRY: Self = Self {
        geometry: true,
        hits: true,
        ..Self::NONE
    };

    pub(crate) const PAINT: Self = Self {
        paint: true,
        ..Self::NONE
    };

    pub(crate) const FOCUS: Self = Self {
        focus: true,
        hits: true,
        ..Self::NONE
    };

    pub(crate) const INTERACTION: Self = Self {
        paint: true,
        focus: true,
        hits: true,
        ..Self::NONE
    };

    pub(crate) fn union(self, other: Self) -> Self {
        Self {
            geometry: self.geometry | other.geometry,
            paint: self.paint | other.paint,
            focus: self.focus | other.focus,
            fields: self.fields | other.fields,
            popup: self.popup | other.popup,
            hits: self.hits | other.hits,
            animate: self.animate | other.animate,
            modal: self.modal | other.modal,
        }
    }
}

pub struct Element<'a, A> {
    pub(crate) id: Key,
    pub(crate) layout: Layout,
    pub(crate) content: Content,
    pub(crate) interaction: Interaction<A>,
    pub(crate) hover: Option<Box<dyn Fn(bool) -> A>>,
    pub(crate) canvas: Option<Canvas<'a>>,
    pub(crate) children: Vec<Element<'a, A>>,
    pub(crate) background: Option<Surface>,
    pub(crate) hover_surface: Option<Surface>,
    pub(crate) layer: Option<Layer>,
    pub(crate) position: Option<Rect>,
    pub(crate) scroll: Option<Scroll>,
    pub(crate) popup: Option<Popup>,
    pub(crate) tooltip: Option<String>,
    pub(crate) cursor: Option<Cursor>,
    pub(crate) enabled: bool,
    pub(crate) focus_ring: Option<Corners>,
    pub(crate) blocks_pointer: bool,
    pub(crate) modal: bool,
}

impl<'a, A> Element<'a, A> {
    pub fn new(layout: Layout) -> Self {
        Self {
            id: Key::NONE,
            layout,
            content: Content::Empty,
            interaction: Interaction::None,
            hover: None,
            canvas: None,
            children: Vec::new(),
            background: None,
            hover_surface: None,
            layer: None,
            position: None,
            scroll: None,
            popup: None,
            tooltip: None,
            cursor: None,
            enabled: true,
            focus_ring: None,
            blocks_pointer: false,
            modal: false,
        }
    }

    pub fn column() -> Self {
        Self::new(Layout::column())
    }

    pub fn row() -> Self {
        Self::new(Layout::row())
    }

    pub fn key(mut self, key: Key) -> Self {
        self.id = key;
        self
    }

    pub fn named(self, name: &str) -> Self {
        self.key(Key::new(name))
    }

    pub fn width(mut self, width: Length) -> Self {
        self.layout.size.width = width;
        if let Content::Button(button) = &mut self.content {
            button.width = width;
        }
        self
    }

    pub fn height(mut self, height: Length) -> Self {
        self.layout.size.height = height;
        if let (Content::Button(button), Length::Fixed(value)) = (&mut self.content, height) {
            button.height = value;
        }
        self
    }

    pub fn padding(mut self, padding: Edges) -> Self {
        self.layout.padding = padding;
        self
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.layout.gap = gap;
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.layout.align = align;
        self
    }

    pub fn justify(mut self, justify: Align) -> Self {
        self.layout.justify = justify;
        self
    }

    pub fn wrap(mut self) -> Self {
        self.layout.wrap = true;
        self
    }

    pub fn clipped(mut self) -> Self {
        self.layout.clip = true;
        self
    }

    pub fn background(mut self, surface: Surface) -> Self {
        self.background = Some(surface);
        self
    }

    pub fn hover_highlight(mut self, surface: Surface) -> Self {
        self.hover_surface = Some(surface);
        if matches!(self.interaction, Interaction::None) {
            self.interaction = Interaction::Hit;
        }
        self
    }

    pub fn layer(mut self, layer: Layer) -> Self {
        self.layer = Some(layer);
        self
    }

    pub fn at(mut self, rect: Rect) -> Self {
        self.position = Some(rect);
        self
    }

    pub fn scroll(mut self, axis: Axis, length: Length, content: Option<f32>) -> Self {
        self.scroll = Some(Scroll {
            axis,
            length,
            content,
        });
        self
    }

    pub fn popup(mut self, anchor: Key, width: f32) -> Self {
        self.popup = Some(Popup {
            anchor,
            width,
            persistent: false,
        });
        self
    }

    pub fn persistent(mut self) -> Self {
        if let Some(popup) = self.popup.as_mut() {
            popup.persistent = true;
        }
        self
    }

    pub fn tooltip(mut self, tooltip: &str) -> Self {
        self.tooltip = (!tooltip.is_empty()).then(|| tooltip.to_string());
        self
    }

    pub fn cursor(mut self, cursor: Cursor) -> Self {
        self.cursor = Some(cursor);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn focus_ring(mut self, corners: Corners) -> Self {
        self.focus_ring = Some(corners);
        self
    }

    pub fn blocks_pointer(mut self) -> Self {
        self.blocks_pointer = true;
        self
    }

    pub fn modal(mut self) -> Self {
        self.modal = true;
        self
    }

    pub fn shaped(mut self, corners: Corners) -> Self {
        match &mut self.content {
            Content::Button(button) => button.corners = Some(corners),
            Content::IconButton(icon) => icon.corners = Some(corners),
            _ => {}
        }
        self
    }

    pub fn centered(self, height: f32) -> Self {
        Element::column()
            .width(Length::Auto)
            .height(Length::Fixed(height))
            .justify(Align::Center)
            .children([self])
    }

    pub fn children(mut self, children: impl IntoIterator<Item = Element<'a, A>>) -> Self {
        self.children = children.into_iter().collect();
        self
    }

    pub fn view<P>(
        mut self,
        props: P,
        paint: impl Fn(&P, &mut Painter, CanvasInfo<'_>) + 'a,
    ) -> Self
    where
        P: Hash + 'a,
    {
        let mut hasher = FnvHasher(0xcbf2_9ce4_8422_2325);
        props.hash(&mut hasher);
        self.canvas = Some(Canvas {
            kind: CanvasKind::Props(hasher.finish()),
            paint: Box::new(move |painter, info| paint(&props, painter, info)),
        });
        self.content = Content::Canvas;
        self
    }

    pub fn view_static(mut self, paint: impl Fn(&mut Painter, CanvasInfo<'_>) + 'a) -> Self {
        self.canvas = Some(Canvas {
            kind: CanvasKind::Static,
            paint: Box::new(paint),
        });
        self.content = Content::Canvas;
        self
    }

    pub fn press(mut self, action: A) -> Self {
        self.interaction = Interaction::Press(action);
        self
    }

    pub fn on_toggle(mut self, action: impl Fn(bool) -> A + 'static) -> Self {
        self.interaction = Interaction::Toggle {
            action: Box::new(action),
        };
        self
    }

    pub fn on_slide(mut self, action: impl Fn(f32) -> A + 'static) -> Self {
        self.interaction = Interaction::Slider {
            action: Box::new(action),
        };
        self
    }

    pub fn on_range(mut self, action: impl Fn(f32, f32) -> A + 'static) -> Self {
        self.interaction = Interaction::RangeSlider {
            action: Box::new(action),
        };
        self
    }

    pub fn on_segment(mut self, action: impl Fn(usize) -> A + 'static) -> Self {
        self.interaction = Interaction::Segment {
            action: Box::new(action),
        };
        self
    }

    pub fn on_drag_value(mut self, speed: f32, action: impl Fn(f32) -> A + 'static) -> Self {
        self.interaction = Interaction::DragValue {
            speed,
            action: Box::new(action),
        };
        self
    }

    pub fn on_commit(mut self, action: impl Fn(&str) -> A + 'static) -> Self {
        self.interaction = Interaction::Field {
            commit: Some(Box::new(action)),
            submit: None,
            cancel: None,
        };
        self
    }

    pub fn on_submit(mut self, action: impl Fn(&str) -> A + 'static) -> Self {
        self.interaction = Interaction::Field {
            commit: None,
            submit: Some(Box::new(action)),
            cancel: None,
        };
        self
    }

    pub fn on_cancel(mut self, action: impl Fn() -> A + 'static) -> Self {
        if let Interaction::Field { cancel, .. } = &mut self.interaction {
            *cancel = Some(Box::new(action));
        }
        self
    }

    pub fn editing(mut self, editing: bool) -> Self {
        if let Content::Field(field) = &mut self.content {
            field.editing = editing;
        }
        self
    }

    pub fn select_all(mut self) -> Self {
        if let Content::Field(field) = &mut self.content {
            field.select_all = true;
        }
        self
    }

    pub fn error(mut self, error: bool) -> Self {
        if let Content::Field(field) = &mut self.content {
            field.error = error;
        }
        self
    }

    pub fn on_color(mut self, action: impl Fn([f32; 3]) -> A + 'static) -> Self {
        self.interaction = Interaction::Color {
            action: Box::new(action),
        };
        self
    }

    pub fn on_hover(mut self, handler: impl Fn(bool) -> A + 'static) -> Self {
        self.hover = Some(Box::new(handler));
        self
    }

    pub fn on_pointer(mut self, handler: impl Fn(Pointer) -> Option<A> + 'static) -> Self {
        self.interaction = Interaction::Pointer {
            handler: Box::new(handler),
        };
        self
    }

    pub fn on_drag_vector(mut self, handler: impl Fn(Vec2) -> Option<A> + 'static) -> Self {
        self.interaction = Interaction::DragVector {
            handler: Box::new(handler),
        };
        self
    }

    pub fn hit_target(mut self) -> Self {
        self.interaction = Interaction::Hit;
        self
    }

    pub fn on_drag(mut self, axis: Axis, handler: impl Fn(f32) -> Option<A> + 'static) -> Self {
        self.interaction = Interaction::Drag {
            axis,
            handler: Box::new(handler),
        };
        self
    }

    pub(crate) fn with_content(mut self, content: Content) -> Self {
        self.content = content;
        self
    }

    pub(crate) fn into_node(self, key: Key, layer: Layer) -> crate::node::Node<A> {
        let mut node = crate::node::Node::new(
            key,
            self.content.kind(),
            self.layout,
            self.content,
            self.interaction,
        );
        node.background = self.background;
        node.hover_surface = self.hover_surface;
        node.hover = self.hover;
        node.layer = self.layer.unwrap_or(layer);
        node.layer_explicit = self.layer.is_some();
        node.position = self.position;
        node.scroll_spec = self.scroll;
        node.popup_spec = self.popup;
        node.tooltip = self.tooltip;
        node.cursor = self.cursor;
        node.enabled = self.enabled;
        node.focus_ring = self.focus_ring;
        node.blocks_pointer = self.blocks_pointer;
        node.modal = self.modal;
        node.canvas = self
            .canvas
            .as_ref()
            .map_or(CanvasKind::None, |canvas| canvas.kind);
        node
    }

    pub(crate) fn patch(self, node: &mut crate::node::Node<A>) -> Dirty {
        let Self {
            id: _,
            layout,
            content,
            interaction,
            hover,
            canvas: _,
            children: _,
            background,
            hover_surface,
            layer: _,
            position,
            scroll,
            popup,
            tooltip,
            cursor,
            enabled,
            focus_ring,
            blocks_pointer,
            modal,
        } = self;
        let mut dirty = Dirty::NONE;
        if node.popup_spec != popup {
            dirty.popup = true;
        }
        if node.layout != layout
            || node.position != position
            || node.scroll_spec != scroll
            || node.popup_spec != popup
        {
            node.layout = layout;
            node.position = position;
            node.scroll_spec = scroll;
            node.popup_spec = popup;
            dirty = dirty.union(Dirty::GEOMETRY);
        }
        if let Some(changed) = content.dirty_since(&node.content) {
            dirty = dirty.union(changed);
            node.kind = content.kind();
            node.content = content;
        }
        if interaction.is_focusable() != node.interaction.is_focusable() {
            dirty = dirty.union(Dirty::FOCUS);
        }
        if interaction.is_interactive() != node.interaction.is_interactive() {
            dirty.hits = true;
        }
        node.interaction = interaction;
        node.hover = hover;
        if node.background != background {
            node.background = background;
            dirty = dirty.union(Dirty::INTERACTION);
        }
        if node.hover_surface != hover_surface {
            node.hover_surface = hover_surface;
            dirty = dirty.union(Dirty::PAINT);
        }
        if node.tooltip != tooltip {
            node.tooltip = tooltip;
        }
        node.cursor = cursor;
        if node.enabled != enabled {
            node.enabled = enabled;
            dirty = dirty.union(Dirty::INTERACTION);
        }
        if node.focus_ring != focus_ring {
            node.focus_ring = focus_ring;
            dirty = dirty.union(Dirty::PAINT);
        }
        if node.blocks_pointer != blocks_pointer {
            node.blocks_pointer = blocks_pointer;
            dirty.hits = true;
        }
        if node.modal != modal {
            node.modal = modal;
            dirty.modal = true;
        }
        dirty
    }
}

pub(crate) fn animates(content: &Content) -> bool {
    matches!(
        content,
        Content::Toggle(_)
            | Content::Checkbox(_)
            | Content::Slider(_)
            | Content::RangeSlider(_)
            | Content::Segment(_)
            | Content::Tabs(_)
            | Content::ColorPicker(_)
            | Content::Loading(_)
    )
}

pub(crate) type TextAction<A> = Box<dyn Fn(&str) -> A>;

pub(crate) enum Interaction<A> {
    None,
    Press(A),
    Toggle {
        action: Box<dyn Fn(bool) -> A>,
    },
    Slider {
        action: Box<dyn Fn(f32) -> A>,
    },
    RangeSlider {
        action: Box<dyn Fn(f32, f32) -> A>,
    },
    Segment {
        action: Box<dyn Fn(usize) -> A>,
    },
    DragValue {
        speed: f32,
        action: Box<dyn Fn(f32) -> A>,
    },
    Field {
        commit: Option<TextAction<A>>,
        submit: Option<TextAction<A>>,
        cancel: Option<Box<dyn Fn() -> A>>,
    },
    Pointer {
        handler: Box<dyn Fn(Pointer) -> Option<A>>,
    },
    Drag {
        axis: Axis,
        handler: Box<dyn Fn(f32) -> Option<A>>,
    },
    DragVector {
        handler: Box<dyn Fn(Vec2) -> Option<A>>,
    },
    Hit,
    Color {
        action: Box<dyn Fn([f32; 3]) -> A>,
    },
}

impl<A> Interaction<A> {
    pub(crate) fn is_interactive(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub(crate) fn is_focusable(&self) -> bool {
        matches!(
            self,
            Self::Press(_)
                | Self::Toggle { .. }
                | Self::Slider { .. }
                | Self::RangeSlider { .. }
                | Self::Segment { .. }
                | Self::DragValue { .. }
                | Self::Field { .. }
                | Self::Color { .. }
        )
    }
}

pub fn text<'a, A>(value: impl Into<String>, style: TextStyle) -> Element<'a, A> {
    Element::new(Layout {
        size: Size::AUTO,
        ..Layout::row()
    })
    .with_content(Content::Text(crate::content::TextContent {
        text: value.into(),
        style,
    }))
}

pub fn canvas<'a, A>(width: Length, height: f32) -> Element<'a, A> {
    Element::new(Layout {
        size: Size::new(width, Length::Fixed(height)),
        ..Layout::column()
    })
}

pub fn spacer<'a, A>(size: f32) -> Element<'a, A> {
    Element::new(Layout {
        size: Size::new(Length::Fixed(0.0), Length::Fixed(size)),
        ..Layout::column()
    })
    .with_content(Content::Empty)
}

pub(crate) fn extent<'a, A>(axis: Axis, size: f32) -> Element<'a, A> {
    Element::new(Layout {
        size: match axis {
            Axis::Column => Size::new(Length::Fixed(0.0), Length::Fixed(size)),
            Axis::Row => Size::new(Length::Fixed(size), Length::Fixed(0.0)),
        },
        ..Layout::column()
    })
    .with_content(Content::Empty)
}

pub fn place<'a, A>(
    rect: Rect,
    children: impl IntoIterator<Item = Element<'a, A>>,
) -> Element<'a, A> {
    Element::new(Layout {
        flow: Flow::Column,
        size: Size::new(Length::Fixed(rect.width()), Length::Fixed(rect.height())),
        ..Layout::column()
    })
    .at(rect)
    .children(children)
}

pub fn stack<'a, A>(
    rect: Rect,
    clip: bool,
    children: impl IntoIterator<Item = Element<'a, A>>,
) -> Element<'a, A> {
    let mut element = place(rect, children);
    element.layout.clip = clip;
    element
}

pub(crate) fn align_factor(align: Align) -> f32 {
    match align {
        Align::Start | Align::Baseline => 0.0,
        Align::Center => 0.5,
        Align::End => 1.0,
    }
}

pub fn column<'a, A>() -> Element<'a, A> {
    Element::column()
}

pub fn row<'a, A>() -> Element<'a, A> {
    Element::row()
}
