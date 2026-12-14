use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, Buffer, BufferDescriptor, BufferUsages, Device,
    TextureView,
};

use crate::layout::Layouts;

pub(crate) const LANE_BYTES: u64 = 16;

pub(crate) const SUPPORT_BYTES: u64 = LANE_BYTES;

pub const RAY_SLOTS: u64 = 4;

pub(crate) const RAY_MIN: u64 = 1;

pub(crate) const RAY_TAG_BYTES: u64 = 4;

pub(crate) const RAY_COLOR_BYTES: u64 = 16;

pub(crate) const CURSOR_BYTES: u64 = 4;

pub(crate) fn bytes_of(size: [u32; 2], lanes: usize, rays: u64) -> u64 {
    assert!(lanes > 0, "a projection target carries at least one lane");
    assert!(
        (RAY_MIN..=RAY_SLOTS).contains(&rays),
        "a projection target interleaves {RAY_MIN} to {RAY_SLOTS} rays"
    );
    let pixels = u64::from(size[0]) * u64::from(size[1]);
    let rays = pixels * rays;
    rays * (lanes as u64 * LANE_BYTES + MARCH_STATE_BYTES + RAY_TAG_BYTES + RAY_COLOR_BYTES)
        + pixels * CURSOR_BYTES
}

pub(crate) const MARCH_STATE_BYTES: u64 = 32;

pub(crate) struct Lanes {
    write: BindGroup,
    read: BindGroup,
    states: Buffer,
    ray_tags: Buffer,
    ray_colors: Buffer,
    retire_cursors: Buffer,
    bytes: u64,
    rays: u64,
    lanes: usize,
}

impl Lanes {
    pub(crate) fn new(
        device: &Device,
        layouts: &Layouts,
        size: [u32; 2],
        lanes: usize,
        rays: u64,
    ) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a projection target covers a positive view"
        );
        assert!(lanes > 0, "a projection target carries at least one lane");
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.lanes"),
            size: pixels * rays * lanes as u64 * LANE_BYTES,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let lanes_total = pixels * rays;
        let states = device.create_buffer(&BufferDescriptor {
            label: Some("grana.lanes.march.states"),
            size: lanes_total * MARCH_STATE_BYTES,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let ray_tags = device.create_buffer(&BufferDescriptor {
            label: Some("grana.lanes.ray.tags"),
            size: lanes_total * RAY_TAG_BYTES,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let ray_colors = device.create_buffer(&BufferDescriptor {
            label: Some("grana.lanes.ray.colors"),
            size: lanes_total * RAY_COLOR_BYTES,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let retire_cursors = device.create_buffer(&BufferDescriptor {
            label: Some("grana.lanes.retire.cursors"),
            size: pixels * CURSOR_BYTES,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let (write, read) = groups(device, layouts, &buffer);
        Self {
            write,
            read,
            states,
            ray_tags,
            ray_colors,
            retire_cursors,
            bytes: bytes_of(size, lanes, rays),
            rays,
            lanes,
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn lanes(&self) -> usize {
        self.lanes
    }

    pub(crate) fn rays(&self) -> u64 {
        self.rays
    }

    pub(crate) fn states(&self) -> &Buffer {
        &self.states
    }

    pub(crate) fn ray_tags(&self) -> &Buffer {
        &self.ray_tags
    }

    pub(crate) fn ray_colors(&self) -> &Buffer {
        &self.ray_colors
    }

    pub(crate) fn retire_cursors(&self) -> &Buffer {
        &self.retire_cursors
    }

    pub(crate) fn march(
        &self,
        device: &Device,
        layouts: &Layouts,
        depth: &TextureView,
    ) -> BindGroup {
        device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.lanes.march.group"),
            layout: &layouts.wavefront_march,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: self.states.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: self.ray_colors.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: self.ray_tags.as_entire_binding(),
                },
            ],
        })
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
