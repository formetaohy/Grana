use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, Buffer, BufferDescriptor, BufferUsages, Device,
};

use crate::layout::Layouts;

pub(crate) const LANE_BYTES: u64 = 16;

pub(crate) const SUPPORT_BYTES: u64 = LANE_BYTES;

pub(crate) fn bytes_of(size: [u32; 2], lanes: usize) -> u64 {
    assert!(lanes > 0, "a projection target carries at least one lane");
    let pixels = u64::from(size[0]) * u64::from(size[1]);
    pixels * lanes as u64 * LANE_BYTES * 2 + pixels * MARCH_STATE_BYTES
}

pub(crate) const MARCH_STATE_BYTES: u64 = 32;

pub(crate) struct Lanes {
    write: BindGroup,
    read: BindGroup,
    states: Buffer,
    progress: Buffer,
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
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.lanes"),
            size: pixels * lanes as u64 * LANE_BYTES,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let states = device.create_buffer(&BufferDescriptor {
            label: Some("grana.lanes.march.states"),
            size: pixels * MARCH_STATE_BYTES,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let progress = device.create_buffer(&BufferDescriptor {
            label: Some("grana.lanes.march.progress"),
            size: pixels * lanes as u64 * LANE_BYTES,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let (write, read) = groups(device, layouts, &buffer);
        Self {
            write,
            read,
            states,
            progress,
            bytes: bytes_of(size, lanes),
            lanes,
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn lanes(&self) -> usize {
        self.lanes
    }

    pub(crate) fn states(&self) -> &Buffer {
        &self.states
    }

    pub(crate) fn progress(&self) -> &Buffer {
        &self.progress
    }

    pub(crate) fn write(&self) -> BindGroup {
        self.write.clone()
    }

    pub(crate) fn read(&self) -> BindGroup {
        self.read.clone()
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
