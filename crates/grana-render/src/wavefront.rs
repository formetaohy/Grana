use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, Buffer, BufferDescriptor, BufferUsages,
    CommandEncoder, Device, TextureView,
};

use crate::layout::Layouts;

pub(crate) const CONTROL_BYTES: u64 = 36;

pub(crate) const DRAW_OFFSET: u64 = 20;

pub(crate) const GROUP_LIMIT: u32 = 65535;

pub(crate) fn bytes_of(size: [u32; 2]) -> u64 {
    let pixels = u64::from(size[0]) * u64::from(size[1]);
    let tiles = u64::from(size[0].div_ceil(crate::temporal::TILE_SIDE))
        * u64::from(size[1].div_ceil(crate::temporal::TILE_SIDE));
    pixels * 4 + CONTROL_BYTES * 2 + 8 + tiles * 4 * 2
}

pub(crate) struct Wavefront {
    control: Buffer,
    indirect: Buffer,
    pixels: Buffer,
    invalidations: Buffer,
    tiles: Buffer,
    build: BindGroup,
    read: BindGroup,
    bytes: u64,
}

impl Wavefront {
    pub(crate) fn new(device: &Device, layouts: &Layouts, size: [u32; 2]) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a wavefront covers a positive view"
        );
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let tile_count = u64::from(size[0].div_ceil(crate::temporal::TILE_SIDE))
            * u64::from(size[1].div_ceil(crate::temporal::TILE_SIDE));
        let pixel_bytes = pixels * 4;
        let tile_bytes = tile_count * 4;
        let counters = device.create_buffer(&BufferDescriptor {
            label: Some("grana.wavefront.live.count"),
            size: 8,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let invalidations = device.create_buffer(&BufferDescriptor {
            label: Some("grana.wavefront.invalidations"),
            size: tile_bytes,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tiles = device.create_buffer(&BufferDescriptor {
            label: Some("grana.wavefront.tiles"),
            size: tile_bytes,
            usage: BufferUsages::STORAGE,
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
                    resource: counters.as_entire_binding(),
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
                BindGroupEntry {
                    binding: 4,
                    resource: tiles.as_entire_binding(),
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
            pixel_bytes + CONTROL_BYTES * 2 + 8 + tile_bytes * 2,
            "a wavefront measures exactly the buffers it allocates"
        );
        Self {
            control,
            indirect,
            pixels: pixels_buffer,
            invalidations,
            tiles,
            build,
            read,
            bytes,
        }
    }

    pub(crate) fn tile_groups(&self) -> u32 {
        self.tiles_count().div_ceil(64).min(GROUP_LIMIT)
    }

    pub(crate) fn pixel_groups(&self) -> u32 {
        ((self.pixels.size() / 4) as u32)
            .div_ceil(64)
            .min(GROUP_LIMIT)
    }

    fn tiles_count(&self) -> u32 {
        (self.tiles.size() / 4) as u32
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

    pub(crate) fn march(
        &self,
        device: &Device,
        layouts: &Layouts,
        states: &Buffer,
        depth: &TextureView,
        lanes: &crate::lane::Lanes,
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
                    resource: lanes.states().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 5,
                    resource: lanes.ray_colors().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 6,
                    resource: lanes.ray_tags().as_entire_binding(),
                },
            ],
        })
    }

    pub(crate) fn compose(&self, device: &Device, layouts: &Layouts, states: &Buffer) -> BindGroup {
        device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.wavefront.compose.group"),
            layout: &layouts.wavefront_compose,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: self.control.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: self.tiles.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: states.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: self.pixels.as_entire_binding(),
                },
            ],
        })
    }

    pub(crate) fn publish(&self, encoder: &mut CommandEncoder) {
        encoder.copy_buffer_to_buffer(self.control(), 0, self.indirect(), 0, CONTROL_BYTES);
    }
}
