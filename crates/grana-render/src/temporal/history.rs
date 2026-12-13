use wgpu::{Buffer, BufferDescriptor, BufferUsages, Device, Texture, TextureUsages, TextureView};

use crate::target::{SCENE_FORMAT, image, view};

pub(crate) const STREAM_BYTES: u64 = 16;

pub(crate) const STATES_BYTES: u64 = 4;

pub(crate) const COUNT_BYTES: u64 = 4;

pub(crate) const SQUARES_BYTES: u64 = 64;

pub(crate) const RESOLVED_BYTES: u64 = 8;

pub(crate) const TILE_SIDE: u32 = 16;

pub(crate) struct History {
    first: Buffer,
    second: Buffer,
    states: Buffer,
    counts: Buffer,
    tiles: Buffer,
    squares: Buffer,
    resolved: Texture,
    resolved_view: TextureView,
}

impl History {
    pub(crate) fn new(device: &Device, size: [u32; 2]) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a temporal history covers a positive surface"
        );
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let streams = |label: &'static str| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: pixels * STREAM_BYTES,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        let first = streams("grana.temporal.first");
        let second = streams("grana.temporal.second");
        let states = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.states"),
            size: pixels * STATES_BYTES,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let counts = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.counts"),
            size: pixels * COUNT_BYTES,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let tile_count = size[0].div_ceil(TILE_SIDE) * size[1].div_ceil(TILE_SIDE);
        let tiles = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.tiles"),
            size: u64::from(tile_count) * 4,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let squares = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.squares"),
            size: pixels * SQUARES_BYTES,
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
            first,
            second,
            states,
            counts,
            tiles,
            squares,
            resolved,
            resolved_view,
        }
    }

    pub(crate) fn size(size: [u32; 2]) -> u64 {
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let tiles = u64::from(size[0].div_ceil(TILE_SIDE) * size[1].div_ceil(TILE_SIDE));
        pixels * (2 * STREAM_BYTES + STATES_BYTES + COUNT_BYTES + SQUARES_BYTES + RESOLVED_BYTES)
            + tiles * 4
    }

    pub(crate) fn first(&self) -> &Buffer {
        &self.first
    }

    pub(crate) fn second(&self) -> &Buffer {
        &self.second
    }

    pub(crate) fn states(&self) -> &Buffer {
        &self.states
    }

    pub(crate) fn counts(&self) -> &Buffer {
        &self.counts
    }

    pub(crate) fn tiles(&self) -> &Buffer {
        &self.tiles
    }

    pub(crate) fn squares(&self) -> &Buffer {
        &self.squares
    }

    pub(crate) fn resolved(&self) -> &TextureView {
        &self.resolved_view
    }

    pub(crate) fn resolved_texture(&self) -> &Texture {
        &self.resolved
    }
}
