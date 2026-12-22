use std::sync::Arc;

use crate::{Calibration, ChannelInfo, Level, Orientation, PackLayout, Region, Spacing, Stretch};

const CALIBRATION_TOLERANCE: f32 = 1.0e-5;

#[derive(Clone, Debug, PartialEq)]
pub struct Pyramid {
    levels: Vec<Level>,
    stored: usize,
    channels: Vec<ChannelInfo>,
    frames: u32,
    frame_interval: f32,
    placement: [f32; 3],
    calibration: Calibration,
    orientations: [Option<Orientation>; 3],
    layout: Arc<PackLayout>,
}

impl Pyramid {
    pub fn new(
        levels: Vec<Level>,
        stored: usize,
        channels: Vec<ChannelInfo>,
        frames: u32,
        frame_interval: f32,
        calibration: Calibration,
    ) -> Self {
        Self::placed(
            levels,
            stored,
            channels,
            frames,
            frame_interval,
            [0.0; 3],
            calibration,
        )
    }

    pub fn placed(
        levels: Vec<Level>,
        stored: usize,
        channels: Vec<ChannelInfo>,
        frames: u32,
        frame_interval: f32,
        placement: [f32; 3],
        calibration: Calibration,
    ) -> Self {
        assert!(!levels.is_empty(), "a pyramid needs at least one level");
        assert!(
            stored > 0 && stored <= levels.len(),
            "the stored levels form a prefix of the pyramid"
        );
        assert!(!channels.is_empty(), "a pyramid needs at least one channel");
        assert!(frames > 0, "a pyramid holds at least one frame");
        assert!(
            frame_interval.is_finite() && frame_interval > 0.0,
            "the frame interval is a positive duration"
        );
        assert!(
            placement.iter().all(|value| value.is_finite()),
            "a pyramid placement is finite"
        );
        if !calibration.measured() {
            let basis = levels[0].basis();
            let steps = [basis.step(0), basis.step(1), basis.step(2)];
            assert!(
                steps
                    .iter()
                    .all(|step| (step - 1.0).abs() <= CALIBRATION_TOLERANCE),
                "an uncalibrated pyramid measures in voxels, so its finest voxel is one unit wide"
            );
        }
        for pair in levels.windows(2) {
            let (fine, coarse) = (pair[0], pair[1]);
            let fine_extent = fine.extent();
            let coarse_extent = coarse.extent();
            assert!(
                fine_extent.x() >= coarse_extent.x()
                    && fine_extent.y() >= coarse_extent.y()
                    && fine_extent.z() >= coarse_extent.z(),
                "pyramid levels must shrink with every step"
            );
            let fine_spacing = fine.spacing();
            let coarse_spacing = coarse.spacing();
            assert!(
                fine_spacing.x() <= coarse_spacing.x()
                    && fine_spacing.y() <= coarse_spacing.y()
                    && fine_spacing.z() <= coarse_spacing.z(),
                "pyramid voxels must grow with every step"
            );
        }
        let layout = Arc::new(PackLayout::of(&channels));
        Self {
            levels,
            stored,
            channels,
            frames,
            frame_interval,
            placement,
            calibration,
            orientations: [None; 3],
            layout,
        }
    }

    pub fn pack_layout(&self) -> &Arc<PackLayout> {
        &self.layout
    }

    pub fn digest(&self) -> u64 {
        let mut value = 0x6a09_e667_f3bc_c909u64;
        let mut mix = |word: u64| {
            value = (value ^ word)
                .wrapping_mul(0x0000_0100_0000_01b3)
                .rotate_left(23);
        };
        mix(self.levels.len() as u64);
        for level in &self.levels {
            mix(level.digest());
        }
        mix(self.stored as u64);
        mix(self.channels.len() as u64);
        for channel in &self.channels {
            mix(channel.digest());
        }
        mix(u64::from(self.frames));
        mix(u64::from(self.frame_interval.to_bits()));
        for component in self.placement {
            mix(u64::from(component.to_bits()));
        }
        mix(u64::from(self.calibration.index()));
        for orientation in self.orientations {
            match orientation {
                Some(orientation) => {
                    mix(1);
                    mix(Orientation::ALL
                        .iter()
                        .position(|held| *held == orientation)
                        .expect("a known orientation has an index") as u64);
                }
                None => mix(0),
            }
        }
        value ^ (value >> 31)
    }

    pub fn levels(&self) -> &[Level] {
        &self.levels
    }

    pub fn level(&self, index: usize) -> Level {
        self.levels[index]
    }

    pub fn level_count(&self) -> usize {
        self.levels.len()
    }

    pub fn stored(&self) -> usize {
        self.stored
    }

    pub fn placement(&self) -> [f32; 3] {
        self.placement
    }

    pub fn calibration(&self) -> Calibration {
        self.calibration
    }

    pub fn orientations(&self) -> [Option<Orientation>; 3] {
        self.orientations
    }

    pub fn anatomy(&self) -> crate::Anatomy {
        crate::Anatomy::of(self.levels[0].basis(), self.orientations)
    }

    pub fn with_orientations(mut self, orientations: [Option<Orientation>; 3]) -> Pyramid {
        self.orientations = orientations;
        self
    }

    pub(crate) fn voxel_is_unit(&self) -> bool {
        let basis = self.levels[0].basis();
        [basis.step(0), basis.step(1), basis.step(2)]
            .iter()
            .all(|step| (step - 1.0).abs() <= CALIBRATION_TOLERANCE)
    }

    pub fn with_calibration(mut self, calibration: Calibration) -> Pyramid {
        assert!(
            calibration.measured() || self.voxel_is_unit(),
            "an uncalibrated pyramid measures in voxels, so its voxels stay one unit wide"
        );
        self.calibration = calibration;
        self
    }

    pub fn with_frame_interval(mut self, frame_interval: f32) -> Pyramid {
        assert!(
            frame_interval.is_finite() && frame_interval > 0.0,
            "the frame interval is a positive finite duration"
        );
        self.frame_interval = frame_interval;
        self
    }

    pub fn rescaled(&self, spacing: Spacing, calibration: Calibration) -> Pyramid {
        assert!(
            calibration.measured() || spacing == Spacing::new(1.0, 1.0, 1.0),
            "an uncalibrated pyramid measures in voxels, so it keeps unit voxels"
        );
        let base = self.levels[0].spacing();
        if base == spacing {
            return self.clone().with_calibration(calibration);
        }
        let stretch = Stretch::between(spacing, base);
        Pyramid {
            levels: self
                .levels
                .iter()
                .map(|level| level.rescaled(stretch))
                .collect(),
            stored: self.stored,
            channels: self.channels.clone(),
            frames: self.frames,
            frame_interval: self.frame_interval,
            placement: self.placement,
            calibration,
            orientations: self.orientations,
            layout: Arc::clone(&self.layout),
        }
    }

    pub fn channels(&self) -> &[ChannelInfo] {
        &self.channels
    }

    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }

    pub fn with_channels(&self, channels: Vec<ChannelInfo>) -> Pyramid {
        assert!(!channels.is_empty(), "a pyramid needs at least one channel");
        let layout = Arc::new(PackLayout::of(&channels));
        Pyramid {
            levels: self.levels.clone(),
            stored: self.stored,
            channels,
            frames: self.frames,
            frame_interval: self.frame_interval,
            placement: self.placement,
            calibration: self.calibration,
            orientations: self.orientations,
            layout,
        }
    }

    pub fn frame_count(&self) -> u32 {
        self.frames
    }

    pub fn brick_bytes(&self) -> u64 {
        let voxels = u64::from(crate::PADDED_SIDE).pow(3);
        let channel: u64 = self
            .channels
            .iter()
            .map(|info| info.format().bytes() as u64)
            .sum();
        voxels * channel
    }

    pub fn frame_interval(&self) -> f32 {
        self.frame_interval
    }

    pub fn fit_level(&self, region: Region, voxels: u64) -> Option<usize> {
        self.fit_level_by(voxels, |index| region.voxels(self.levels[index]))
    }

    pub fn fit_level_by(&self, voxels: u64, cost: impl Fn(usize) -> Option<u64>) -> Option<usize> {
        assert!(voxels > 0, "a level budget covers at least one voxel");
        (0..self.levels.len()).find(|index| cost(*index).is_none_or(|cost| cost <= voxels))
    }
}
