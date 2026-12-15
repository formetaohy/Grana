use grana_gpu::{Poll, Readback};
use wgpu::{
    Buffer, BufferDescriptor, BufferUsages, CommandEncoder, Device, Features, QuerySet,
    QuerySetDescriptor, QueryType, Queue,
};

const SLOTS: usize = 4;

const BYTES: u64 = Phase::MARKS as u64 * 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Prepare,
    Shadow,
    Dense,
    March,
    Surface,
    Composite,
    Finish,
    Accumulate,
    Present,
}

impl Phase {
    const LIMIT: usize = 9;

    const MARKS: u32 = Self::LIMIT as u32 + 1;

    pub(crate) const ALL: [Self; Self::LIMIT] = [
        Self::Prepare,
        Self::Shadow,
        Self::Dense,
        Self::March,
        Self::Surface,
        Self::Composite,
        Self::Finish,
        Self::Accumulate,
        Self::Present,
    ];

    fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Prepare => "prepare",
            Self::Shadow => "shadow",
            Self::Dense => "dense",
            Self::March => "march",
            Self::Surface => "surface",
            Self::Composite => "composite",
            Self::Finish => "finish",
            Self::Accumulate => "accumulate",
            Self::Present => "present",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Profile {
    spans: [f32; Phase::LIMIT],
    total: f32,
    worst_march: f32,
}

impl Profile {
    pub fn of(self, phase: Phase) -> f32 {
        self.spans[phase.index()]
    }

    pub fn total(self) -> f32 {
        self.total
    }

    pub fn worst_march(self) -> f32 {
        self.worst_march
    }

    pub fn add(&mut self, other: Self) {
        for (held, value) in self.spans.iter_mut().zip(other.spans) {
            *held += value;
        }
        self.total += other.total;
        self.worst_march = self.worst_march.max(other.worst_march);
    }

    pub fn scaled(self, factor: f32) -> Self {
        Self {
            spans: self.spans.map(|span| span * factor),
            total: self.total * factor,
            worst_march: self.worst_march,
        }
    }

    pub fn sections(self) -> impl Iterator<Item = (&'static str, f32)> {
        Phase::ALL
            .into_iter()
            .map(move |phase| (phase.name(), self.of(phase)))
    }
}

pub(super) struct Profiler {
    enabled: bool,
    queries: QuerySet,
    resolve: Buffer,
    readback: Readback,
    period: f32,
    marks: u32,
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
            count: Phase::MARKS,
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

    pub(super) fn take_latest(&mut self) -> Option<Profile> {
        self.latest.take()
    }

    pub(super) fn begin(&mut self) {
        self.marks = 0;
    }

    pub(super) fn mark(&mut self, encoder: &mut CommandEncoder) {
        if !self.enabled || self.marks >= Phase::MARKS {
            return;
        }
        encoder.write_timestamp(&self.queries, self.marks);
        self.marks += 1;
    }

    pub(super) fn resolve(&mut self, device: &Device, queue: &Queue) {
        if !self.enabled || self.marks < Phase::MARKS {
            return;
        }
        let Some(slot) = self.readback.reserve() else {
            return;
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.profile.resolve"),
        });
        encoder.resolve_query_set(&self.queries, 0..Phase::MARKS, &self.resolve, 0);
        self.readback
            .stage(&mut encoder, slot, 0, &self.resolve, BYTES);
        let submitted = queue.submit([encoder.finish()]);
        self.readback.submitted(submitted);
        self.readback.register();
    }

    pub(super) fn poll(&mut self, device: &Device) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        let period = self.period;
        let read = |_: usize, bytes: &[u8]| {
            let marks = bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|word| u64::from_le_bytes(*word))
                .collect::<Vec<_>>();
            let millis = |from: u64, to: u64| {
                (to.saturating_sub(from) as f64 * f64::from(period) / 1.0e6) as f32
            };
            let mut profile = Profile::default();
            for phase in Phase::ALL {
                let index = phase.index();
                profile.spans[index] = millis(marks[index], marks[index + 1]);
            }
            profile.total = millis(marks[0], marks[Phase::LIMIT]);
            profile.worst_march = profile.spans[Phase::March.index()];
            profile
        };
        if let Some(profile) = self.readback.take_with(device, Poll::Now, read)? {
            self.latest = Some(profile);
        }
        Ok(())
    }
}

pub(super) struct Marks<'a> {
    profiler: Option<&'a mut Profiler>,
}

impl<'a> Marks<'a> {
    pub(super) fn of(profiler: Option<&'a mut Profiler>) -> Self {
        Self { profiler }
    }

    pub(super) fn at(&mut self, encoder: &mut CommandEncoder) {
        if let Some(profiler) = self.profiler.as_deref_mut() {
            profiler.mark(encoder);
        }
    }
}

pub(super) fn begin(profiler: Option<&mut Profiler>, encoder: &mut CommandEncoder) {
    if let Some(profiler) = profiler {
        profiler.begin();
        profiler.mark(encoder);
    }
}

pub(super) fn resolve(profiler: Option<&mut Profiler>, device: &Device, queue: &Queue) {
    if let Some(profiler) = profiler {
        profiler.resolve(device, queue);
    }
}

#[cfg(test)]
mod tests {
    use super::{Phase, Profile};

    fn profiled(march: f32) -> Profile {
        let mut profile = Profile::default();
        profile.spans[Phase::March.index()] = march;
        profile.total = march;
        profile.worst_march = march;
        profile
    }

    #[test]
    fn accumulation_keeps_the_worst_march_span() {
        let mut total = profiled(2.0);
        total.add(profiled(5.0));
        total.add(profiled(3.0));
        assert_eq!(total.of(Phase::March), 10.0);
        assert_eq!(total.worst_march(), 5.0);
        assert_eq!(
            total.scaled(0.25).worst_march(),
            5.0,
            "averaging spans never dilutes the worst single dispatch"
        );
        assert_eq!(total.scaled(0.25).of(Phase::March), 2.5);
    }
}
