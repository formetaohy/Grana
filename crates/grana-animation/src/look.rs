use std::collections::BTreeMap;

use glam::Quat;
use grana_volume::{Clip, GAMMA_MAXIMUM, GAMMA_MINIMUM, Intensity};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelLook {
    enabled: bool,
    opacity: f32,
    gamma: Option<f32>,
    window: Option<Intensity>,
}

impl ChannelLook {
    pub fn new(enabled: bool, opacity: f32) -> Self {
        Self::checked(enabled, opacity).expect("a channel look holds a unit opacity")
    }

    pub fn checked(enabled: bool, opacity: f32) -> Result<Self, &'static str> {
        Self::complete(enabled, opacity, None, None)
    }

    pub fn toned(
        enabled: bool,
        opacity: f32,
        gamma: f32,
        window: Intensity,
    ) -> Result<Self, &'static str> {
        Self::complete(enabled, opacity, Some(gamma), Some(window))
    }

    pub fn complete(
        enabled: bool,
        opacity: f32,
        gamma: Option<f32>,
        window: Option<Intensity>,
    ) -> Result<Self, &'static str> {
        if !(opacity.is_finite() && (0.0..=1.0).contains(&opacity)) {
            return Err("a channel look holds a unit opacity");
        }
        if gamma.is_some_and(|value| {
            !(value.is_finite() && (GAMMA_MINIMUM..=GAMMA_MAXIMUM).contains(&value))
        }) {
            return Err("a channel look holds a gamma in its domain");
        }
        Ok(Self {
            enabled,
            opacity,
            gamma,
            window,
        })
    }

    pub fn enabled(self) -> bool {
        self.enabled
    }

    pub fn opacity(self) -> f32 {
        self.opacity
    }

    pub fn gamma(self) -> Option<f32> {
        self.gamma
    }

    pub fn window(self) -> Option<Intensity> {
        self.window
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetLook {
    key: String,
    visible: bool,
    opacity: f32,
}

impl SetLook {
    pub fn checked(
        key: impl Into<String>,
        visible: bool,
        opacity: f32,
    ) -> Result<Self, &'static str> {
        let key = key.into();
        if key.trim().is_empty() {
            return Err("an object look names its object set");
        }
        if !(opacity.is_finite() && (0.0..=1.0).contains(&opacity)) {
            return Err("an object look holds a unit opacity");
        }
        Ok(Self {
            key,
            visible,
            opacity,
        })
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn opacity(&self) -> f32 {
        self.opacity
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    channels: Vec<ChannelLook>,
    sets: Vec<SetLook>,
    exposure: Option<f32>,
    clip: Option<Clip>,
}

impl Look {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn new(channels: Vec<ChannelLook>, sets: Vec<SetLook>) -> Result<Self, &'static str> {
        Self::complete(channels, sets, None, None)
    }

    pub fn complete(
        channels: Vec<ChannelLook>,
        mut sets: Vec<SetLook>,
        exposure: Option<f32>,
        clip: Option<Clip>,
    ) -> Result<Self, &'static str> {
        if exposure.is_some_and(|value| !(value.is_finite() && value > 0.0)) {
            return Err("a look scales radiance by a positive exposure");
        }
        sets.sort_by(|left, right| left.key.cmp(&right.key));
        if sets.windows(2).any(|pair| pair[0].key == pair[1].key) {
            return Err("a look names one object set once");
        }
        Ok(Self {
            channels,
            sets,
            exposure,
            clip,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.channels.is_empty()
            && self.sets.is_empty()
            && self.exposure.is_none()
            && self.clip.is_none()
    }

    pub fn channels(&self) -> &[ChannelLook] {
        &self.channels
    }

    pub fn sets(&self) -> &[SetLook] {
        &self.sets
    }

    pub fn exposure(&self) -> Option<f32> {
        self.exposure
    }

    pub fn clip(&self) -> Option<Clip> {
        self.clip
    }

    pub(crate) fn blended(from: &Self, to: &Self, eased: f32) -> Self {
        let channels = (0..from.channels.len().max(to.channels.len()))
            .map(
                |index| match (from.channels.get(index), to.channels.get(index)) {
                    (Some(left), Some(right)) => ChannelLook {
                        enabled: if eased < 0.5 {
                            left.enabled
                        } else {
                            right.enabled
                        },
                        opacity: lerp(left.opacity, right.opacity, eased),
                        gamma: blend_option(left.gamma, right.gamma, |start, end| {
                            lerp(start, end, eased)
                        }),
                        window: blend_option(left.window, right.window, |start, end| {
                            Intensity::new(
                                lerp(start.min(), end.min(), eased),
                                lerp(start.max(), end.max(), eased),
                            )
                        }),
                    },
                    (Some(held), None) | (None, Some(held)) => *held,
                    (None, None) => unreachable!("the index lies inside a channel look"),
                },
            )
            .collect();
        let mut keys = BTreeMap::new();
        for set in from.sets.iter().chain(&to.sets) {
            keys.insert(set.key.as_str(), ());
        }
        let sets = keys
            .keys()
            .map(|key| {
                let left = from.sets.iter().find(|set| set.key == *key);
                let right = to.sets.iter().find(|set| set.key == *key);
                match (left, right) {
                    (Some(left), Some(right)) => SetLook {
                        key: (*key).to_string(),
                        visible: if eased < 0.5 {
                            left.visible
                        } else {
                            right.visible
                        },
                        opacity: lerp(left.opacity, right.opacity, eased),
                    },
                    (Some(held), None) | (None, Some(held)) => held.clone(),
                    (None, None) => unreachable!("the key was taken from one of the looks"),
                }
            })
            .collect();
        let exposure = blend_option(from.exposure, to.exposure, |start, end| {
            lerp(start, end, eased)
        });
        let clip = blend_option(from.clip, to.clip, |start, end| {
            blend_clip(start, end, eased)
        });
        Self {
            channels,
            sets,
            exposure,
            clip,
        }
    }

    pub(crate) fn hash_into(&self, mut mix: impl FnMut(u64)) {
        mix(self.channels.len() as u64);
        for channel in &self.channels {
            mix(u64::from(channel.enabled));
            mix(u64::from(channel.opacity.to_bits()));
            hash_option(channel.gamma, &mut mix, |value| u64::from(value.to_bits()));
            match channel.window {
                Some(window) => {
                    mix(1);
                    mix(u64::from(window.min().to_bits()));
                    mix(u64::from(window.max().to_bits()));
                }
                None => mix(0),
            }
        }
        mix(self.sets.len() as u64);
        for set in &self.sets {
            mix(set.key.len() as u64);
            for byte in set.key.bytes() {
                mix(u64::from(byte));
            }
            mix(u64::from(set.visible));
            mix(u64::from(set.opacity.to_bits()));
        }
        hash_option(self.exposure, &mut mix, |value| u64::from(value.to_bits()));
        match self.clip {
            Some(clip) => {
                mix(1);
                mix(u64::from(clip.enabled()));
                let (normal, offset) = clip.parts();
                for value in normal.into_iter().chain([offset]) {
                    mix(u64::from(value.to_bits()));
                }
            }
            None => mix(0),
        }
    }
}

fn blend_option<T: Copy>(from: Option<T>, to: Option<T>, blend: impl Fn(T, T) -> T) -> Option<T> {
    match (from, to) {
        (Some(left), Some(right)) => Some(blend(left, right)),
        (Some(held), None) | (None, Some(held)) => Some(held),
        (None, None) => None,
    }
}

fn hash_option<T>(value: Option<T>, mix: &mut impl FnMut(u64), hash: impl FnOnce(T) -> u64) {
    match value {
        Some(value) => {
            mix(1);
            mix(hash(value));
        }
        None => mix(0),
    }
}

fn blend_clip(from: Clip, to: Clip, eased: f32) -> Clip {
    if !from.enabled() || !to.enabled() {
        return if eased < 0.5 { from } else { to };
    }
    let start = from.normal();
    let end = to.normal();
    let turn = Quat::from_rotation_arc(start, end);
    let normal = Quat::IDENTITY.slerp(turn, eased).mul_vec3(start);
    let offset = lerp(from.offset(), to.offset(), eased);
    Clip::new(normal, offset)
}

fn lerp(start: f32, end: f32, eased: f32) -> f32 {
    (f64::from(start) + (f64::from(end) - f64::from(start)) * f64::from(eased)) as f32
}
