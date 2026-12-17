use grana_volume::{
    BRICK_SIDE, BrickCoord, BrickGrid, BrickRequest, ChannelSet, Damage, OCCUPANCY_COLUMN,
    PADDED_SIDE, Pack, PackSpec, PackedBrick, Reel,
};
use wgpu::{BindGroupLayout, Sampler, TextureView};

use crate::atlas::ResidentBrick;
use crate::brick::BrickRecord;
use crate::occupancy::Occupancy;
use crate::reserve::Plan;

use super::arrival::Bounds;
use super::plan::Arrival;
use super::*;

const APRON: u32 = 1;
const ARRIVAL_LIMIT: usize = 8192;

pub(super) enum Shortfall {
    Memory,
    Detail(String),
}

pub(super) struct Resources {
    device: Device,
    atlas_layout: BindGroupLayout,
    atlas_sampler: Sampler,
    dummy_view: TextureView,
    pub(super) pyramid: Pyramid,
    pub(super) atlas: Atlas,
    pub(super) arena: BrickArena,
    pub(super) bricks: Vec<Option<BrickTable>>,
    pub(super) occupancy: Occupancy,
    pub(super) occupancy_group: BindGroup,
    pub(super) staged: Vec<(usize, u32, usize)>,
    pub(super) level_group: BindGroup,
    pub(super) shadow: Shadow,
    pub(super) scene: crate::table::SceneTable,
    pub(super) channels: usize,
    pub(super) slot_bytes: u64,
    pub(super) surface: u64,
    pub(super) summary: Option<signature::SceneSummary>,
}

impl Resources {
    pub(super) fn new(
        device: &Device,
        layouts: &Layouts,
        sampler: &Sampler,
        dummy: &TextureView,
        pyramid: &Pyramid,
        plan: &Plan,
    ) -> Result<Self, Shortfall> {
        match grana_gpu::scoped(device, || {
            Self::allocate(device, layouts, sampler, dummy, pyramid, plan)
        }) {
            Ok(Ok(resources)) => Ok(resources),
            Ok(Err(detail)) => Err(Shortfall::Detail(detail)),
            Err(wgpu::Error::OutOfMemory { .. }) => Err(Shortfall::Memory),
            Err(error) => Err(Shortfall::Detail(format!(
                "the renderer could not allocate its dataset resources: {error}"
            ))),
        }
    }

    fn allocate(
        device: &Device,
        layouts: &Layouts,
        sampler: &Sampler,
        dummy: &TextureView,
        pyramid: &Pyramid,
        plan: &Plan,
    ) -> Result<Self, String> {
        let channels = pyramid.channel_count();
        assert!(
            (1..=CHANNEL_LIMIT).contains(&channels),
            "a dataset holds one to {CHANNEL_LIMIT} channels"
        );
        assert!(
            !pyramid.levels().is_empty(),
            "a pyramid holds at least one level"
        );
        let atlas = Atlas::new(
            device,
            crate::atlas::AtlasBinding {
                layout: &layouts.atlas,
                dummy,
                sampler,
            },
            pyramid.channels(),
            plan.slots(),
        );
        let slots = atlas.slots();
        let occupancy = Occupancy::new(device, slots, pyramid.channel_count());
        let arena = BrickArena::new(device, pyramid, plan.record_limit())
            .expect("the record share holds the coarsest level");
        let level_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.level.group"),
            layout: &layouts.level,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: arena.buffer().as_entire_binding(),
            }],
        });
        let occupancy_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.occupancy.group"),
            layout: &layouts.occupancy,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: occupancy.buffer().as_entire_binding(),
            }],
        });
        let shadow = Shadow::new(device, layouts);
        let coverage = crate::table::Coverage::of(pyramid);
        let scene = crate::table::SceneTable::new(
            device,
            layouts,
            coverage,
            crate::label::label_capacity(pyramid),
            coverage.entries(),
        );
        let resources = Self {
            device: device.clone(),
            atlas_layout: layouts.atlas.clone(),
            atlas_sampler: sampler.clone(),
            dummy_view: dummy.clone(),
            pyramid: pyramid.clone(),
            atlas,
            arena,
            bricks: (0..pyramid.level_count()).map(|_| None).collect(),
            occupancy,
            occupancy_group,
            staged: Vec::new(),
            level_group,
            shadow,
            scene,
            channels,
            slot_bytes: plan.slot_bytes(),
            surface: plan.surface(),
            summary: None,
        };
        assert_eq!(
            resources.bytes(),
            plan.dataset(),
            "the renderer's resources hold exactly the bytes its plan charges"
        );
        Ok(resources)
    }

    pub(super) fn bytes(&self) -> u64 {
        self.atlas.bytes()
            + self.arena.bytes()
            + self.occupancy.bytes()
            + self.shadow.bytes()
            + self.scene.bytes()
    }

    pub(super) fn carry(&mut self, device: &Device, queue: &Queue, old: &Self) {
        if self.atlas.label().enabled() || old.atlas.label().enabled() {
            return;
        }
        let carried = old.atlas.survivors(self.slots(), self.arena.first());
        if carried.is_empty() {
            return;
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.residency.carry"),
        });
        for (_, slot) in &carried {
            old.atlas.copy_slot(&mut encoder, *slot, &self.atlas);
        }
        queue.submit([encoder.finish()]);
        self.atlas.adopt(&carried);
        let Self { occupancy, .. } = self;
        for (_, slot) in &carried {
            occupancy.adopt(*slot, old.occupancy.columns(*slot));
            occupancy.touch(*slot);
        }
    }

    pub(super) fn slots(&self) -> usize {
        self.atlas.slots()
    }

    pub(super) fn drop_hollows(&mut self, forgotten: &[u32]) {
        let Self { bricks, arena, .. } = self;
        for time in forgotten {
            for table in bricks.iter_mut().flatten() {
                table.drop_hollows(arena, *time);
            }
        }
    }

    pub(super) fn publish(
        &mut self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
    ) {
        let Self {
            bricks,
            arena,
            occupancy,
            atlas,
            ..
        } = self;
        for table in bricks.iter_mut().flatten() {
            table.flush(transfer, encoder, arena);
        }
        occupancy.publish(transfer, encoder);
        atlas.publish_labels(transfer, encoder);
    }

    pub(super) fn surface_bytes(&self) -> u64 {
        self.surface
    }

    pub(super) fn first_level(&self) -> usize {
        self.arena.first()
    }

    pub(super) fn invalidate(&mut self) {
        self.atlas.reset();
        self.summary = None;
    }
    pub(super) fn scopes(&self, damages: &[Damage]) -> Vec<(Region, ChannelSet)> {
        damages
            .iter()
            .filter_map(|damage| {
                let channels = self.scope(damage.channels());
                (!channels.is_empty()).then(|| (damage.region(), channels))
            })
            .collect()
    }

    fn scope(&self, channels: ChannelSet) -> ChannelSet {
        channels
            .iter()
            .filter(|channel| *channel < self.channels)
            .fold(ChannelSet::NONE, |scope, channel| {
                let first = channel / PACK * PACK;
                (first..first + PACK)
                    .filter(|member| *member < self.channels)
                    .fold(scope, ChannelSet::with)
            })
    }

    pub(super) fn damage(&mut self, scopes: &[(Region, ChannelSet)], residence: &mut Residence) {
        residence.clear_prefetch();
        let Self {
            pyramid,
            arena,
            atlas,
            bricks,
            ..
        } = self;
        let refreshes = residence.refreshes();
        let mut released = Vec::new();
        let mut resident = Vec::new();
        let mut dropped = Vec::new();
        for (region, channels) in scopes {
            for level in arena.first()..pyramid.level_count() {
                let source = pyramid.level(level);
                let Some(ranges) = region.voxel_range(source) else {
                    continue;
                };
                let extent = source.extent();
                let limits = [extent.x(), extent.y(), extent.z()];
                let ranges = [0, 1, 2].map(|axis| {
                    ranges[axis].start.saturating_sub(APRON)
                        ..(ranges[axis].end + APRON).min(limits[axis])
                });
                let grid = BrickGrid::new(extent);
                let (first, last) = grid.cover(&ranges);
                for z in first[2]..=last[2] {
                    for y in first[1]..=last[1] {
                        for x in first[0]..=last[0] {
                            let coord = BrickCoord::new(x, y, z);
                            let index = grid.index(coord);
                            atlas.affect(level, index, &mut resident, &mut dropped);
                            for brick in &resident {
                                refreshes
                                    .insert(BrickRequest::of(brick.time, level, coord, *channels));
                            }
                            for time in &dropped {
                                released.push((*time, level, index));
                            }
                        }
                    }
                }
            }
        }
        for (brick_time, level, index) in released {
            if let Some(table) = bricks[level].as_mut() {
                table.drop_record(arena, index, brick_time);
            }
        }
    }

    pub(super) fn upload(
        &mut self,
        bricks: &[(BrickRequest, &PackedBrick)],
        transfer: &mut grana_gpu::Transfer,
        claim: &mut grana_gpu::Claim,
        residence: &mut Residence,
    ) -> Uploaded {
        let Self {
            device,
            atlas_layout,
            atlas_sampler,
            dummy_view,
            bricks: tables,
            atlas,
            arena,
            pyramid,
            channels,
            staged,
            occupancy,
            ..
        } = self;
        let before = atlas.bytes();
        let needed = bricks
            .iter()
            .map(|(_, packed)| packed_segments(packed))
            .max()
            .unwrap_or(0);
        if needed > atlas.label_segments() {
            let _ = atlas.ensure_label_segments(
                device,
                atlas_layout,
                dummy_view,
                atlas_sampler,
                needed,
                claim,
            );
        }
        let grown = atlas.bytes().saturating_sub(before);
        let segments_available = atlas.label_segments();
        let content = residence.content();
        let mut generation = residence.generation();
        let mut settled = Vec::new();
        let mut released = Vec::new();
        let mut missing = Vec::new();
        let mut rewritten = 0usize;
        let mut evicted_total = 0usize;
        let mut dropped = Vec::new();
        let mut forgotten = Vec::new();
        let mut superseded = 0usize;
        let mut discarded = 0u64;
        let mut footprints = Vec::new();
        let mut flood = false;
        let mut arrived_prefetch = Vec::new();
        let total = *channels;
        let arrivals = {
            let placement = Placement {
                pyramid,
                arena,
                total,
            };
            bricks
                .iter()
                .map(|(request, packed)| {
                    placement
                        .index(request, packed)
                        .map(|_| residence.arrival(request))
                })
                .collect::<Vec<_>>()
        };
        {
            let placement = Placement {
                pyramid,
                arena,
                total,
            };
            let (prefetched, refreshes) = residence.streams();
            for (position, ((request, packed), arrival)) in bricks.iter().zip(arrivals).enumerate()
            {
                let Some(arrival) = arrival else {
                    prefetched.remove(request);
                    dropped.push(*request);
                    continue;
                };
                if arrival == Arrival::Superseded {
                    prefetched.remove(request);
                    superseded += 1;
                    discarded += packed.bytes();
                    dropped.push(*request);
                    continue;
                }
                if packed_segments(packed) > segments_available {
                    prefetched.remove(request);
                    dropped.push(*request);
                    continue;
                }
                let BrickRequest {
                    time: held,
                    level,
                    channels: scope,
                    ..
                } = *request;
                let Some(index) = placement.index(request, packed) else {
                    unreachable!("the arrival was resolved from a valid placement")
                };
                let prefetch = prefetched.remove(request);
                if let Some(slot) = atlas.slot(held, level, index) {
                    let refresh = refreshes.remove(request);
                    if refresh || !scope.covers(total) {
                        if packed.empty() {
                            let (times, _) = atlas.assign_hollow(held, level, index);
                            atlas.label_mut().free_slot(slot);
                            forgotten.extend(times);
                            occupancy.reset(slot);
                            occupancy.touch(slot);
                            if let Some(table) = tables[level].as_mut() {
                                table.set_record(arena, index, BrickRecord::hollow(held, content));
                            }
                            generation += 1;
                        } else {
                            rewritten += 1;
                            for (pack, block) in packed.packs() {
                                let spec = &pyramid.pack_layout().packs()[pack];
                                if spec.is_label() {
                                    atlas.label_mut().free_pack(slot, pack);
                                    atlas.label_mut().assign(slot, pack, block.label_words());
                                } else {
                                    staged.push((pack, slot, position));
                                }
                                occupy(occupancy, spec, slot, block);
                            }
                            occupancy.touch(slot);
                            generation += 1;
                            flooded(&mut footprints, &mut flood, pyramid, level, request.coord);
                        }
                    }
                    if prefetch {
                        arrived_prefetch.push(*request);
                    }
                    settled.push(*request);
                    continue;
                }
                if !scope.covers(total) || atlas.is_hollow(held, level, index) {
                    dropped.push(*request);
                    continue;
                }
                if packed.empty() {
                    let (times, _) = atlas.assign_hollow(held, level, index);
                    forgotten.extend(times);
                    if let Some(table) = tables[level].as_mut() {
                        table.set_record(arena, index, BrickRecord::hollow(held, content));
                    }
                    settled.push(*request);
                    continue;
                }
                missing.push(Pending {
                    request: *request,
                    position,
                    held,
                    level,
                    index,
                    prefetch,
                });
                refreshes.remove(request);
            }
        }
        let mut evicted = Vec::new();
        missing.sort_by_key(|pending| (pending.held, pending.level, pending.index));
        let leaders = missing
            .iter()
            .enumerate()
            .filter(|(position, pending)| {
                *position == 0
                    || (pending.held, pending.level, pending.index)
                        != (
                            missing[position - 1].held,
                            missing[position - 1].level,
                            missing[position - 1].index,
                        )
            })
            .map(|(position, _)| position)
            .collect::<Vec<_>>();
        let mut granted: Vec<Option<u32>> = vec![None; leaders.len()];
        {
            let mut cursor = 0usize;
            while cursor < leaders.len() {
                let held = missing[leaders[cursor]].held;
                let mut end = cursor;
                while end < leaders.len() && missing[leaders[end]].held == held {
                    end += 1;
                }
                for (offset, slot) in atlas
                    .reserve(held, end - cursor, &mut evicted)
                    .iter()
                    .enumerate()
                {
                    granted[cursor + offset] = Some(*slot);
                }
                cursor = end;
            }
        }
        for brick in evicted {
            if let Some(other) = tables.get_mut(brick.level).and_then(Option::as_mut) {
                other.drop_record(arena, brick.index, brick.time);
            }
            evicted_total += 1;
            flooded(
                &mut footprints,
                &mut flood,
                pyramid,
                brick.level,
                BrickGrid::new(pyramid.level(brick.level).extent()).coord(brick.index),
            );
            released.push((brick.time, brick.level, brick.index));
        }
        let freed = atlas.take_freed();
        for slot in freed {
            atlas.label_mut().free_slot(slot);
        }
        let mut denied = Vec::new();
        for (rank, leader) in leaders.iter().enumerate() {
            let scope_end = leaders.get(rank + 1).copied().unwrap_or(missing.len());
            let Some(slot) = granted[rank] else {
                denied.extend(
                    missing[*leader..scope_end]
                        .iter()
                        .map(|pending| pending.request),
                );
                continue;
            };
            let pending = &missing[*leader];
            let (position, packed) = (pending.position, &bricks[pending.position].1);
            occupancy.reset(slot);
            atlas.label_mut().free_slot(slot);
            for (pack, block) in packed.packs() {
                let spec = &pyramid.pack_layout().packs()[pack];
                if spec.is_label() {
                    atlas.label_mut().assign(slot, pack, block.label_words());
                } else {
                    staged.push((pack, slot, position));
                }
                occupy(occupancy, spec, slot, block);
            }
            occupancy.touch(slot);
            atlas.assign(
                slot,
                ResidentBrick {
                    time: pending.held,
                    level: pending.level,
                    index: pending.index,
                },
                true,
            );
            if let Some(table) = tables[pending.level].as_mut() {
                table.set_record(
                    arena,
                    pending.index,
                    BrickRecord::new(slot + 1, pending.held, content),
                );
            }
            generation += 1;
            flooded(
                &mut footprints,
                &mut flood,
                pyramid,
                pending.level,
                pending.request.coord,
            );
            for pending in &missing[*leader..scope_end] {
                if pending.prefetch {
                    arrived_prefetch.push(pending.request);
                }
                settled.push(pending.request);
            }
        }
        residence.set_generation(generation);
        residence.prefetch_arrived(arrived_prefetch);
        stage(transfer, atlas, bricks, staged);
        let uploaded = settled.len();
        for request in settled {
            residence.supply(request);
        }
        for time in &forgotten {
            for table in tables.iter_mut().flatten() {
                table.drop_hollows(arena, *time);
            }
        }
        Uploaded {
            written: uploaded,
            denied,
            dropped,
            superseded,
            discarded,
            rewritten,
            churned: evicted_total,
            arrivals: footprints,
            flood,
            grown,
        }
    }

    pub(super) fn abandon(&mut self, requests: &[BrickRequest], residence: &mut Residence) {
        let Self {
            pyramid,
            arena,
            atlas,
            ..
        } = self;
        residence.discard(requests);
        for request in requests {
            let BrickRequest {
                time: held,
                level,
                coord,
                ..
            } = *request;
            if level >= pyramid.level_count()
                || level < arena.first()
                || held >= pyramid.frame_count()
            {
                continue;
            }
            let extent = pyramid.level(level).extent();
            if coord.x() >= extent.x().div_ceil(BRICK_SIDE)
                || coord.y() >= extent.y().div_ceil(BRICK_SIDE)
                || coord.z() >= extent.z().div_ceil(BRICK_SIDE)
            {
                continue;
            }
            let index = BrickGrid::new(extent).index(coord);
            if atlas.slot(held, level, index).is_some() {
                continue;
            }
            atlas.assign_unavailable(held, level, index);
            residence.abandoned(*request);
        }
    }

    pub(super) fn retire(&mut self, time: u32, level: usize) {
        self.atlas
            .retire(Reel::new(self.pyramid.frame_count(), time), level);
    }

    pub(super) fn forget_unavailable(&mut self, requests: &[BrickRequest]) {
        let Self {
            pyramid,
            arena,
            atlas,
            ..
        } = self;
        for request in requests {
            let BrickRequest {
                time, level, coord, ..
            } = *request;
            if level >= pyramid.level_count() || level < arena.first() {
                continue;
            }
            let extent = pyramid.level(level).extent();
            if coord.x() >= extent.x().div_ceil(BRICK_SIDE)
                || coord.y() >= extent.y().div_ceil(BRICK_SIDE)
                || coord.z() >= extent.z().div_ceil(BRICK_SIDE)
            {
                continue;
            }
            let index = BrickGrid::new(extent).index(coord);
            atlas.retry(time, level, index);
        }
    }

    pub(super) fn forget_unavailable_time(&mut self, time: u32) {
        self.atlas.retry_time(time);
    }
}

fn flooded(
    footprints: &mut Vec<Bounds>,
    flood: &mut bool,
    pyramid: &Pyramid,
    level: usize,
    coord: BrickCoord,
) {
    if *flood {
        return;
    }
    if footprints.len() >= ARRIVAL_LIMIT {
        *flood = true;
        footprints.clear();
        return;
    }
    footprints.push(arrival_bounds(pyramid, level, coord));
}

fn arrival_bounds(pyramid: &Pyramid, level: usize, coord: BrickCoord) -> Bounds {
    let source = pyramid.level(level);
    let extent = source.extent();
    let limits = [extent.x(), extent.y(), extent.z()];
    let low = [coord.x(), coord.y(), coord.z()].map(|value| value * BRICK_SIDE);
    let low = [0, 1, 2].map(|axis| low[axis].saturating_sub(1));
    let high = [0, 1, 2].map(|axis| (low[axis] + BRICK_SIDE + 1).min(limits[axis]));
    let (minimum, maximum) = source.cell_bounds(low, high);
    Bounds::new(minimum, maximum)
}

struct Pending {
    request: BrickRequest,
    position: usize,
    held: u32,
    level: usize,
    index: usize,
    prefetch: bool,
}

pub(super) struct Uploaded {
    pub(super) written: usize,
    pub(super) denied: Vec<BrickRequest>,
    pub(super) dropped: Vec<BrickRequest>,
    pub(super) superseded: usize,
    pub(super) discarded: u64,
    pub(super) rewritten: usize,
    pub(super) churned: usize,
    pub(super) arrivals: Vec<Bounds>,
    pub(super) flood: bool,
    pub(super) grown: u64,
}

fn packed_segments(packed: &PackedBrick) -> usize {
    packed
        .packs()
        .filter(|(_, block)| block.is_label())
        .map(|(_, block)| crate::label_store::segment_count(block.label_words().len()))
        .max()
        .unwrap_or(0)
}

struct Placement<'a> {
    pyramid: &'a Pyramid,
    arena: &'a BrickArena,
    total: usize,
}

impl Placement<'_> {
    fn index(&self, request: &BrickRequest, packed: &PackedBrick) -> Option<usize> {
        let BrickRequest {
            time, level, coord, ..
        } = *request;
        if level >= self.pyramid.level_count()
            || level < self.arena.first()
            || time >= self.pyramid.frame_count()
            || packed.channels() != self.total
        {
            return None;
        }
        let extent = self.pyramid.level(level).extent();
        if coord.x() >= extent.x().div_ceil(BRICK_SIDE)
            || coord.y() >= extent.y().div_ceil(BRICK_SIDE)
            || coord.z() >= extent.z().div_ceil(BRICK_SIDE)
        {
            return None;
        }
        Some(BrickGrid::new(extent).index(coord))
    }
}

fn occupy(occupancy: &mut Occupancy, spec: &PackSpec, slot: u32, block: &Pack) {
    let column = OCCUPANCY_COLUMN;
    assert_eq!(
        block.ranges().len(),
        spec.channels().len() * column,
        "a packed brick carries one dense occupancy column per component"
    );
    for (component, channel) in spec.channels().iter().enumerate() {
        occupancy.stage(
            slot,
            *channel,
            &block.ranges()[component * column..(component + 1) * column],
        );
    }
}

fn stage(
    transfer: &mut grana_gpu::Transfer,
    atlas: &Atlas,
    bricks: &[(BrickRequest, &PackedBrick)],
    staged: &mut Vec<(usize, u32, usize)>,
) {
    if staged.is_empty() {
        return;
    }
    staged.sort_by_key(|(pack, slot, _)| (*pack, *slot));
    let mut deduped: Vec<(usize, u32, usize)> = Vec::with_capacity(staged.len());
    for &entry in staged.iter() {
        match deduped.last_mut() {
            Some(held) if held.0 == entry.0 && held.1 == entry.1 => *held = entry,
            _ => deduped.push(entry),
        }
    }
    *staged = deduped;
    let columns = atlas.slot_grid()[0];
    let mut bytes = Vec::new();
    let mut first = 0;
    while first < staged.len() {
        let (pack, slot, position) = staged[first];
        let block = bricks[position]
            .1
            .pack(pack)
            .expect("a staged brick names one of its packs");
        assert_eq!(
            block.texel_bytes(),
            atlas.texel_bytes(pack),
            "a staged brick measures the texels its atlas pack holds"
        );
        let mut last = first + 1;
        while last < staged.len() {
            let (other, next, _) = staged[last];
            if other != pack || next != staged[last - 1].1 + 1 || next.is_multiple_of(columns) {
                break;
            }
            last += 1;
        }
        bytes.clear();
        bytes.extend(staged[first..last].iter().map(|(pack, _, position)| {
            bricks[*position]
                .1
                .pack(*pack)
                .expect("a staged brick names one of its packs")
                .rows()
        }));
        let origin = atlas.origin(slot);
        transfer.bricks(
            atlas.texture(pack),
            [origin.x, origin.y, origin.z],
            PADDED_SIDE,
            atlas.texel_bytes(pack),
            &bytes,
        );
        first = last;
    }
    staged.clear();
}
