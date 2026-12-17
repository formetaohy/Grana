use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelLook {
    enabled: bool,
    opacity: f32,
}

impl ChannelLook {
    pub fn new(enabled: bool, opacity: f32) -> Self {
        Self::checked(enabled, opacity).expect("a channel look holds a unit opacity")
    }

    pub fn checked(enabled: bool, opacity: f32) -> Result<Self, &'static str> {
        if !(opacity.is_finite() && (0.0..=1.0).contains(&opacity)) {
            return Err("a channel look holds a unit opacity");
        }
        Ok(Self { enabled, opacity })
    }

    pub fn enabled(self) -> bool {
        self.enabled
    }

    pub fn opacity(self) -> f32 {
        self.opacity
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
}

impl Look {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn new(channels: Vec<ChannelLook>, mut sets: Vec<SetLook>) -> Result<Self, &'static str> {
        sets.sort_by(|left, right| left.key.cmp(&right.key));
        if sets.windows(2).any(|pair| pair[0].key == pair[1].key) {
            return Err("a look names one object set once");
        }
        Ok(Self { channels, sets })
    }

    pub fn is_empty(&self) -> bool {
        self.channels.is_empty() && self.sets.is_empty()
    }

    pub fn channels(&self) -> &[ChannelLook] {
        &self.channels
    }

    pub fn sets(&self) -> &[SetLook] {
        &self.sets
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
        Self { channels, sets }
    }

    pub(crate) fn hash_into(&self, mut mix: impl FnMut(u64)) {
        mix(self.channels.len() as u64);
        for channel in &self.channels {
            mix(u64::from(channel.enabled));
            mix(u64::from(channel.opacity.to_bits()));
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
    }
}

fn lerp(start: f32, end: f32, eased: f32) -> f32 {
    (f64::from(start) + (f64::from(end) - f64::from(start)) * f64::from(eased)) as f32
}
