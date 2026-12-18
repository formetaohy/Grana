use crate::color::Color;
use crate::geometry::Corners;
use crate::style::{Border, Fill, State, Surface};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Sheet,
    Dialog,
    FloatingToolbar,
    Menu,
    Card,
    CardElevated,
    Filled,
    PrimaryContainer,
    Tonal,
    TertiaryContainer,
    SurfaceHigh,
    Outlined,
    Standard,
    Destructive,
    Field,
    Error,
}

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
            width: 100.0,
            grade: 0.0,
            tracking: 0.0,
            leading,
            monospace: false,
        }
    }

    pub fn leading(self) -> f32 {
        self.leading
    }

    pub(crate) const fn with_tracking(mut self, tracking: f32) -> Self {
        self.tracking = tracking;
        self
    }

    pub const fn glyph(self, hint: bool) -> grana_text::GlyphStyle {
        grana_text::GlyphStyle::new(self.size, self.weight)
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
        self.size.to_bits().hash(state);
        self.weight.to_bits().hash(state);
        self.width.to_bits().hash(state);
        self.grade.to_bits().hash(state);
        self.tracking.to_bits().hash(state);
        self.leading.to_bits().hash(state);
        self.monospace.hash(state);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub(crate) surface_dim: Color,
    pub(crate) surface: Color,
    pub(crate) surface_bright: Color,
    pub(crate) surface_container_lowest: Color,
    pub(crate) surface_container_low: Color,
    pub(crate) surface_container: Color,
    pub(crate) surface_container_high: Color,
    pub(crate) surface_container_highest: Color,
    pub(crate) on_surface: Color,
    pub(crate) on_surface_variant: Color,
    pub(crate) outline: Color,
    pub(crate) outline_variant: Color,
    pub(crate) primary: Color,
    pub(crate) on_primary: Color,
    pub(crate) primary_container: Color,
    pub(crate) on_primary_container: Color,
    pub(crate) secondary: Color,
    pub(crate) on_secondary: Color,
    pub(crate) secondary_container: Color,
    pub(crate) on_secondary_container: Color,
    pub(crate) tertiary: Color,
    pub(crate) on_tertiary: Color,
    pub(crate) tertiary_container: Color,
    pub(crate) on_tertiary_container: Color,
    pub(crate) error: Color,
    pub(crate) on_error: Color,
    pub(crate) error_container: Color,
    pub(crate) on_error_container: Color,
    pub(crate) warning: Color,
    pub(crate) success: Color,
    pub(crate) scrim: Color,
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            surface_dim: Color::bytes(9, 11, 16),
            surface: Color::bytes(15, 18, 24),
            surface_bright: Color::bytes(52, 57, 70),
            surface_container_lowest: Color::bytes(7, 9, 13),
            surface_container_low: Color::bytes(22, 26, 35),
            surface_container: Color::bytes(28, 33, 44),
            surface_container_high: Color::bytes(38, 44, 58),
            surface_container_highest: Color::bytes(49, 56, 72),
            on_surface: Color::bytes(226, 228, 236),
            on_surface_variant: Color::bytes(194, 198, 212),
            outline: Color::bytes(140, 144, 159),
            outline_variant: Color::bytes(66, 71, 84),
            primary: Color::bytes(168, 199, 250),
            on_primary: Color::bytes(6, 46, 111),
            primary_container: Color::bytes(8, 66, 160),
            on_primary_container: Color::bytes(211, 227, 253),
            secondary: Color::bytes(190, 198, 220),
            on_secondary: Color::bytes(40, 48, 65),
            secondary_container: Color::bytes(51, 68, 94),
            on_secondary_container: Color::bytes(216, 226, 255),
            tertiary: Color::bytes(120, 243, 224),
            on_tertiary: Color::bytes(0, 55, 49),
            tertiary_container: Color::bytes(0, 80, 71),
            on_tertiary_container: Color::bytes(156, 242, 228),
            error: Color::bytes(242, 184, 181),
            on_error: Color::bytes(96, 20, 16),
            error_container: Color::bytes(140, 29, 24),
            on_error_container: Color::bytes(249, 222, 220),
            warning: Color::bytes(255, 185, 81),
            success: Color::bytes(109, 213, 140),
            scrim: Color::rgba(0.0, 0.0, 0.0, 0.62),
        }
    }

    pub fn surface_dim(self) -> Color {
        self.surface_dim
    }

    pub fn surface(self) -> Color {
        self.surface
    }

    pub fn surface_container_lowest(self) -> Color {
        self.surface_container_lowest
    }

    pub fn surface_container_low(self) -> Color {
        self.surface_container_low
    }

    pub fn surface_container(self) -> Color {
        self.surface_container
    }

    pub fn surface_container_high(self) -> Color {
        self.surface_container_high
    }

    pub fn surface_container_highest(self) -> Color {
        self.surface_container_highest
    }

    pub fn on_surface(self) -> Color {
        self.on_surface
    }

    pub fn on_surface_variant(self) -> Color {
        self.on_surface_variant
    }

    pub fn outline(self) -> Color {
        self.outline
    }

    pub fn outline_variant(self) -> Color {
        self.outline_variant
    }

    pub fn primary(self) -> Color {
        self.primary
    }

    pub fn on_primary(self) -> Color {
        self.on_primary
    }

    pub fn primary_container(self) -> Color {
        self.primary_container
    }

    pub fn on_primary_container(self) -> Color {
        self.on_primary_container
    }

    pub fn secondary_container(self) -> Color {
        self.secondary_container
    }

    pub fn on_secondary_container(self) -> Color {
        self.on_secondary_container
    }

    pub fn tertiary(self) -> Color {
        self.tertiary
    }

    pub fn tertiary_container(self) -> Color {
        self.tertiary_container
    }

    pub fn on_tertiary_container(self) -> Color {
        self.on_tertiary_container
    }

    pub fn error(self) -> Color {
        self.error
    }

    pub fn error_container(self) -> Color {
        self.error_container
    }

    pub fn on_error_container(self) -> Color {
        self.on_error_container
    }

    pub fn warning(self) -> Color {
        self.warning
    }

    pub fn success(self) -> Color {
        self.success
    }

    pub fn scrim(self) -> Color {
        self.scrim
    }

    pub fn series(self) -> [Color; 6] {
        [
            self.primary,
            self.tertiary,
            self.warning,
            self.error,
            Color::bytes(216, 180, 254),
            Color::bytes(109, 213, 140),
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub(crate) control_height: f32,
    pub(crate) row_height: f32,
    pub(crate) group_gap: f32,
    pub(crate) corner_xs: f32,
    pub(crate) corner_sm: f32,
    pub(crate) corner_md: f32,
    pub(crate) corner_lg: f32,
    pub(crate) corner_xl: f32,
    pub(crate) corner_xxl: f32,
    pub(crate) slider_track: f32,
    pub(crate) slider_gap: f32,
    pub(crate) slider_handle_width: f32,
    pub(crate) slider_handle_height: f32,
    pub(crate) switch_width: f32,
    pub(crate) switch_height: f32,
    pub(crate) spinner: f32,
}

impl Metrics {
    pub fn control_height(self) -> f32 {
        self.control_height
    }

    pub fn group_gap(self) -> f32 {
        self.group_gap
    }

    pub fn corner_xs(self) -> f32 {
        self.corner_xs
    }

    pub fn corner_sm(self) -> f32 {
        self.corner_sm
    }

    pub fn corner_md(self) -> f32 {
        self.corner_md
    }

    pub fn corner_lg(self) -> f32 {
        self.corner_lg
    }

    pub fn corner_xl(self) -> f32 {
        self.corner_xl
    }

    pub fn corner_xxl(self) -> f32 {
        self.corner_xxl
    }

    pub fn slider_track(self) -> f32 {
        self.slider_track
    }

    pub fn slider_gap(self) -> f32 {
        self.slider_gap
    }

    pub fn switch_width(self) -> f32 {
        self.switch_width
    }

    pub(crate) const fn expressive() -> Self {
        Self {
            control_height: 30.0,
            row_height: 32.0,
            group_gap: 2.0,
            corner_xs: 4.0,
            corner_sm: 8.0,
            corner_md: 12.0,
            corner_lg: 16.0,
            corner_xl: 20.0,
            corner_xxl: 28.0,
            slider_track: 14.0,
            slider_gap: 5.0,
            slider_handle_width: 4.0,
            slider_handle_height: 22.0,
            switch_width: 40.0,
            switch_height: 22.0,
            spinner: 20.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Typography {
    pub(crate) display: TypeStyle,
    pub(crate) headline: TypeStyle,
    pub(crate) title: TypeStyle,
    pub(crate) body: TypeStyle,
    pub(crate) label: TypeStyle,
    pub(crate) caption: TypeStyle,
    pub(crate) overline: TypeStyle,
    pub(crate) monospace: TypeStyle,
}

impl Typography {
    pub(crate) const fn expressive() -> Self {
        Self {
            display: TypeStyle {
                size: 22.0,
                weight: 700.0,
                width: 108.0,
                grade: 0.0,
                tracking: -0.2,
                leading: 28.0,
                monospace: false,
            },
            headline: TypeStyle {
                size: 15.0,
                weight: 650.0,
                width: 104.0,
                grade: 0.0,
                tracking: 0.0,
                leading: 20.0,
                monospace: false,
            },
            title: TypeStyle {
                size: 13.0,
                weight: 600.0,
                width: 102.0,
                grade: 0.0,
                tracking: 0.0,
                leading: 18.0,
                monospace: false,
            },
            body: TypeStyle {
                size: 12.5,
                weight: 400.0,
                width: 100.0,
                grade: 0.0,
                tracking: 0.0,
                leading: 17.0,
                monospace: false,
            },
            label: TypeStyle {
                size: 12.0,
                weight: 550.0,
                width: 100.0,
                grade: 20.0,
                tracking: 0.1,
                leading: 16.0,
                monospace: false,
            },
            caption: TypeStyle {
                size: 11.0,
                weight: 450.0,
                width: 100.0,
                grade: 0.0,
                tracking: 0.1,
                leading: 14.5,
                monospace: false,
            },
            overline: TypeStyle {
                size: 10.0,
                weight: 650.0,
                width: 106.0,
                grade: 25.0,
                tracking: 0.65,
                leading: 13.5,
                monospace: false,
            },
            monospace: TypeStyle {
                size: 11.0,
                weight: 450.0,
                width: 100.0,
                grade: 0.0,
                tracking: 0.0,
                leading: 15.0,
                monospace: true,
            },
        }
    }

    pub fn style(&self, level: Level) -> TypeStyle {
        match level {
            Level::Display => self.display,
            Level::Headline => self.headline,
            Level::Title => self.title,
            Level::Body => self.body,
            Level::Label => self.label,
            Level::Caption => self.caption,
            Level::Overline => self.overline,
            Level::Monospace => self.monospace,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub palette: Palette,
    pub(crate) typography: Typography,
    pub metrics: Metrics,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            palette: Palette::dark(),
            typography: Typography::expressive(),
            metrics: Metrics::expressive(),
        }
    }

    pub fn text(&self, level: Level) -> Color {
        match level {
            Level::Display | Level::Headline | Level::Title | Level::Body => {
                self.palette.on_surface
            }
            Level::Label | Level::Monospace => self.palette.on_surface_variant,
            Level::Caption | Level::Overline => self.palette.outline,
        }
    }

    pub fn font(&self, level: Level) -> TypeStyle {
        self.typography.style(level)
    }

    pub fn button_font(&self) -> TypeStyle {
        self.typography.label
    }

    pub fn label_font(&self) -> TypeStyle {
        self.typography.caption
    }

    pub fn surface(&self, role: Role, state: State) -> Surface {
        let p = self.palette;
        let m = self.metrics;
        let disabled = state == State::Disabled;
        let hovered = state == State::Hover;
        let pressed = state == State::Pressed;
        let selected = state == State::Selected;
        let button_corners = if pressed {
            Corners::all(m.corner_sm)
        } else if selected {
            Corners::all(m.corner_md)
        } else {
            Corners::capsule()
        };
        let lift = |base: Color, on: Color| {
            if disabled {
                base.with_alpha(0.38)
            } else if pressed {
                base.lerp(on, 0.16)
            } else if hovered || selected {
                base.lerp(on, 0.10)
            } else {
                base
            }
        };
        match role {
            Role::Sheet => Surface {
                fill: Fill::Solid(p.surface_container_low),
                corners: Corners::all(m.corner_xl),
                border: Border::NONE,
                text: p.on_surface,
            },
            Role::Dialog => Surface {
                fill: Fill::Solid(p.surface_container_high),
                corners: Corners::all(m.corner_xxl),
                border: Border::NONE,
                text: p.on_surface,
            },
            Role::FloatingToolbar => Surface {
                fill: Fill::Solid(p.surface_container),
                corners: Corners::capsule(),
                border: Border::NONE,
                text: p.on_surface,
            },
            Role::Menu => Surface {
                fill: Fill::Solid(p.surface_container_high),
                corners: Corners::all(m.corner_md),
                border: Border::NONE,
                text: p.on_surface,
            },
            Role::Card => Surface {
                fill: Fill::Solid(p.surface_container),
                corners: Corners::all(m.corner_lg),
                border: Border::NONE,
                text: p.on_surface,
            },
            Role::CardElevated => Surface {
                fill: Fill::Solid(p.surface_container_high),
                corners: Corners::all(m.corner_lg),
                border: Border::NONE,
                text: p.on_surface,
            },
            Role::Filled => Surface {
                fill: Fill::Solid(lift(p.primary, p.on_primary)),
                corners: button_corners,
                border: Border::NONE,
                text: if disabled {
                    p.on_surface.with_alpha(0.38)
                } else {
                    p.on_primary
                },
            },
            Role::PrimaryContainer => Surface {
                fill: Fill::Solid(lift(p.primary_container, p.on_primary_container)),
                corners: button_corners,
                border: Border::NONE,
                text: if disabled {
                    p.on_surface.with_alpha(0.38)
                } else {
                    p.on_primary_container
                },
            },
            Role::Tonal => Surface {
                fill: Fill::Solid(lift(p.secondary_container, p.on_secondary_container)),
                corners: button_corners,
                border: Border::NONE,
                text: if disabled {
                    p.on_surface.with_alpha(0.38)
                } else {
                    p.on_secondary_container
                },
            },
            Role::TertiaryContainer => Surface {
                fill: Fill::Solid(lift(p.tertiary_container, p.on_tertiary_container)),
                corners: button_corners,
                border: Border::NONE,
                text: if disabled {
                    p.on_surface.with_alpha(0.38)
                } else {
                    p.on_tertiary_container
                },
            },
            Role::SurfaceHigh => Surface {
                fill: Fill::Solid(lift(p.surface_container_high, p.on_surface)),
                corners: button_corners,
                border: Border::NONE,
                text: if disabled {
                    p.on_surface.with_alpha(0.38)
                } else {
                    p.on_surface
                },
            },
            Role::Outlined => Surface {
                fill: Fill::Solid(if pressed {
                    p.on_surface.with_alpha(0.12)
                } else if hovered || selected {
                    p.on_surface.with_alpha(0.08)
                } else {
                    Color::TRANSPARENT
                }),
                corners: button_corners,
                border: Border {
                    width: 1.0,
                    color: if disabled {
                        p.outline_variant.with_alpha(0.38)
                    } else if hovered || pressed {
                        p.outline
                    } else {
                        p.outline_variant
                    },
                },
                text: if disabled {
                    p.on_surface.with_alpha(0.38)
                } else {
                    p.on_surface_variant.lerp(
                        p.on_surface,
                        if hovered || pressed || selected {
                            1.0
                        } else {
                            0.0
                        },
                    )
                },
            },
            Role::Standard => Surface {
                fill: Fill::Solid(if disabled {
                    Color::TRANSPARENT
                } else if pressed {
                    p.on_surface.with_alpha(0.14)
                } else if hovered || selected {
                    p.on_surface.with_alpha(0.09)
                } else {
                    Color::TRANSPARENT
                }),
                corners: button_corners,
                border: Border::NONE,
                text: if disabled {
                    p.on_surface.with_alpha(0.38)
                } else if hovered || pressed || selected {
                    p.on_surface
                } else {
                    p.on_surface_variant
                },
            },
            Role::Destructive => Surface {
                fill: Fill::Solid(if disabled {
                    Color::TRANSPARENT
                } else if pressed {
                    p.error_container.with_alpha(0.92)
                } else if hovered || selected {
                    p.error_container.with_alpha(0.68)
                } else {
                    Color::TRANSPARENT
                }),
                corners: button_corners,
                border: Border::NONE,
                text: if disabled {
                    p.on_surface.with_alpha(0.38)
                } else if hovered || pressed {
                    p.on_error_container
                } else {
                    p.on_surface_variant
                },
            },
            Role::Field => Surface {
                fill: Fill::Solid(if disabled {
                    p.surface_container_highest.with_alpha(0.45)
                } else if pressed || selected {
                    p.surface_container_highest.lerp(p.primary, 0.10)
                } else if hovered {
                    p.surface_container_highest.lerp(p.on_surface, 0.06)
                } else {
                    p.surface_container_highest
                }),
                corners: Corners::all(m.corner_sm),
                border: Border {
                    width: 1.0,
                    color: if pressed || selected {
                        p.primary.with_alpha(0.75)
                    } else {
                        Color::TRANSPARENT
                    },
                },
                text: if disabled {
                    p.on_surface.with_alpha(0.38)
                } else {
                    p.on_surface
                },
            },
            Role::Error => Surface {
                fill: Fill::Solid(if disabled {
                    Color::TRANSPARENT
                } else if pressed {
                    p.error_container.with_alpha(0.85)
                } else if hovered {
                    p.error_container.with_alpha(0.55)
                } else {
                    p.error_container.with_alpha(0.28)
                }),
                corners: button_corners,
                border: Border::NONE,
                text: if disabled {
                    p.on_surface.with_alpha(0.38)
                } else if hovered || pressed {
                    p.on_error_container
                } else {
                    p.error
                },
            },
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}
