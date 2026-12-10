#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reel {
    frames: u32,
    current: u32,
}

impl Reel {
    pub(crate) const HORIZON: u32 = 1;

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
