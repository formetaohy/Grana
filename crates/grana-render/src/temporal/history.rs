use wgpu::{Buffer, BufferDescriptor, BufferUsages, Device, Texture, TextureUsages, TextureView};

use crate::target::{SCENE_FORMAT, image, view};

pub(crate) const STREAM_BYTES: u64 = 16;

pub(crate) const STATES_BYTES: u64 = 4;

pub(crate) const COUNT_BYTES: u64 = 4;

pub(crate) const SQUARES_BYTES: u64 = 64;

pub(crate) const RESOLVED_BYTES: u64 = 8;

pub(crate) const TILE_SIDE: u32 = 16;

pub(crate) struct Accumulation {
    first: Buffer,
    second: Buffer,
    counts: Buffer,
    squares: Buffer,
}

impl Accumulation {
    fn new(device: &Device, pixels: u64) -> Self {
        let streams = |label: &'static str| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: pixels * STREAM_BYTES,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        let counts = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.counts"),
            size: pixels * COUNT_BYTES,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let squares = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.squares"),
            size: pixels * SQUARES_BYTES,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Self {
            first: streams("grana.temporal.first"),
            second: streams("grana.temporal.second"),
            counts,
            squares,
        }
    }

    fn bytes(pixels: u64) -> u64 {
        pixels * (2 * STREAM_BYTES + COUNT_BYTES + SQUARES_BYTES)
    }
}

pub(crate) struct History {
    states: Buffer,
    tiles: Buffer,
    resolved: Texture,
    resolved_view: TextureView,
    accumulation: Option<Accumulation>,
    size: [u32; 2],
}

impl History {
    pub(crate) fn new(device: &Device, size: [u32; 2]) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a temporal history covers a positive surface"
        );
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let states = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.states"),
            size: pixels * STATES_BYTES,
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
            states,
            tiles,
            resolved,
            resolved_view,
            accumulation: Some(Accumulation::new(device, pixels)),
            size,
        }
    }

    pub(crate) fn size(size: [u32; 2]) -> u64 {
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        Accumulation::bytes(pixels) + Self::retained(size)
    }

    pub(crate) fn retained(size: [u32; 2]) -> u64 {
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let tiles = u64::from(size[0].div_ceil(TILE_SIDE) * size[1].div_ceil(TILE_SIDE));
        pixels * (STATES_BYTES + RESOLVED_BYTES) + tiles * 4
    }

    pub(crate) fn bytes(&self) -> u64 {
        let pixels = self.pixels();
        let accumulation = self.accumulation.is_some() as u64 * Accumulation::bytes(pixels);
        accumulation + Self::retained(self.size)
    }

    fn pixels(&self) -> u64 {
        u64::from(self.size[0]) * u64::from(self.size[1])
    }

    pub(crate) fn evacuate(&mut self) -> bool {
        self.accumulation.take().is_some()
    }

    pub(crate) fn rematerialize(&mut self, device: &Device) -> bool {
        if self.accumulation.is_some() {
            return false;
        }
        self.accumulation = Some(Accumulation::new(device, self.pixels()));
        true
    }

    pub(crate) fn first(&self) -> &Buffer {
        &self
            .accumulation
            .as_ref()
            .expect("a sampled frame holds its first mean stream")
            .first
    }

    pub(crate) fn second(&self) -> &Buffer {
        &self
            .accumulation
            .as_ref()
            .expect("a sampled frame holds its second mean stream")
            .second
    }

    pub(crate) fn states(&self) -> &Buffer {
        &self.states
    }

    pub(crate) fn counts(&self) -> &Buffer {
        &self
            .accumulation
            .as_ref()
            .expect("a sampled frame holds its stream counts")
            .counts
    }

    pub(crate) fn tiles(&self) -> &Buffer {
        &self.tiles
    }

    pub(crate) fn squares(&self) -> &Buffer {
        &self
            .accumulation
            .as_ref()
            .expect("a sampled frame holds its stream squares")
            .squares
    }

    pub(crate) fn resolved(&self) -> &TextureView {
        &self.resolved_view
    }

    pub(crate) fn resolved_texture(&self) -> &Texture {
        &self.resolved
    }
}
