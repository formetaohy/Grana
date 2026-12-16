use std::time::{Duration, Instant};

#[derive(Default, Clone, Copy, Debug)]
enum Clock {
    #[default]
    Paused,
    Frames(Instant),
    Preview(Instant),
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Playback {
    clock: Clock,
    pub position: f32,
    pub selected: Option<usize>,
}

impl Playback {
    pub fn play(&mut self, enabled: bool) {
        self.clock = if enabled {
            Clock::Frames(Instant::now())
        } else {
            Clock::Paused
        };
    }

    pub(crate) fn preview(&mut self, enabled: bool) {
        self.clock = if enabled {
            Clock::Preview(Instant::now())
        } else {
            Clock::Paused
        };
    }

    pub fn pause(&mut self) {
        self.clock = Clock::Paused;
    }

    pub fn playing(self) -> bool {
        matches!(self.clock, Clock::Frames(_))
    }

    pub fn previewing(self) -> bool {
        matches!(self.clock, Clock::Preview(_))
    }

    pub fn delay(self, period: Duration) -> Duration {
        match self.clock {
            Clock::Frames(last) => period.saturating_sub(last.elapsed()),
            _ => Duration::MAX,
        }
    }

    pub fn step(&mut self, period: Duration) -> bool {
        let Clock::Frames(last) = &mut self.clock else {
            return false;
        };
        let now = Instant::now();
        if now.duration_since(*last) < period {
            return false;
        }
        *last = now;
        true
    }

    pub fn advance(&mut self, duration: f32) {
        if let Clock::Preview(last) = &mut self.clock {
            let now = Instant::now();
            self.position = (self.position + now.duration_since(*last).as_secs_f32()) % duration;
            *last = now;
        }
    }
}
