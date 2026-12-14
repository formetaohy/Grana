use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, Buffer, BufferDescriptor, BufferUsages,
    CommandEncoder, Device,
};

use crate::layout::Layouts;

pub(crate) const CONTROL_BYTES: u64 = 12;

pub(crate) const GROUP_LIMIT: u32 = 65535;

pub(crate) fn bytes_of(size: [u32; 2]) -> u64 {
    let tiles = u64::from(size[0].div_ceil(TILE_SIDE)) * u64::from(size[1].div_ceil(TILE_SIDE));
    CONTROL_BYTES * 2 + tiles * 4
}

pub(crate) const TILE_SIDE: u32 = 16;

pub(crate) struct Wavefront {
    control: Buffer,
    indirect: Buffer,
    invalidations: Buffer,
    control_group: BindGroup,
    bytes: u64,
    tiles: u32,
}

impl Wavefront {
    pub(crate) fn new(device: &Device, layouts: &Layouts, size: [u32; 2]) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a wavefront covers a positive view"
        );
        let tiles = size[0].div_ceil(TILE_SIDE) * size[1].div_ceil(TILE_SIDE);
        let tile_bytes = u64::from(tiles) * 4;
        let control = device.create_buffer(&BufferDescriptor {
            label: Some("grana.wavefront.control"),
            size: CONTROL_BYTES,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let indirect = device.create_buffer(&BufferDescriptor {
            label: Some("grana.wavefront.indirect"),
            size: CONTROL_BYTES,
            usage: BufferUsages::INDIRECT | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let invalidations = device.create_buffer(&BufferDescriptor {
            label: Some("grana.wavefront.invalidations"),
            size: tile_bytes,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let control_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.wavefront.control.group"),
            layout: &layouts.wavefront_control,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: control.as_entire_binding(),
            }],
        });
        let bytes = bytes_of(size);
        assert_eq!(
            bytes,
            CONTROL_BYTES * 2 + tile_bytes,
            "a wavefront measures exactly the buffers it allocates"
        );
        Self {
            control,
            indirect,
            invalidations,
            control_group,
            bytes,
            tiles,
        }
    }

    pub(crate) fn tile_groups(&self) -> u32 {
        self.tiles.div_ceil(64).min(GROUP_LIMIT)
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn indirect(&self) -> &Buffer {
        &self.indirect
    }

    pub(crate) fn invalidations(&self) -> &Buffer {
        &self.invalidations
    }

    pub(crate) fn control(&self) -> &BindGroup {
        &self.control_group
    }

    pub(crate) fn publish(&self, encoder: &mut CommandEncoder) {
        encoder.copy_buffer_to_buffer(&self.control, 0, &self.indirect, 0, CONTROL_BYTES);
    }
}
