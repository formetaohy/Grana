use std::sync::Arc;

use rayon::prelude::*;

use crate::brick::{CELL_AXIS, CELL_COUNT, CELL_SIDE};
use crate::occupancy::{OCCUPANCY_REACH, occupancy_unit};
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

#[derive(Clone, Debug)]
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

#[derive(Clone, Debug)]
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

#[derive(Clone)]
pub struct Pack {
    components: usize,
    depth: Depth,
    maximum: f32,
    empty: bool,
    cells: [f32; CELL_COUNT],
    rows: Rows,
}

impl Pack {
    pub fn texel_bytes(&self) -> u32 {
        (texels(self.components) * self.depth.bytes()) as u32
    }

    pub fn maximum(&self) -> f32 {
        self.maximum
    }

    pub fn empty(&self) -> bool {
        self.empty
    }

    pub fn cells(&self) -> &[f32] {
        &self.cells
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
            maximum: occupancy_unit(staged.maximum),
            empty: staged.empty,
            cells: staged.cells.map(occupancy_unit),
            rows: Rows::Byte(Arc::new(staged.rows)),
        }
    }

    fn assemble_word(pyramid: &Pyramid, data: &BrickData, spec: &PackSpec) -> Self {
        let staged = staged_word(pyramid, data, spec);
        Self {
            components: spec.channels().len(),
            depth: Depth::Word,
            maximum: occupancy_unit(staged.maximum),
            empty: staged.empty,
            cells: staged.cells.map(occupancy_unit),
            rows: Rows::Word(Arc::new(staged.rows)),
        }
    }

    pub fn bytes(&self) -> u64 {
        (self.rows.bytes().len() + size_of_val(&self.cells)) as u64
    }
}

struct StagedByte {
    rows: Vec<u8>,
    maximum: u16,
    empty: bool,
    cells: [u16; CELL_COUNT],
}

struct StagedWord {
    rows: Vec<u16>,
    maximum: u16,
    empty: bool,
    cells: [u16; CELL_COUNT],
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
    let mut cells = [0u16; CELL_COUNT];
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
        fold_occupancy(&occupancy_lane, components, z, &mut cells);
    }
    let maximum = cells.iter().copied().fold(0u16, u16::max);
    StagedByte {
        rows,
        maximum,
        empty,
        cells,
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
    let mut cells = [0u16; CELL_COUNT];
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
        fold_occupancy(&lane, components, z, &mut cells);
    }
    let maximum = cells.iter().copied().fold(0u16, u16::max);
    StagedWord {
        rows,
        maximum,
        empty,
        cells,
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

fn fold_occupancy(lane: &[u16], components: usize, z: usize, cells: &mut [u16; CELL_COUNT]) {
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
    let mut along = [0u16; PADDED * PADDED];
    for index in 0..slice {
        along[index] = (0..components)
            .map(|component| lane[component * slice + index])
            .fold(0u16, u16::max);
    }
    let mut across = [0u16; PADDED * CELL_AXIS];
    for (y, row) in along.as_chunks::<PADDED>().0.iter().enumerate() {
        for cell in 0..CELL_AXIS {
            let low = cell * CELL;
            across[y * CELL_AXIS + cell] =
                row[low..low + reach].iter().copied().fold(0u16, u16::max);
        }
    }
    let within =
        |at: usize| at.saturating_sub(reach - 1).div_ceil(CELL)..=(at / CELL).min(CELL_AXIS - 1);
    let mut plane = [0u16; CELL_AXIS * CELL_AXIS];
    for y in 0..PADDED {
        for cell in within(y) {
            for column in 0..CELL_AXIS {
                let slot = &mut plane[column * CELL_AXIS + cell];
                *slot = (*slot).max(across[y * CELL_AXIS + column]);
            }
        }
    }
    for layer in within(z) {
        for cell in 0..CELL_AXIS {
            for column in 0..CELL_AXIS {
                let slot = &mut cells[cell + CELL_AXIS * (column + CELL_AXIS * layer)];
                *slot = (*slot).max(plane[cell * CELL_AXIS + column]);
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
        let layout = PackLayout::of(pyramid.channels());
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
