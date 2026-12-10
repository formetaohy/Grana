use bytemuck::cast_slice;
use grana_volume::{OCCUPANCY_COLUMN, PACK_LIMIT, occupancy_code};
use wgpu::{Buffer, BufferDescriptor, BufferUsages, Device};

use grana_gpu::Upload;

pub(crate) const CELL_WORDS: usize = OCCUPANCY_COLUMN;

pub(crate) const STRIDE_WORDS: usize = CELL_WORDS;

const MASK_SHIFT: u32 = 16;

pub(crate) fn bytes(slots: usize) -> u64 {
    (slots * STRIDE_WORDS * size_of::<u32>()) as u64
}

pub(crate) struct Occupancy {
    buffer: Buffer,
    columns: Vec<u16>,
    words: Vec<u32>,
    dirty: Vec<u32>,
    slots: usize,
}

impl Occupancy {
    pub(crate) fn new(device: &Device, slots: usize) -> Self {
        assert!(
            slots > 0,
            "an occupancy table covers at least one brick slot"
        );
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.brick.occupancy"),
            size: bytes(slots),
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            columns: vec![0; slots * PACK_LIMIT * CELL_WORDS],
            words: vec![0; slots * STRIDE_WORDS],
            dirty: Vec::new(),
            slots,
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        bytes(self.slots)
    }

    pub(crate) fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub(crate) fn reset(&mut self, slot: u32) {
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        let start = slot as usize * PACK_LIMIT * CELL_WORDS;
        self.columns[start..start + PACK_LIMIT * CELL_WORDS].fill(0);
    }

    pub(crate) fn columns(&self, slot: u32) -> &[u16] {
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        let start = slot as usize * PACK_LIMIT * CELL_WORDS;
        &self.columns[start..start + PACK_LIMIT * CELL_WORDS]
    }

    pub(crate) fn adopt(&mut self, slot: u32, columns: &[u16]) {
        assert_eq!(
            columns.len(),
            PACK_LIMIT * CELL_WORDS,
            "an adopted occupancy slot holds a value per cell and per pack"
        );
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        let start = slot as usize * PACK_LIMIT * CELL_WORDS;
        self.columns[start..start + columns.len()].copy_from_slice(columns);
    }

    pub(crate) fn stage(&mut self, slot: u32, pack: usize, values: &[f32]) {
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        assert!(
            pack < PACK_LIMIT,
            "an occupancy pack names one of the channel packs"
        );
        assert!(
            values.len() == CELL_WORDS,
            "an occupancy pack holds one brick value and one value per cell"
        );
        let start = (slot as usize * PACK_LIMIT + pack) * CELL_WORDS;
        for (column, value) in self.columns[start..start + CELL_WORDS]
            .iter_mut()
            .zip(values)
        {
            *column = quantize(*value);
        }
    }

    pub(crate) fn touch(&mut self, slot: u32) {
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        let base = slot as usize * PACK_LIMIT * CELL_WORDS;
        let target = slot as usize * STRIDE_WORDS;
        self.dirty.push(slot);
        for word in 0..STRIDE_WORDS {
            let mut value = 0u16;
            let mut packs = 0u32;
            for pack in 0..PACK_LIMIT {
                let column = self.columns[base + pack * CELL_WORDS + word];
                value = value.max(column);
                if column != 0 {
                    packs |= 1 << pack;
                }
            }
            self.words[target + word] = u32::from(value) | (packs << MASK_SHIFT);
        }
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
        let start = run.start as usize * STRIDE_WORDS;
        let end = run.end as usize * STRIDE_WORDS;
        upload.buffer(
            &self.buffer,
            (start * size_of::<u32>()) as u64,
            cast_slice(&self.words[start..end]),
        );
    }
}

fn quantize(value: f32) -> u16 {
    occupancy_code(value)
}
