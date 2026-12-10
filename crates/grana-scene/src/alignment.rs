use grana_volume::Stretch;
use grana_warp::{Warp, Warps};

use crate::drift::Drift;
use crate::registration::Registration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Alignment {
    channel: usize,
    drift: Drift,
    registration: Registration,
}

impl Alignment {
    pub fn new(channel: usize, drift: Drift, registration: Registration) -> Self {
        assert!(
            drift.is_empty() || drift.channel() == channel,
            "an object set aligns with the drift of the channel it was measured in"
        );
        Self {
            channel,
            drift,
            registration,
        }
    }

    pub fn identity(channel: usize) -> Self {
        Self::new(channel, Drift::default(), Registration::default())
    }

    pub fn channel(&self) -> usize {
        self.channel
    }

    pub fn drift(&self) -> &Drift {
        &self.drift
    }

    pub fn registration(&self) -> &Registration {
        &self.registration
    }

    pub fn warp(&self, time: u32) -> Warp {
        self.drift
            .warp(time)
            .added(self.registration.warp(self.channel))
    }

    pub fn place(&self, time: u32, source: [f32; 3]) -> [f32; 3] {
        let offset = self.warp(time).sample(source);
        [0, 1, 2].map(|axis| source[axis] - offset[axis])
    }

    pub fn sampling(&self, time: u32, channels: usize) -> Warps {
        Warps::uniform(channels, self.drift.warp(time).clone())
    }

    pub fn is_empty(&self) -> bool {
        self.drift.is_empty() && self.registration.is_empty()
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        Self::new(
            self.channel,
            self.drift.scaled(stretch),
            self.registration.scaled(stretch),
        )
    }
}

pub(crate) fn displaced(from: &Warp, to: &Warp, point: [f32; 3]) -> [f32; 3] {
    let offset = from.sample(point);
    let raw = [0, 1, 2].map(|axis| point[axis] + offset[axis]);
    let offset = to.sample(raw);
    [0, 1, 2].map(|axis| raw[axis] - offset[axis])
}
