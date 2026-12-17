use bytemuck::cast_slice;
use grana_gpu::{Claim, Transfer};
use grana_volume::{LABEL_MAX_WORDS, LABEL_SEGMENTS, LABEL_SLOT_WORDS, PACK_LIMIT};
use wgpu::{Buffer, BufferDescriptor, BufferUsages, CommandEncoder, Device, util::DeviceExt};

pub(crate) const DUMMY_BYTES: u64 = 16;

pub(crate) fn segment_bytes(slots: usize) -> u64 {
    slots as u64 * u64::from(LABEL_SLOT_WORDS) * size_of::<u32>() as u64
}

pub(crate) fn descriptor_bytes(slots: usize) -> u64 {
    slots as u64 * PACK_LIMIT as u64 * size_of::<u32>() as u64
}

pub(crate) fn bytes(slots: usize, enabled: bool, segments: usize) -> u64 {
    DUMMY_BYTES
        + if enabled {
            descriptor_bytes(slots) + segments as u64 * segment_bytes(slots)
        } else {
            0
        }
}

pub(crate) fn max_segments_for(words: usize) -> usize {
    assert!(
        words <= LABEL_MAX_WORDS,
        "a label brick holds at most {LABEL_MAX_WORDS} words"
    );
    words.div_ceil(LABEL_SLOT_WORDS as usize)
}

pub(crate) fn segment_count(words: usize) -> usize {
    if words == 0 {
        return 0;
    }
    max_segments_for(words).min(LABEL_SEGMENTS)
}

struct PendingWrite {
    segment: usize,
    slot: u32,
    words: Vec<u32>,
}

pub(crate) struct LabelStore {
    slots: usize,
    enabled: bool,
    dummy: Buffer,
    descriptors: Option<Buffer>,
    table: Vec<u32>,
    dirty: Vec<u32>,
    segments: Vec<Buffer>,
    pending: Vec<PendingWrite>,
}

impl LabelStore {
    pub(crate) fn new(device: &Device, slots: usize, enabled: bool, segments: usize) -> Self {
        assert!(slots > 0, "a label store holds at least one slot");
        let dummy = device.create_buffer(&BufferDescriptor {
            label: Some("grana.label.dummy"),
            size: DUMMY_BYTES,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        if !enabled {
            return Self {
                slots,
                enabled,
                dummy,
                descriptors: None,
                table: Vec::new(),
                dirty: Vec::new(),
                segments: Vec::new(),
                pending: Vec::new(),
            };
        }
        assert!(
            (1..=LABEL_SEGMENTS).contains(&segments),
            "a label store holds between one and {LABEL_SEGMENTS} segment buffers"
        );
        let table = vec![u32::MAX; slots * PACK_LIMIT];
        let descriptors = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grana.label.descriptors"),
            contents: cast_slice(&table),
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        });
        let segments = (0..segments)
            .map(|_| segment_buffer(device, slots))
            .collect();
        Self {
            slots,
            enabled,
            dummy,
            descriptors: Some(descriptors),
            table,
            dirty: Vec::new(),
            segments,
            pending: Vec::new(),
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn segments(&self) -> usize {
        self.segments.len()
    }

    pub(crate) fn bytes(&self) -> u64 {
        bytes(self.slots, self.enabled, self.segments.len())
    }

    pub(crate) fn descriptor_buffer(&self) -> &Buffer {
        self.descriptors.as_ref().unwrap_or(&self.dummy)
    }

    pub(crate) fn segment_buffer(&self, segment: usize) -> &Buffer {
        self.segments.get(segment).unwrap_or(&self.dummy)
    }

    fn mark(&mut self, slot: u32) {
        self.dirty.push(slot);
    }

    pub(crate) fn free_pack(&mut self, slot: u32, pack: usize) {
        if !self.enabled {
            return;
        }
        let index = slot as usize * PACK_LIMIT + pack;
        if self.table[index] != u32::MAX {
            self.table[index] = u32::MAX;
            self.mark(slot);
        }
    }

    pub(crate) fn free_slot(&mut self, slot: u32) {
        if !self.enabled {
            return;
        }
        let base = slot as usize * PACK_LIMIT;
        let mut changed = false;
        for word in &mut self.table[base..base + PACK_LIMIT] {
            if *word != u32::MAX {
                *word = u32::MAX;
                changed = true;
            }
        }
        if changed {
            self.mark(slot);
        }
    }

    pub(crate) fn clear(&mut self) {
        if !self.enabled {
            return;
        }
        self.table.fill(u32::MAX);
        self.pending.clear();
        self.dirty.clear();
        for slot in 0..self.slots as u32 {
            self.dirty.push(slot);
        }
    }

    pub(crate) fn assign(&mut self, slot: u32, pack: usize, words: &[u32]) {
        assert!(self.enabled, "a label brick lands in a label store");
        assert!(
            !words.is_empty() && words.len() <= LABEL_MAX_WORDS,
            "a label brick holds between one and {LABEL_MAX_WORDS} words"
        );
        let index = slot as usize * PACK_LIMIT + pack;
        self.table[index] = 1;
        self.mark(slot);
        for (segment, chunk) in words.chunks(LABEL_SLOT_WORDS as usize).enumerate() {
            assert!(
                segment < self.segments.len(),
                "a label brick segment has an allocated gpu buffer"
            );
            self.pending.push(PendingWrite {
                segment,
                slot,
                words: chunk.to_vec(),
            });
        }
    }

    pub(crate) fn grow(&mut self, device: &Device, need: usize, claim: &mut Claim) -> (bool, bool) {
        if !self.enabled {
            return (false, true);
        }
        assert!(need <= LABEL_SEGMENTS);
        let mut changed = false;
        while self.segments.len() < need {
            let bytes = segment_bytes(self.slots);
            if !claim.resize(claim.bytes() + bytes) {
                break;
            }
            self.segments.push(segment_buffer(device, self.slots));
            changed = true;
        }
        (changed, self.segments.len() >= need)
    }

    pub(crate) fn publish(&mut self, transfer: &mut Transfer, encoder: &mut CommandEncoder) {
        if !self.enabled {
            return;
        }
        if !self.dirty.is_empty() {
            self.dirty.sort_unstable();
            self.dirty.dedup();
            let descriptors = self
                .descriptors
                .as_ref()
                .expect("a label store holds descriptors");
            for slot in self.dirty.drain(..) {
                let start = slot as usize * PACK_LIMIT;
                transfer.buffer(
                    encoder,
                    descriptors,
                    (start * size_of::<u32>()) as u64,
                    cast_slice(&self.table[start..start + PACK_LIMIT]),
                );
            }
        }
        for write in self.pending.drain(..) {
            let target = &self.segments[write.segment];
            let offset = write.slot as u64 * u64::from(LABEL_SLOT_WORDS) * size_of::<u32>() as u64;
            assert!(
                offset + (write.words.len() * size_of::<u32>()) as u64 <= segment_bytes(self.slots),
                "a staged label run lies inside its segment"
            );
            transfer.buffer(encoder, target, offset, cast_slice(&write.words));
        }
    }
}

fn segment_buffer(device: &Device, slots: usize) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("grana.label.segment"),
        size: segment_bytes(slots),
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}
