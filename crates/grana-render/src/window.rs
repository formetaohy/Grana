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
            if tail + bricks > budget {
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

#[cfg(test)]
mod tests {
    use super::*;
    use grana_volume::{
        Calibration, ChannelInfo, Extent, Intensity, Level, Spacing, Statistics, VoxelFormat,
    };

    fn pyramid(sides: &[u32]) -> Pyramid {
        let levels = sides
            .iter()
            .map(|side| {
                Level::new(
                    Extent::new(*side, *side, *side),
                    Spacing::new(1.0, 1.0, 1.0),
                )
            })
            .collect::<Vec<_>>();
        Pyramid::new(
            levels,
            1,
            vec![ChannelInfo::new(
                "channel",
                [1.0, 1.0, 1.0],
                Statistics::of(Intensity::new(0.0, 255.0), 256),
                VoxelFormat::U8,
            )],
            1,
            1.0,
            Calibration::Recorded,
        )
    }

    fn tail(pyramid: &Pyramid, pin: usize) -> usize {
        if pin > pyramid.level_count() - 1 {
            return 0;
        }
        (pin..pyramid.level_count())
            .map(|level| BrickGrid::new(pyramid.level(level).extent()).count())
            .sum()
    }

    #[test]
    fn the_pin_tail_never_exceeds_its_share_of_capacity() {
        let pyramid = pyramid(&[1024, 512, 256, 128, 64, 32]);
        for capacity in [16usize, 64, 256, 1024, 4096] {
            for target in 0..pyramid.level_count() {
                let window = Window::of(&pyramid, target, capacity);
                let share = (capacity / PIN_SHARE).clamp(1, PIN_BRICKS);
                assert!(
                    tail(&pyramid, window.pin) <= share,
                    "capacity {capacity} target {target}: pin tail {} exceeds the share {share}",
                    tail(&pyramid, window.pin)
                );
            }
        }
    }

    #[test]
    fn an_unpinnable_pyramid_pins_nothing() {
        let pyramid = pyramid(&[100]);
        let window = Window::of(&pyramid, 0, 1);
        assert_eq!(
            window.pin,
            pyramid.level_count(),
            "a single level that outgrows the pin budget is not pinned at all"
        );
    }

    #[test]
    fn the_coarsest_level_joins_the_tail_when_it_fits() {
        let pyramid = pyramid(&[4096, 2048, 1024, 512, 256]);
        let window = Window::of(&pyramid, 0, 4096);
        assert!(
            window.pin < pyramid.level_count(),
            "a comfortable budget keeps the coarse fallback pinned"
        );
    }
}
