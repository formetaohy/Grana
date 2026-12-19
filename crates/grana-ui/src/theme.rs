use crate::color::Color;
use crate::geometry::Corners;
use crate::style::{Border, Fill, State, Surface};

mod typography;
pub use typography::{Level, TypeStyle};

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

macro_rules! scale {
    ($name:ident, $ty:ty, $($key:ident : $value:expr),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct $name { $(pub(crate) $key: $ty),+ }
        impl $name {
            const INSTRUMENT: Self = Self { $($key: $value),+ };
            $(pub const fn $key(self) -> $ty { self.$key })+
        }
    };
}

scale!(Palette, Color,
    surface_dim: Color::bytes(10,11,11),
    surface: Color::bytes(16,17,17),
    surface_container_lowest: Color::bytes(12,13,13),
    surface_container_low: Color::bytes(25,26,26),
    surface_container: Color::bytes(32,33,33),
    surface_container_high: Color::bytes(38,39,39),
    surface_container_highest: Color::bytes(55,57,57),
    on_surface: Color::bytes(237,239,239),
    on_surface_variant: Color::bytes(192,196,195),
    outline: Color::bytes(163,166,165),
    outline_variant: Color::bytes(75,78,77),
    primary: Color::bytes(255,100,46),
    on_primary: Color::bytes(22,14,11),
    primary_container: Color::bytes(68,44,34),
    on_primary_container: Color::bytes(255,193,163),
    secondary_container: Color::bytes(62,65,65),
    on_secondary_container: Color::bytes(250,251,250),
    tertiary: Color::bytes(143,213,213),
    tertiary_container: Color::bytes(35,61,61),
    on_tertiary_container: Color::bytes(192,238,237),
    error: Color::bytes(255,134,141),
    error_container: Color::bytes(93,35,43),
    on_error_container: Color::bytes(255,209,214),
    warning: Color::bytes(246,196,104),
    success: Color::bytes(133,218,166),
    scrim: Color::rgba(0.0,0.0,0.0,0.66),
);

impl Palette {
    pub const fn dark() -> Self {
        Self::INSTRUMENT
    }

    pub fn series(self) -> [Color; 6] {
        [
            Color::bytes(132, 188, 255),
            self.tertiary,
            self.warning,
            self.error,
            Color::bytes(200, 162, 251),
            self.success,
        ]
    }
}

scale!(Metrics, f32,
    control_height: 28.0, row_height: 30.0, group_gap: 2.0,
    corner_xs: 2.0, corner_sm: 5.0, corner_md: 7.0,
    corner_lg: 8.0, corner_xl: 12.0, corner_xxl: 14.0,
    slider_track: 2.0, slider_gap: 2.0, slider_handle_width: 3.0, slider_handle_height: 16.0,
    switch_width: 34.0, switch_height: 24.0, spinner: 20.0,
);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub palette: Palette,
    pub metrics: Metrics,
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

impl Theme {
    pub const fn dark() -> Self {
        Self {
            palette: Palette::dark(),
            metrics: Metrics::INSTRUMENT,
        }
    }

    pub fn surface(&self, role: Role, state: State) -> Surface {
        let p = self.palette;
        let m = self.metrics;
        let plate = |fill, radius| Surface {
            fill,
            corners: Corners::all(radius),
            text: p.on_surface,
            border: Border::NONE,
        };
        let glass = |tone: Color, alpha, radius| plate(Fill::Glass(tone.with_alpha(alpha)), radius);
        let disabled = state == State::Disabled;
        let active = matches!(state, State::Selected | State::Pressed);
        let lit = active || state == State::Hover;
        let amount = match state {
            State::Rest | State::Disabled => 0.0,
            State::Hover => 0.075,
            State::Pressed => 0.16,
            State::Selected => 0.11,
        };
        let (base, ink) = match role {
            Role::Sheet => return glass(p.surface_container_low, 0.975, m.corner_xl),
            Role::FloatingToolbar => return glass(p.surface_container_low, 0.945, m.corner_xl),
            Role::Menu => return glass(p.surface_container_high, 0.99, m.corner_lg),
            Role::Dialog => return glass(p.surface_container, 1.0, m.corner_xxl),
            Role::Card => return plate(Fill::Solid(p.surface_container), m.corner_lg),
            Role::CardElevated => return plate(Fill::Solid(p.surface_container_high), m.corner_lg),
            Role::Filled => (p.on_surface, p.surface_dim),
            Role::PrimaryContainer => (p.primary_container, p.on_primary_container),
            Role::Tonal => (p.secondary_container, p.on_secondary_container),
            Role::TertiaryContainer => (p.tertiary_container, p.on_tertiary_container),
            Role::SurfaceHigh => (p.surface_container_highest, p.on_surface),
            Role::Outlined | Role::Standard => (
                Color::TRANSPARENT,
                if lit {
                    p.on_surface
                } else {
                    p.on_surface_variant
                },
            ),
            Role::Destructive | Role::Error => (
                if lit || role == Role::Error {
                    p.error_container
                } else {
                    Color::TRANSPARENT
                },
                if lit { p.on_error_container } else { p.error },
            ),
            Role::Field => (p.surface_container_lowest, p.on_surface),
        };
        let edge = match role {
            Role::Field if active => p.primary,
            Role::Outlined | Role::Field if lit => p.outline,
            Role::Outlined => p.outline_variant,
            Role::Field => p.outline_variant.with_alpha(0.55),
            _ => Color::TRANSPARENT,
        };
        let fill = if base.alpha == 0.0 {
            p.on_surface.with_alpha(amount)
        } else {
            base.lerp(ink, amount)
        };
        Surface {
            fill: Fill::Solid(if disabled {
                fill.with_alpha(fill.alpha * 0.24)
            } else {
                fill
            }),
            corners: Corners::all(if role == Role::Field {
                m.corner_xs
            } else {
                m.corner_sm
            }),
            border: Border {
                width: 1.0,
                color: if disabled {
                    edge.with_alpha(edge.alpha * 0.35)
                } else {
                    edge
                },
            },
            text: if disabled {
                p.on_surface.with_alpha(0.4)
            } else {
                ink
            },
        }
    }
}
