use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, Buffer, BufferDescriptor, BufferUsages,
    CommandEncoder, Device, TextureView,
};

pub(crate) const MARCH_STATE_BYTES: u64 = 32;

use crate::layout::Layouts;

pub(crate) const CONTROL_BYTES: u64 = 16;

pub(crate) const GROUP_LIMIT: u32 = 65535;

pub(crate) fn bytes_of(size: [u32; 2]) -> u64 {
    let pixels = u64::from(size[0]) * u64::from(size[1]);
    let tiles = u64::from(size[0].div_ceil(crate::temporal::TILE_SIDE))
        * u64::from(size[1].div_ceil(crate::temporal::TILE_SIDE));
    pixels * 4 + pixels * MARCH_STATE_BYTES + CONTROL_BYTES * 2 + 4 + tiles * 4
}

pub(crate) struct Wavefront {
    control: Buffer,
    indirect: Buffer,
    pixels: Buffer,
    march_states: Buffer,
    invalidations: Buffer,
    build: BindGroup,
    read: BindGroup,
    groups: u32,
    tiles: u32,
    bytes: u64,
}

impl Wavefront {
    pub(crate) fn new(device: &Device, layouts: &Layouts, size: [u32; 2]) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a wavefront covers a positive view"
        );
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let tile_count = size[0].div_ceil(crate::temporal::TILE_SIDE)
            * size[1].div_ceil(crate::temporal::TILE_SIDE);
        let pixel_bytes = pixels * 4;
        let state_bytes = pixels * MARCH_STATE_BYTES;
        let march_states = device.create_buffer(&BufferDescriptor {
            label: Some("grana.wavefront.march.states"),
            size: state_bytes,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let live_count = device.create_buffer(&BufferDescriptor {
            label: Some("grana.wavefront.live.count"),
            size: 4,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let tile_bytes = tile_count as u64 * 4;
        let invalidations = device.create_buffer(&BufferDescriptor {
            label: Some("grana.wavefront.invalidations"),
            size: tile_bytes,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pixels_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.wavefront.pixels"),
            size: pixel_bytes,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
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
        let build = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.wavefront.build.group"),
            layout: &layouts.wavefront_build,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: live_count.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: pixels_buffer.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: control.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: invalidations.as_entire_binding(),
                },
            ],
        });
        let read = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.wavefront.read.group"),
            layout: &layouts.wavefront_read,
            entries: &[
                BindGroupEntry {
                    binding: 1,
                    resource: pixels_buffer.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: control.as_entire_binding(),
                },
            ],
        });
        let bytes = bytes_of(size);
        assert_eq!(
            bytes,
            pixel_bytes + state_bytes + CONTROL_BYTES * 2 + 4 + tile_bytes,
            "a wavefront measures exactly the buffers it allocates"
        );
        Self {
            control,
            indirect,
            pixels: pixels_buffer,
            march_states,
            invalidations,
            build,
            read,
            groups: pixels.div_ceil(256) as u32,
            tiles: tile_count,
            bytes,
        }
    }

    pub(crate) fn tile_groups(&self) -> u32 {
        self.tiles.div_ceil(64).min(GROUP_LIMIT)
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn control(&self) -> &Buffer {
        &self.control
    }

    pub(crate) fn indirect(&self) -> &Buffer {
        &self.indirect
    }

    pub(crate) fn invalidations(&self) -> &Buffer {
        &self.invalidations
    }

    pub(crate) fn build(&self) -> &BindGroup {
        &self.build
    }

    pub(crate) fn read(&self) -> &BindGroup {
        &self.read
    }

    pub(crate) fn groups(&self) -> u32 {
        self.groups.min(GROUP_LIMIT)
    }

    pub(crate) fn march(
        &self,
        device: &Device,
        layouts: &Layouts,
        states: &Buffer,
        depth: &TextureView,
    ) -> BindGroup {
        device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.wavefront.march.group"),
            layout: &layouts.wavefront_march,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: states.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: self.pixels.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: self.control.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                BindGroupEntry {
                    binding: 4,
                    resource: self.march_states.as_entire_binding(),
                },
            ],
        })
    }

    pub(crate) fn clear_march_states(&self, encoder: &mut CommandEncoder) {
        encoder.clear_buffer(&self.march_states, 0, None);
    }
}
