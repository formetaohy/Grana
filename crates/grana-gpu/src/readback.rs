use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use wgpu::{
    Buffer, BufferAsyncError, BufferDescriptor, BufferUsages, CommandEncoder, Device, MapMode,
    PollType, SubmissionIndex, TexelCopyBufferInfo, TexelCopyBufferLayout, TexelCopyTextureInfo,
    Texture,
};

const COPY_ALIGNMENT: u64 = 4;

const SLICE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Watchdog {
    limit: Duration,
}

impl Default for Watchdog {
    fn default() -> Self {
        Self::of_worst_march(None)
    }
}

impl Watchdog {
    pub const FLOOR: Duration = Duration::from_secs(15);
    pub const CEILING: Duration = Duration::from_secs(120);
    pub const HEADROOM: u32 = 32;

    pub fn of_worst_march(millis: Option<f32>) -> Self {
        let limit = millis
            .filter(|value| value.is_finite() && *value > 0.0)
            .map_or(Self::CEILING, |value| {
                let limit =
                    Duration::from_secs_f64(f64::from(value) * f64::from(Self::HEADROOM) / 1000.0);
                limit.clamp(Self::FLOOR, Self::CEILING)
            });
        Self { limit }
    }

    pub fn limit(self) -> Duration {
        self.limit
    }

    fn slices(self) -> u64 {
        let limit = self.limit.as_nanos();
        let slice = SLICE.as_nanos();
        u64::try_from(limit.div_ceil(slice)).expect("a watchdog counts bounded slices")
    }
}

pub fn drain(device: &Device, submission: Option<SubmissionIndex>) -> Result<(), String> {
    drain_with(device, submission, Watchdog::default())
}

pub fn drain_with(
    device: &Device,
    submission: Option<SubmissionIndex>,
    watchdog: Watchdog,
) -> Result<(), String> {
    let mut stalled = 0u64;
    let limit = watchdog.limit();
    loop {
        if let Some(report) = crate::health() {
            return Err(report.detail);
        }
        let poll_type = match submission.clone() {
            Some(index) => PollType::Wait {
                submission_index: Some(index),
                timeout: Some(SLICE),
            },
            None => PollType::Wait {
                submission_index: None,
                timeout: Some(SLICE),
            },
        };
        match device.poll(poll_type) {
            Ok(_) => {
                return match crate::health() {
                    Some(report) => Err(report.detail),
                    None => Ok(()),
                };
            }
            Err(wgpu::PollError::Timeout) => {
                stalled += 1;
                if stalled >= watchdog.slices() {
                    return Err(format!(
                        "the graphics device made no progress for {:.1} seconds while waiting for a submission; the device or its driver is wedged",
                        limit.as_secs_f64(),
                    ));
                }
            }
            Err(error) => {
                return Err(format!(
                    "the graphics device failed while waiting for a submission: {error}"
                ));
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poll {
    Now,
    Await,
}

struct Slot {
    buffer: Buffer,
    mapping: Option<Receiver<Result<(), BufferAsyncError>>>,
    ready: bool,
    reserved: bool,
    submission: Option<SubmissionIndex>,
}

pub struct Readback {
    slots: Vec<Slot>,
    pending: VecDeque<usize>,
    staged: Vec<usize>,
}

impl Readback {
    pub fn bytes_of(size: u64, slots: usize) -> u64 {
        assert!(
            size > 0 && size.is_multiple_of(COPY_ALIGNMENT),
            "a readback slot is a whole number of aligned bytes"
        );
        assert!(slots > 0, "a readback ring holds at least one slot");
        size.saturating_mul(slots as u64)
    }

    pub fn validate(device: &Device, size: u64, slots: usize) -> Result<(), String> {
        assert!(
            size > 0 && size.is_multiple_of(COPY_ALIGNMENT),
            "a readback slot is a whole number of aligned bytes"
        );
        assert!(slots > 0, "a readback ring holds at least one slot");
        let limit = device.limits().max_buffer_size;
        if size > limit {
            return Err(format!(
                "a readback slot needs {:.1} MiB and the device limits one buffer to {:.1} MiB",
                size as f64 / (1u64 << 20) as f64,
                limit as f64 / (1u64 << 20) as f64
            ));
        }
        Ok(())
    }

    pub fn try_new(
        device: &Device,
        label: &'static str,
        size: u64,
        slots: usize,
    ) -> Result<Self, String> {
        Self::validate(device, size, slots)?;
        Ok(Self::allocate(device, label, size, slots))
    }

    pub fn new(device: &Device, label: &'static str, size: u64, slots: usize) -> Self {
        Self::validate(device, size, slots)
            .expect("a readback ring fits the device's buffer limit");
        Self::allocate(device, label, size, slots)
    }

    fn allocate(device: &Device, label: &'static str, size: u64, slots: usize) -> Self {
        let slots = (0..slots)
            .map(|_| Slot {
                buffer: device.create_buffer(&BufferDescriptor {
                    label: Some(label),
                    size,
                    usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                mapping: None,
                ready: false,
                reserved: false,
                submission: None,
            })
            .collect();
        Self {
            slots,
            pending: VecDeque::new(),
            staged: Vec::new(),
        }
    }

    pub fn pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn bytes(&self) -> u64 {
        self.slots
            .iter()
            .map(|slot| slot.buffer.size())
            .sum::<u64>()
    }

    fn track(&mut self, slot: usize) {
        assert!(
            self.slots[slot].reserved,
            "a readback stages a copy into a slot it reserved"
        );
        if !self.staged.contains(&slot) {
            self.staged.push(slot);
        }
    }

    pub fn reserve(&mut self) -> Option<usize> {
        let slot = self.slots.iter().position(|slot| !slot.reserved)?;
        self.slots[slot].reserved = true;
        Some(slot)
    }

    pub fn stage(
        &mut self,
        encoder: &mut CommandEncoder,
        slot: usize,
        offset: u64,
        source: &Buffer,
        size: u64,
    ) {
        self.track(slot);
        encoder.copy_buffer_to_buffer(source, 0, &self.slots[slot].buffer, offset, size);
    }

    pub fn stage_pixel(
        &mut self,
        encoder: &mut CommandEncoder,
        slot: usize,
        texture: &Texture,
        row: u64,
    ) {
        self.stage_level(encoder, slot, texture, 0, row);
    }

    pub(crate) fn stage_level(
        &mut self,
        encoder: &mut CommandEncoder,
        slot: usize,
        texture: &Texture,
        level: u32,
        row: u64,
    ) {
        assert!(
            row.is_multiple_of(COPY_ALIGNMENT) && row <= self.slots[slot].buffer.size(),
            "a pixel readback row fits its staging buffer"
        );
        self.track(slot);
        encoder.copy_texture_to_buffer(
            TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            TexelCopyBufferInfo {
                buffer: &self.slots[slot].buffer,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(u32::try_from(row).expect("a readback row fits u32")),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }

    pub fn stage_image(
        &mut self,
        encoder: &mut CommandEncoder,
        slot: usize,
        texture: &Texture,
        size: [u32; 2],
        stride: u64,
    ) {
        let reach = stride * u64::from(size[1]);
        assert!(
            stride.is_multiple_of(COPY_ALIGNMENT) && reach <= self.slots[slot].buffer.size(),
            "a staged image fits its readback slot"
        );
        self.track(slot);
        encoder.copy_texture_to_buffer(
            TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            TexelCopyBufferInfo {
                buffer: &self.slots[slot].buffer,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(u32::try_from(stride).expect("a staged row fits u32")),
                    rows_per_image: Some(size[1]),
                },
            },
            wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
        );
    }

    pub fn submitted(&mut self, index: SubmissionIndex) {
        for slot in self.staged.drain(..) {
            assert!(
                self.slots[slot].submission.is_none(),
                "a readback slot holds one copy per submission"
            );
            self.slots[slot].submission = Some(index.clone());
        }
    }

    pub fn register(&mut self) {
        for (slot, held) in self.slots.iter_mut().enumerate() {
            if held.reserved && held.mapping.is_none() {
                assert!(
                    held.submission.is_some(),
                    "a staged readback names the submission that carries its copy"
                );
                let (sender, receiver) = mpsc::sync_channel(1);
                held.buffer
                    .slice(..)
                    .map_async(MapMode::Read, move |result| {
                        let _ = sender.send(result);
                    });
                held.mapping = Some(receiver);
                self.pending.push_back(slot);
            }
        }
    }

    pub fn take_with<R>(
        &mut self,
        device: &Device,
        poll: Poll,
        read: impl FnOnce(usize, &[u8]) -> R,
    ) -> Result<Option<R>, String> {
        Ok(self.ready(device, poll)?.then(|| self.take_ready(read)))
    }

    pub fn ready(&mut self, device: &Device, poll: Poll) -> Result<bool, String> {
        let Some(&slot) = self.pending.front() else {
            return Ok(false);
        };
        if self.slots[slot].ready {
            return Ok(true);
        }
        match poll {
            Poll::Now => {
                if let Err(error) = device.poll(PollType::Poll) {
                    return Err(format!(
                        "the graphics device failed while reading back a frame: {error}"
                    ));
                }
                if let Some(report) = crate::health() {
                    return Err(report.detail);
                }
            }
            Poll::Await => drain(device, self.slots[slot].submission.clone())?,
        }
        let receiver = self.slots[slot]
            .mapping
            .as_ref()
            .expect("a pending readback slot is registered before it is taken");
        match receiver.try_recv() {
            Ok(Ok(())) => {
                if self.slots[slot]
                    .buffer
                    .slice(..)
                    .get_mapped_range()
                    .is_err()
                {
                    return Err(
                        "the graphics device dropped the mapped readback staging buffer"
                            .to_string(),
                    );
                }
                self.slots[slot].ready = true;
                Ok(true)
            }
            Ok(Err(error)) => Err(format!(
                "the graphics device dropped the readback staging buffer: {error}"
            )),
            Err(TryRecvError::Empty) => Ok(false),
            Err(TryRecvError::Disconnected) => {
                Err("the readback callback reported no result".to_string())
            }
        }
    }

    pub fn take_ready<R>(&mut self, read: impl FnOnce(usize, &[u8]) -> R) -> R {
        let slot = *self
            .pending
            .front()
            .expect("a ready readback slot is pending");
        assert!(
            self.slots[slot].ready,
            "a readback slot is taken once its mapping completed"
        );
        let slice = self.slots[slot].buffer.slice(..);
        let value = {
            let mapped = slice
                .get_mapped_range()
                .expect("the mapped readback staging buffer stays mapped");
            read(slot, &mapped)
        };
        self.slots[slot].buffer.unmap();
        self.slots[slot].mapping = None;
        self.slots[slot].ready = false;
        self.slots[slot].reserved = false;
        self.slots[slot].submission = None;
        self.pending.pop_front();
        value
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::Watchdog;

    #[test]
    fn a_watchdog_scales_with_the_worst_single_dispatch() {
        let unprofiled = Watchdog::of_worst_march(None);
        assert_eq!(unprofiled.limit(), Watchdog::CEILING);
        let quiet = Watchdog::of_worst_march(Some(40.0));
        assert_eq!(quiet.limit(), Watchdog::FLOOR);
        let long = Watchdog::of_worst_march(Some(500.0));
        assert_eq!(long.limit(), Duration::from_secs(16));
        assert_eq!(
            Watchdog::of_worst_march(Some(5000.0)).limit(),
            Watchdog::CEILING
        );
        assert_eq!(
            Watchdog::of_worst_march(Some(f32::NAN)).limit(),
            Watchdog::CEILING
        );
        assert!(long.slices() > quiet.slices());
    }
}
