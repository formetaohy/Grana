use grana_volume::{BrickGrid, Pyramid};

pub(crate) const LEVEL_LIMIT: usize = 16;

const PIN_SHARE: usize = 4;

const PIN_BRICKS: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Window {
    pub(crate) target: usize,
    pub(crate) last: usize,
    pub(crate) pin: usize,
    pub(crate) capacity: usize,
}

impl Window {
    pub(crate) fn of(pyramid: &Pyramid, target: usize, capacity: usize) -> Self {
        assert!(capacity > 0, "a window streams into a positive slot count");
        assert!(
            pyramid.level_count() > 0,
            "a window spans the levels of a pyramid"
        );
        let count = pyramid.level_count();
        assert!(
            count <= LEVEL_LIMIT,
            "a pyramid of {count} levels exceeds the {LEVEL_LIMIT} level window of the renderer"
        );
        let target = target.min(count - 1);
        let last = count - 1;
        let budget = (capacity / PIN_SHARE).clamp(1, PIN_BRICKS);
        let mut pin = last + 1;
        let mut tail = 0usize;
        for level in (target..=last).rev() {
            let bricks = BrickGrid::new(pyramid.level(level).extent()).count();
            if level < last && tail + bricks > budget {
                break;
            }
            tail += bricks;
            pin = level;
        }
        Self {
            target,
            last,
            pin,
            capacity,
        }
    }

    pub(crate) fn count(self) -> usize {
        self.levels().count()
    }

    pub(crate) fn levels_descending(self) -> impl Iterator<Item = usize> {
        (self.target + 1..=self.last)
            .rev()
            .chain(std::iter::once(self.target))
    }

    pub(crate) fn levels(self) -> impl Iterator<Item = usize> {
        self.target..=self.last
    }
}
