use std::ops::Range;

use grana_profile::{Line, Profile, SampleContext, Source};
use grana_sync::Cancel;
use grana_volume::{Extent, VoxelData};
use grana_warp::Warps;

use crate::channels::Channels;

pub struct ProfileSource<'a> {
    channels: &'a Channels,
    time: u32,
    warps: Warps,
    cancel: &'a Cancel,
}

impl<'a> ProfileSource<'a> {
    pub fn new(channels: &'a Channels, time: u32, warps: Warps, cancel: &'a Cancel) -> Self {
        assert!(
            time < channels.pyramid().frame_count(),
            "a profile samples a frame the dataset holds"
        );
        Self {
            channels,
            time,
            warps,
            cancel,
        }
    }

    pub fn profile(
        &self,
        line: Line,
        spacing: f32,
        names: &[String],
        context: SampleContext,
    ) -> Result<Profile, grana_fault::Fault> {
        assert_eq!(
            context.frame(),
            self.time,
            "a profile samples the frame its context names"
        );
        grana_profile::sample(self, line, spacing, names, context)
    }
}

impl Source for ProfileSource<'_> {
    fn extent(&self) -> Extent {
        self.channels.pyramid().level(0).extent()
    }

    fn voxel(&self) -> [f32; 3] {
        let spacing = self.channels.pyramid().level(0).spacing();
        [spacing.x(), spacing.y(), spacing.z()]
    }

    fn read(
        &self,
        channel: usize,
        ranges: &[Range<u32>; 3],
    ) -> Result<VoxelData, grana_fault::Fault> {
        self.channels
            .read_region(self.time, 0, channel, ranges, &self.warps, self.cancel)
            .map_err(grana_fault::Fault::from)
    }
}
