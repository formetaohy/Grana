use bytemuck::cast_slice;
use grana_volume::OCCUPANCY_COLUMN;
use wgpu::{Buffer, BufferDescriptor, BufferUsages, CommandEncoder, Device};

use grana_gpu::Transfer;

pub(crate) fn stride(channels: usize) -> usize {
    channels * OCCUPANCY_COLUMN
}

pub(crate) fn bytes(slots: usize, channels: usize) -> u64 {
    (slots * stride(channels) * size_of::<u32>()) as u64
}

pub(crate) struct Occupancy {
    buffer: Buffer,
    columns: Vec<u32>,
    dirty: Vec<u32>,
    slots: usize,
    channels: usize,
}

impl Occupancy {
    pub(crate) fn new(device: &Device, slots: usize, channels: usize) -> Self {
        assert!(
            slots > 0,
            "an occupancy table covers at least one brick slot"
        );
        assert!(
            channels > 0,
            "an occupancy table covers at least one channel"
        );
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.brick.occupancy"),
            size: bytes(slots, channels),
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            columns: vec![0; slots * stride(channels)],
            dirty: Vec::new(),
            slots,
            channels,
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        bytes(self.slots, self.channels)
    }

    pub(crate) fn stride(&self) -> usize {
        stride(self.channels)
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
            "an adopted occupancy slot holds one column per channel"
        );
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        let start = slot as usize * stride;
        self.columns[start..start + columns.len()].copy_from_slice(columns);
    }

    pub(crate) fn stage(&mut self, slot: u32, channel: usize, ranges: &[(u16, u16)]) {
        assert!(
            (slot as usize) < self.slots,
            "an occupancy slot lies inside the table"
        );
        assert_eq!(
            ranges.len(),
            OCCUPANCY_COLUMN,
            "a staged occupancy column holds one range per word"
        );
        assert!(
            channel < self.channels,
            "an occupancy channel lies inside the table"
        );
        let start = slot as usize * self.stride() + channel * OCCUPANCY_COLUMN;
        for (word, (low, high)) in self.columns[start..start + OCCUPANCY_COLUMN]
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

    pub(crate) fn publish(&mut self, transfer: &mut Transfer, encoder: &mut CommandEncoder) {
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
                self.run(transfer, encoder, run.clone());
                run = slot..slot + 1;
            }
        }
        self.run(transfer, encoder, run);
        self.dirty.clear();
    }

    fn run(
        &self,
        transfer: &mut Transfer,
        encoder: &mut CommandEncoder,
        run: std::ops::Range<u32>,
    ) {
        let start = run.start as usize * self.stride();
        let end = run.end as usize * self.stride();
        transfer.buffer(
            encoder,
            &self.buffer,
            (start * size_of::<u32>()) as u64,
            cast_slice(&self.columns[start..end]),
        );
    }
}
