use std::collections::HashMap;

use grana_volume::PADDED_SIDE;
use grana_volume::Reel;
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindingResource,
    CommandEncoder, Device, Extent3d, Sampler, TexelCopyTextureInfo, Texture, TextureAspect,
    TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
    TextureViewDescriptor, TextureViewDimension,
};

use grana_volume::CHANNEL_LIMIT;

use grana_volume::{ChannelInfo, Depth, PACK_LIMIT, components, depths};

const HOLLOW_BYTES: u64 = 8 << 20;

const ABSENT: u32 = u32::MAX;

fn pack_format(components: usize, depth: Depth) -> TextureFormat {
    match (components, depth) {
        (1, Depth::Byte) => TextureFormat::R8Unorm,
        (2, Depth::Byte) => TextureFormat::Rg8Unorm,
        (3 | 4, Depth::Byte) => TextureFormat::Rgba8Unorm,
        (1, Depth::Word) => TextureFormat::R16Unorm,
        (2, Depth::Word) => TextureFormat::Rg16Unorm,
        (3 | 4, Depth::Word) => TextureFormat::Rgba16Unorm,
        _ => unreachable!("a channel pack holds one to four channels"),
    }
}

pub(crate) fn bytes(slots: crate::slots::Slots, channels: &[ChannelInfo]) -> u64 {
    let texels = slots.grid().iter().fold(1u64, |held, count| {
        held * u64::from(*count) * u64::from(PADDED_SIDE)
    });
    let depths = depths(channels);
    (0..grana_volume::pack_count(channels.len()))
        .map(|pack| {
            texels
                * (grana_volume::texels(components(channels.len(), pack)) * depths[pack].bytes())
                    as u64
        })
        .sum()
}

#[derive(Clone, Copy)]
pub(crate) struct ResidentBrick {
    pub time: u32,
    pub level: usize,
    pub index: usize,
}

pub(crate) struct Resident {
    pub index: usize,
    pub slot: Option<u32>,
}

#[derive(Clone, Copy)]
struct Slot {
    brick: Option<ResidentBrick>,
    hold_epoch: u32,
    referenced: bool,
    previous: u32,
    next: u32,
}

impl Slot {
    const EMPTY: Self = Self {
        brick: None,
        hold_epoch: 0,
        referenced: false,
        previous: ABSENT,
        next: ABSENT,
    };
}

#[derive(Clone, Copy)]
struct Frame {
    head: u32,
    tail: u32,
}

struct Space {
    words: Vec<u64>,
    free: usize,
    cursor: usize,
}

impl Space {
    fn new(capacity: usize) -> Self {
        let mut words = vec![u64::MAX; capacity.div_ceil(u64::BITS as usize)];
        let held = capacity % u64::BITS as usize;
        if held != 0
            && let Some(last) = words.last_mut()
        {
            *last = (1u64 << held) - 1;
        }
        Self {
            words,
            free: capacity,
            cursor: 0,
        }
    }

    fn take(&mut self) -> Option<u32> {
        if self.free == 0 {
            return None;
        }
        let count = self.words.len();
        for offset in 0..count {
            let word = (self.cursor + offset) % count;
            let bits = self.words[word];
            if bits == 0 {
                continue;
            }
            let bit = bits.trailing_zeros() as usize;
            self.words[word] &= !(1u64 << bit);
            self.free -= 1;
            self.cursor = word;
            return Some((word * u64::BITS as usize + bit) as u32);
        }
        None
    }

    fn release(&mut self, slot: u32) {
        let index = slot as usize;
        assert!(
            self.words[index / u64::BITS as usize] & (1u64 << (index % u64::BITS as usize)) == 0,
            "a released brick slot was occupied"
        );
        self.words[index / u64::BITS as usize] |= 1u64 << (index % u64::BITS as usize);
        self.free += 1;
    }

    fn occupy(&mut self, slot: u32) {
        let index = slot as usize;
        let word = index / u64::BITS as usize;
        let bit = 1u64 << (index % u64::BITS as usize);
        assert!(
            self.words[word] & bit != 0,
            "an adopted brick slot was free"
        );
        self.words[word] &= !bit;
        self.free -= 1;
    }

    fn restore(&mut self, capacity: usize) {
        *self = Self::new(capacity);
    }
}

#[derive(Default)]
struct BrickFrame {
    words: Vec<u64>,
    count: usize,
}

impl BrickFrame {
    fn holds(&self, index: usize) -> bool {
        self.words
            .get(index / u64::BITS as usize)
            .is_some_and(|word| word & (1u64 << (index % u64::BITS as usize)) != 0)
    }

    fn set(&mut self, index: usize) -> bool {
        let word = index / u64::BITS as usize;
        if self.words.len() <= word {
            self.words.resize(word + 1, 0);
        }
        let bit = 1u64 << (index % u64::BITS as usize);
        if self.words[word] & bit != 0 {
            return false;
        }
        self.words[word] |= bit;
        self.count += 1;
        true
    }

    fn clear(&mut self, index: usize) -> bool {
        let word = index / u64::BITS as usize;
        if self.words.len() <= word {
            return false;
        }
        let bit = 1u64 << (index % u64::BITS as usize);
        if self.words[word] & bit == 0 {
            return false;
        }
        self.words[word] &= !bit;
        self.count -= 1;
        true
    }
}

#[derive(Default)]
struct Frames {
    frames: HashMap<(u32, usize), BrickFrame>,
}

impl Frames {
    fn holds(&self, time: u32, level: usize, index: usize) -> bool {
        self.frames
            .get(&(time, level))
            .is_some_and(|frame| frame.holds(index))
    }

    fn set(&mut self, time: u32, level: usize, index: usize) -> bool {
        self.frames.entry((time, level)).or_default().set(index)
    }

    fn clear(&mut self, time: u32, level: usize, index: usize) -> bool {
        let Some(frame) = self.frames.get_mut(&(time, level)) else {
            return false;
        };
        if !frame.clear(index) {
            return false;
        }
        if frame.count == 0 {
            self.frames.remove(&(time, level));
        }
        true
    }

    fn reset(&mut self) {
        self.frames.clear();
    }

    fn clear_time(&mut self, time: u32) {
        self.frames.retain(|(held, _), _| *held != time);
    }

    fn drop_frame(&mut self, time: u32) {
        self.frames.retain(|(held, _), _| *held != time);
    }

    fn retain(&mut self, keep: impl Fn(u32, usize) -> bool) {
        self.frames.retain(|(time, level), _| keep(*time, *level));
    }

    fn words(&self, time: u32, level: usize) -> Option<&[u64]> {
        self.frames
            .get(&(time, level))
            .map(|frame| frame.words.as_slice())
    }

    fn contents(&self) -> Vec<(u32, usize, Vec<u64>)> {
        let mut contents = self
            .frames
            .iter()
            .map(|((time, level), frame)| (*time, *level, frame.words.clone()))
            .collect::<Vec<_>>();
        contents.sort_unstable_by_key(|(time, level, _)| (*time, *level));
        contents
    }

    fn holds_time(&self, time: u32) -> bool {
        self.frames.keys().any(|(held, _)| *held == time)
    }

    fn bytes(&self) -> u64 {
        self.frames
            .values()
            .map(|frame| frame.words.len() as u64 * size_of::<u64>() as u64)
            .sum()
    }
}

struct Hollows {
    frames: Frames,
    order: Vec<u32>,
}

impl Hollows {
    fn new() -> Self {
        Self {
            frames: Frames::default(),
            order: Vec::new(),
        }
    }

    fn clear(&mut self) {
        self.frames.reset();
        self.order.clear();
    }

    fn holds(&self, time: u32, level: usize, index: usize) -> bool {
        self.frames.holds(time, level, index)
    }

    fn assign(&mut self, time: u32, level: usize, index: usize) -> Vec<u32> {
        if self.frames.holds(time, level, index) {
            return Vec::new();
        }
        let forgotten = self.remember(time);
        self.frames.set(time, level, index);
        forgotten
    }

    fn release(&mut self, time: u32, level: usize, index: usize) -> bool {
        let released = self.frames.clear(time, level, index);
        if released && !self.frames.holds_time(time) {
            self.order.retain(|held| *held != time);
        }
        released
    }

    fn remember(&mut self, time: u32) -> Vec<u32> {
        if !self.frames.holds_time(time) {
            return Vec::new();
        }
        match self.order.iter().position(|held| *held == time) {
            Some(position) if position + 1 == self.order.len() => return Vec::new(),
            Some(position) => {
                self.order.remove(position);
            }
            None => {}
        }
        self.order.push(time);
        let mut forgotten = Vec::new();
        while self.order.len() > 1 && self.frames.bytes() > HOLLOW_BYTES {
            let dropped = self.order.remove(0);
            self.frames.drop_frame(dropped);
            forgotten.push(dropped);
        }
        forgotten
    }

    fn words(&self, time: u32, level: usize) -> Option<&[u64]> {
        self.frames.words(time, level)
    }

    fn contents(&self) -> Vec<(u32, usize, Vec<u64>)> {
        let mut contents = Vec::with_capacity(self.order.len());
        for time in &self.order {
            let mut held = self
                .frames
                .frames
                .iter()
                .filter(|((frame, _), _)| frame == time)
                .map(|((_, level), frame)| (*level, frame.words.clone()))
                .collect::<Vec<_>>();
            held.sort_unstable_by_key(|(level, _)| *level);
            contents.extend(held.into_iter().map(|(level, words)| (*time, level, words)));
        }
        contents
    }
}

pub(crate) struct AtlasBinding<'a> {
    pub layout: &'a BindGroupLayout,
    pub dummy: &'a TextureView,
    pub sampler: &'a Sampler,
}

pub(crate) struct Atlas {
    textures: Vec<Texture>,
    group: BindGroup,
    slot_grid: [u32; 3],
    space: Space,
    slots: Vec<Slot>,
    frames: HashMap<(u32, usize), Frame>,
    hollow: Hollows,
    unavailable: Frames,
    hand: usize,
    hold_epoch: u32,
    evictions: u64,
    epoch: u64,
    now: u32,
    identity: HashMap<(u32, usize, usize), u32>,
    pin: usize,
    bytes: u64,
    texel_bytes: [u32; PACK_LIMIT],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    Data(u32),
    Hollow,
    Absent,
}

impl Atlas {
    pub(crate) fn new(
        device: &Device,
        binding: AtlasBinding<'_>,
        channels: &[ChannelInfo],
        slots: crate::slots::Slots,
    ) -> Self {
        let AtlasBinding {
            layout,
            dummy,
            sampler,
        } = binding;
        let channel_count = channels.len();
        let slot_side = PADDED_SIDE;
        assert!(
            (1..=CHANNEL_LIMIT).contains(&channel_count),
            "an atlas binds one to {} channels",
            CHANNEL_LIMIT
        );
        let slot_grid = slots.grid();
        let capacity = slots.capacity();
        let dims = slot_grid.map(|count| count * slot_side);
        let packs = grana_volume::pack_count(channel_count);
        let depths = depths(channels);
        let widths = (0..packs)
            .map(|pack| (components(channel_count, pack), depths[pack]))
            .collect::<Vec<_>>();
        let textures = widths
            .iter()
            .map(|(width, depth)| {
                device.create_texture(&TextureDescriptor {
                    label: Some("grana.atlas"),
                    size: wgpu::Extent3d {
                        width: dims[0],
                        height: dims[1],
                        depth_or_array_layers: dims[2],
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D3,
                    format: pack_format(*width, *depth),
                    usage: TextureUsages::TEXTURE_BINDING
                        | TextureUsages::COPY_DST
                        | TextureUsages::COPY_SRC,
                    view_formats: &[],
                })
            })
            .collect::<Vec<_>>();
        let views = textures
            .iter()
            .map(|texture| {
                texture.create_view(&TextureViewDescriptor {
                    label: Some("grana.atlas.view"),
                    dimension: Some(TextureViewDimension::D3),
                    ..Default::default()
                })
            })
            .collect::<Vec<_>>();
        let mut bindings = views.iter().collect::<Vec<&TextureView>>();
        bindings.resize(PACK_LIMIT, dummy);
        let group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.atlas.group"),
            layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureViewArray(&bindings),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(sampler),
                },
            ],
        });
        Self {
            textures,
            group,
            slot_grid,
            space: Space::new(capacity),
            slots: vec![Slot::EMPTY; capacity],
            frames: HashMap::new(),
            hollow: Hollows::new(),
            unavailable: Frames::default(),
            hand: 0,
            hold_epoch: 1,
            evictions: 0,
            epoch: 0,
            now: 0,
            identity: HashMap::new(),
            pin: usize::MAX,
            bytes: bytes(slots, channels),
            texel_bytes: std::array::from_fn(|pack| {
                let pack = pack.min(packs - 1);
                (grana_volume::texels(components(channel_count, pack)) * depths[pack].bytes())
                    as u32
            }),
        }
    }

    pub(crate) fn texel_bytes(&self, pack: usize) -> u32 {
        self.texel_bytes[pack]
    }

    pub(crate) fn pin(&mut self, level: usize) {
        assert!(
            level < usize::MAX,
            "a residency pins the levels from a reachable one onwards"
        );
        self.pin = level;
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn group(&self) -> &BindGroup {
        &self.group
    }

    pub(crate) fn slot_grid(&self) -> [u32; 3] {
        self.slot_grid
    }

    pub(crate) fn slots(&self) -> usize {
        self.slots.len()
    }

    pub(crate) fn slot(&self, time: u32, level: usize, index: usize) -> Option<u32> {
        self.identity.get(&(time, level, index)).copied()
    }

    pub(crate) fn evictions(&self) -> u64 {
        self.evictions
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) fn occupied(&self) -> usize {
        self.space.free.abs_diff(self.slots.len())
    }

    pub(crate) fn times(&self) -> usize {
        let mut times = self.frames.keys().map(|frame| frame.0).collect::<Vec<_>>();
        times.sort_unstable();
        times.dedup();
        times.len()
    }

    pub(crate) fn affect(
        &mut self,
        level: usize,
        index: usize,
        held: &mut Vec<ResidentBrick>,
        released: &mut Vec<u32>,
    ) {
        held.clear();
        released.clear();
        for frame in self.frames.keys() {
            if frame.1 != level {
                continue;
            }
            if self.identity.contains_key(&(frame.0, level, index)) {
                held.push(ResidentBrick {
                    time: frame.0,
                    level,
                    index,
                });
            }
        }
        let remembered = self.hollow.order.clone();
        for time in remembered {
            if self.hollow.release(time, level, index) {
                self.epoch = self.epoch.wrapping_add(1);
                released.push(time);
            }
        }
    }

    pub(crate) fn evict(&mut self, keep: impl Fn(u32) -> bool) -> Vec<ResidentBrick> {
        self.epoch = self.epoch.wrapping_add(1);
        let Self {
            slots,
            frames,
            space,
            identity,
            ..
        } = self;
        let doomed = frames
            .keys()
            .copied()
            .filter(|frame| !keep(frame.0))
            .collect::<Vec<_>>();
        let mut evicted = Vec::new();
        for key in doomed {
            let Some(frame) = frames.remove(&key) else {
                continue;
            };
            let mut cursor = frame.head;
            while cursor != ABSENT {
                let slot = &mut slots[cursor as usize];
                let brick = slot.brick.take().expect("a framed slot holds a brick");
                let next = slot.next;
                *slot = Slot::EMPTY;
                identity.remove(&(brick.time, brick.level, brick.index));
                space.release(cursor);
                self.evictions += 1;
                evicted.push(brick);
                cursor = next;
            }
        }
        evicted
    }

    pub(crate) fn is_hollow(&self, time: u32, level: usize, index: usize) -> bool {
        self.hollow.holds(time, level, index)
    }

    pub(crate) fn assign_hollow(&mut self, time: u32, level: usize, index: usize) -> Vec<u32> {
        self.unavailable.clear(time, level, index);
        let forgotten = self.hollow.assign(time, level, index);
        self.epoch = self.epoch.wrapping_add(1);
        forgotten
    }

    pub(crate) fn is_unavailable(&self, time: u32, level: usize, index: usize) -> bool {
        self.unavailable.holds(time, level, index)
    }

    pub(crate) fn assign_unavailable(&mut self, time: u32, level: usize, index: usize) {
        if self.hollow.holds(time, level, index) {
            return;
        }
        self.unavailable.set(time, level, index);
        self.epoch = self.epoch.wrapping_add(1);
    }

    pub(crate) fn retry(&mut self, time: u32, level: usize, index: usize) {
        if self.unavailable.clear(time, level, index) {
            self.epoch = self.epoch.wrapping_add(1);
        }
    }

    pub(crate) fn retry_time(&mut self, time: u32) {
        self.epoch = self.epoch.wrapping_add(1);
        self.unavailable.clear_time(time);
    }

    pub(crate) fn retire(&mut self, reel: Reel, level: usize) {
        self.unavailable.retain(|held, held_level| {
            reel.live(held) && (held != reel.current() || held_level == level)
        });
    }

    pub(crate) fn remember(&mut self, time: u32) -> Vec<u32> {
        let forgotten = self.hollow.remember(time);
        if !forgotten.is_empty() {
            self.epoch = self.epoch.wrapping_add(1);
        }
        forgotten
    }

    pub(crate) fn reset(&mut self) {
        let capacity = self.slots.len();
        self.epoch = self.epoch.wrapping_add(1);
        self.space.restore(capacity);
        self.slots.fill(Slot::EMPTY);
        self.frames.clear();
        self.hollow.clear();
        self.unavailable.reset();
        self.hand = 0;
        self.hold_epoch = 1;
        self.identity.clear();
        self.pin = usize::MAX;
    }

    pub(crate) fn hollow_words(&self) -> Vec<(u32, usize, Vec<u64>)> {
        self.hollow.contents()
    }

    pub(crate) fn unavailable_words(&self) -> Vec<(u32, usize, Vec<u64>)> {
        self.unavailable.contents()
    }

    pub(crate) fn survivors(
        &self,
        capacity: usize,
        first_level: usize,
    ) -> Vec<(ResidentBrick, u32)> {
        let mut carried = self
            .identity
            .iter()
            .filter(|((_, level, _), slot)| *level >= first_level && (**slot as usize) < capacity)
            .map(|((time, level, index), slot)| {
                (
                    ResidentBrick {
                        time: *time,
                        level: *level,
                        index: *index,
                    },
                    *slot,
                )
            })
            .collect::<Vec<_>>();
        carried.sort_unstable_by_key(|(brick, slot)| (brick.time, brick.level, *slot));
        carried
    }

    pub(crate) fn adopt(&mut self, carried: &[(ResidentBrick, u32)]) {
        for (brick, slot) in carried {
            assert!(
                (*slot as usize) < self.slots.len(),
                "an adopted brick slot lies inside the atlas"
            );
            self.space.occupy(*slot);
            self.link(*slot, *brick, false);
            self.epoch = self.epoch.wrapping_add(1);
        }
    }

    pub(crate) fn copy_slot(&self, encoder: &mut CommandEncoder, slot: u32, target: &Atlas) {
        assert_eq!(
            self.textures.len(),
            target.textures.len(),
            "a carried atlas keeps the packs of the atlas it came from"
        );
        let source = self.origin(slot);
        let destination = target.origin(slot);
        let extent = Extent3d {
            width: PADDED_SIDE,
            height: PADDED_SIDE,
            depth_or_array_layers: PADDED_SIDE,
        };
        for (texture, held) in self.textures.iter().zip(&target.textures) {
            encoder.copy_texture_to_texture(
                TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: source,
                    aspect: TextureAspect::All,
                },
                TexelCopyTextureInfo {
                    texture: held,
                    mip_level: 0,
                    origin: destination,
                    aspect: TextureAspect::All,
                },
                extent,
            );
        }
    }

    pub(crate) fn restore_hollow(&mut self, words: Vec<(u32, usize, Vec<u64>)>) {
        for (time, level, bits) in words {
            let frame = self.hollow.frames.frames.entry((time, level)).or_default();
            if frame.words.len() < bits.len() {
                frame.words.resize(bits.len(), 0);
            }
            for (held, other) in frame.words.iter_mut().zip(bits) {
                *held |= other;
            }
            frame.count = frame
                .words
                .iter()
                .map(|word| word.count_ones() as usize)
                .sum();
            self.hollow.remember(time);
        }
    }

    pub(crate) fn restore_unavailable(&mut self, words: Vec<(u32, usize, Vec<u64>)>) {
        for (time, level, bits) in words {
            let frame = self.unavailable.frames.entry((time, level)).or_default();
            if frame.words.len() < bits.len() {
                frame.words.resize(bits.len(), 0);
            }
            for (held, other) in frame.words.iter_mut().zip(bits) {
                *held |= other;
            }
            frame.count = frame
                .words
                .iter()
                .map(|word| word.count_ones() as usize)
                .sum();
        }
    }

    pub(crate) fn residents(&self, time: u32, level: usize, out: &mut Vec<Resident>) {
        out.clear();
        let mut cursor = self
            .frames
            .get(&(time, level))
            .map_or(ABSENT, |frame| frame.head);
        while cursor != ABSENT {
            let slot = &self.slots[cursor as usize];
            out.push(Resident {
                index: slot.brick.expect("a framed slot holds a brick").index,
                slot: Some(cursor),
            });
            cursor = slot.next;
        }
        if let Some(words) = self.hollow.words(time, level) {
            for (position, word) in words.iter().enumerate() {
                let mut bits = *word;
                while bits != 0 {
                    let bit = bits.trailing_zeros() as usize;
                    out.push(Resident {
                        index: position * u64::BITS as usize + bit,
                        slot: None,
                    });
                    bits &= bits - 1;
                }
            }
        }
    }

    pub(crate) fn standing(&self, time: u32, level: usize, index: usize) -> Standing {
        match self.identity.get(&(time, level, index)).copied() {
            Some(slot) => Standing::Data(slot),
            None => match self.hollow.holds(time, level, index) {
                true => Standing::Hollow,
                false => Standing::Absent,
            },
        }
    }

    pub(crate) fn pin_slot(&mut self, slot: u32) {
        self.hold(slot);
        self.slots[slot as usize].referenced = true;
    }

    fn hold(&mut self, slot: u32) {
        self.slots[slot as usize].hold_epoch = self.hold_epoch;
    }

    fn held(&self, slot: u32) -> bool {
        self.slots[slot as usize].hold_epoch == self.hold_epoch
    }

    pub(crate) fn advance_holds(&mut self) {
        self.hold_epoch = self.hold_epoch.wrapping_add(1);
        if self.hold_epoch == 0 {
            self.hold_epoch = 1;
            for slot in &mut self.slots {
                slot.hold_epoch = 0;
            }
        }
    }

    pub(crate) fn reserve(
        &mut self,
        now: u32,
        count: usize,
        evicted: &mut Vec<ResidentBrick>,
    ) -> Vec<u32> {
        self.now = now;
        let mut ahead: Option<usize> = None;
        let mut slots = Vec::with_capacity(count);
        while slots.len() < count {
            if let Some(slot) = self.space.take() {
                slots.push(slot);
                continue;
            }
            let future = *ahead.get_or_insert_with(|| {
                self.slots
                    .iter()
                    .filter(|slot| slot.brick.is_some_and(|brick| brick.time > now))
                    .count()
            });
            let Some(victim) = self.victim(future > 0) else {
                break;
            };
            if let Some(brick) = self.detach(victim) {
                if brick.time > now {
                    ahead = Some(future.saturating_sub(1));
                }
                evicted.push(brick);
            }
            slots.push(victim);
        }
        slots
    }

    fn detach(&mut self, slot: u32) -> Option<ResidentBrick> {
        let Self {
            slots,
            frames,
            identity,
            ..
        } = self;
        let held = slots[slot as usize];
        let brick = held.brick?;
        self.evictions += 1;
        self.epoch = self.epoch.wrapping_add(1);
        let key = (brick.time, brick.level);
        let (previous, next) = (held.previous, held.next);
        slots[slot as usize] = Slot::EMPTY;
        identity.remove(&(brick.time, brick.level, brick.index));
        if let Some(frame) = frames.get_mut(&key) {
            if previous == ABSENT {
                frame.head = next;
            } else {
                slots[previous as usize].next = next;
            }
            if next == ABSENT {
                frame.tail = previous;
            } else {
                slots[next as usize].previous = previous;
            }
            if frame.head == ABSENT {
                frames.remove(&key);
            }
        }
        Some(brick)
    }

    fn victim(&mut self, ahead: bool) -> Option<u32> {
        if ahead {
            if let Some(slot) = self.sweep(true, true) {
                return Some(slot);
            }
            if let Some(slot) = self.sweep(true, false) {
                return Some(slot);
            }
        }
        self.sweep(false, true).or_else(|| self.sweep(false, false))
    }

    fn sweep(&mut self, future: bool, referenced: bool) -> Option<u32> {
        for _ in 0..self.slots.len() {
            let slot = self.hand;
            self.hand = (self.hand + 1) % self.slots.len();
            let candidate = self.slots[slot];
            let Some(brick) = candidate.brick else {
                continue;
            };
            if brick.level >= self.pin {
                continue;
            }
            if self.held(slot as u32) {
                continue;
            }
            if self.future(slot as u32) != future {
                continue;
            }
            if !referenced {
                return Some(slot as u32);
            }
            if candidate.referenced {
                self.slots[slot].referenced = false;
            } else {
                return Some(slot as u32);
            }
        }
        None
    }

    fn future(&self, slot: u32) -> bool {
        self.slots[slot as usize]
            .brick
            .expect("a placed slot holds a brick")
            .time
            > self.now
    }

    pub(crate) fn assign(&mut self, slot: u32, brick: ResidentBrick, hold: bool) {
        assert!(
            self.slots[slot as usize].brick.is_none(),
            "an allocated brick slot is vacant"
        );
        self.hollow.release(brick.time, brick.level, brick.index);
        self.unavailable.clear(brick.time, brick.level, brick.index);
        self.link(slot, brick, hold);
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn link(&mut self, slot: u32, brick: ResidentBrick, hold: bool) {
        let Self {
            slots,
            frames,
            identity,
            hold_epoch,
            ..
        } = self;
        identity.insert((brick.time, brick.level, brick.index), slot);
        let frame = frames.entry((brick.time, brick.level)).or_insert(Frame {
            head: ABSENT,
            tail: ABSENT,
        });
        let tail = frame.tail;
        slots[slot as usize].previous = tail;
        slots[slot as usize].next = ABSENT;
        slots[slot as usize].brick = Some(brick);
        slots[slot as usize].referenced = true;
        if tail == ABSENT {
            frame.head = slot;
        } else {
            slots[tail as usize].next = slot;
        }
        frame.tail = slot;
        slots[slot as usize].hold_epoch = if hold { *hold_epoch } else { 0 };
    }

    pub(crate) fn texture(&self, pack: usize) -> &Texture {
        assert!(
            pack < self.textures.len(),
            "a brick pack names one of the atlas textures"
        );
        &self.textures[pack]
    }

    pub(crate) fn origin(&self, slot: u32) -> wgpu::Origin3d {
        assert!(
            (slot as usize) < self.slots.len(),
            "a brick slot lies inside the atlas"
        );
        let origin = slot_origin(slot, self.slot_grid);
        wgpu::Origin3d {
            x: origin[0],
            y: origin[1],
            z: origin[2],
        }
    }
}

fn slot_origin(slot: u32, slot_grid: [u32; 3]) -> [u32; 3] {
    let layer = slot / (slot_grid[0] * slot_grid[1]);
    let remainder = slot % (slot_grid[0] * slot_grid[1]);
    let row = remainder / slot_grid[0];
    let column = remainder % slot_grid[0];
    [column * PADDED_SIDE, row * PADDED_SIDE, layer * PADDED_SIDE]
}
