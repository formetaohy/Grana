use grana_volume::{BrickGrid, Pyramid};

pub(crate) const LEVEL_LIMIT: usize = 8;

const PIN_SHARE: usize = 4;

const PIN_BRICKS: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Window {
    pub(crate) target: usize,
    pub(crate) last: usize,
    pub(crate) pin: usize,
    pub(crate) capacity: usize,
    ladder: bool,
}

impl Window {
    pub(crate) fn progressive(pyramid: &Pyramid, target: usize, capacity: usize) -> Self {
        Self::of(pyramid, target, capacity, true)
    }

    pub(crate) fn assured(pyramid: &Pyramid, target: usize, capacity: usize) -> Self {
        Self::of(pyramid, target, capacity, false)
    }

    fn of(pyramid: &Pyramid, target: usize, capacity: usize, ladder: bool) -> Self {
        assert!(capacity > 0, "a window streams into a positive slot count");
        assert!(
            pyramid.level_count() > 0,
            "a window spans the levels of a pyramid"
        );
        let count = pyramid.level_count();
        let target = target.min(count - 1);
        let last = match ladder {
            true => (target + LEVEL_LIMIT - 1).min(count - 1),
            false => target,
        };
        let budget = (capacity / PIN_SHARE).clamp(1, PIN_BRICKS);
        let total = (target..=last)
            .map(|level| BrickGrid::new(pyramid.level(level).extent()).count())
            .sum::<usize>();
        let mut pin = last + 1;
        let mut tail = 0usize;
        if total <= capacity {
            pin = target;
        } else if ladder {
            for level in (target..=last).rev() {
                tail += BrickGrid::new(pyramid.level(level).extent()).count();
                if tail > budget {
                    break;
                }
                pin = level;
            }
        }
        Self {
            target,
            last,
            pin,
            capacity,
            ladder,
        }
    }

    pub(crate) fn count(self) -> usize {
        self.last - self.target + 1
    }

    pub(crate) fn holds(self, level: usize) -> bool {
        level >= self.target && level <= self.last
    }

    pub(crate) fn pinned(self, level: usize) -> bool {
        level >= self.pin && level <= self.last
    }

    pub(crate) fn truncates(self) -> bool {
        self.ladder && self.pin > self.last
    }

    pub(crate) fn levels(self) -> impl Iterator<Item = usize> {
        self.target..=self.last
    }

    pub(crate) fn tail(self, pyramid: &Pyramid) -> usize {
        self.levels()
            .filter(|level| self.pinned(*level))
            .map(|level| BrickGrid::new(pyramid.level(level).extent()).count())
            .sum()
    }

    pub(crate) fn reserves(self, pyramid: &Pyramid) -> usize {
        match self.pinned(self.target) {
            true => 0,
            false => self.tail(pyramid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_volume::{
        Calibration, ChannelInfo, Extent, Intensity, Level, Spacing, Statistics, VoxelFormat,
        VoxelSemantics,
    };

    fn pyramid(levels: usize) -> Pyramid {
        let mut extents = vec![Extent::new(4096, 1024, 256)];
        for _ in 1..levels {
            let last = *extents.last().expect("a level");
            extents.push(Extent::new(
                last.x().div_ceil(2),
                last.y().div_ceil(2),
                last.z().div_ceil(2),
            ));
        }
        let levels = extents
            .into_iter()
            .map(|extent| Level::new(extent, Spacing::new(1.0, 1.0, 1.0)))
            .collect::<Vec<_>>();
        let statistics = Statistics::declared(Intensity::new(0.0, 255.0), VoxelSemantics::Scalar);
        let channel = ChannelInfo::new("signal", [0.2, 0.6, 0.2], statistics, VoxelFormat::U8);
        Pyramid::new(levels, 1, vec![channel], 1, 1.0, Calibration::Recorded)
    }

    #[test]
    fn the_window_pins_the_finest_tail_a_quarter_of_the_residency_holds() {
        let sampled = pyramid(12);
        let window = Window::progressive(&sampled, 0, 4096);
        assert_eq!(window.count(), LEVEL_LIMIT);
        assert_eq!(window.last, LEVEL_LIMIT - 1);
        assert!(!window.truncates(), "the coarsest level of the window fits");
        assert_eq!(window.pin, 2, "level two and coarser form the pinned tail");
        assert_eq!(window.tail(&sampled), 599);
        assert!(
            window.tail(&sampled) + BrickGrid::new(sampled.level(1).extent()).count() > 1024,
            "the level above the tail overflows the pin budget"
        );
    }

    #[test]
    fn a_residency_that_holds_every_level_pins_them_all() {
        let sampled = pyramid(2);
        let window = Window::progressive(&sampled, 0, 1 << 20);
        assert_eq!(
            window.pin, 0,
            "a residency holding every level pins them all"
        );
        assert_eq!(
            window.tail(&sampled),
            window
                .levels()
                .map(|level| BrickGrid::new(sampled.level(level).extent()).count())
                .sum::<usize>(),
            "a window pinned from the finest level holds every brick of every level"
        );
    }

    #[test]
    fn an_assured_window_holds_one_level_and_pins_all_of_it() {
        let sampled = pyramid(12);
        let window = Window::assured(&sampled, 3, 4096);
        assert_eq!((window.target, window.last, window.pin), (3, 3, 3));
        assert_eq!(
            window.levels().count(),
            1,
            "an assured window holds one level"
        );
        assert_eq!(
            window.tail(&sampled),
            BrickGrid::new(sampled.level(3).extent()).count()
        );
    }

    #[test]
    fn an_assured_window_too_small_for_its_level_streams_without_pinning() {
        let sampled = pyramid(12);
        let window = Window::assured(&sampled, 3, 8);
        assert_eq!((window.target, window.last), (3, 3));
        assert_eq!(window.pin, 4, "nothing is pinned when the level cannot fit");
        assert!(
            !window.truncates(),
            "an assured frame reports no truncation"
        );
        assert_eq!(window.levels().count(), 1);
    }

    #[test]
    fn a_level_no_residency_can_hold_pins_nothing() {
        let sampled = pyramid(1);
        assert!(Window::progressive(&sampled, 0, 1024).truncates());
        assert!(!Window::progressive(&pyramid(3), 0, 4096).truncates());
    }
}
