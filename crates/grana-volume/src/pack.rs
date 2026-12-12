use std::sync::Arc;

use rayon::prelude::*;

use crate::brick::{CELL_AXIS, CELL_COUNT, CELL_SIDE};
use crate::occupancy::OCCUPANCY_REACH;
use crate::voxel::{Depth, Quantum, VoxelUnits, fill_unit};
use crate::{BrickData, CHANNEL_LIMIT, ChannelInfo, ChannelSet, NoData, PADDED_SIDE, Pyramid};

pub const PACK: usize = 4;

pub const PACK_LIMIT: usize = CHANNEL_LIMIT;

const PADDED: usize = PADDED_SIDE as usize;

const CELL: usize = CELL_SIDE as usize;

fn texels(components: usize) -> usize {
    match components {
        1 => 1,
        2 => 2,
        3 | 4 => 4,
        _ => unreachable!("a channel pack holds one to four channels"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackSpec {
    depth: Depth,
    channels: Vec<usize>,
}

impl PackSpec {
    pub fn depth(&self) -> Depth {
        self.depth
    }

    pub fn channels(&self) -> &[usize] {
        &self.channels
    }

    pub fn texel_bytes(&self) -> usize {
        texels(self.channels.len()) * self.depth.bytes()
    }

    pub fn covers(&self, scope: ChannelSet) -> bool {
        self.channels.iter().all(|channel| scope.contains(*channel))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackLayout {
    packs: Vec<PackSpec>,
}

impl PackLayout {
    pub fn of(channels: &[ChannelInfo]) -> Self {
        assert!(
            channels.len() <= CHANNEL_LIMIT,
            "a layout packs at most {CHANNEL_LIMIT} channels"
        );
        let mut byte = Vec::new();
        let mut word = Vec::new();
        for (channel, info) in channels.iter().enumerate() {
            match Depth::of(info.format()) {
                Depth::Byte => byte.push(channel),
                Depth::Word => word.push(channel),
            }
        }
        let mut packs = Vec::new();
        let rest_byte = full(&byte, Depth::Byte, &mut packs);
        let rest_word = full(&word, Depth::Word, &mut packs);
        remainders(rest_byte, rest_word, &mut packs);
        assert!(
            packs.len() <= PACK_LIMIT,
            "a layout holds at most {PACK_LIMIT} packs"
        );
        Self { packs }
    }

    pub fn packs(&self) -> &[PackSpec] {
        &self.packs
    }

    pub fn pack_count(&self) -> usize {
        self.packs.len()
    }
}

fn spec(depth: Depth, channels: &[usize]) -> PackSpec {
    PackSpec {
        depth,
        channels: channels.to_vec(),
    }
}

fn full<'a>(queue: &'a [usize], depth: Depth, packs: &mut Vec<PackSpec>) -> &'a [usize] {
    let mut rest = queue;
    while rest.len() >= PACK {
        packs.push(spec(depth, &rest[..PACK]));
        rest = &rest[PACK..];
    }
    rest
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Plan {
    bytes: usize,
    packs: u32,
    mixed: u32,
}

fn remainders(byte: &[usize], word: &[usize], packs: &mut Vec<PackSpec>) {
    if byte.is_empty() && word.is_empty() {
        return;
    }
    if word.is_empty() {
        packs.push(spec(Depth::Byte, byte));
        return;
    }
    if byte.is_empty() {
        packs.push(spec(Depth::Word, word));
        return;
    }
    let mut best = Plan {
        bytes: texels(byte.len()) + texels(word.len()) * Depth::Word.bytes(),
        packs: 2,
        mixed: 0,
    };
    let mut mixed = (0, 0);
    for taken_byte in 0..=byte.len() {
        for taken_word in 0..=word.len() {
            if taken_byte == 0
                || taken_word == 0
                || taken_byte + taken_word > PACK
                || (taken_byte < byte.len() && taken_word < word.len())
            {
                continue;
            }
            let rest_byte = byte.len() - taken_byte;
            let rest_word = word.len() - taken_word;
            let candidate = Plan {
                bytes: texels(taken_byte + taken_word) * Depth::Word.bytes()
                    + if rest_byte > 0 { texels(rest_byte) } else { 0 }
                    + if rest_word > 0 {
                        texels(rest_word) * Depth::Word.bytes()
                    } else {
                        0
                    },
                packs: 1 + u32::from(rest_byte > 0) + u32::from(rest_word > 0),
                mixed: u32::from(taken_byte > 0 && taken_word > 0),
            };
            if candidate < best {
                best = candidate;
                mixed = (taken_byte, taken_word);
            }
        }
    }
    let (taken_byte, taken_word) = mixed;
    let rest_byte = &byte[..byte.len() - taken_byte];
    let rest_word = &word[..word.len() - taken_word];
    if !rest_byte.is_empty() {
        packs.push(spec(Depth::Byte, rest_byte));
    }
    if !rest_word.is_empty() {
        packs.push(spec(Depth::Word, rest_word));
    }
    if taken_byte > 0 || taken_word > 0 {
        let mut members = byte[byte.len() - taken_byte..].to_vec();
        members.extend(word[word.len() - taken_word..].iter().copied());
        members.sort_unstable();
        packs.push(PackSpec {
            depth: Depth::Word,
            channels: members,
        });
    }
}

pub fn packed_bytes(channels: &[ChannelInfo], scope: ChannelSet) -> u64 {
    let side = PADDED_SIDE as u64;
    PackLayout::of(channels)
        .packs()
        .iter()
        .filter(|spec| spec.covers(scope))
        .map(|spec| {
            side.pow(3) * spec.texel_bytes() as u64 + CELL_COUNT as u64 * size_of::<f32>() as u64
        })
        .sum()
}

pub fn fill_is_background(pyramid: &Pyramid, fill: NoData, scope: ChannelSet) -> bool {
    let layout = PackLayout::of(pyramid.channels());
    layout
        .packs()
        .iter()
        .filter(|spec| spec.covers(scope))
        .flat_map(|spec| {
            spec.channels()
                .iter()
                .map(move |channel| (spec.depth(), *channel))
        })
        .all(|(depth, channel)| {
            let info = &pyramid.channels()[channel];
            let background = fill_unit(info.intensity(), info.no_data(), info.fill(), depth);
            fill_unit(info.intensity(), info.no_data(), fill, depth) == background
        })
}

#[derive(Clone)]
enum Rows {
    Byte(Arc<Vec<u8>>),
    Word(Arc<Vec<u16>>),
}

impl Rows {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Byte(rows) => rows.as_slice(),
            Self::Word(rows) => bytemuck::cast_slice(rows.as_slice()),
        }
    }
}

pub const RANGE_PAIRS: usize = PACK * (1 + CELL_COUNT);

#[derive(Clone)]
pub struct Pack {
    components: usize,
    depth: Depth,
    ranges: [(u16, u16); RANGE_PAIRS],
    empty: bool,
    rows: Rows,
}

impl Pack {
    pub fn texel_bytes(&self) -> u32 {
        (texels(self.components) * self.depth.bytes()) as u32
    }

    pub fn empty(&self) -> bool {
        self.empty
    }

    pub fn ranges(&self) -> &[(u16, u16); RANGE_PAIRS] {
        &self.ranges
    }

    pub fn rows(&self) -> &[u8] {
        self.rows.bytes()
    }

    pub fn components(&self) -> usize {
        self.components
    }

    pub fn depth(&self) -> Depth {
        self.depth
    }

    fn of(pyramid: &Pyramid, data: &BrickData, spec: &PackSpec) -> Self {
        match spec.depth() {
            Depth::Byte => Self::assemble_byte(pyramid, data, spec),
            Depth::Word => Self::assemble_word(pyramid, data, spec),
        }
    }

    fn assemble_byte(pyramid: &Pyramid, data: &BrickData, spec: &PackSpec) -> Self {
        let staged = staged_byte(pyramid, data, spec);
        Self {
            components: spec.channels().len(),
            depth: Depth::Byte,
            ranges: staged.ranges,
            empty: staged.empty,
            rows: Rows::Byte(Arc::new(staged.rows)),
        }
    }

    fn assemble_word(pyramid: &Pyramid, data: &BrickData, spec: &PackSpec) -> Self {
        let staged = staged_word(pyramid, data, spec);
        Self {
            components: spec.channels().len(),
            depth: Depth::Word,
            ranges: staged.ranges,
            empty: staged.empty,
            rows: Rows::Word(Arc::new(staged.rows)),
        }
    }

    pub fn bytes(&self) -> u64 {
        (self.rows.bytes().len() + size_of_val(&self.ranges)) as u64
    }
}

struct StagedByte {
    rows: Vec<u8>,
    ranges: [(u16, u16); RANGE_PAIRS],
    empty: bool,
}

struct StagedWord {
    rows: Vec<u16>,
    ranges: [(u16, u16); RANGE_PAIRS],
    empty: bool,
}

fn staged_byte(pyramid: &Pyramid, data: &BrickData, spec: &PackSpec) -> StagedByte {
    let components = spec.channels().len();
    let sources = pack_units(pyramid, data, spec, Depth::Byte);
    let occupancy_sources = pack_units(pyramid, data, spec, Depth::Word);
    let backgrounds: [u8; PACK] = std::array::from_fn(|component| {
        let info = &pyramid.channels()[spec.channels()[component.min(components - 1)]];
        u8::of(fill_unit(
            info.intensity(),
            info.no_data(),
            info.fill(),
            Depth::Byte,
        ))
    });
    let stride = texels(components);
    let slice = PADDED * PADDED;
    let mut rows = vec![0u8; PADDED * PADDED * PADDED * stride];
    let mut lane = vec![0u8; slice * components];
    let mut occupancy_lane = vec![0u16; slice * components];
    let mut along = vec![0u8; slice];
    let mut empty = true;
    let mut ranges = [(u16::MAX, 0u16); RANGE_PAIRS];
    let mut fold = vec![(u16::MAX, 0u16); slice * components];
    for z in 0..PADDED {
        let first = z * slice;
        for component in 0..components {
            sources[component].quantize_pair(
                &occupancy_sources[component],
                first..first + slice,
                &mut lane[component * slice..(component + 1) * slice],
                &mut occupancy_lane[component * slice..(component + 1) * slice],
            );
        }
        let target = &mut rows[first * stride..(first + slice) * stride];
        let plane = |component: usize| &lane[component * slice..(component + 1) * slice];
        match components {
            1 => weave::<u8, 1>(
                [plane(0)],
                &backgrounds[..components],
                target,
                &mut along,
                &mut empty,
            ),
            2 => weave::<u8, 2>(
                [plane(0), plane(1)],
                &backgrounds[..components],
                target,
                &mut along,
                &mut empty,
            ),
            3 => weave::<u8, 3>(
                [plane(0), plane(1), plane(2)],
                &backgrounds[..components],
                target,
                &mut along,
                &mut empty,
            ),
            4 => weave::<u8, 4>(
                [plane(0), plane(1), plane(2), plane(3)],
                &backgrounds[..components],
                target,
                &mut along,
                &mut empty,
            ),
            _ => unreachable!("a channel pack holds one to four channels"),
        }
        fold_occupancy(&occupancy_lane, components, z, &mut ranges, &mut fold);
    }
    finish_ranges(&mut ranges, components);
    StagedByte {
        rows,
        ranges,
        empty,
    }
}

fn staged_word(pyramid: &Pyramid, data: &BrickData, spec: &PackSpec) -> StagedWord {
    let components = spec.channels().len();
    let sources = pack_units(pyramid, data, spec, Depth::Word);
    let backgrounds: [u16; PACK] = std::array::from_fn(|component| {
        let info = &pyramid.channels()[spec.channels()[component.min(components - 1)]];
        u16::of(fill_unit(
            info.intensity(),
            info.no_data(),
            info.fill(),
            Depth::Word,
        ))
    });
    let stride = texels(components);
    let slice = PADDED * PADDED;
    let mut rows = vec![0u16; PADDED * PADDED * PADDED * stride];
    let mut lane = vec![0u16; slice * components];
    let mut along = vec![0u16; slice];
    let mut empty = true;
    let mut ranges = [(u16::MAX, 0u16); RANGE_PAIRS];
    let mut fold = vec![(u16::MAX, 0u16); slice * components];
    for z in 0..PADDED {
        let first = z * slice;
        for (component, source) in sources[..components].iter().enumerate() {
            source.quantize(
                first..first + slice,
                &mut lane[component * slice..(component + 1) * slice],
            );
        }
        let target = &mut rows[first * stride..(first + slice) * stride];
        let plane = |component: usize| &lane[component * slice..(component + 1) * slice];
        match components {
            1 => weave::<u16, 1>(
                [plane(0)],
                &backgrounds[..components],
                target,
                &mut along,
                &mut empty,
            ),
            2 => weave::<u16, 2>(
                [plane(0), plane(1)],
                &backgrounds[..components],
                target,
                &mut along,
                &mut empty,
            ),
            3 => weave::<u16, 3>(
                [plane(0), plane(1), plane(2)],
                &backgrounds[..components],
                target,
                &mut along,
                &mut empty,
            ),
            4 => weave::<u16, 4>(
                [plane(0), plane(1), plane(2), plane(3)],
                &backgrounds[..components],
                target,
                &mut along,
                &mut empty,
            ),
            _ => unreachable!("a channel pack holds one to four channels"),
        }
        fold_occupancy(&lane, components, z, &mut ranges, &mut fold);
    }
    finish_ranges(&mut ranges, components);
    StagedWord {
        rows,
        ranges,
        empty,
    }
}

fn pack_units<'a>(
    pyramid: &Pyramid,
    data: &'a BrickData,
    spec: &PackSpec,
    depth: Depth,
) -> [VoxelUnits<'a>; PACK] {
    let components = spec.channels().len();
    std::array::from_fn(|component| {
        let channel = spec.channels()[component.min(components - 1)];
        let info = &pyramid.channels()[channel];
        data.channels()[channel].units(info.intensity(), info.no_data(), depth)
    })
}

fn merge(low: &mut u16, high: &mut u16, value: u16) {
    *low = (*low).min(value);
    *high = (*high).max(value);
}

fn fold_occupancy(
    lane: &[u16],
    components: usize,
    z: usize,
    ranges: &mut [(u16, u16); RANGE_PAIRS],
    fold: &mut [(u16, u16)],
) {
    assert_eq!(
        lane.len(),
        PADDED * PADDED * components,
        "an occupancy lane holds one value per component and texel"
    );
    assert!(
        z < PADDED,
        "an occupancy slice lies inside the padded brick"
    );
    let slice = PADDED * PADDED;
    let reach = OCCUPANCY_REACH;
    let (plane_scratch, across_scratch) = fold.split_at_mut(CELL_AXIS * CELL_AXIS);
    let across = &mut across_scratch[..PADDED * CELL_AXIS];
    let within =
        |at: usize| at.saturating_sub(reach - 1).div_ceil(CELL)..=(at / CELL).min(CELL_AXIS - 1);
    for component in 0..components {
        let plane_in = &lane[component * slice..(component + 1) * slice];
        across.fill((u16::MAX, 0u16));
        for (y, row) in plane_in.as_chunks::<PADDED>().0.iter().enumerate() {
            for cell in 0..CELL_AXIS {
                let low = cell * CELL;
                let mut pair = (u16::MAX, 0u16);
                for value in row[low..low + reach].iter().copied() {
                    merge(&mut pair.0, &mut pair.1, value);
                }
                across[y * CELL_AXIS + cell] = pair;
            }
        }
        plane_scratch.fill((u16::MAX, 0u16));
        for y in 0..PADDED {
            for cell in within(y) {
                for column in 0..CELL_AXIS {
                    let (spread_low, spread_high) = across[y * CELL_AXIS + column];
                    let slot = &mut plane_scratch[column * CELL_AXIS + cell];
                    merge(&mut slot.0, &mut slot.1, spread_low);
                    merge(&mut slot.0, &mut slot.1, spread_high);
                }
            }
        }
        let base = component * (1 + CELL_COUNT);
        for layer in within(z) {
            for cell in 0..CELL_AXIS {
                for column in 0..CELL_AXIS {
                    let (spread_low, spread_high) = plane_scratch[cell * CELL_AXIS + column];
                    let index = cell + CELL_AXIS * (column + CELL_AXIS * layer);
                    let slot = &mut ranges[base + 1 + index];
                    merge(&mut slot.0, &mut slot.1, spread_low);
                    merge(&mut slot.0, &mut slot.1, spread_high);
                }
            }
        }
    }
}

fn finish_ranges(ranges: &mut [(u16, u16); RANGE_PAIRS], components: usize) {
    for component in 0..components {
        let base = component * (1 + CELL_COUNT);
        let mut brick = (u16::MAX, 0u16);
        for pair in ranges[base + 1..base + 1 + CELL_COUNT].iter().copied() {
            merge(&mut brick.0, &mut brick.1, pair.0);
            merge(&mut brick.0, &mut brick.1, pair.1);
        }
        ranges[base] = brick;
    }
    for component in components..PACK {
        let base = component * (1 + CELL_COUNT);
        for pair in &mut ranges[base..base + 1 + CELL_COUNT] {
            if pair.0 == u16::MAX {
                *pair = (0, 0);
            }
        }
    }
}

fn weave<Q: Quantum, const N: usize>(
    lanes: [&[Q]; N],
    blanks: &[Q],
    target: &mut [Q],
    along: &mut [Q],
    empty: &mut bool,
) {
    let stride = texels(N);
    assert_eq!(
        blanks.len(),
        N,
        "a woven plane carries one background per lane"
    );
    assert!(
        lanes.iter().all(|lane| lane.len() == along.len()),
        "a woven plane holds one value per lane and texel"
    );
    assert_eq!(
        target.len(),
        along.len() * stride,
        "a woven plane fills every texel of its destination"
    );
    for (x, (slot, texel)) in along
        .iter_mut()
        .zip(target.chunks_exact_mut(stride))
        .enumerate()
    {
        let mut values = [Q::ZERO; 4];
        let mut held = Q::ZERO;
        let mut blank = true;
        for component in 0..N {
            let value = lanes[component][x];
            values[component] = value;
            held = held.max(value);
            blank &= value == blanks[component];
        }
        texel.copy_from_slice(&values[..stride]);
        *slot = held;
        *empty &= blank;
    }
}

#[derive(Clone)]
pub struct PackedBrick {
    channels: usize,
    packs: Vec<Option<Pack>>,
}

impl PackedBrick {
    pub fn of(data: &BrickData, pyramid: &Pyramid, scope: ChannelSet) -> Self {
        let channels = pyramid.channel_count();
        assert_eq!(
            data.channels().len(),
            channels,
            "a brick carries one value per dataset channel"
        );
        let layout = pyramid.pack_layout();
        let packs = layout
            .packs()
            .par_iter()
            .map(|spec| spec.covers(scope).then(|| Pack::of(pyramid, data, spec)))
            .collect::<Vec<_>>();
        Self { channels, packs }
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn pack(&self, pack: usize) -> Option<&Pack> {
        self.packs.get(pack).and_then(Option::as_ref)
    }

    pub fn packs(&self) -> impl Iterator<Item = (usize, &Pack)> {
        self.packs
            .iter()
            .enumerate()
            .filter_map(|(pack, held)| held.as_ref().map(|held| (pack, held)))
    }

    pub fn empty(&self) -> bool {
        self.packs().all(|(_, block)| block.empty())
    }

    pub fn bytes(&self) -> u64 {
        self.packs().map(|(_, block)| block.bytes()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brick::{BRICK_SIDE, BrickData, BrickGrid, PADDED_SIDE as PADDED_SIDE_U32};
    use crate::{Calibration, Extent, Intensity, Level, Statistics, VoxelData, VoxelFormat};

    fn cube(spikes: &[(usize, usize, usize, u8)]) -> VoxelData {
        let side = PADDED_SIDE_U32 as usize;
        let mut data = vec![0u8; side * side * side];
        for &(x, y, z, value) in spikes {
            data[z * side * side + y * side + x] = value;
        }
        VoxelData::U8(data)
    }

    fn fixture(channels: usize) -> (Pyramid, BrickData) {
        let extent = Extent::new(BRICK_SIDE, BRICK_SIDE, BRICK_SIDE);
        let infos = (0..channels)
            .map(|channel| {
                ChannelInfo::new(
                    format!("channel {channel}"),
                    [1.0, 1.0, 1.0],
                    Statistics::of(Intensity::new(0.0, 255.0), 256),
                    VoxelFormat::U8,
                )
            })
            .collect();
        let pyramid = Pyramid::new(
            vec![Level::new(extent, crate::Spacing::new(1.0, 1.0, 1.0))],
            1,
            infos,
            1,
            1.0,
            Calibration::Assumed,
        );
        let data = BrickData::new(
            (0..channels)
                .map(|channel| match channel {
                    0 => cube(&[(1, 1, 1, 255)]),
                    _ => cube(&[(32, 32, 32, 255)]),
                })
                .collect(),
        );
        (pyramid, data)
    }

    fn code(value: u8) -> u16 {
        (u32::from(value) * 65535 / 255) as u16
    }

    fn pair_of(pack: &Pack, component: usize, word: usize) -> (u16, u16) {
        pack.ranges()[component * (1 + CELL_COUNT) + word]
    }

    fn cell_word(x: usize, y: usize, z: usize) -> usize {
        1 + x + CELL_AXIS * (y + CELL_AXIS * z)
    }

    #[test]
    fn occupancy_ranges_hold_per_component_minima_and_maxima() {
        let (pyramid, data) = fixture(2);
        assert_eq!(BrickGrid::new(pyramid.level(0).extent()).count(), 1);
        let layout = PackLayout::of(pyramid.channels());
        let packed = PackedBrick::of(&data, &pyramid, ChannelSet::ALL);
        let (pack_index, _) = layout
            .packs()
            .iter()
            .enumerate()
            .next()
            .expect("the fixture layout holds a pack");
        let block = packed
            .pack(pack_index)
            .expect("the packed brick carries its channels");
        assert!(!block.empty(), "a spiked brick is not empty");
        let bottom = code(0);
        let top = code(255);
        assert_eq!(
            pair_of(block, 0, 0),
            (bottom, top),
            "the first channel brick range spans background to spike"
        );
        assert_eq!(
            pair_of(block, 1, 0),
            (bottom, top),
            "the second channel brick range spans background to spike"
        );
        assert_eq!(
            pair_of(block, 0, cell_word(0, 0, 0)),
            (bottom, top),
            "the first channel spike at interior origin lands in the first cell"
        );
        assert_eq!(
            pair_of(block, 0, cell_word(1, 0, 0)),
            (bottom, bottom),
            "the first channel spike lies outside the reach of the next cell"
        );
        assert_eq!(
            pair_of(block, 0, cell_word(3, 3, 3)),
            (bottom, bottom),
            "the first channel reaches nowhere near the far corner cell"
        );
        assert_eq!(
            pair_of(block, 1, cell_word(3, 3, 3)),
            (bottom, top),
            "the second channel spike at interior end lands in the far corner cell"
        );
        assert_eq!(
            pair_of(block, 1, cell_word(0, 0, 0)),
            (bottom, bottom),
            "the second channel stays empty in the first cell, independent of the first channel"
        );
        for component in 2..PACK {
            for word in 0..1 + CELL_COUNT {
                assert_eq!(
                    pair_of(block, component, word),
                    (0, 0),
                    "unused components carry empty ranges"
                );
            }
        }
    }

    #[test]
    fn occupancy_ranges_cover_the_halo_reach_exactly() {
        let (pyramid, data) = fixture(1);
        let packed = PackedBrick::of(&data, &pyramid, ChannelSet::ALL);
        let layout = PackLayout::of(pyramid.channels());
        let (pack_index, _) = layout
            .packs()
            .iter()
            .enumerate()
            .next()
            .expect("the fixture layout holds a pack");
        let block = packed
            .pack(pack_index)
            .expect("the packed brick carries its channel");
        let bottom = code(0);
        let top = code(255);
        assert_eq!(
            pair_of(block, 0, cell_word(0, 0, 0)),
            (bottom, top),
            "the spike voxel shares its cell"
        );
        assert_eq!(
            pair_of(block, 0, cell_word(0, 1, 0)),
            (bottom, bottom),
            "a texel one voxel inside the brick reaches only its own column"
        );
        assert_eq!(
            pair_of(block, 0, 0).1,
            top,
            "the brick maximum reaches the spike"
        );
        assert!(
            OCCUPANCY_REACH >= CELL_SIDE as usize,
            "the reach covers a whole cell by construction"
        );
    }
}
