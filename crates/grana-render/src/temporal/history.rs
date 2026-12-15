use wgpu::{
    Buffer, BufferDescriptor, BufferUsages, CommandEncoder, Device, TextureUsages, TextureView,
};

use crate::target::{SCENE_FORMAT, image, view};

pub(crate) const MEAN_BYTES: u64 = 16;

pub(crate) const COUNT_BYTES: u64 = 4;

pub(crate) const RESOLVED_BYTES: u64 = 8;

pub(crate) const TILE: u32 = 16;

pub(crate) struct History {
    mean: Buffer,
    counts: Buffer,
    dirty: Buffer,
    zeros: Vec<u32>,
    resolved: TextureView,
    size: [u32; 2],
}

impl History {
    pub(crate) fn new(device: &Device, size: [u32; 2]) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a temporal history covers a positive surface"
        );
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let mean = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.mean"),
            size: pixels * MEAN_BYTES,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let counts = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.counts"),
            size: pixels * COUNT_BYTES,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let tiles = [size[0].div_ceil(TILE), size[1].div_ceil(TILE)];
        let zeros = vec![0u32; ((tiles[0] * tiles[1]) as usize).div_ceil(32).max(1)];
        let dirty = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.dirty"),
            size: zeros.len() as u64 * 4,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let resolved = image(
            device,
            "grana.temporal.resolved",
            size,
            SCENE_FORMAT,
            TextureUsages::TEXTURE_BINDING
                | TextureUsages::STORAGE_BINDING
                | TextureUsages::COPY_SRC,
        );
        Self {
            mean,
            counts,
            dirty,
            zeros,
            resolved: view(&resolved),
            size,
        }
    }

    pub(crate) fn dirty(&self) -> &Buffer {
        &self.dirty
    }

    pub(crate) fn write_dirty(
        &self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        words: &[u32],
    ) {
        assert!(
            words.len() <= self.zeros.len(),
            "a footprint stays inside the surface width"
        );
        transfer.buffer(encoder, &self.dirty, 0, bytemuck::cast_slice(words));
    }

    pub(crate) fn clear_dirty(
        &self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
    ) {
        transfer.buffer(encoder, &self.dirty, 0, bytemuck::cast_slice(&self.zeros));
    }

    pub(crate) fn size(size: [u32; 2]) -> u64 {
        let tiles = [size[0].div_ceil(TILE), size[1].div_ceil(TILE)];
        let dirty = u64::from(((tiles[0] * tiles[1]).div_ceil(32)).max(1)) * 4;
        u64::from(size[0]) * u64::from(size[1]) * (MEAN_BYTES + COUNT_BYTES + RESOLVED_BYTES)
            + dirty
    }

    pub(crate) fn bytes(&self) -> u64 {
        Self::size(self.size)
    }

    pub(crate) fn mean(&self) -> &Buffer {
        &self.mean
    }

    pub(crate) fn counts(&self) -> &Buffer {
        &self.counts
    }

    pub(crate) fn resolved(&self) -> &TextureView {
        &self.resolved
    }
}
