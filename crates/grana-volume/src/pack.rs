use std::sync::Arc;

use rayon::prelude::*;

use crate::occupancy::{OCCUPANCY_REACH, occupancy_unit};
use crate::voxel::{Depth, Quantum, fill_unit};
use crate::{
    BrickData, CELL_AXIS, CELL_COUNT, CELL_SIDE, CHANNEL_LIMIT, ChannelInfo, ChannelSet, NoData,
    PADDED_SIDE, Pyramid,
};

pub const PACK: usize = 4;

pub const PACK_LIMIT: usize = CHANNEL_LIMIT / PACK;

const PADDED: usize = PADDED_SIDE as usize;

const CELL: usize = CELL_SIDE as usize;

pub fn pack_count(channels: usize) -> usize {
    channels.div_ceil(PACK)
}

pub fn components(channels: usize, pack: usize) -> usize {
    assert!(pack * PACK < channels, "a pack holds at least one channel");
    (channels - pack * PACK).min(PACK)
}

pub fn texels(components: usize) -> usize {
    match components {
        1 => 1,
        2 => 2,
        3 | 4 => 4,
        _ => unreachable!("a channel pack holds one to four channels"),
    }
}

pub fn depth(channels: &[ChannelInfo], pack: usize) -> Depth {
    (pack * PACK..(pack + 1) * PACK)
        .filter_map(|channel| channels.get(channel))
        .map(|info| Depth::of(info.format()))
        .fold(Depth::Byte, Depth::wider)
}

pub fn depths(channels: &[ChannelInfo]) -> [Depth; PACK_LIMIT] {
    std::array::from_fn(|pack| depth(channels, pack))
}

fn covers(channels: usize, scope: ChannelSet, pack: usize) -> bool {
    (pack * PACK..(pack + 1) * PACK).all(|channel| channel >= channels || scope.contains(channel))
}

pub fn packed_bytes(channels: &[ChannelInfo], scope: ChannelSet) -> u64 {
    let side = PADDED_SIDE as u64;
    let depths = depths(channels);
    (0..pack_count(channels.len()))
        .filter(|pack| covers(channels.len(), scope, *pack))
        .map(|pack| {
            side.pow(3) * (texels(components(channels.len(), pack)) * depths[pack].bytes()) as u64
                + CELL_COUNT as u64 * size_of::<f32>() as u64
        })
        .sum()
}

pub fn fill_is_background(pyramid: &Pyramid, fill: NoData, scope: ChannelSet) -> bool {
    let channels = pyramid.channel_count();
    let depths = depths(pyramid.channels());
    (0..pack_count(channels))
        .filter(|pack| covers(channels, scope, *pack))
        .flat_map(|pack| {
            (0..components(channels, pack)).map(move |held| (pack, pack * PACK + held))
        })
        .all(|(pack, channel)| {
            let info = &pyramid.channels()[channel];
            let background = fill_unit(info.intensity(), info.no_data(), info.fill(), depths[pack]);
            fill_unit(info.intensity(), info.no_data(), fill, depths[pack]) == background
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

    fn of(pyramid: &Pyramid, data: &BrickData, pack: usize) -> Self {
        match depth(pyramid.channels(), pack) {
            Depth::Byte => assemble::<u8>(pyramid, data, pack, |rows| Rows::Byte(Arc::new(rows))),
            Depth::Word => assemble::<u16>(pyramid, data, pack, |rows| Rows::Word(Arc::new(rows))),
        }
    }

    pub fn bytes(&self) -> u64 {
        (self.rows.bytes().len() + size_of_val(&self.cells)) as u64
    }
}

struct Staged<Q> {
    rows: Vec<Q>,
    maximum: u16,
    empty: bool,
    cells: [u16; CELL_COUNT],
}

fn assemble<Q: Quantum>(
    pyramid: &Pyramid,
    data: &BrickData,
    pack: usize,
    rows: impl FnOnce(Vec<Q>) -> Rows,
) -> Pack {
    let staged = staged::<Q>(pyramid, data, pack);
    Pack {
        components: components(pyramid.channel_count(), pack),
        depth: Q::DEPTH,
        maximum: occupancy_unit(staged.maximum),
        empty: staged.empty,
        cells: staged.cells.map(occupancy_unit),
        rows: rows(staged.rows),
    }
}

fn staged<Q: Quantum>(pyramid: &Pyramid, data: &BrickData, pack: usize) -> Staged<Q> {
    let components = components(pyramid.channel_count(), pack);
    let infos = (0..components)
        .map(|component| &pyramid.channels()[pack * PACK + component])
        .collect::<Vec<_>>();
    let sources = infos
        .iter()
        .enumerate()
        .map(|(component, info)| {
            data.channels()[pack * PACK + component].units(
                info.intensity(),
                info.no_data(),
                Q::DEPTH,
            )
        })
        .collect::<Vec<_>>();
    let occupancy_sources = infos
        .iter()
        .enumerate()
        .map(|(component, info)| {
            data.channels()[pack * PACK + component].units(
                info.intensity(),
                info.no_data(),
                Depth::Word,
            )
        })
        .collect::<Vec<_>>();
    let backgrounds = infos
        .iter()
        .map(|info| fill_unit(info.intensity(), info.no_data(), info.fill(), Q::DEPTH))
        .map(Q::of)
        .collect::<Vec<_>>();
    let stride = texels(components);
    let slice = PADDED * PADDED;
    let mut rows = vec![Q::ZERO; PADDED * PADDED * PADDED * stride];
    let mut lane = vec![Q::ZERO; slice * components];
    let mut occupancy_lane = vec![0u16; slice * components];
    let mut along = vec![Q::ZERO; slice];
    let mut occupancy_along = vec![0u16; slice];
    let mut empty = true;
    let mut cells = [0u16; CELL_COUNT];
    let mut across = [0u16; PADDED * CELL_AXIS];
    let reach = OCCUPANCY_REACH;
    for z in 0..PADDED {
        let first = z * slice;
        for (component, source) in sources.iter().enumerate() {
            source.quantize(
                first..first + slice,
                &mut lane[component * slice..(component + 1) * slice],
            );
        }
        for (component, source) in occupancy_sources.iter().enumerate() {
            source.quantize(
                first..first + slice,
                &mut occupancy_lane[component * slice..(component + 1) * slice],
            );
        }
        let target = &mut rows[first * stride..(first + slice) * stride];
        let plane = |component: usize| &lane[component * slice..(component + 1) * slice];
        match components {
            1 => weave::<Q, 1>([plane(0)], &backgrounds, target, &mut along, &mut empty),
            2 => weave::<Q, 2>(
                [plane(0), plane(1)],
                &backgrounds,
                target,
                &mut along,
                &mut empty,
            ),
            3 => weave::<Q, 3>(
                [plane(0), plane(1), plane(2)],
                &backgrounds,
                target,
                &mut along,
                &mut empty,
            ),
            4 => weave::<Q, 4>(
                [plane(0), plane(1), plane(2), plane(3)],
                &backgrounds,
                target,
                &mut along,
                &mut empty,
            ),
            _ => unreachable!("a channel pack holds one to four channels"),
        }
        for index in 0..slice {
            occupancy_along[index] = (0..components)
                .map(|component| occupancy_lane[component * slice + index])
                .fold(0u16, u16::max);
        }
        for (y, row) in occupancy_along.as_chunks::<PADDED>().0.iter().enumerate() {
            for cell in 0..CELL_AXIS {
                let low = cell * CELL;
                across[y * CELL_AXIS + cell] =
                    row[low..low + reach].iter().copied().fold(0u16, u16::max);
            }
        }
        let within = |at: usize| {
            at.saturating_sub(reach - 1).div_ceil(CELL)..=(at / CELL).min(CELL_AXIS - 1)
        };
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
    let maximum = cells.iter().copied().fold(0u16, u16::max);
    Staged {
        rows,
        maximum,
        empty,
        cells,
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
        let packs = (0..pack_count(channels))
            .into_par_iter()
            .map(|pack| covers(channels, scope, pack).then(|| Pack::of(pyramid, data, pack)))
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
