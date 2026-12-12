use bytemuck::{Pod, cast_slice};
use wgpu::{Buffer, CommandEncoder, Device};

use crate::Transfer;

pub struct Table<T: Pod> {
    label: &'static str,
    buffer: Buffer,
    capacity: usize,
    _marker: std::marker::PhantomData<T>,
}

impl<T: Pod> Table<T> {
    pub fn new(device: &Device, label: &'static str) -> Self {
        Self::with_capacity(device, label, 1)
    }

    pub fn with_capacity(device: &Device, label: &'static str, capacity: usize) -> Self {
        assert!(capacity > 0, "a storage table holds at least one row");
        Self {
            label,
            buffer: crate::buffer::storage::<T>(device, label, capacity),
            capacity,
            _marker: std::marker::PhantomData,
        }
    }

    pub fn write(
        &mut self,
        device: &Device,
        transfer: &mut Transfer,
        encoder: &mut CommandEncoder,
        rows: &[T],
    ) -> bool {
        let grown = self.reserve(device, rows.len());
        if !rows.is_empty() {
            transfer.buffer(encoder, &self.buffer, 0, cast_slice(rows));
        }
        grown
    }

    pub fn write_at(
        &mut self,
        transfer: &mut Transfer,
        encoder: &mut CommandEncoder,
        offset: usize,
        rows: &[T],
    ) {
        assert!(
            offset + rows.len() <= self.capacity,
            "a table slice lies inside the table it writes"
        );
        if !rows.is_empty() {
            transfer.buffer(
                encoder,
                &self.buffer,
                (offset * size_of::<T>()) as u64,
                cast_slice(rows),
            );
        }
    }

    pub fn reserve(&mut self, device: &Device, capacity: usize) -> bool {
        if capacity <= self.capacity {
            return false;
        }
        self.capacity = capacity.next_power_of_two();
        self.buffer = crate::buffer::storage::<T>(device, self.label, self.capacity);
        true
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn bytes(&self) -> u64 {
        (self.capacity * size_of::<T>()) as u64
    }
}
