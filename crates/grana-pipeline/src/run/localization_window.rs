use std::sync::Arc;

use grana_analysis::localization::{LocalizationFrame, LocalizationSource};
use grana_object::{LocalizationFilter, Spot, SpotSet};
use grana_scene::ObjectSet;

#[derive(Clone)]
pub struct LocalizationWindow {
    times: Vec<u32>,
    frames: Vec<Option<Arc<SpotSet>>>,
    visible: Vec<Option<Arc<Vec<bool>>>>,
    empty: Arc<[Spot]>,
}

impl LocalizationWindow {
    pub fn new(
        times: Vec<u32>,
        frames: Vec<Option<Arc<SpotSet>>>,
        visible: Vec<Option<Arc<Vec<bool>>>>,
    ) -> Self {
        assert_eq!(
            times.len(),
            frames.len(),
            "a localization window holds a frame for every time it names"
        );
        assert_eq!(
            times.len(),
            visible.len(),
            "a localization window marks every frame it ranges over"
        );
        assert!(
            times.windows(2).all(|pair| pair[0] < pair[1]),
            "a localization window names its frames in increasing order"
        );
        Self {
            times,
            frames,
            visible,
            empty: Vec::new().into(),
        }
    }

    pub fn of(set: &ObjectSet, frames: [u32; 2]) -> Result<Self, grana_base::fault::Fault> {
        assert!(
            frames[0] <= frames[1] && frames[1] < set.frame_count(),
            "a localization window ranges over the frames of its object set"
        );
        let masked = set.restricted();
        let mut times = Vec::new();
        let mut held = Vec::new();
        let mut visible = Vec::new();
        for time in frames[0]..=frames[1] {
            let Some(frame) = set.frame_handle(time) else {
                continue;
            };
            times.push(time);
            held.push(frame.spot_frame()?);
            visible.push(if masked {
                Some(Arc::new(
                    (0..set.object_count(time))
                        .map(|index| {
                            Ok(
                                set.filtered_object(time, index)?
                                    && !set.hidden_object(time, index),
                            )
                        })
                        .collect::<Result<Vec<_>, grana_base::fault::Fault>>()?,
                ))
            } else {
                None
            });
        }
        Ok(Self::new(times, held, visible))
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
}

impl LocalizationSource for LocalizationWindow {
    fn len(&self) -> usize {
        self.frames.len()
    }

    fn time(&self, index: usize) -> u32 {
        self.times.get(index).copied().unwrap_or(0)
    }

    fn frame(&self, index: usize, filter: LocalizationFilter) -> LocalizationFrame {
        let spots = match self.frames.get(index) {
            Some(Some(set)) => set.shared_spots(),
            _ => Arc::clone(&self.empty),
        };
        LocalizationFrame::new(
            spots,
            self.visible.get(index).and_then(Option::clone),
            filter,
        )
    }
}
