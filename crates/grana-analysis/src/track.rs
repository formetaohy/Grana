use grana_sync::Cancel;

use grana_object::{TrackDetection, TrackParams, TrackSet};
use grana_volume::Spacing;

mod calibration;
mod candidate;
mod chain;
mod detection;
mod motion;
mod packing;
mod set;
mod solve;
#[cfg(test)]
mod tests;

pub struct TrackLinker {
    params: TrackParams,
    spacing: Spacing,
}

impl TrackLinker {
    pub fn new(params: TrackParams, spacing: Spacing) -> Self {
        Self { params, spacing }
    }

    pub fn link(
        &self,
        frames: &[&[TrackDetection]],
        frame_interval: f32,
        cancel: &Cancel,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Option<TrackSet> {
        let detections = detection::Detections::new(frames, self.spacing);
        if detections.is_empty() {
            return Some(
                TrackSet::try_with_links(frame_interval, Vec::new(), Vec::new())
                    .expect("an empty track set is valid"),
            );
        }
        let chains = solve::solve(&detections, self.params, cancel, progress)?;
        Some(set::build(&chains, &detections, frame_interval))
    }
}
