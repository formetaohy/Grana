use grana_volume::{BrickGrid, LABEL_SLOT_WORDS, PACK_LIMIT, PADDED_SIDE, Pyramid};

use crate::atlas;
use crate::brick::{self, BrickArena};
use crate::label_store;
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
    Support,
    Surface,
    Frames,
    Splats,
}

impl Charge {
    pub(crate) const COUNT: usize = 9;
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
        slots: usize,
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
                slots,
                surface,
            } if budget > least => Some(Self::Display {
                budget: (budget / 2).max(least),
                slots,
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
        max_allocation: u64,
    ) -> Result<Self, String> {
        let slot_bytes = slot_bytes(pyramid);
        let slot_limit = slot_limit(pyramid, max_allocation);
        match allocation {
            Allocation::Display {
                budget,
                slots,
                surface,
            } => {
                let (slots, record_limit) = display(
                    pyramid,
                    budget,
                    labels,
                    max_dimension,
                    slots,
                    surface,
                    slot_limit,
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
                let mut wanted = slots
                    .max(MINIMUM_SLOTS as usize)
                    .min(brick_count(pyramid))
                    .max(1);
                loop {
                    let grid = cover(wanted, max_dimension, slot_limit)?;
                    let capacity = grid.capacity();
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
                    if wanted <= MINIMUM_SLOTS as usize || capacity <= MINIMUM_SLOTS as usize {
                        return Err(format!(
                            "an export at this size holds {:.1} MiB of frame targets, {:.1} MiB for the smallest brick residency and {:.1} MiB of surfaces, and the export ceiling holds {:.1} MiB; lower the export width",
                            held as f64 / (1u64 << 20) as f64,
                            least.total() as f64 / (1u64 << 20) as f64,
                            surface as f64 / (1u64 << 20) as f64,
                            ceiling as f64 / (1u64 << 20) as f64
                        ));
                    }
                    let next = ((capacity as u128 * ceiling as u128) / total.max(1) as u128)
                        .min((wanted - 1) as u128)
                        .max(MINIMUM_SLOTS as u128);
                    wanted = next as usize;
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
    labels: usize,
    max_dimension: u32,
    wanted: usize,
    surface: u64,
    slot_limit: usize,
) -> Result<(Slots, usize), String> {
    let slot_bytes = slot_bytes(pyramid);
    let limit = (budget / RECORD_SHARE / brick::RECORD_BYTES) as usize;
    let record_limit = limit.max(coarsest_count(pyramid));
    let (_, records) = BrickArena::plan(pyramid, record_limit).ok_or_else(|| {
        format!(
            "the brick residency cannot hold the {} records of the coarsest level",
            coarsest_count(pyramid)
        )
    })?;
    let held = budget
        .saturating_sub(brick::charge(records))
        .saturating_sub(surface)
        .saturating_sub(floor(pyramid, labels));
    let affordable = (held / per_slot(pyramid, slot_bytes))
        .max(1)
        .min(slot_limit as u64);
    let affordable = usize::try_from(affordable).unwrap_or(usize::MAX);
    let slots = match wanted {
        0 => Slots::fitting(MINIMUM_SLOTS as usize, max_dimension),
        _ => cover(wanted, max_dimension, affordable)
            .ok()
            .unwrap_or_else(|| Slots::fitting(affordable, max_dimension)),
    };
    Ok((slots, record_limit))
}

fn dataset(pyramid: &Pyramid, slots: Slots, record_limit: usize, labels: usize) -> Charges {
    let capacity = slots.capacity();
    let (_, records) = BrickArena::plan(pyramid, record_limit)
        .expect("a planned arena holds the records of its levels");
    let mut charges = Charges::default();
    charges.set(Charge::Atlas, atlas::bytes(slots, pyramid.channels()));
    charges.set(Charge::Records, brick::charge(records));
    charges.set(
        Charge::Occupancy,
        occupancy::bytes(capacity, pyramid.channel_count()),
    );
    charges.set(Charge::Shadow, shadow::bytes());
    charges.set(
        Charge::Scene,
        table::bytes(labels, palette_entries(pyramid)),
    );
    charges
}

fn per_slot(pyramid: &Pyramid, slot_bytes: u64) -> u64 {
    slot_bytes + occupancy::bytes(1, pyramid.channel_count())
}

fn floor(pyramid: &Pyramid, labels: usize) -> u64 {
    shadow::bytes() + table::bytes(labels, palette_entries(pyramid)) + label_store::DUMMY_BYTES
}

fn palette_entries(pyramid: &Pyramid) -> usize {
    crate::table::Coverage::of(pyramid).entries()
}

pub(crate) fn slot_bytes(pyramid: &Pyramid) -> u64 {
    let texels = u64::from(PADDED_SIDE).pow(3);
    let packing = pyramid.pack_layout();
    let scalar = packing
        .packs()
        .iter()
        .filter(|spec| !spec.is_label())
        .map(|spec| spec.texel_bytes() as u64)
        .sum::<u64>()
        * texels;
    let label = match packing.has_labels() {
        true => {
            u64::from(LABEL_SLOT_WORDS) * size_of::<u32>() as u64
                + PACK_LIMIT as u64 * size_of::<u32>() as u64
        }
        false => 0,
    };
    scalar + label
}

pub(crate) fn least(pyramid: &Pyramid, slot_bytes: u64, labels: usize) -> u64 {
    slot_bytes * MINIMUM_SLOTS + brick::charge(coarsest_count(pyramid)) + floor(pyramid, labels)
}

fn coarsest_count(pyramid: &Pyramid) -> usize {
    BrickGrid::new(pyramid.level(pyramid.level_count() - 1).extent()).count()
}

pub(crate) fn brick_count(pyramid: &Pyramid) -> usize {
    pyramid
        .levels()
        .iter()
        .map(|level| BrickGrid::new(level.extent()).count())
        .sum()
}

fn slot_limit(pyramid: &Pyramid, max_allocation: u64) -> usize {
    let texels = (grana_volume::PADDED_SIDE as u64).pow(3);
    let packing = pyramid.pack_layout();
    let texel = packing
        .packs()
        .iter()
        .filter(|spec| !spec.is_label())
        .map(|spec| spec.texel_bytes() as u64)
        .max()
        .unwrap_or(0);
    let usable = max_allocation.saturating_sub(max_allocation / 16);
    let scalar = match texel > 0 {
        true => {
            usize::try_from((usable / (texels.saturating_mul(texel)).max(1)).max(MINIMUM_SLOTS))
                .unwrap_or(usize::MAX)
        }
        false => usize::MAX,
    };
    let label = match packing.has_labels() {
        true => usize::try_from(
            (usable / (u64::from(LABEL_SLOT_WORDS) * size_of::<u32>() as u64).max(1))
                .max(MINIMUM_SLOTS),
        )
        .unwrap_or(usize::MAX),
        false => usize::MAX,
    };
    scalar.min(label)
}

fn cover(wanted: usize, max_dimension: u32, limit: usize) -> Result<Slots, String> {
    let mut wanted = wanted.min(limit).max(1);
    loop {
        let slots = Slots::covering(wanted, max_dimension)?;
        if slots.capacity() <= limit {
            return Ok(slots);
        }
        if wanted <= 1 {
            return Err(format!(
                "the renderer's device allocates at most {limit} brick slots for one atlas texture"
            ));
        }
        let next = (wanted as u128 * limit as u128) / slots.capacity() as u128;
        wanted = (next as usize).clamp(1, wanted - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::cover;

    #[test]
    fn an_allocation_limit_bounds_the_atlas_grid() {
        for (dimension, limits) in [(256u32, &[8usize, 64][..]), (2048, &[8, 64, 1000])] {
            for &limit in limits {
                let slots = cover(usize::MAX / 4, dimension, limit)
                    .expect("a reachable slot limit covers the demand");
                assert!(
                    slots.capacity() <= limit,
                    "{} slots exceed the limit {limit}",
                    slots.capacity()
                );
            }
        }
        assert!(cover(1, 2048, 1).is_err());
    }
}
