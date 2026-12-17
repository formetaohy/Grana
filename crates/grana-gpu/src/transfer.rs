use std::sync::mpsc::{self, Receiver, Sender};

use rayon::prelude::*;
use wgpu::{
    Buffer, BufferDescriptor, BufferUsages, CommandEncoder, Device, Extent3d, Origin3d, Queue,
    SubmissionIndex, TexelCopyBufferInfo, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture,
    TextureAspect,
};

const ALIGNMENT: usize = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;

const GATHER_BYTES: usize = 128 << 10;

const SLAB_BYTES: usize = 4 << 20;

pub const INFLIGHT_STAGING_BYTES: u64 = 32 << 20;

fn run_columns(bound: usize, side: u32, texel: u32) -> usize {
    let rows = (side as usize) * (side as usize);
    let stride = (side * texel) as usize;
    let bound = (bound / rows / ALIGNMENT) * ALIGNMENT;
    (bound / stride).max(1)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub copies: u64,
    pub textures: u64,
    pub columns: u64,
    pub bricks: u64,
    pub chunks: u64,
    pub staged: u64,
    pub payload: u64,
}

impl std::ops::AddAssign for Counters {
    fn add_assign(&mut self, other: Self) {
        self.copies += other.copies;
        self.textures += other.textures;
        self.columns += other.columns;
        self.bricks += other.bricks;
        self.chunks += other.chunks;
        self.staged += other.staged;
        self.payload += other.payload;
    }
}

struct Slab {
    buffer: Buffer,
    cursor: usize,
}

struct BrickCopy {
    buffer: Buffer,
    offset: u64,
    row_bytes: u32,
    side: u32,
    texture: Texture,
    origin: [u32; 3],
    columns: u32,
}

impl Slab {
    fn create(device: &Device, bytes: usize) -> Self {
        Self {
            buffer: device.create_buffer(&BufferDescriptor {
                label: Some("grana.transfer.slab"),
                size: bytes as u64,
                usage: BufferUsages::MAP_WRITE | BufferUsages::COPY_SRC,
                mapped_at_creation: true,
            }),
            cursor: 0,
        }
    }
}

type Drain = fn(&Device, Option<SubmissionIndex>) -> Result<(), String>;

pub struct Transfer {
    device: Device,
    slab_bytes: usize,
    slabs: Vec<Slab>,
    pending: Vec<BrickCopy>,
    sender: Sender<u64>,
    receiver: Receiver<u64>,
    outstanding: u64,
    epoch_slabs: u64,
    counters: Counters,
    gather_seconds: f64,
    drain: Drain,
    failure: Option<String>,
}

impl Transfer {
    pub fn new(device: &Device) -> Self {
        let limit = usize::try_from(device.limits().max_buffer_size)
            .unwrap_or(usize::MAX)
            .max(ALIGNMENT);
        let slab_bytes = SLAB_BYTES.min(limit / ALIGNMENT * ALIGNMENT).max(ALIGNMENT);
        let (sender, receiver) = mpsc::channel();
        Self {
            device: device.clone(),
            slab_bytes,
            slabs: Vec::new(),
            pending: Vec::new(),
            sender,
            receiver,
            outstanding: 0,
            epoch_slabs: 0,
            counters: Counters::default(),
            gather_seconds: 0.0,
            drain: crate::drain,
            failure: None,
        }
    }

    pub fn slab_bytes(&self) -> usize {
        self.slab_bytes
    }

    pub fn inflight_limit(&self) -> u64 {
        INFLIGHT_STAGING_BYTES
    }

    fn collect(&mut self) {
        while let Ok(bytes) = self.receiver.try_recv() {
            self.outstanding = self.outstanding.saturating_sub(bytes);
        }
    }

    pub fn staging_room(&mut self) -> u64 {
        self.collect();
        INFLIGHT_STAGING_BYTES.saturating_sub(self.outstanding)
    }

    fn throttle(&mut self) -> Result<(), String> {
        self.collect();
        while self.outstanding >= INFLIGHT_STAGING_BYTES {
            (self.drain)(&self.device, None)?;
            self.collect();
        }
        Ok(())
    }

    fn abort(&mut self, detail: String) {
        if self.failure.is_none() {
            self.failure = Some(detail);
        }
        self.pending.clear();
        self.epoch_slabs = 0;
        self.counters = Counters::default();
        self.gather_seconds = 0.0;
    }

    fn write(&mut self, length: usize) -> Option<(Buffer, u64)> {
        assert!(
            length <= self.slab_bytes,
            "a staged segment fits one slab: {length} bytes"
        );
        if self.failure.is_some() {
            return None;
        }
        let aligned = length.next_multiple_of(ALIGNMENT);
        if let Some(slab) = self.slabs.last_mut()
            && slab.cursor + aligned <= self.slab_bytes
        {
            let offset = slab.cursor as u64;
            slab.cursor += aligned;
            return Some((slab.buffer.clone(), offset));
        }
        if let Err(detail) = self.throttle() {
            self.abort(detail);
            return None;
        }
        let mut slab = Slab::create(&self.device, self.slab_bytes);
        slab.cursor = aligned;
        self.slabs.push(slab);
        self.epoch_slabs += 1;
        let slab = self.slabs.last().expect("a pushed slab exists");
        Some((slab.buffer.clone(), 0))
    }

    pub fn buffer(
        &mut self,
        encoder: &mut CommandEncoder,
        target: &Buffer,
        target_offset: u64,
        bytes: &[u8],
    ) {
        assert!(
            !bytes.is_empty(),
            "a transferred buffer run holds at least one byte"
        );
        assert!(
            target_offset.is_multiple_of(4) && bytes.len().is_multiple_of(4),
            "a transferred buffer run keeps the copy alignment"
        );
        if self.failure.is_some() {
            return;
        }
        let mut start = 0usize;
        let mut copies = 0u64;
        while start < bytes.len() {
            let segment = (bytes.len() - start).min(self.slab_bytes);
            let Some((buffer, offset)) = self.write(segment) else {
                return;
            };
            {
                let mut view = buffer
                    .slice(offset..offset + segment as u64)
                    .get_mapped_range_mut()
                    .expect("a staged slab stays mapped");
                view.copy_from_slice(&bytes[start..start + segment]);
            }
            encoder.copy_buffer_to_buffer(
                &buffer,
                offset,
                target,
                target_offset + start as u64,
                segment as u64,
            );
            copies += 1;
            start += segment;
        }
        self.counters.copies += copies;
        self.counters.chunks += 1;
        self.counters.payload += bytes.len() as u64;
        self.counters.staged += bytes.len() as u64;
    }

    pub fn texture(
        &mut self,
        encoder: &mut CommandEncoder,
        texture: &Texture,
        origin: [u32; 3],
        extent: [u32; 3],
        texel: u32,
        bytes: &[u8],
    ) {
        assert!(
            extent.iter().all(|side| *side > 0),
            "a transferred texture region covers a positive volume"
        );
        let stride = texel as usize;
        let row = stride * extent[0] as usize;
        let rows = extent[1] as usize * extent[2] as usize;
        assert_eq!(
            bytes.len(),
            row * rows,
            "a transferred texture region covers every texel of its rows"
        );
        if self.failure.is_some() {
            return;
        }
        let row_bytes = row.next_multiple_of(ALIGNMENT);
        let height = extent[1] as usize;
        let mut copies = 0u64;
        for z in 0..extent[2] as usize {
            let mut y = 0usize;
            while y < height {
                let lines = (self.slab_bytes / row_bytes).max(1).min(height - y);
                let length = row_bytes * lines;
                let source = (z * height + y) * row;
                let Some((buffer, offset)) = self.write(length) else {
                    return;
                };
                {
                    let mut view = buffer
                        .slice(offset..offset + length as u64)
                        .get_mapped_range_mut()
                        .expect("a staged slab stays mapped");
                    if row_bytes == row {
                        view.slice(..lines * row)
                            .copy_from_slice(&bytes[source..source + lines * row]);
                    } else {
                        let task = row_bytes * (GATHER_BYTES / row_bytes).max(1);
                        let bands = split(view.slice(..length), task);
                        bands
                            .into_par_iter()
                            .enumerate()
                            .for_each(|(index, mut band)| {
                                let band = &mut band.0;
                                let base = index * (task / row_bytes);
                                let band_lines = band.len() / row_bytes;
                                for line in base..base + band_lines {
                                    if line >= lines {
                                        break;
                                    }
                                    let at = line - base;
                                    band.slice(at * row_bytes..at * row_bytes + row)
                                        .copy_from_slice(
                                            &bytes[source + line * row..source + (line + 1) * row],
                                        );
                                }
                            });
                    }
                }
                encoder.copy_buffer_to_texture(
                    TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: TexelCopyBufferLayout {
                            offset,
                            bytes_per_row: Some(
                                u32::try_from(row_bytes).expect("a texture row fits u32"),
                            ),
                            rows_per_image: Some(
                                u32::try_from(lines).expect("texture rows fit u32"),
                            ),
                        },
                    },
                    TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: Origin3d {
                            x: origin[0],
                            y: origin[1] + y as u32,
                            z: origin[2] + z as u32,
                        },
                        aspect: TextureAspect::All,
                    },
                    Extent3d {
                        width: extent[0],
                        height: lines as u32,
                        depth_or_array_layers: 1,
                    },
                );
                copies += 1;
                y += lines;
            }
        }
        self.counters.copies += copies;
        self.counters.chunks += 1;
        self.counters.textures += 1;
        self.counters.payload += bytes.len() as u64;
        let staged = (row_bytes * rows) as u64;
        self.counters.staged += staged;
    }

    pub fn bricks(
        &mut self,
        texture: &Texture,
        origin: [u32; 3],
        side: u32,
        texel: u32,
        columns: &[&[u8]],
    ) {
        assert!(
            !columns.is_empty(),
            "a transferred brick batch holds at least one brick"
        );
        let stride = (side * texel) as usize;
        let extent = usize::try_from(side).expect("a brick side fits this platform's addresses");
        for column in columns {
            assert_eq!(
                column.len(),
                stride * extent * extent,
                "a transferred brick covers every texel of its rows"
            );
        }
        if self.failure.is_some() {
            return;
        }
        self.counters.columns += columns.len() as u64;
        self.counters.bricks += columns.len() as u64;
        self.counters.textures += 1;
        let rows = extent * extent;
        let timer = std::time::Instant::now();
        let mut start = 0usize;
        while start < columns.len() {
            let room = match self.slabs.last() {
                Some(slab) => self.slab_bytes - slab.cursor,
                None => self.slab_bytes,
            };
            let width = run_columns(room, side, texel);
            let count = width.min(columns.len() - start);
            let run = &columns[start..start + count];
            let row_bytes = (stride * count).next_multiple_of(ALIGNMENT);
            let length = row_bytes * rows;
            let Some((buffer, offset)) = self.write(length) else {
                return;
            };
            {
                let mut view = buffer
                    .slice(offset..offset + length as u64)
                    .get_mapped_range_mut()
                    .expect("a staged slab stays mapped");
                for (column, source) in run.iter().enumerate() {
                    for line in 0..rows {
                        let at = line * row_bytes + column * stride;
                        view.slice(at..at + stride)
                            .copy_from_slice(&source[line * stride..(line + 1) * stride]);
                    }
                }
            }
            self.counters.payload += (stride * count * rows) as u64;
            self.counters.staged += length as u64;
            self.counters.copies += 1;
            self.counters.chunks += 1;
            self.pending.push(BrickCopy {
                buffer,
                offset,
                row_bytes: u32::try_from(row_bytes).expect("a brick row fits u32"),
                side,
                texture: texture.clone(),
                origin: [origin[0] + (start as u32) * side, origin[1], origin[2]],
                columns: u32::try_from(count).expect("a brick run fits u32 columns"),
            });
            start += count;
        }
        self.gather_seconds += timer.elapsed().as_secs_f64();
    }

    pub fn encode(&mut self, encoder: &mut CommandEncoder) {
        for copy in self.pending.drain(..) {
            encoder.copy_buffer_to_texture(
                TexelCopyBufferInfo {
                    buffer: &copy.buffer,
                    layout: TexelCopyBufferLayout {
                        offset: copy.offset,
                        bytes_per_row: Some(copy.row_bytes),
                        rows_per_image: Some(copy.side),
                    },
                },
                TexelCopyTextureInfo {
                    texture: &copy.texture,
                    mip_level: 0,
                    origin: Origin3d {
                        x: copy.origin[0],
                        y: copy.origin[1],
                        z: copy.origin[2],
                    },
                    aspect: TextureAspect::All,
                },
                Extent3d {
                    width: copy.side * copy.columns,
                    height: copy.side,
                    depth_or_array_layers: copy.side,
                },
            );
        }
    }

    pub fn finish(&mut self) -> Counters {
        if std::env::var_os("GRANA_TRACE").is_some()
            && (self.counters.staged > 0 || self.gather_seconds > 0.0)
        {
            eprintln!(
                "upload staged={:.1}MiB payload={:.1}MiB gather={:.1}ms copies={} chunks={}",
                self.counters.staged as f64 / (1u64 << 20) as f64,
                self.counters.payload as f64 / (1u64 << 20) as f64,
                self.gather_seconds * 1.0e3,
                self.counters.copies,
                self.counters.chunks,
            );
        }
        let counters = self.counters;
        self.counters = Counters::default();
        self.gather_seconds = 0.0;
        counters
    }

    pub fn submit(
        &mut self,
        encoder: CommandEncoder,
        queue: &Queue,
    ) -> Result<(Counters, SubmissionIndex), String> {
        if let Some(detail) = self.failure.take() {
            self.discard();
            return Err(detail);
        }
        assert!(
            self.pending.is_empty(),
            "every staged brick copy is encoded before the frame submits"
        );
        let counters = self.finish();
        for slab in self.slabs.drain(..) {
            slab.buffer.unmap();
        }
        let encoders = vec![encoder.finish()];
        let staged = self.epoch_slabs * self.slab_bytes as u64;
        self.epoch_slabs = 0;
        let submission = queue.submit(encoders);
        if staged > 0 {
            self.collect();
            self.outstanding = self.outstanding.saturating_add(staged);
            let sender = self.sender.clone();
            queue.on_submitted_work_done(move || {
                let _ = sender.send(staged);
            });
        }
        Ok((counters, submission))
    }

    pub fn discard(&mut self) {
        for slab in self.slabs.drain(..) {
            slab.buffer.unmap();
        }
        self.pending.clear();
        self.epoch_slabs = 0;
        self.counters = Counters::default();
        self.gather_seconds = 0.0;
        self.failure = None;
    }

    pub fn pending(&self) -> Counters {
        self.counters
    }
}

struct SendWrite<'a>(wgpu::WriteOnly<'a, [u8]>);

unsafe impl Send for SendWrite<'_> {}

fn split<'a>(mut rest: wgpu::WriteOnly<'a, [u8]>, task: usize) -> Vec<SendWrite<'a>> {
    let mut bands = Vec::new();
    while !rest.is_empty() {
        let len = rest.len();
        let Some(front) = rest.split_off(..task.min(len)) else {
            break;
        };
        bands.push(SendWrite(front));
    }
    bands
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_throttled_drain_failure_propagates_instead_of_panicking() {
        let Ok(headless) = crate::Headless::shared() else {
            return;
        };
        let device = headless.device.clone();
        let queue = headless.queue.clone();
        let mut transfer = Transfer::new(&device);
        let target = device.create_buffer(&BufferDescriptor {
            label: Some("grana.transfer.test.throttle"),
            size: 9 * transfer.slab_bytes() as u64,
            usage: BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let data = vec![0u8; 9 * transfer.slab_bytes()];
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.transfer.test.throttle.first"),
        });
        transfer.buffer(&mut encoder, &target, 0, &data);
        transfer
            .submit(encoder, &queue)
            .expect("the first staging epoch submits");
        transfer.drain = |_, _| Err("the injected staging drain failure".to_string());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.transfer.test.throttle.second"),
        });
        transfer.buffer(&mut encoder, &target, 0, &[0u8; 4]);
        let error = transfer
            .submit(encoder, &queue)
            .expect_err("the throttled drain failure propagates to the submit");
        assert!(
            error.contains("the injected staging drain failure"),
            "the submit reports the drain failure: {error}"
        );
        assert_eq!(transfer.pending(), Counters::default());
        assert!(transfer.failure.is_none());
    }
}
