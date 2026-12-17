use grana_display::{AZIMUTH_LIMIT, ELEVATION_LIMIT, Shading};
use grana_volume::{CHANNEL_LIMIT, Clip, GAMMA_MAXIMUM, GAMMA_MINIMUM};

use crate::state::ChannelState;
use crate::validate::{SceneFault, fault};

const HASH_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const HASH_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Clone, Debug, PartialEq)]
pub struct Presentation {
    channels: Vec<ChannelState>,
    selected: usize,
    shading: Shading,
    exposure: f32,
    clip: Clip,
}

impl Presentation {
    pub fn new(
        channels: Vec<ChannelState>,
        selected: usize,
        shading: Shading,
        exposure: f32,
        clip: Clip,
    ) -> Result<Self, SceneFault> {
        if channels.is_empty() || channels.len() > CHANNEL_LIMIT {
            return Err(fault(
                "a view presentation carries an impossible channel count",
            ));
        }
        if selected >= channels.len() {
            return Err(fault(
                "a view presentation selects a channel the dataset does not hold",
            ));
        }
        if !(exposure.is_finite() && exposure > 0.0) {
            return Err(fault(
                "a view presentation scales radiance by a positive exposure",
            ));
        }
        if !(0.0..=1.0).contains(&shading.ambient)
            || !(0.0..=1.0).contains(&shading.diffuse)
            || !(0.0..=1.0).contains(&shading.shadows)
            || !(shading.azimuth.is_finite() && shading.azimuth.abs() <= AZIMUTH_LIMIT)
            || !(shading.elevation.is_finite() && shading.elevation.abs() <= ELEVATION_LIMIT)
        {
            return Err(fault(
                "a view presentation carries shading outside its domain",
            ));
        }
        let (normal, offset) = clip.parts();
        if Clip::restore(normal, offset).is_none() {
            return Err(fault(
                "a view presentation carries an impossible clip plane",
            ));
        }
        for channel in &channels {
            if !(channel.opacity().is_finite() && (0.0..=1.0).contains(&channel.opacity())) {
                return Err(fault(
                    "a view presentation carries a channel outside the unit opacity",
                ));
            }
            if !(channel.gamma().is_finite()
                && (GAMMA_MINIMUM..=GAMMA_MAXIMUM).contains(&channel.gamma()))
            {
                return Err(fault(
                    "a view presentation carries a gamma outside its domain",
                ));
            }
            let window = channel.window();
            if !(window.min().is_finite()
                && window.max().is_finite()
                && window.min() <= window.max())
            {
                return Err(fault(
                    "a view presentation carries an unordered channel window",
                ));
            }
            if channel.tint().is_some_and(|tint| {
                tint.iter()
                    .any(|value| !(value.is_finite() && (0.0..=1.0).contains(value)))
            }) {
                return Err(fault("a view presentation carries an srgb tint"));
            }
        }
        Ok(Self {
            channels,
            selected,
            shading,
            exposure,
            clip,
        })
    }

    pub fn channels(&self) -> &[ChannelState] {
        &self.channels
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn shading(&self) -> Shading {
        self.shading
    }

    pub fn exposure(&self) -> f32 {
        self.exposure
    }

    pub fn clip(&self) -> Clip {
        self.clip
    }

    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        let mut mix = |value: u64| {
            hash = (hash ^ value).wrapping_mul(HASH_PRIME);
        };
        mix(self.channels.len() as u64);
        mix(self.selected as u64);
        for channel in &self.channels {
            mix(u64::from(channel.enabled()));
            mix(u64::from(channel.opacity().to_bits()));
            mix(u64::from(channel.window().min().to_bits()));
            mix(u64::from(channel.window().max().to_bits()));
            mix(channel.projection().index() as u64);
            mix(u64::from(channel.gamma().to_bits()));
            mix(u64::from(channel.equalized()));
            match channel.tint() {
                Some(tint) => {
                    mix(1);
                    for component in tint {
                        mix(u64::from(component.to_bits()));
                    }
                }
                None => mix(0),
            }
            match channel.transfer() {
                Some(transfer) => {
                    mix(1);
                    mix(u64::from(transfer.stops().is_some()));
                    mix(u64::from(transfer.is_identity()));
                    for stop in transfer.stops().unwrap_or_default() {
                        mix(u64::from(stop.position().to_bits()));
                        mix(u64::from(stop.opacity().to_bits()));
                        for component in stop.color() {
                            mix(u64::from(component.to_bits()));
                        }
                    }
                    for color in transfer.colors() {
                        for component in color {
                            mix(u64::from(component.to_bits()));
                        }
                    }
                }
                None => mix(0),
            }
        }
        for value in [
            self.shading.ambient,
            self.shading.diffuse,
            self.shading.shadows,
            self.shading.azimuth,
            self.shading.elevation,
            self.exposure,
        ] {
            mix(u64::from(value.to_bits()));
        }
        let (normal, offset) = self.clip.parts();
        for value in normal.into_iter().chain([offset]) {
            mix(u64::from(value.to_bits()));
        }
        hash
    }
}
