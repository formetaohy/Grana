#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reel {
    frames: u32,
    current: u32,
}

impl Reel {
    pub const HORIZON: u32 = 1;

    pub fn new(frames: u32, current: u32) -> Self {
        assert!(frames > 0, "a reel carries at least one frame");
        assert!(current < frames, "the current frame lies on the reel");
        Self { frames, current }
    }

    pub fn frames(self) -> u32 {
        self.frames
    }

    pub fn current(self) -> u32 {
        self.current
    }

    pub fn carried(self) -> Option<u32> {
        (self.frames > 1).then(|| self.stepped(1))
    }

    pub fn stepped(self, steps: u32) -> u32 {
        (self.current + steps % self.frames) % self.frames
    }

    pub fn offset(self, time: u32) -> u32 {
        assert!(time < self.frames, "a reel time lies on the reel");
        (time + self.frames - self.current) % self.frames
    }

    pub fn live(self, time: u32) -> bool {
        self.offset(time) <= Self::HORIZON
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reel_carries_the_frame_that_follows_the_last_one() {
        let last = Reel::new(4, 3);
        assert_eq!(last.carried(), Some(0), "the reel carries past its end");
        assert!(last.live(0), "the carried frame stays live across the wrap");
        assert!(last.live(3), "the current frame stays live");
        assert!(
            !last.live(1) && !last.live(2),
            "a frame beyond the horizon is stale"
        );
        assert!(
            !Reel::new(4, 0).live(3),
            "a request from before the wrap is stale"
        );
        assert_eq!(Reel::new(1, 0).carried(), None);
        assert!(Reel::new(2, 1).live(0));
    }
}
