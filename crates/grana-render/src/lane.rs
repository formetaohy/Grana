use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, Buffer, BufferDescriptor, BufferUsages,
    CommandEncoder, Device,
};

use crate::layout::Layouts;

pub(crate) const LANE_BYTES: u64 = 16;

pub(crate) const SUPPORT_BYTES: u64 = LANE_BYTES;

pub(crate) fn bytes_of(size: [u32; 2], lanes: usize) -> u64 {
    assert!(lanes > 0, "a projection target carries at least one lane");
    u64::from(size[0]) * u64::from(size[1]) * lanes as u64 * LANE_BYTES
}

pub(crate) struct Lanes {
    buffer: Buffer,
    write: BindGroup,
    read: BindGroup,
    bytes: u64,
    lanes: usize,
}

impl Lanes {
    pub(crate) fn new(device: &Device, layouts: &Layouts, size: [u32; 2], lanes: usize) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a projection target covers a positive view"
        );
        assert!(lanes > 0, "a projection target carries at least one lane");
        let bytes = bytes_of(size, lanes);
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.lanes"),
            size: bytes,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (write, read) = groups(device, layouts, &buffer);
        Self {
            buffer,
            write,
            read,
            bytes,
            lanes,
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn lanes(&self) -> usize {
        self.lanes
    }

    pub(crate) fn write(&self) -> BindGroup {
        self.write.clone()
    }

    pub(crate) fn read(&self) -> BindGroup {
        self.read.clone()
    }

    pub(crate) fn clear(&self, encoder: &mut CommandEncoder) {
        encoder.clear_buffer(&self.buffer, 0, None);
    }
}

pub(crate) fn dummy(device: &Device, layouts: &Layouts) -> (BindGroup, BindGroup) {
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("grana.lanes.dummy"),
        size: LANE_BYTES,
        usage: BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    groups(device, layouts, &buffer)
}

fn groups(device: &Device, layouts: &Layouts, buffer: &Buffer) -> (BindGroup, BindGroup) {
    let bind = |label: &'static str, layout| {
        device.create_bind_group(&BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    };
    (
        bind("grana.lanes.write", &layouts.lane),
        bind("grana.lanes.read", &layouts.lane_read),
    )
}
