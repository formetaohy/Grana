use crate::{Histogram, Intensity, Ramp};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    position: f32,
    color: [f32; 3],
    opacity: f32,
}

impl Stop {
    pub fn new(position: f32, color: [f32; 3], opacity: f32) -> Self {
        assert!(
            (0.0..=1.0).contains(&position),
            "stop position must lie in the unit interval"
        );
        assert!(
            (0.0..=1.0).contains(&opacity),
            "stop opacity must lie in the unit interval"
        );
        assert!(
            color.iter().all(|channel| (0.0..=1.0).contains(channel)),
            "stop color must be an srgb triple"
        );
        Self {
            position,
            color,
            opacity,
        }
    }

    pub fn position(self) -> f32 {
        self.position
    }

    pub fn color(self) -> [f32; 3] {
        self.color
    }

    pub fn opacity(self) -> f32 {
        self.opacity
    }

    pub fn set_position(&mut self, position: f32) {
        assert!(
            (0.0..=1.0).contains(&position),
            "stop position must lie in the unit interval"
        );
        self.position = position;
    }

    pub fn set_color(&mut self, color: [f32; 3]) {
        assert!(
            color.iter().all(|channel| (0.0..=1.0).contains(channel)),
            "stop color must be an srgb triple"
        );
        self.color = color;
    }

    pub fn set_opacity(&mut self, opacity: f32) {
        assert!(
            (0.0..=1.0).contains(&opacity),
            "stop opacity must lie in the unit interval"
        );
        self.opacity = opacity;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TransferFunction {
    Ramp { stops: Vec<Stop> },
    Table { colors: Vec<[f32; 3]> },
    Identity,
}

impl TransferFunction {
    pub fn new(mut stops: Vec<Stop>) -> Self {
        assert!(
            !stops.is_empty(),
            "a transfer function needs at least one stop"
        );
        sort(&mut stops);
        Self::Ramp { stops }
    }

    pub fn tinted(tint: [f32; 3]) -> Self {
        assert!(
            tint.iter().all(|channel| (0.0..=1.0).contains(channel)),
            "a channel tint is an srgb triple"
        );
        Self::new(
            profile(tint)
                .into_iter()
                .map(|(position, color, opacity)| Stop::new(position, color, opacity))
                .collect(),
        )
    }

    pub fn emissive(tint: [f32; 3]) -> Self {
        assert!(
            tint.iter().all(|channel| (0.0..=1.0).contains(channel)),
            "a channel tint is an srgb triple"
        );
        let linear = srgb_to_linear(tint);
        let steps = 32;
        Self::new(
            (0..=steps)
                .map(|index| {
                    let position = index as f32 / steps as f32;
                    let decoded = srgb_component_to_linear(position);
                    let color = [0, 1, 2].map(|axis| linear_to_srgb(linear[axis] * decoded));
                    Stop::new(position, color, 0.0)
                })
                .collect(),
        )
    }

    pub fn anchored(tint: [f32; 3], background: f32, ramp: Ramp) -> Self {
        assert!(
            (0.0..=1.0).contains(&background),
            "a background position lies in the unit interval"
        );
        let upward = ramp == Ramp::Ascending;
        let reach = if upward { 1.0 - background } else { background };
        if reach <= 0.0 {
            return Self::tinted(tint);
        }
        let sign = if upward { 1.0 } else { -1.0 };
        Self::new(
            profile(tint)
                .into_iter()
                .map(|(position, color, opacity)| {
                    let anchor = background + sign * position * reach;
                    Stop::new(anchor.clamp(0.0, 1.0), color, opacity)
                })
                .collect(),
        )
    }

    pub fn reversed(&self) -> Option<Self> {
        let stops = self.stops()?;
        let first = stops.first()?;
        let last = stops.last()?;
        if first.position() >= last.position() {
            return None;
        }
        let span = first.position() + last.position();
        let mut next = stops.to_vec();
        for stop in &mut next {
            stop.set_position((span - stop.position()).clamp(0.0, 1.0));
        }
        Some(Self::new(next))
    }

    pub fn retinted(&self, from: [f32; 3], to: [f32; 3]) -> Option<Self> {
        let Self::Ramp { stops } = self else {
            return None;
        };
        Some(Self::new(
            stops
                .iter()
                .map(|stop| {
                    Stop::new(
                        stop.position(),
                        gain(stop.color(), from, to),
                        stop.opacity(),
                    )
                })
                .collect(),
        ))
    }

    pub fn grayscale() -> Self {
        Self::new(vec![
            Stop::new(0.00, [0.00, 0.00, 0.00], 0.00),
            Stop::new(0.30, [0.45, 0.45, 0.45], 0.10),
            Stop::new(0.70, [0.85, 0.85, 0.85], 0.45),
            Stop::new(1.00, [1.00, 1.00, 1.00], 1.00),
        ])
    }

    pub fn indexed(colors: impl Into<Vec<[f32; 3]>>) -> Self {
        let colors = colors.into();
        assert!(
            colors.len() >= 2,
            "an indexed transfer function holds at least two colours"
        );
        assert!(
            colors
                .iter()
                .flatten()
                .all(|channel| (0.0..=1.0).contains(channel)),
            "an indexed transfer function entry is an srgb triple"
        );
        Self::Table { colors }
    }

    pub fn identity() -> Self {
        Self::Identity
    }

    pub fn is_identity(&self) -> bool {
        matches!(self, Self::Identity)
    }

    pub fn digest(&self) -> u64 {
        let mut value = 0x6a09_e667_f3bc_c909u64;
        let mut mix = |word: u64| {
            value = (value ^ word)
                .wrapping_mul(0x0000_0100_0000_01b3)
                .rotate_left(23);
        };
        match self {
            Self::Ramp { stops } => {
                mix(1);
                mix(stops.len() as u64);
                for stop in stops {
                    mix(u64::from(stop.position.to_bits()));
                    mix(u64::from(stop.opacity.to_bits()));
                    for component in stop.color {
                        mix(u64::from(component.to_bits()));
                    }
                }
            }
            Self::Table { colors } => {
                mix(2);
                mix(colors.len() as u64);
                for color in colors {
                    for component in color {
                        mix(u64::from(component.to_bits()));
                    }
                }
            }
            Self::Identity => mix(3),
        }
        value ^ (value >> 31)
    }

    pub fn stops(&self) -> Option<&[Stop]> {
        match self {
            Self::Ramp { stops } => Some(stops),
            Self::Table { .. } | Self::Identity => None,
        }
    }

    pub fn colors(&self) -> &[[f32; 3]] {
        match self {
            Self::Ramp { .. } | Self::Identity => &[],
            Self::Table { colors } => colors,
        }
    }

    pub(crate) fn ramp_mut(&mut self) -> Option<&mut Vec<Stop>> {
        match self {
            Self::Ramp { stops } => Some(stops),
            Self::Table { .. } | Self::Identity => None,
        }
    }

    pub fn add_stop(&mut self, stop: Stop) -> bool {
        let Some(stops) = self.ramp_mut() else {
            return false;
        };
        stops.push(stop);
        sort(stops);
        true
    }

    pub fn remove_stop(&mut self, index: usize) -> bool {
        let Some(stops) = self.ramp_mut() else {
            return false;
        };
        if stops.len() <= 1 || index >= stops.len() {
            return false;
        }
        stops.remove(index);
        true
    }

    pub fn lut(&self, size: usize) -> Vec<[f32; 4]> {
        assert!(size >= 2, "a lookup table needs at least two entries");
        match self {
            Self::Ramp { stops } => {
                let last = (size - 1) as f32;
                (0..size)
                    .map(|index| ramp_entry(stops, index as f32 / last))
                    .collect()
            }
            Self::Table { colors } => (0..size)
                .map(|index| {
                    let entry = index * colors.len() / size;
                    let [red, green, blue] = srgb_to_linear(colors[entry]);
                    [red, green, blue, f32::from(u8::from(entry > 0))]
                })
                .collect(),
            Self::Identity => (0..size)
                .map(|index| {
                    let [red, green, blue] = srgb_to_linear(identity_color(index as u32));
                    [red, green, blue, f32::from(u8::from(index > 0))]
                })
                .collect(),
        }
    }

    pub fn table_len(&self) -> Option<usize> {
        match self {
            Self::Ramp { .. } | Self::Identity => None,
            Self::Table { colors } => Some(colors.len()),
        }
    }

    pub fn lut_mapped(&self, size: usize, curve: &DisplayCurve) -> Vec<[f32; 4]> {
        assert!(size > 0, "a mapped lookup table holds at least one entry");
        let lut = self.lut(size);
        if curve.identity() || matches!(self, Self::Table { .. } | Self::Identity) {
            return lut;
        }
        let last = (size - 1) as f32;
        (0..size)
            .map(|index| {
                let position = curve.forward((index as f32 + 0.5) / size as f32) * last;
                let lower = position.floor().clamp(0.0, last) as usize;
                let upper = (lower + 1).min(size - 1);
                let fraction = (position - lower as f32).clamp(0.0, 1.0);
                [
                    lerp(lut[lower][0], lut[upper][0], fraction),
                    lerp(lut[lower][1], lut[upper][1], fraction),
                    lerp(lut[lower][2], lut[upper][2], fraction),
                    lerp(lut[lower][3], lut[upper][3], fraction),
                ]
            })
            .collect()
    }
}

pub const GAMMA_MINIMUM: f32 = 0.1;

pub const GAMMA_MAXIMUM: f32 = 4.0;

pub struct DisplayCurve<'a> {
    window: Intensity,
    gamma: f32,
    cdf_low: f64,
    cdf_high: f64,
    equalized: bool,
    histogram: Option<&'a Histogram>,
}

impl<'a> DisplayCurve<'a> {
    pub fn new(
        window: Intensity,
        gamma: f32,
        equalized: bool,
        histogram: Option<&'a Histogram>,
    ) -> Self {
        assert!(
            gamma.is_finite() && gamma > 0.0,
            "a display gamma is a positive finite value"
        );
        let (cdf_low, cdf_high, equalized) = match (equalized, histogram) {
            (true, Some(held)) if window.span() > 0.0 => {
                let low = held.cdf(window.min());
                let high = held.cdf(window.max());
                (low, high, high > low)
            }
            _ => (0.0, 1.0, false),
        };
        Self {
            window,
            gamma,
            cdf_low,
            cdf_high,
            equalized,
            histogram,
        }
    }

    pub fn identity(&self) -> bool {
        self.gamma == 1.0 && !self.equalized
    }

    pub fn forward(&self, position: f32) -> f32 {
        let position = position.clamp(0.0, 1.0);
        let equalized = if self.equalized {
            let held = self
                .histogram
                .expect("an equalizing curve holds a histogram")
                .cdf(self.window.min() + position * self.window.span());
            ((held - self.cdf_low) / (self.cdf_high - self.cdf_low)).clamp(0.0, 1.0) as f32
        } else {
            position
        };
        if self.gamma == 1.0 {
            equalized
        } else {
            equalized.powf(self.gamma)
        }
    }
}

fn profile(tint: [f32; 3]) -> [(f32, [f32; 3], f32); 5] {
    let dim = |factor: f32| [tint[0] * factor, tint[1] * factor, tint[2] * factor];
    let lighten = |amount: f32| {
        [
            tint[0] + (1.0 - tint[0]) * amount,
            tint[1] + (1.0 - tint[1]) * amount,
            tint[2] + (1.0 - tint[2]) * amount,
        ]
    };
    [
        (0.00, [0.0, 0.0, 0.0], 0.00),
        (0.25, dim(0.35), 0.04),
        (0.50, dim(0.75), 0.22),
        (0.75, tint, 0.55),
        (1.00, lighten(0.45), 1.00),
    ]
}

fn gain(color: [f32; 3], from: [f32; 3], to: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|component| {
        if from[component] > 0.0 {
            (color[component] * to[component] / from[component]).clamp(0.0, 1.0)
        } else if color[component] > 0.0 {
            to[component]
        } else {
            0.0
        }
    })
}

fn ramp_entry(stops: &[Stop], position: f32) -> [f32; 4] {
    let right = stops.partition_point(|stop| stop.position < position);
    let (left, right) = match right {
        0 => (&stops[0], &stops[0]),
        index if index >= stops.len() => (
            stops.last().expect("a transfer function is never empty"),
            stops.last().expect("a transfer function is never empty"),
        ),
        index => (&stops[index - 1], &stops[index]),
    };
    let span = right.position - left.position;
    let t = if span > 0.0 {
        ((position - left.position) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let color = [
        lerp(left.color[0], right.color[0], t),
        lerp(left.color[1], right.color[1], t),
        lerp(left.color[2], right.color[2], t),
    ];
    let [red, green, blue] = srgb_to_linear(color);
    [red, green, blue, lerp(left.opacity, right.opacity, t)]
}

fn sort(stops: &mut [Stop]) {
    stops.sort_by(|left, right| {
        left.position
            .partial_cmp(&right.position)
            .expect("stop positions are finite")
    });
}

fn lerp(from: f32, to: f32, t: f32) -> f32 {
    (from + (to - from) * t).clamp(0.0, 1.0)
}

const IDENTITY_STEP: u64 = 0x9E37_79B9_7F4A_7C15;

pub fn identity_color(identity: u32) -> [f32; 3] {
    assert!(identity != 0, "an object identity is positive");
    let mixed = identity_mix(u64::from(identity));
    let hue = (u64::from(identity).wrapping_mul(IDENTITY_STEP) >> 40) as f32 / 16_777_216.0;
    let band = (mixed >> 40) as u8 as f32 / 255.0;
    let saturation = (0.58 + 0.26 * band).min(1.0);
    let lightness = 0.46 + 0.20 * band;
    hsl(hue, saturation, lightness)
}

fn identity_mix(value: u64) -> u64 {
    let value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

fn hsl(hue: f32, saturation: f32, lightness: f32) -> [f32; 3] {
    let high = match lightness < 0.5 {
        true => lightness * (1.0 + saturation),
        false => lightness + saturation - lightness * saturation,
    };
    let low = 2.0 * lightness - high;
    let channel = |offset: f32| {
        let position = (hue + offset).rem_euclid(1.0);
        if position < 1.0 / 6.0 {
            low + (high - low) * 6.0 * position
        } else if position < 0.5 {
            high
        } else if position < 2.0 / 3.0 {
            low + (high - low) * (2.0 / 3.0 - position) * 6.0
        } else {
            low
        }
    };
    [channel(1.0 / 3.0), channel(0.0), channel(-1.0 / 3.0)]
}

pub fn srgb_to_linear(srgb: [f32; 3]) -> [f32; 3] {
    srgb.map(srgb_component_to_linear)
}

pub fn srgb_component_to_linear(channel: f32) -> f32 {
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(channel: f32) -> f32 {
    if channel <= 0.003_130_8 {
        channel * 12.92
    } else {
        1.055 * channel.powf(1.0 / 2.4) - 0.055
    }
}
