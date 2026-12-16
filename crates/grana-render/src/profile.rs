use std::cell::Cell;

use grana_gpu::{Poll, Readback};
use wgpu::{
    Buffer, BufferDescriptor, BufferUsages, CommandEncoder, ComputePass, Device, Features,
    QuerySet, QuerySetDescriptor, QueryType, Queue,
};

const SLOTS: usize = 4;

pub(crate) const BAND_LIMIT: usize = 2048;

const BAND_MARKS: u32 = BAND_LIMIT as u32 + 1;

const BYTES: u64 = BAND_OFFSET + BAND_MARKS as u64 * 8;

const BAND_OFFSET: u64 = 256;

const BAND_WORD: usize = (BAND_OFFSET / 8) as usize;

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
    fn assemble(marks: &[u64], bands: u32, period: f32) -> Self {
        let millis = |from: u64, to: u64| {
            (to.saturating_sub(from) as f64 * f64::from(period) / 1.0e6) as f32
        };
        let mut profile = Profile::default();
        for phase in Phase::ALL {
            let index = phase.index();
            profile.spans[index] = millis(marks[index], marks[index + 1]);
        }
        profile.total = millis(marks[0], marks[Phase::LIMIT]);
        profile.worst_march = if bands >= 2 {
            worst_band(&marks[BAND_WORD..], bands, period)
        } else {
            profile.spans[Phase::March.index()]
        };
        profile
    }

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

pub(crate) struct BandTimer<'a> {
    queries: &'a QuerySet,
    next: Cell<u32>,
}

impl<'a> BandTimer<'a> {
    fn new(queries: &'a QuerySet) -> Self {
        Self {
            queries,
            next: Cell::new(0),
        }
    }

    pub(crate) fn begin(&self, pass: &mut ComputePass<'_>) {
        self.next.set(1);
        pass.write_timestamp(self.queries, 0);
    }

    pub(crate) fn mark(&self, pass: &mut ComputePass<'_>) {
        let index = self.next.get();
        pass.write_timestamp(self.queries, index);
        self.next.set(index + 1);
    }

    pub(crate) fn marks(&self) -> u32 {
        self.next.get()
    }
}

fn worst_band(marks: &[u64], bands: u32, period: f32) -> f32 {
    let count = bands as usize;
    marks[..count]
        .windows(2)
        .map(|span| (span[1].saturating_sub(span[0]) as f64 * f64::from(period) / 1.0e6) as f32)
        .fold(0.0f32, f32::max)
}

fn capabilities(features: Features) -> (bool, bool) {
    let timestamps = features.contains(Features::TIMESTAMP_QUERY);
    (
        timestamps && features.contains(Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
        timestamps && features.contains(Features::TIMESTAMP_QUERY_INSIDE_PASSES),
    )
}

#[derive(Clone, Copy, Default)]
struct Slot {
    phases: bool,
    bands: u32,
}

enum Reading {
    Profile(Profile),
    Band(f32),
}

pub(super) struct Profiler {
    profiling: bool,
    phases: Option<QuerySet>,
    bands: Option<QuerySet>,
    slots: [Slot; SLOTS],
    resolve: Buffer,
    readback: Readback,
    period: f32,
    marks: u32,
    band_marks: u32,
    latest: Option<Profile>,
    worst_march: Option<f32>,
}

impl Profiler {
    pub(super) fn new(device: &Device, queue: &Queue) -> Option<Self> {
        let (phase_supported, band_supported) = capabilities(device.features());
        if !phase_supported && !band_supported {
            return None;
        }
        let query_set = |label: &'static str, count: u32| {
            device.create_query_set(&QuerySetDescriptor {
                label: Some(label),
                ty: QueryType::Timestamp,
                count,
            })
        };
        let phases = phase_supported.then(|| query_set("grana.profile", Phase::MARKS));
        let bands = band_supported.then(|| query_set("grana.profile.bands", BAND_MARKS));
        let resolve = device.create_buffer(&BufferDescriptor {
            label: Some("grana.profile.resolve"),
            size: BYTES,
            usage: BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Some(Self {
            profiling: false,
            phases,
            bands,
            slots: [Slot::default(); SLOTS],
            resolve,
            readback: Readback::new(device, "grana.profile.readback", BYTES, SLOTS),
            period: queue.get_timestamp_period(),
            marks: 0,
            band_marks: 0,
            latest: None,
            worst_march: None,
        })
    }

    pub(super) fn enabled(&self) -> bool {
        self.profiling && self.phases.is_some()
    }

    pub(super) fn set_enabled(&mut self, enabled: bool) {
        let enabled = enabled && self.phases.is_some();
        if self.profiling == enabled {
            return;
        }
        self.profiling = enabled;
        self.latest = None;
    }

    pub(super) fn take_latest(&mut self) -> Option<Profile> {
        self.latest.take()
    }

    pub(super) fn watchdog(&self) -> grana_gpu::Watchdog {
        grana_gpu::Watchdog::of_worst_march(self.worst_march)
    }

    pub(super) fn worst_march(&self) -> Option<f32> {
        self.worst_march
    }

    pub(super) fn banded(&self) -> bool {
        self.bands.is_some()
    }

    pub(super) fn begin(&mut self) {
        self.marks = 0;
        self.band_marks = 0;
    }

    pub(super) fn band_timer(&self) -> Option<BandTimer<'_>> {
        self.bands.as_ref().map(BandTimer::new)
    }

    pub(super) fn note_bands(&mut self, bands: u32) {
        assert!(
            bands <= BAND_MARKS,
            "a march writes at most BAND_LIMIT band timestamps"
        );
        assert!(
            bands == 0 || self.bands.is_some(),
            "a march only reports bands when band timing is supported"
        );
        self.band_marks = bands;
    }

    pub(super) fn mark(&mut self, encoder: &mut CommandEncoder) {
        if !self.enabled() || self.marks >= Phase::MARKS {
            return;
        }
        let queries = self
            .phases
            .as_ref()
            .expect("profiling requires phase timestamp queries");
        encoder.write_timestamp(queries, self.marks);
        self.marks += 1;
    }

    pub(super) fn resolve(&mut self, device: &Device, queue: &Queue) {
        let phases = self.enabled() && self.marks >= Phase::MARKS;
        let bands = self.bands.is_some() && self.band_marks > 0;
        if !phases && !bands {
            return;
        }
        let Some(slot) = self.readback.reserve() else {
            return;
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.profile.resolve"),
        });
        if phases {
            let queries = self
                .phases
                .as_ref()
                .expect("profiling requires phase timestamp queries");
            encoder.resolve_query_set(queries, 0..Phase::MARKS, &self.resolve, 0);
        }
        if bands {
            let queries = self
                .bands
                .as_ref()
                .expect("band timestamps require a band query set");
            encoder.resolve_query_set(queries, 0..self.band_marks, &self.resolve, BAND_OFFSET);
        }
        self.slots[slot] = Slot {
            phases,
            bands: if bands { self.band_marks } else { 0 },
        };
        let copy = if phases {
            BYTES
        } else {
            (BAND_OFFSET + u64::from(self.band_marks) * 8)
                .next_multiple_of(4)
                .min(BYTES)
        };
        self.readback
            .stage(&mut encoder, slot, 0, &self.resolve, copy);
        let submitted = queue.submit([encoder.finish()]);
        self.readback.submitted(submitted);
        self.readback.register();
    }

    pub(super) fn poll(&mut self, device: &Device) -> Result<(), String> {
        if self.phases.is_none() && self.bands.is_none() {
            return Ok(());
        }
        let period = self.period;
        let slots = self.slots;
        let read = |slot: usize, bytes: &[u8]| -> Reading {
            let held = slots[slot];
            if held.phases {
                let marks = bytes
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|word| u64::from_le_bytes(*word))
                    .collect::<Vec<_>>();
                Reading::Profile(Profile::assemble(&marks, held.bands, period))
            } else {
                Reading::Band(worst_band_bytes(bytes, held.bands, period))
            }
        };
        let reading = self.readback.take_with(device, Poll::Now, read)?;
        if let Some(reading) = reading {
            match reading {
                Reading::Profile(profile) => {
                    self.worst_march = Some(profile.worst_march());
                    if self.enabled() {
                        self.latest = Some(profile);
                    }
                }
                Reading::Band(worst) => {
                    self.worst_march = Some(worst);
                }
            }
        }
        Ok(())
    }
}

fn worst_band_bytes(bytes: &[u8], count: u32, period: f32) -> f32 {
    if count < 2 {
        return 0.0;
    }
    let start = BAND_OFFSET as usize;
    let end = (start + count as usize * 8).min(bytes.len());
    let mut worst = 0.0f32;
    let mut previous = None;
    for chunk in bytes[start..end].as_chunks::<8>().0 {
        let now = u64::from_le_bytes(*chunk);
        if let Some(previous) = previous {
            let span = (now.saturating_sub(previous) as f64 * f64::from(period) / 1.0e6) as f32;
            worst = worst.max(span);
        }
        previous = Some(now);
    }
    worst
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

    pub(super) fn bands(&mut self) -> Option<BandTimer<'_>> {
        self.profiler
            .as_deref_mut()
            .and_then(|profiler| profiler.band_timer())
    }

    pub(super) fn note_bands(&mut self, bands: u32) {
        if let Some(profiler) = self.profiler.as_deref_mut() {
            profiler.note_bands(bands);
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
    use super::{Phase, Profile, capabilities, worst_band_bytes};
    use wgpu::Features;

    #[test]
    fn timestamp_capabilities_keep_band_and_phase_modes_separate() {
        assert_eq!(capabilities(Features::empty()), (false, false));
        assert_eq!(
            capabilities(Features::TIMESTAMP_QUERY | Features::TIMESTAMP_QUERY_INSIDE_PASSES),
            (false, true)
        );
        assert_eq!(
            capabilities(Features::TIMESTAMP_QUERY | Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
            (true, false)
        );
        assert_eq!(
            capabilities(
                Features::TIMESTAMP_QUERY
                    | Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
                    | Features::TIMESTAMP_QUERY_INSIDE_PASSES
            ),
            (true, true)
        );
    }

    #[test]
    fn band_only_readback_reports_the_worst_single_dispatch() {
        let mut bytes = vec![0u8; super::BYTES as usize];
        let marks = [100u64, 110, 145, 150];
        for (index, mark) in marks.iter().enumerate() {
            let at = super::BAND_OFFSET as usize + index * 8;
            bytes[at..at + 8].copy_from_slice(&mark.to_le_bytes());
        }
        assert_eq!(worst_band_bytes(&bytes, 4, 1.0e6), 35.0);
        assert_eq!(worst_band_bytes(&bytes, 2, 1.0e6), 10.0);
        assert_eq!(worst_band_bytes(&bytes, 0, 1.0e6), 0.0);
    }

    fn profiled(march: f32) -> Profile {
        let mut profile = Profile::default();
        profile.spans[Phase::March.index()] = march;
        profile.total = march;
        profile.worst_march = march;
        profile
    }

    #[test]
    fn assembly_reports_the_worst_band_not_the_whole_march() {
        use super::BAND_WORD;
        let mut marks = vec![0u64; BAND_WORD];
        marks[..10].copy_from_slice(&[0, 100, 200, 300, 390, 490, 590, 690, 790, 890]);
        marks.extend_from_slice(&[300, 310, 345, 360]);
        let profiled = Profile::assemble(&marks, 4, 1.0e6);
        assert_eq!(profiled.of(Phase::March), 90.0);
        assert_eq!(
            profiled.worst_march(),
            35.0,
            "the worst band is the longest single dispatch, not the whole march"
        );
        let plain = Profile::assemble(&marks, 0, 1.0e6);
        assert_eq!(plain.worst_march(), 90.0);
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
