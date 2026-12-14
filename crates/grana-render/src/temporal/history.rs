use wgpu::{Buffer, BufferDescriptor, BufferUsages, Device, Texture, TextureUsages, TextureView};

use crate::target::{SCENE_FORMAT, image, view};

pub(crate) const MEAN_BYTES: u64 = 16;

pub(crate) const COUNT_BYTES: u64 = 4;

pub(crate) const RESOLVED_BYTES: u64 = 8;

pub(crate) struct History {
    mean: Buffer,
    counts: Buffer,
    resolved: Texture,
    resolved_view: TextureView,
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
        let resolved = image(
            device,
            "grana.temporal.resolved",
            size,
            SCENE_FORMAT,
            TextureUsages::TEXTURE_BINDING
                | TextureUsages::STORAGE_BINDING
                | TextureUsages::COPY_SRC,
        );
        let resolved_view = view(&resolved);
        Self {
            mean,
            counts,
            resolved,
            resolved_view,
            size,
        }
    }

    pub(crate) fn size(size: [u32; 2]) -> u64 {
        u64::from(size[0]) * u64::from(size[1]) * (MEAN_BYTES + COUNT_BYTES + RESOLVED_BYTES)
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
        &self.resolved_view
    }

    pub(crate) fn resolved_texture(&self) -> &Texture {
        &self.resolved
    }
}
