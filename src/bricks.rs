use std::sync::Arc;

use grana_core::{BrickData, BrickRequest, NoData};
use grana_offscreen::Bricks;
use grana_pipeline::Channels;

pub(crate) struct ImageBricks {
    channels: Arc<Channels>,
}

impl ImageBricks {
    pub(crate) fn new(channels: Arc<Channels>) -> Self {
        Self { channels }
    }
}

impl Bricks for ImageBricks {
    fn read(
        &self,
        request: BrickRequest,
        warps: &grana_warp::Warps,
        cancel: &grana_base::sync::Cancel,
    ) -> Result<BrickData, String> {
        self.channels
            .read_brick(
                request.time,
                request.level,
                request.coord,
                warps,
                request.channels,
                cancel,
            )
            .map_err(|error| error.to_string())
    }

    fn empty(
        &self,
        request: BrickRequest,
        warps: &grana_warp::Warps,
    ) -> Result<Option<NoData>, String> {
        self.channels
            .empty(request.time, request.level, request.coord, warps)
            .map_err(|error| error.to_string())
    }

    fn hollow(&self, level: usize, time: u32) -> Option<Vec<u64>> {
        self.channels.hollow(level, time)
    }

    fn save_hollow(&self, level: usize, time: u32, words: &[u64]) {
        self.channels.save_hollow(level, time, words);
    }
}
