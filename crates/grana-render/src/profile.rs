use grana_gpu::Readback;
use wgpu::{
    Buffer, BufferDescriptor, BufferUsages, CommandEncoder, Device, Features, QuerySet,
    QuerySetDescriptor, QueryType, Queue,
};

const MARKS: u32 = 5;

const SLOTS: usize = 4;

const BYTES: u64 = MARKS as u64 * 8;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Profile {
    pub prepare: f32,
    pub render: f32,
    pub samples: u32,
    pub converge: f32,
    pub present: f32,
    pub total: f32,
}

impl Profile {
    pub fn millis(&self) -> f32 {
        self.total
    }
}

pub(super) struct Profiler {
    enabled: bool,
    queries: QuerySet,
    resolve: Buffer,
    readback: Readback,
    period: f32,
    marks: u32,
    samples: u32,
    latest: Option<Profile>,
}

impl Profiler {
    pub(super) fn new(device: &Device, queue: &Queue) -> Option<Self> {
        if !device.features().contains(Features::TIMESTAMP_QUERY) {
            return None;
        }
        let queries = device.create_query_set(&QuerySetDescriptor {
            label: Some("grana.profile"),
            ty: QueryType::Timestamp,
            count: MARKS,
        });
        let resolve = device.create_buffer(&BufferDescriptor {
            label: Some("grana.profile.resolve"),
            size: BYTES,
            usage: BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Some(Self {
            enabled: false,
            queries,
            resolve,
            readback: Readback::new(device, "grana.profile.readback", BYTES, SLOTS),
            period: queue.get_timestamp_period(),
            marks: 0,
            samples: 0,
            latest: None,
        })
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        self.latest = None;
    }

    pub(super) fn latest(&self) -> Option<Profile> {
        self.latest
    }

    pub(super) fn begin(&mut self) {
        self.marks = 0;
        self.samples = 0;
    }

    pub(super) fn mark(&mut self, encoder: &mut CommandEncoder) {
        if !self.enabled || self.marks >= MARKS {
            return;
        }
        encoder.write_timestamp(&self.queries, self.marks);
        self.marks += 1;
    }

    pub(super) fn stamp(&mut self, device: &Device, queue: &Queue, samples: u32) {
        if !self.enabled {
            return;
        }
        self.samples = samples.max(1);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.profile.stamp"),
        });
        self.mark(&mut encoder);
        queue.submit([encoder.finish()]);
    }

    pub(super) fn resolve(&mut self, device: &Device, queue: &Queue) {
        if !self.enabled || self.marks < MARKS {
            return;
        }
        let Some(slot) = self.readback.reserve() else {
            return;
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.profile.resolve"),
        });
        encoder.resolve_query_set(&self.queries, 0..MARKS, &self.resolve, 0);
        self.readback
            .stage(&mut encoder, slot, 0, &self.resolve, BYTES);
        queue.submit([encoder.finish()]);
        self.readback.register();
    }

    pub(super) fn poll(&mut self, device: &Device) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        let period = self.period;
        let samples = self.samples;
        let read = |_: usize, bytes: &[u8]| {
            let mut marks = [0u64; MARKS as usize];
            for (index, mark) in marks.iter_mut().enumerate() {
                let at = index * 8;
                let mut raw = [0u8; 8];
                raw.copy_from_slice(&bytes[at..at + 8]);
                *mark = u64::from_le_bytes(raw);
            }
            let millis = |from: u64, to: u64| {
                (to.saturating_sub(from) as f64 * f64::from(period) / 1.0e6) as f32
            };
            Profile {
                prepare: millis(marks[0], marks[1]),
                render: millis(marks[1], marks[2]),
                samples,
                converge: millis(marks[2], marks[3]),
                present: millis(marks[3], marks[4]),
                total: millis(marks[0], marks[4]),
            }
        };
        if let Some(profile) = self.readback.take_with(device, read)? {
            self.latest = Some(profile);
        }
        Ok(())
    }
}
