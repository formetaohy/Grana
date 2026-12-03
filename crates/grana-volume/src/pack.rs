use std::sync::Arc;

use rayon::prelude::*;

use crate::voxel::{UNIT_MAXIMUM, fill_unit};
use crate::{
    BRICK_APRON, BrickData, CELL_AXIS, CELL_COUNT, CELL_SIDE, CHANNEL_LIMIT, ChannelSet, NoData,
    PADDED_SIDE, Pyramid,
};

pub const PACK: usize = 4;

pub const PACK_LIMIT: usize = CHANNEL_LIMIT / PACK;

const PADDED: usize = PADDED_SIDE as usize;

const APRON: usize = BRICK_APRON as usize;

const CELL: usize = CELL_SIDE as usize;

const _: () = assert!(
    cfg!(target_endian = "little"),
    "a packed brick stores its words little endian"
);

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

fn covers(channels: usize, scope: ChannelSet, pack: usize) -> bool {
    (pack * PACK..(pack + 1) * PACK).all(|channel| channel >= channels || scope.contains(channel))
}

pub fn packed_bytes(channels: usize, scope: ChannelSet) -> u64 {
    let side = PADDED_SIDE as u64;
    (0..pack_count(channels))
        .filter(|pack| covers(channels, scope, *pack))
        .map(|pack| {
            side.pow(3) * texels(components(channels, pack)) as u64 * 2
                + CELL_COUNT as u64 * size_of::<f32>() as u64
        })
        .sum()
}

pub fn fill_is_background(pyramid: &Pyramid, fill: NoData, scope: ChannelSet) -> bool {
    let channels = pyramid.channel_count();
    (0..pack_count(channels))
        .filter(|pack| covers(channels, scope, *pack))
        .flat_map(|pack| (0..components(channels, pack)).map(move |held| pack * PACK + held))
        .all(|channel| {
            let info = &pyramid.channels()[channel];
            let background = fill_unit(info.intensity(), info.no_data(), info.fill());
            fill_unit(info.intensity(), info.no_data(), fill) == background
        })
}

#[derive(Clone)]
pub struct Pack {
    components: usize,
    maximum: f32,
    empty: bool,
    cells: [f32; CELL_COUNT],
    rows: Arc<Vec<u16>>,
}

impl Pack {
    pub fn texel_bytes(&self) -> u32 {
        (texels(self.components) * size_of::<u16>()) as u32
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

    pub fn rows(&self) -> &[u16] {
        self.rows.as_slice()
    }

    pub fn components(&self) -> usize {
        self.components
    }

    pub fn restore(
        components: usize,
        maximum: f32,
        empty: bool,
        cells: [f32; CELL_COUNT],
        rows: Vec<u16>,
    ) -> Option<Self> {
        if !(1..=PACK).contains(&components) {
            return None;
        }
        if rows.len() != (PADDED_SIDE as usize).pow(3) * texels(components) {
            return None;
        }
        if !maximum.is_finite() || !(0.0..=UNIT_MAXIMUM).contains(&maximum) {
            return None;
        }
        if cells
            .iter()
            .any(|cell| !cell.is_finite() || !(0.0..=UNIT_MAXIMUM).contains(cell))
        {
            return None;
        }
        Some(Self {
            components,
            maximum,
            empty,
            cells,
            rows: Arc::new(rows),
        })
    }

    fn new(components: usize) -> Self {
        Self {
            components,
            maximum: 0.0,
            empty: true,
            cells: [0.0; CELL_COUNT],
            rows: Arc::new(vec![0; PADDED * PADDED * PADDED * texels(components)]),
        }
    }

    fn stage(&mut self, pyramid: &Pyramid, data: &BrickData, pack: usize) {
        let infos = (0..self.components)
            .map(|component| &pyramid.channels()[pack * PACK + component])
            .collect::<Vec<_>>();
        let sources = infos
            .iter()
            .enumerate()
            .map(|(component, info)| {
                data.channels()[pack * PACK + component].units(info.intensity(), info.no_data())
            })
            .collect::<Vec<_>>();
        let backgrounds = infos
            .iter()
            .map(|info| fill_unit(info.intensity(), info.no_data(), info.fill()))
            .map(|background| background.round() as u16)
            .collect::<Vec<_>>();
        let stride = texels(self.components);
        let row = PADDED * stride;
        let rows =
            Arc::get_mut(&mut self.rows).expect("a pack stages its rows while it owns them alone");
        rows.par_chunks_mut(row * PADDED)
            .enumerate()
            .for_each(|(slice, chunk)| {
                let range = slice * PADDED * PADDED..(slice + 1) * PADDED * PADDED;
                for (component, source) in sources.iter().enumerate() {
                    let mut x = 0;
                    let mut y = 0;
                    source.visit(range.clone(), |fixed| {
                        chunk[y * row + x * stride + component] = fixed.round() as u16;
                        x += 1;
                        if x == PADDED {
                            x = 0;
                            y += 1;
                        }
                    });
                }
            });
        let stored = rows.as_slice();
        let (maximum, empty) = (0..PADDED)
            .into_par_iter()
            .map(|z| {
                let mut maximum = 0u16;
                let mut empty = true;
                for y in 0..PADDED {
                    for x in 0..PADDED {
                        let base = (z * PADDED + y) * row + x * stride;
                        for (component, background) in backgrounds.iter().enumerate() {
                            let value = stored[base + component];
                            maximum = maximum.max(value);
                            empty &= value == *background;
                        }
                    }
                }
                (maximum, empty)
            })
            .reduce(
                || (0u16, true),
                |left, right| (left.0.max(right.0), left.1 && right.1),
            );
        let cells = (0..CELL_COUNT)
            .into_par_iter()
            .map(|cell| {
                let coord = [
                    cell % CELL_AXIS,
                    (cell / CELL_AXIS) % CELL_AXIS,
                    cell / (CELL_AXIS * CELL_AXIS),
                ]
                .map(|axis| axis * CELL);
                let mut maximum = 0u16;
                for z in coord[2]..coord[2] + CELL + 2 * APRON {
                    for y in coord[1]..coord[1] + CELL + 2 * APRON {
                        for x in coord[0]..coord[0] + CELL + 2 * APRON {
                            let base = (z * PADDED + y) * row + x * stride;
                            for component in 0..self.components {
                                maximum = maximum.max(stored[base + component]);
                            }
                        }
                    }
                }
                maximum
            })
            .collect::<Vec<u16>>();
        self.maximum = f32::from(maximum);
        self.empty = empty;
        for (cell, value) in self.cells.iter_mut().zip(cells) {
            *cell = f32::from(value);
        }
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
            .map(|pack| {
                covers(channels, scope, pack).then(|| {
                    let mut held = Pack::new(components(channels, pack));
                    held.stage(pyramid, data, pack);
                    held
                })
            })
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
        self.packs()
            .map(|(_, block)| (size_of_val(block.rows()) + size_of_val(block.cells())) as u64)
            .sum()
    }

    pub fn restore(channels: usize, packs: Vec<Option<Pack>>) -> Option<Self> {
        if !(1..=CHANNEL_LIMIT).contains(&channels) || packs.len() != pack_count(channels) {
            return None;
        }
        for (pack, held) in packs.iter().enumerate() {
            if let Some(held) = held
                && held.components() != components(channels, pack)
            {
                return None;
            }
        }
        Some(Self { channels, packs })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.stored_bytes() as usize);
        bytes.extend_from_slice(&MAGIC);
        bytes.push(VERSION);
        bytes.extend_from_slice(&(self.channels as u32).to_le_bytes());
        bytes.extend_from_slice(&(self.packs.len() as u32).to_le_bytes());
        for pack in &self.packs {
            let Some(pack) = pack else {
                bytes.push(ABSENT);
                continue;
            };
            bytes.push(PRESENT);
            bytes.push(pack.components as u8);
            bytes.push(u8::from(pack.empty));
            bytes.extend_from_slice(&pack.maximum.to_le_bytes());
            for cell in &pack.cells {
                bytes.extend_from_slice(&cell.to_le_bytes());
            }
            bytes.extend_from_slice(bytemuck::cast_slice(pack.rows.as_slice()));
        }
        assert_eq!(
            bytes.len() as u64,
            self.stored_bytes(),
            "an encoded brick holds the bytes it reports"
        );
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut reader = Reader { bytes };
        if reader.take(MAGIC.len())? != MAGIC || reader.u8()? != VERSION {
            return None;
        }
        let channels = reader.u32()? as usize;
        let count = reader.u32()? as usize;
        if !(1..=CHANNEL_LIMIT).contains(&channels) || count != pack_count(channels) {
            return None;
        }
        let mut packs = Vec::with_capacity(count);
        for _ in 0..count {
            match reader.u8()? {
                ABSENT => packs.push(None),
                PRESENT => {
                    let components = reader.u8()? as usize;
                    if !(1..=PACK).contains(&components) {
                        return None;
                    }
                    let empty = match reader.u8()? {
                        0 => false,
                        1 => true,
                        _ => return None,
                    };
                    let maximum = reader.f32()?;
                    let mut cells = [0.0f32; CELL_COUNT];
                    for cell in &mut cells {
                        *cell = reader.f32()?;
                    }
                    let rows = reader.u16s((PADDED_SIDE as usize).pow(3) * texels(components))?;
                    packs.push(Some(Pack::restore(
                        components, maximum, empty, cells, rows,
                    )?));
                }
                _ => return None,
            }
        }
        if !reader.bytes.is_empty() {
            return None;
        }
        Self::restore(channels, packs)
    }

    pub fn stored_bytes(&self) -> u64 {
        let packs = self
            .packs
            .iter()
            .map(|pack| match pack {
                None => 1,
                Some(pack) => PACK_HEADER + size_of_val(pack.rows.as_slice()),
            })
            .sum::<usize>();
        (HEADER + packs) as u64
    }
}

const MAGIC: [u8; 4] = *b"GRBP";

const VERSION: u8 = 1;

const HEADER: usize = MAGIC.len() + 1 + size_of::<u32>() + size_of::<u32>();

const PACK_HEADER: usize = 3 + size_of::<f32>() + CELL_COUNT * size_of::<f32>();

const ABSENT: u8 = 0;

const PRESENT: u8 = 1;

struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.bytes.split_at_checked(count)?;
        self.bytes = rest;
        Some(taken)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    fn u16s(&mut self, count: usize) -> Option<Vec<u16>> {
        let bytes = self.take(count.checked_mul(size_of::<u16>())?)?;
        Some(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect(),
        )
    }

    fn u32(&mut self) -> Option<u32> {
        let bytes = self.take(size_of::<u32>())?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_bits(self.u32()?))
    }
}
