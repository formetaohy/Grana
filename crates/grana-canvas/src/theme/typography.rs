use super::{Color, Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Display,
    Headline,
    Title,
    Body,
    Label,
    Caption,
    Overline,
    Monospace,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeStyle {
    pub(crate) size: f32,
    pub(crate) weight: f32,
    pub(crate) width: f32,
    pub(crate) grade: f32,
    pub(crate) tracking: f32,
    pub(crate) leading: f32,
    pub(crate) monospace: bool,
}

impl TypeStyle {
    pub const fn new(size: f32, weight: f32, leading: f32) -> Self {
        Self {
            size,
            weight,
            leading,
            width: 100.0,
            grade: 0.0,
            tracking: 0.0,
            monospace: false,
        }
    }
    pub fn leading(self) -> f32 {
        self.leading
    }
    pub(crate) const fn with_tracking(self, tracking: f32) -> Self {
        Self { tracking, ..self }
    }
    pub const fn glyph(self, hint: bool) -> grana_graphics::font::GlyphStyle {
        grana_graphics::font::GlyphStyle::new(self.size, self.weight)
            .with_axes(self.width, self.grade)
            .hinted(hint)
    }
    pub const fn medium(self) -> Self {
        Self {
            weight: 500.0,
            ..self
        }
    }
    pub const fn semibold(self) -> Self {
        Self {
            weight: 600.0,
            ..self
        }
    }
}

impl std::hash::Hash for TypeStyle {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        [
            self.size,
            self.weight,
            self.width,
            self.grade,
            self.tracking,
            self.leading,
        ]
        .map(f32::to_bits)
        .hash(state);
        self.monospace.hash(state);
    }
}

impl Theme {
    pub fn text(&self, level: Level) -> Color {
        match level {
            Level::Caption | Level::Overline => self.palette.outline,
            Level::Label => self.palette.on_surface_variant,
            _ => self.palette.on_surface,
        }
    }
    pub const fn font(&self, level: Level) -> TypeStyle {
        match level {
            Level::Display => TypeStyle::new(29.0, 580.0, 35.0).with_tracking(-0.85),
            Level::Headline => TypeStyle::new(17.0, 560.0, 22.0).with_tracking(-0.32),
            Level::Title => TypeStyle::new(13.0, 580.0, 18.0).with_tracking(-0.12),
            Level::Body => TypeStyle::new(12.5, 425.0, 17.0),
            Level::Label => TypeStyle::new(12.0, 510.0, 16.0),
            Level::Caption => TypeStyle::new(11.5, 450.0, 15.0),
            Level::Overline => TypeStyle::new(10.0, 620.0, 14.0).with_tracking(1.15),
            Level::Monospace => TypeStyle {
                monospace: true,
                ..TypeStyle::new(11.0, 475.0, 15.0)
            },
        }
    }
    pub fn button_font(&self) -> TypeStyle {
        self.font(Level::Label)
    }
    pub fn label_font(&self) -> TypeStyle {
        self.font(Level::Caption)
    }
}
