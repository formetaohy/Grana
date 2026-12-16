use std::collections::BTreeMap;

use grana_volume::{BrickGrid, Pyramid};

#[derive(Default)]
pub struct BrickMask {
    levels: BTreeMap<(u32, usize), Vec<u64>>,
}

impl BrickMask {
    pub fn load(
        pyramid: &Pyramid,
        time: u32,
        mut read: impl FnMut(usize) -> Option<Vec<u64>>,
    ) -> Self {
        assert!(time < pyramid.frame_count());
        let mut mask = Self::default();
        for (level, source) in pyramid.levels().iter().enumerate() {
            if let Some(words) = read(level) {
                let count = BrickGrid::new(source.extent()).count();
                assert!(words.len() <= count.div_ceil(64));
                if !count.is_multiple_of(64) && words.len() == count.div_ceil(64) {
                    assert_eq!(words[count / 64] >> (count % 64), 0);
                }
                if words.iter().any(|&bits| bits != 0) {
                    mask.levels.insert((time, level), words);
                }
            }
        }
        mask
    }

    pub fn count(&self) -> usize {
        self.levels
            .values()
            .flatten()
            .map(|word| word.count_ones() as usize)
            .sum()
    }

    pub fn capacity(&self, pyramid: &Pyramid) -> usize {
        let total = crate::reserve::brick_count(pyramid);
        if pyramid.frame_count() == 1 {
            total - self.count()
        } else {
            total
        }
    }

    pub(crate) fn into_words(self) -> Vec<(u32, usize, Vec<u64>)> {
        self.levels
            .into_iter()
            .map(|((time, level), words)| (time, level, words))
            .collect()
    }

    pub fn insert(&mut self, pyramid: &Pyramid, time: u32, level: usize, index: u32) {
        assert!(time < pyramid.frame_count());
        assert!((index as usize) < BrickGrid::new(pyramid.level(level).extent()).count());
        let words = self.levels.entry((time, level)).or_default();
        let word = index as usize / 64;
        if words.len() <= word {
            words.resize(word + 1, 0);
        }
        words[word] |= 1 << (index % 64);
    }
}
