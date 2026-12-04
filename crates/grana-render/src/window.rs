use grana_volume::{BrickGrid, Pyramid};

pub(crate) const LEVEL_LIMIT: usize = 8;

const PIN_SHARE: usize = 4;

const PIN_BRICKS: usize = 2048;

const SHADOW_SHARE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Shape {
    Solid,
    Ladder,
    Streamed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Window {
    pub(crate) target: usize,
    pub(crate) last: usize,
    pub(crate) pin: usize,
    pub(crate) capacity: usize,
    shape: Shape,
}

impl Window {
    pub(crate) fn progressive(pyramid: &Pyramid, target: usize, capacity: usize) -> Self {
        Self::of(pyramid, target, capacity, Shape::Ladder)
    }

    pub(crate) fn assured(pyramid: &Pyramid, target: usize, capacity: usize) -> Self {
        Self::of(pyramid, target, capacity, Shape::Solid)
    }

    pub(crate) fn streamed(
        pyramid: &Pyramid,
        target: usize,
        capacity: usize,
        shadow: usize,
    ) -> Self {
        let mut window = Self::of(pyramid, target, capacity, Shape::Streamed);
        window.last = shadow.clamp(window.target, pyramid.level_count() - 1);
        window.pin = match window.last > window.target {
            true => window.last,
            false => window.target + 1,
        };
        window
    }

    pub(crate) fn shadow(pyramid: &Pyramid, target: usize, capacity: usize) -> usize {
        let count = pyramid.level_count();
        let share = (capacity / SHADOW_SHARE).max(1);
        (target + 1..count)
            .find(|level| BrickGrid::new(pyramid.level(*level).extent()).count() <= share)
            .unwrap_or(count - 1)
            .max(target)
    }

    fn of(pyramid: &Pyramid, target: usize, capacity: usize, shape: Shape) -> Self {
        assert!(capacity > 0, "a window streams into a positive slot count");
        assert!(
            pyramid.level_count() > 0,
            "a window spans the levels of a pyramid"
        );
        let count = pyramid.level_count();
        let target = target.min(count - 1);
        let ladder = shape == Shape::Ladder;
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
            shape,
        }
    }

    pub(crate) fn count(self) -> usize {
        self.levels().count()
    }

    pub(crate) fn truncates(self) -> bool {
        self.shape == Shape::Ladder && self.pin > self.last
    }

    pub(crate) fn levels_descending(self) -> impl Iterator<Item = usize> {
        let coarse = match self.shape {
            Shape::Ladder => Some((self.target + 1..=self.last).rev()),
            Shape::Solid | Shape::Streamed => None,
        };
        let shadow = match self.shape {
            Shape::Streamed => Some(self.last).filter(|last| *last != self.target),
            Shape::Solid | Shape::Ladder => None,
        };
        shadow
            .into_iter()
            .chain(coarse.into_iter().flatten())
            .chain(std::iter::once(self.target))
    }

    pub(crate) fn levels(self) -> impl Iterator<Item = usize> {
        let range = match self.shape {
            Shape::Ladder => self.target..=self.last,
            Shape::Solid | Shape::Streamed => self.target..=self.target,
        };
        let shadow = match self.shape {
            Shape::Streamed => Some(self.last).filter(|last| *last != self.target),
            Shape::Solid | Shape::Ladder => None,
        };
        range.chain(shadow)
    }
}
