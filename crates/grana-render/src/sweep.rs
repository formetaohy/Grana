use wgpu::{Buffer, BufferDescriptor, BufferUsages, Device};

pub(crate) const SLOTS: u32 = 32;

const WORDS_PER_PIXEL: u64 = SLOTS as u64 / 2;

const BYTES_PER_PIXEL: u64 = WORDS_PER_PIXEL * 4;

const WORK_PER_DRAW: u64 = 128_000_000;

pub(crate) const SAMPLE_PRIOR: u32 = 2;

pub(crate) fn bytes(size: [u32; 2]) -> u64 {
    assert!(
        size[0] > 0 && size[1] > 0,
        "a sweep state covers a positive view"
    );
    u64::from(size[0]) * u64::from(size[1]) * BYTES_PER_PIXEL
}

pub(crate) fn count(size: [u32; 2], total: u32) -> u32 {
    assert!(total > 0, "a sweep draw marches some sample");
    let pixels = u64::from(size[0]).max(1) * u64::from(size[1]).max(1);
    let fitted = (WORK_PER_DRAW / pixels).clamp(1, crate::frame::SWEEP_LIMIT as u64);
    (fitted as u32).min(total)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) shift: u32,
    pub(crate) count: u32,
    pub(crate) total: u32,
    pub(crate) accumulate: bool,
    pub(crate) resumed: bool,
}

pub(crate) struct Sweep {
    buffer: Buffer,
    size: [u32; 2],
}

impl Sweep {
    pub(crate) fn new(device: &Device, size: [u32; 2]) -> Self {
        let bytes = bytes(size);
        assert!(
            bytes <= device.limits().max_buffer_size,
            "a sweep state of {bytes} bytes fits the device buffer limit"
        );
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.sweep.state"),
            size: bytes,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { buffer, size }
    }

    pub(crate) fn fits(&self, size: [u32; 2]) -> bool {
        self.size == size
    }

    pub(crate) fn buffer(&self) -> &Buffer {
        &self.buffer
    }
}

pub(crate) fn dummy(device: &Device) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("grana.sweep.dummy"),
        size: BYTES_PER_PIXEL,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
