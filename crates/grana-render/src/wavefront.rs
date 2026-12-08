use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, Buffer, BufferDescriptor, BufferUsages, Device,
    TextureView,
};

use crate::layout::Layouts;

pub(crate) const TILE: u32 = 256;
pub(crate) const CONTROL_BYTES: u64 = 16;

pub(crate) fn bytes_of(size: [u32; 2]) -> u64 {
    let pixels = u64::from(size[0]) * u64::from(size[1]);
    let blocks = pixels.div_ceil(u64::from(TILE));
    pixels * 4 + blocks * 4 + CONTROL_BYTES * 2
}

pub(crate) struct Wavefront {
    control: Buffer,
    indirect: Buffer,
    build: BindGroup,
    march: BindGroup,
    groups: u32,
    bytes: u64,
}

impl Wavefront {
    pub(crate) fn new(
        device: &Device,
        layouts: &Layouts,
        size: [u32; 2],
        depth: &TextureView,
    ) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a wavefront covers a positive view"
        );
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let block_bytes = pixels.div_ceil(u64::from(TILE)) * 4;
        let groups = pixels.div_ceil(u64::from(TILE)) as u32;
        let pixel_bytes = pixels * 4;
        let blocks = device.create_buffer(&BufferDescriptor {
            label: Some("grana.wavefront.blocks"),
            size: block_bytes,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let pixels = device.create_buffer(&BufferDescriptor {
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
                    resource: blocks.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: pixels.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: control.as_entire_binding(),
                },
            ],
        });
        let march = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.wavefront.march.group"),
            layout: &layouts.wavefront_march,
            entries: &[
                BindGroupEntry {
                    binding: 1,
                    resource: pixels.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: control.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
            ],
        });
        Self {
            control,
            indirect,
            build,
            march,
            groups,
            bytes: block_bytes + pixel_bytes + CONTROL_BYTES * 2,
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn build(&self) -> &BindGroup {
        &self.build
    }

    pub(crate) fn march(&self) -> &BindGroup {
        &self.march
    }

    pub(crate) fn control(&self) -> &Buffer {
        &self.control
    }

    pub(crate) fn indirect(&self) -> &Buffer {
        &self.indirect
    }

    pub(crate) fn groups(&self) -> u32 {
        self.groups
    }
}
