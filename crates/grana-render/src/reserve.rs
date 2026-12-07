use grana_volume::{BrickGrid, Pyramid};

use crate::atlas;
use crate::brick::{self, BrickArena};
use crate::occupancy;
use crate::shadow;
use crate::slots::Slots;
use crate::table;

const RECORD_SHARE: u64 = 16;

const MINIMUM_SLOTS: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Charge {
    Atlas = 0,
    Records,
    Occupancy,
    Shadow,
    Scene,
    Lane,
    Support,
    Surface,
    Frames,
    Splats,
}

impl Charge {
    pub(crate) const COUNT: usize = 10;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Charges([u64; Charge::COUNT]);

impl Charges {
    pub(crate) fn of(self, charge: Charge) -> u64 {
        self.0[charge as usize]
    }

    pub(crate) fn set(&mut self, charge: Charge, bytes: u64) {
        self.0[charge as usize] = bytes;
    }

    pub(crate) fn total(self) -> u64 {
        self.0.iter().sum()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Footprint {
    pub(crate) frames: u64,
    pub(crate) splats: u64,
    pub(crate) support: u64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Allocation {
    Display {
        budget: u64,
        volume: bool,
        surface: u64,
    },
    Export {
        slots: usize,
        ceiling: u64,
        surface: u64,
    },
}

impl Allocation {
    pub(crate) fn shrink(self, least: u64) -> Option<Self> {
        match self {
            Self::Display {
                budget,
                volume,
                surface,
            } if budget > least => Some(Self::Display {
                budget: (budget / 2).max(least),
                volume,
                surface,
            }),
            Self::Export {
                slots,
                ceiling,
                surface,
            } if slots > MINIMUM_SLOTS as usize => Some(Self::Export {
                slots: (slots / 2).max(MINIMUM_SLOTS as usize),
                ceiling,
                surface,
            }),
            Self::Display { .. } | Self::Export { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    target: u64,
    slots: Slots,
    record_limit: usize,
    slot_bytes: u64,
    surface: u64,
    charges: Charges,
}

impl Plan {
    pub(crate) fn of(
        pyramid: &Pyramid,
        allocation: Allocation,
        footprint: Footprint,
        labels: usize,
        max_dimension: u32,
    ) -> Result<Self, String> {
        let slot_bytes = slot_bytes(pyramid);
        match allocation {
            Allocation::Display {
                budget,
                volume,
                surface,
            } => {
                let (slots, record_limit) = display(
                    pyramid,
                    budget,
                    slot_bytes,
                    labels,
                    max_dimension,
                    volume,
                    surface,
                )?;
                let charges = dataset(pyramid, slots, record_limit, labels);
                Ok(Self::assemble(
                    Self {
                        target: budget,
                        slots,
                        record_limit,
                        slot_bytes,
                        surface,
                        charges,
                    },
                    charges,
                    footprint,
                ))
            }
            Allocation::Export {
                slots,
                ceiling,
                surface,
            } => {
                let record_limit = brick_count(pyramid) + 1;
                let least = dataset(
                    pyramid,
                    Slots::covering(MINIMUM_SLOTS as usize, max_dimension)?,
                    record_limit,
                    labels,
                );
                let room = ceiling.saturating_sub(least.total());
                if surface > room {
                    return Err(format!(
                        "an export at this size draws {:.1} MiB of surfaces and holds at most {:.1} MiB for them; lower the export resolution or hide some object sets",
                        surface as f64 / (1u64 << 20) as f64,
                        room as f64 / (1u64 << 20) as f64
                    ));
                }
                let held = footprint.frames + footprint.splats + footprint.support;
                let mut slots = slots
                    .max(MINIMUM_SLOTS as usize)
                    .min(Slots::limit(max_dimension).pow(3))
                    .min(brick_count(pyramid));
                loop {
                    let grid = Slots::covering(slots, max_dimension)?;
                    let charges = dataset(pyramid, grid, record_limit, labels);
                    let total = charges.total() + surface + held;
                    if total <= ceiling {
                        return Ok(Self::assemble(
                            Self {
                                target: total,
                                slots: grid,
                                record_limit,
                                slot_bytes,
                                surface,
                                charges,
                            },
                            charges,
                            footprint,
                        ));
                    }
                    if slots <= MINIMUM_SLOTS as usize {
                        return Err(format!(
                            "an export at this size holds {:.1} MiB of frame targets, {:.1} MiB for the smallest brick residency and {:.1} MiB of surfaces, and the export ceiling holds {:.1} MiB; lower the export width",
                            held as f64 / (1u64 << 20) as f64,
                            least.total() as f64 / (1u64 << 20) as f64,
                            surface as f64 / (1u64 << 20) as f64,
                            ceiling as f64 / (1u64 << 20) as f64
                        ));
                    }
                    slots = ((slots as u64).saturating_mul(ceiling) / total)
                        .clamp(MINIMUM_SLOTS, slots as u64 - 1)
                        as usize;
                }
            }
        }
    }

    fn assemble(mut plan: Self, mut charges: Charges, footprint: Footprint) -> Self {
        charges.set(Charge::Surface, plan.surface);
        charges.set(Charge::Frames, footprint.frames);
        charges.set(Charge::Splats, footprint.splats);
        charges.set(Charge::Support, footprint.support);
        plan.charges = charges;
        plan
    }

    pub(crate) fn target(&self) -> u64 {
        self.target
    }

    pub(crate) fn slots(&self) -> Slots {
        self.slots
    }

    pub(crate) fn slot_bytes(&self) -> u64 {
        self.slot_bytes
    }

    pub(crate) fn record_limit(&self) -> usize {
        self.record_limit
    }

    pub(crate) fn surface(&self) -> u64 {
        self.surface
    }

    pub(crate) fn dataset(&self) -> u64 {
        self.charges.total()
            - self.charges.of(Charge::Surface)
            - self.charges.of(Charge::Frames)
            - self.charges.of(Charge::Splats)
            - self.charges.of(Charge::Support)
    }

    pub(crate) fn residency(&self) -> u64 {
        self.dataset() + self.surface
    }

    pub(crate) fn total(&self) -> u64 {
        self.charges.total()
    }
}

fn display(
    pyramid: &Pyramid,
    budget: u64,
    slot_bytes: u64,
    labels: usize,
    max_dimension: u32,
    volume: bool,
    surface: u64,
) -> Result<(Slots, usize), String> {
    let limit = (budget / RECORD_SHARE / brick::RECORD_BYTES) as usize;
    let record_limit = limit.max(coarsest_count(pyramid));
    let (_, records) = BrickArena::plan(pyramid, record_limit).ok_or_else(|| {
        format!(
            "the brick residency cannot hold the {} records of the coarsest level",
            coarsest_count(pyramid)
        )
    })?;
    let held = budget
        .saturating_sub(brick::size(records))
        .saturating_sub(surface)
        .saturating_sub(floor(pyramid, labels));
    let affordable = (held / per_slot(slot_bytes)).max(1);
    let affordable = usize::try_from(affordable).unwrap_or(usize::MAX);
    let slots = match volume {
        true => Slots::covering(brick_count(pyramid), max_dimension)
            .ok()
            .filter(|slots| slots.capacity() <= affordable)
            .unwrap_or_else(|| Slots::fitting(affordable, max_dimension)),
        false => Slots::fitting(MINIMUM_SLOTS as usize, max_dimension),
    };
    Ok((slots, record_limit))
}

fn dataset(pyramid: &Pyramid, slots: Slots, record_limit: usize, labels: usize) -> Charges {
    let capacity = slots.capacity();
    let (_, records) = BrickArena::plan(pyramid, record_limit)
        .expect("a planned arena holds the records of its levels");
    let mut charges = Charges::default();
    charges.set(Charge::Atlas, atlas::bytes(slots, pyramid.channels()));
    charges.set(Charge::Records, brick::size(records));
    charges.set(Charge::Occupancy, occupancy::bytes(capacity));
    charges.set(Charge::Shadow, shadow::bytes());
    charges.set(
        Charge::Scene,
        table::bytes(labels, palette_entries(pyramid)),
    );
    charges.set(Charge::Lane, 2 * crate::lane::SUPPORT_BYTES);
    charges
}

fn per_slot(slot_bytes: u64) -> u64 {
    slot_bytes + occupancy::bytes(1)
}

fn floor(pyramid: &Pyramid, labels: usize) -> u64 {
    shadow::bytes()
        + table::bytes(labels, palette_entries(pyramid))
        + 2 * crate::lane::SUPPORT_BYTES
}

fn palette_entries(pyramid: &Pyramid) -> usize {
    crate::table::Coverage::of(pyramid).entries()
}

pub(crate) fn slot_bytes(pyramid: &Pyramid) -> u64 {
    let channels = pyramid.channel_count();
    let depths = grana_volume::depths(pyramid.channels());
    (0..grana_volume::pack_count(channels))
        .map(|pack| {
            grana_volume::texels(grana_volume::components(channels, pack)) * depths[pack].bytes()
        })
        .sum::<usize>() as u64
        * (grana_volume::PADDED_SIDE as u64).pow(3)
}

pub(crate) fn least(pyramid: &Pyramid, slot_bytes: u64, labels: usize) -> u64 {
    slot_bytes * MINIMUM_SLOTS
        + coarsest_count(pyramid) as u64 * brick::RECORD_BYTES
        + floor(pyramid, labels)
}

fn coarsest_count(pyramid: &Pyramid) -> usize {
    BrickGrid::new(pyramid.level(pyramid.level_count() - 1).extent()).count()
}

fn brick_count(pyramid: &Pyramid) -> usize {
    pyramid
        .levels()
        .iter()
        .map(|level| BrickGrid::new(level.extent()).count())
        .sum()
}
