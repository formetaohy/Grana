use std::ops::Range;

use grana_volume::NoData;

#[derive(Clone, Copy)]
pub(crate) struct Read<'a> {
    pub(crate) time: u32,
    pub(crate) level: usize,
    pub(crate) channel: usize,
    pub(crate) ranges: &'a [Range<u32>; 3],
    pub(crate) fill: NoData,
}

impl<'a> Read<'a> {
    pub(crate) fn new(
        time: u32,
        level: usize,
        channel: usize,
        ranges: &'a [Range<u32>; 3],
        fill: NoData,
    ) -> Self {
        Self {
            time,
            level,
            channel,
            ranges,
            fill,
        }
    }

    pub(crate) fn at(self, ranges: &'a [Range<u32>; 3]) -> Self {
        Self { ranges, ..self }
    }
}
