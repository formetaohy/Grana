use bytemuck::cast_slice;
use grana_volume::{PACK_LIMIT, RANGE_PAIRS};
use wgpu::{Buffer, BufferDescriptor, BufferUsages, Device};

use grana_gpu::Upload;

pub(crate) const COMPONENT_WORDS: usize = RANGE_PAIRS;

pub(crate) const PACK_WORDS: usize = PACK_LIMIT * COMPONENT_WORDS;

pub(crate) fn stride(packs: usize) -> usize {
    packs * PACK_WORDS
}

pub(crate) fn bytes(slots: usize, packs: usize) -> u64 {
    (slots * stride(packs) * size_of::<u32>()) as u64
}

pub(crate) struct Occupancy {
    buffer: Buffer,
    columns: Vec<u32>,
    dirty: Vec<u32>,
    slots: usize,
    packs: usize,
}

impl Occupancy {
    pub(crate) fn new(device: &Device, slots: usize, packs: usize) -> Self {
        assert!(
            slots > 0,
            "an occupancy table covers at least one brick slot"
        );
        assert!(
            (1..=PACK_LIMIT).contains(&packs),
            "an occupancy table covers the packs of the dataset"
        );
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.brick.occupancy"),
            size: bytes(slots, packs),
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            columns: vec![0; slots * stride(packs)],
            dirty: Vec::new(),
            slots,
            packs,
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        bytes(self.slots, self.packs)
    }

    pub(crate) fn stride(&self) -> usize {
        stride(self.packs)
    }

    pub(crate) fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub(crate) fn reset(&mut self, slot: u32) {
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        let stride = self.stride();
        let start = slot as usize * stride;
        self.columns[start..start + stride].fill(0);
    }

    pub(crate) fn columns(&self, slot: u32) -> &[u32] {
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        let start = slot as usize * self.stride();
        &self.columns[start..start + self.stride()]
    }

    pub(crate) fn adopt(&mut self, slot: u32, columns: &[u32]) {
        let stride = self.stride();
        assert_eq!(
            columns.len(),
            stride,
            "an adopted occupancy slot holds one stride per pack"
        );
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        let start = slot as usize * stride;
        self.columns[start..start + columns.len()].copy_from_slice(columns);
    }

    pub(crate) fn stage(&mut self, slot: u32, pack: usize, ranges: &[(u16, u16); RANGE_PAIRS]) {
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        assert!(
            pack < self.packs,
            "an occupancy pack names one of the channel packs"
        );
        let start = slot as usize * self.stride() + pack * PACK_WORDS;
        for (word, (low, high)) in self.columns[start..start + PACK_WORDS]
            .iter_mut()
            .zip(ranges)
        {
            *word = u32::from(*low) | (u32::from(*high) << 16);
        }
    }

    pub(crate) fn touch(&mut self, slot: u32) {
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        self.dirty.push(slot);
    }

    pub(crate) fn publish(&mut self, upload: &mut Upload) {
        if self.dirty.is_empty() {
            return;
        }
        self.dirty.sort_unstable();
        self.dirty.dedup();
        let mut run = self.dirty[0]..self.dirty[0] + 1;
        for slot in self.dirty.iter().copied().skip(1) {
            if slot == run.end {
                run.end = slot + 1;
            } else {
                self.run(upload, run.clone());
                run = slot..slot + 1;
            }
        }
        self.run(upload, run);
        self.dirty.clear();
    }

    fn run(&self, upload: &mut Upload, run: std::ops::Range<u32>) {
        let start = run.start as usize * self.stride();
        let end = run.end as usize * self.stride();
        upload.buffer(
            &self.buffer,
            (start * size_of::<u32>()) as u64,
            cast_slice(&self.columns[start..end]),
        );
    }
}
