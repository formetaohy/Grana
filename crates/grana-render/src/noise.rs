pub const SIDE: u32 = 64;
pub const WGSL: &str = include_str!("noise.wgsl");

include!(concat!(env!("OUT_DIR"), "/pattern.rs"));

pub fn texel(x: u32, y: u32) -> f32 {
    values()[((y % SIDE) as usize) * SIDE as usize + (x % SIDE) as usize] - 0.5
}

pub(crate) fn values() -> &'static [f32] {
    &VALUES
}

use wgpu::{BindGroupEntry, Buffer, BufferDescriptor, BufferUsages, Device};

pub(crate) struct Noise {
    buffer: Buffer,
}

impl Noise {
    pub(crate) fn new(device: &Device) -> Self {
        let values = crate::noise::values();
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.noise"),
            size: size_of_val(values) as u64,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: true,
        });
        buffer
            .slice(..)
            .get_mapped_range_mut()
            .expect("a buffer created as mapped writes its blue noise pattern")
            .copy_from_slice(bytemuck::cast_slice(values));
        buffer.unmap();
        Self { buffer }
    }

    pub(crate) fn entry(&self, binding: u32) -> BindGroupEntry<'_> {
        BindGroupEntry {
            binding,
            resource: self.buffer.as_entire_binding(),
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.buffer.size()
    }
}
