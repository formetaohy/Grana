use grana_volume::{BrickGrid, LABEL_SLOT_WORDS, PACK_LIMIT, PADDED_SIDE, Pyramid};

use crate::brick::{self, BrickArena};
use crate::label_store;
use crate::occupancy;
use crate::shadow;
use crate::slots::Slots;
use crate::table;

const RECORD_SHARE: u64 = 16;

pub(crate) const MINIMUM_SLOTS: usize = 2;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    budget: u64,
    slots: Slots,
    record_limit: usize,
    slot_bytes: u64,
    surface: u64,
}

impl Plan {
    pub(crate) fn display(
        pyramid: &Pyramid,
        budget: u64,
        wanted: usize,
        labels: usize,
        max_dimension: u32,
        max_allocation: u64,
    ) -> Result<Self, String> {
        let coarsest = coarsest_count(pyramid);
        let limit = (budget / RECORD_SHARE / brick::RECORD_BYTES) as usize;
        let record_limit = limit.max(coarsest);
        let fixed = fixed(pyramid, record_limit, labels)?;
        let affordable = affordable(pyramid, budget.saturating_sub(fixed), max_allocation);
        let slots = match wanted {
            0 => {
                let slots = Slots::fitting(MINIMUM_SLOTS, max_dimension);
                if slots.capacity() > affordable {
                    return Err(too_small(budget, fixed));
                }
                slots
            }
            wanted => cover(wanted, max_dimension, affordable)?,
        };
        Ok(Self {
            budget,
            slots,
            record_limit,
            slot_bytes: slot_bytes(pyramid),
            surface: 0,
        })
    }

    pub(crate) fn export(
        pyramid: &Pyramid,
        budget: u64,
        wanted: usize,
        labels: usize,
        max_dimension: u32,
        max_allocation: u64,
    ) -> Result<Self, String> {
        let record_limit = brick_count(pyramid) + 1;
        let fixed = fixed(pyramid, record_limit, labels)?;
        let affordable = affordable(pyramid, budget.saturating_sub(fixed), max_allocation);
        let limit = affordable.min(slot_limit(pyramid, max_allocation));
        if limit == 0 {
            return Err(too_small(budget, fixed));
        }
        let slots = cover(wanted.max(1), max_dimension, limit)?;
        Ok(Self {
            budget,
            slots,
            record_limit,
            slot_bytes: slot_bytes(pyramid),
            surface: 0,
        })
    }

    pub(crate) fn shrink(mut self, max_dimension: u32) -> Option<Self> {
        let capacity = self.slots.capacity();
        if capacity <= MINIMUM_SLOTS {
            return None;
        }
        let target = (capacity / 2).max(MINIMUM_SLOTS);
        self.slots = Slots::fitting(target, max_dimension);
        self.budget = (self.budget / 2).max(1);
        Some(self)
    }

    pub(crate) fn with_surface(mut self, surface: u64) -> Self {
        self.surface = surface;
        self
    }

    pub(crate) fn budget(&self) -> u64 {
        self.budget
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
}

fn fixed(pyramid: &Pyramid, record_limit: usize, labels: usize) -> Result<u64, String> {
    let (_, records) = BrickArena::plan(pyramid, record_limit).ok_or_else(|| {
        format!(
            "the brick residency cannot hold the {} records of the coarsest level",
            coarsest_count(pyramid)
        )
    })?;
    Ok(brick::charge(records) + floor(pyramid, labels))
}

fn affordable(pyramid: &Pyramid, budget: u64, max_allocation: u64) -> usize {
    let affordable = budget / per_slot(pyramid);
    usize::try_from(affordable)
        .unwrap_or(usize::MAX)
        .min(slot_limit(pyramid, max_allocation))
}

fn too_small(budget: u64, fixed: u64) -> String {
    format!(
        "the renderer needs {:.1} MiB for a brick residency, above the {:.1} MiB the texture budget leaves for the dataset; lower the texture budget or close running analyses",
        fixed as f64 / (1u64 << 20) as f64,
        budget as f64 / (1u64 << 20) as f64
    )
}

fn per_slot(pyramid: &Pyramid) -> u64 {
    slot_bytes(pyramid) + occupancy::bytes(1, pyramid.channel_count())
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
    slot_bytes * MINIMUM_SLOTS as u64
        + brick::charge(coarsest_count(pyramid))
        + floor(pyramid, labels)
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
        true => usize::try_from(
            (usable / (texels.saturating_mul(texel)).max(1)).max(MINIMUM_SLOTS as u64),
        )
        .unwrap_or(usize::MAX),
        false => usize::MAX,
    };
    let label = match packing.has_labels() {
        true => usize::try_from(
            (usable / (u64::from(LABEL_SLOT_WORDS) * size_of::<u32>() as u64).max(1))
                .max(MINIMUM_SLOTS as u64),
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
