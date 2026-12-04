use rayon::prelude::*;
use wgpu::{
    Buffer, BufferDescriptor, BufferUsages, CommandEncoder, CommandEncoderDescriptor, Device,
    Extent3d, Queue, TexelCopyBufferInfo, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture,
    TextureAspect,
};

const ALIGNMENT: usize = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;

pub(crate) const PART_BYTES: u64 = 16 << 20;

const WIDE_PARTS: u64 = 4;

const WIDE_BUDGET: u64 = 2 << 30;

const GATHER_BYTES: usize = 128 << 10;

pub(crate) fn staging(budget: u64) -> u64 {
    match budget >= WIDE_BUDGET {
        true => PART_BYTES * WIDE_PARTS,
        false => PART_BYTES,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counters {
    pub(crate) copies: u64,
    pub(crate) textures: u64,
    pub(crate) columns: u64,
    pub(crate) bricks: u64,
    pub(crate) chunks: u64,
    pub(crate) staged: u64,
    pub(crate) payload: u64,
}

enum Copy {
    Texture {
        texture: Texture,
        origin: [u32; 3],
        extent: [u32; 3],
        rows: u32,
        row_bytes: u32,
        offset: u64,
    },
    Buffer {
        target: Buffer,
        target_offset: u64,
        offset: u64,
        size: u64,
    },
}

impl Copy {
    fn offset(&self) -> u64 {
        match self {
            Self::Texture { offset, .. } | Self::Buffer { offset, .. } => *offset,
        }
    }
}

pub(crate) struct Upload {
    buffer: Buffer,
    window: u64,
    bytes: Vec<u8>,
    filled: usize,
    copies: Vec<Copy>,
    commanded: u64,
    textures: u64,
    columns: u64,
    bricks: u64,
    chunks: u64,
    staged: u64,
    payload: u64,
}

impl Upload {
    pub fn new(device: &Device, window: u64) -> Self {
        assert!(window > 0, "an upload staging window holds a positive run");
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.upload.staging"),
            size: window,
            usage: BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            window,
            bytes: Vec::new(),
            filled: 0,
            copies: Vec::new(),
            commanded: 0,
            textures: 0,
            columns: 0,
            bricks: 0,
            chunks: 0,
            staged: 0,
            payload: 0,
        }
    }

    pub fn bytes(&self) -> u64 {
        self.window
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
            "an uploaded brick batch holds at least one brick"
        );
        let stride = (side * texel) as usize;
        let extent = usize::try_from(side).expect("a brick side fits this platform's addresses");
        for column in columns {
            assert_eq!(
                column.len(),
                stride * extent * extent,
                "an uploaded brick covers every texel of its rows"
            );
        }
        self.columns += columns.len() as u64;
        self.bricks += columns.len() as u64;
        self.textures += 1;
        let rows = extent * extent;
        let width = width(stride, rows, self.window as usize).min(columns.len());
        let mut first = 0;
        while first < columns.len() {
            let (offset, room) = self.room(ALIGNMENT);
            let Some(fit) = columns_in(room, stride, rows) else {
                self.skip(ALIGNMENT);
                continue;
            };
            let last = (first + width.min(fit)).min(columns.len());
            let held = &columns[first..last];
            let payload = stride * held.len();
            let row_bytes = payload.next_multiple_of(ALIGNMENT);
            let length = row_bytes * rows;
            let offset = self.reserve_at(offset, length);
            self.payload += (payload * rows) as u64;
            self.commanded += 1;
            let task = row_bytes * (GATHER_BYTES / row_bytes).max(1);
            self.bytes[offset..offset + length]
                .par_chunks_mut(task)
                .enumerate()
                .for_each(|(index, band)| {
                    let base = index * (task / row_bytes);
                    for (position, held_row) in band.chunks_mut(row_bytes).enumerate() {
                        let line = base + position;
                        for (column, source) in held.iter().enumerate() {
                            held_row[column * stride..(column + 1) * stride]
                                .copy_from_slice(&source[line * stride..(line + 1) * stride]);
                        }
                    }
                });
            self.copies.push(Copy::Texture {
                texture: texture.clone(),
                origin: [
                    origin[0]
                        + u32::try_from(first).expect("a brick batch fits u32 columns") * side,
                    origin[1],
                    origin[2],
                ],
                extent: [
                    side * u32::try_from(held.len()).expect("a brick run fits u32 columns"),
                    side,
                    side,
                ],
                rows: side,
                row_bytes: u32::try_from(row_bytes).expect("a brick row fits u32"),
                offset: offset as u64,
            });
            first = last;
        }
    }

    pub fn buffer(&mut self, target: &Buffer, target_offset: u64, bytes: &[u8]) {
        assert!(
            target_offset.is_multiple_of(4) && bytes.len().is_multiple_of(4),
            "an uploaded buffer run keeps the copy alignment"
        );
        if bytes.is_empty() {
            return;
        }
        let offset = self.reserve(bytes, 4) as u64;
        self.payload += bytes.len() as u64;
        self.commanded += 1;
        self.copies.push(Copy::Buffer {
            target: target.clone(),
            target_offset,
            offset,
            size: bytes.len() as u64,
        });
    }

    pub fn flush(&mut self, device: &Device, queue: &Queue) -> Counters {
        let chunk = self.window as usize;
        let mut first = 0;
        while first < self.copies.len() {
            let start = self.copies[first].offset() as usize / chunk * chunk;
            let mut last = first + 1;
            while last < self.copies.len()
                && (self.copies[last].offset() as usize) / chunk * chunk == start
            {
                last += 1;
            }
            let reach = self.filled.min(start + chunk).saturating_sub(start);
            if reach > 0 {
                queue.write_buffer(&self.buffer, 0, &self.bytes[start..start + reach]);
                self.staged += reach as u64;
                self.chunks += 1;
                let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
                    label: Some("grana.upload"),
                });
                for copy in &self.copies[first..last] {
                    stage(&mut encoder, &self.buffer, copy, start as u64);
                }
                queue.submit([encoder.finish()]);
            }
            first = last;
        }
        let counters = Counters {
            copies: self.commanded,
            textures: self.textures,
            columns: self.columns,
            bricks: self.bricks,
            chunks: self.chunks,
            staged: self.staged,
            payload: self.payload,
        };
        self.copies.clear();
        self.filled = 0;
        self.commanded = 0;
        self.textures = 0;
        self.columns = 0;
        self.bricks = 0;
        self.chunks = 0;
        self.staged = 0;
        self.payload = 0;
        counters
    }

    pub fn discard(&mut self) {
        self.copies.clear();
        self.bytes.clear();
        self.filled = 0;
        self.commanded = 0;
        self.textures = 0;
        self.columns = 0;
        self.bricks = 0;
        self.chunks = 0;
        self.staged = 0;
        self.payload = 0;
    }

    fn reserve(&mut self, bytes: &[u8], alignment: usize) -> usize {
        let offset = self.reserve_blank(bytes.len(), alignment);
        self.bytes[offset..offset + bytes.len()].copy_from_slice(bytes);
        offset
    }

    fn reserve_blank(&mut self, len: usize, alignment: usize) -> usize {
        let (offset, room) = self.room(alignment);
        let range = match room >= len {
            true => offset,
            false => {
                self.skip(alignment);
                self.room(alignment).0
            }
        };
        self.reserve_at(range, len)
    }

    fn reserve_at(&mut self, offset: usize, len: usize) -> usize {
        let end = offset + len;
        assert!(
            end <= (offset / self.window as usize + 1) * self.window as usize,
            "an uploaded run fits one staging window"
        );
        if self.bytes.len() < end {
            self.bytes.resize(end, 0);
        }
        self.filled = end;
        offset
    }

    fn room(&self, alignment: usize) -> (usize, usize) {
        let chunk = self.window as usize;
        let offset = self.filled.next_multiple_of(alignment);
        let end = (offset / chunk + 1) * chunk;
        (offset, end - offset)
    }

    fn skip(&mut self, alignment: usize) {
        let chunk = self.window as usize;
        self.filled = self
            .filled
            .next_multiple_of(alignment)
            .next_multiple_of(chunk);
    }
}

fn columns_in(room: usize, stride: usize, rows: usize) -> Option<usize> {
    let max = room / rows / stride;
    (1..=max)
        .rev()
        .find(|count| (stride * count).next_multiple_of(ALIGNMENT) * rows <= room)
}

fn width(stride: usize, rows: usize, window: usize) -> usize {
    let mut best = 1;
    let mut packed = 0.0;
    for candidate in 1.. {
        let payload = stride * candidate;
        let row = payload.next_multiple_of(ALIGNMENT);
        if row * rows > window {
            break;
        }
        let density = payload as f64 / row as f64;
        if density >= packed {
            packed = density;
            best = candidate;
        }
    }
    best
}

fn stage(encoder: &mut CommandEncoder, buffer: &Buffer, copy: &Copy, start: u64) {
    match copy {
        Copy::Texture {
            texture,
            origin,
            extent,
            rows,
            row_bytes,
            offset,
        } => encoder.copy_buffer_to_texture(
            TexelCopyBufferInfo {
                buffer,
                layout: TexelCopyBufferLayout {
                    offset: offset - start,
                    bytes_per_row: Some(*row_bytes),
                    rows_per_image: Some(*rows),
                },
            },
            TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: origin[0],
                    y: origin[1],
                    z: origin[2],
                },
                aspect: TextureAspect::All,
            },
            Extent3d {
                width: extent[0],
                height: extent[1],
                depth_or_array_layers: extent[2],
            },
        ),
        Copy::Buffer {
            target,
            target_offset,
            offset,
            size,
        } => encoder.copy_buffer_to_buffer(buffer, offset - start, target, *target_offset, *size),
    }
}
