use rayon::prelude::*;
use wgpu::{
    Buffer, Extent3d, Queue, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture, TextureAspect,
};

const ALIGNMENT: usize = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;

const GATHER_BYTES: usize = 128 << 10;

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

enum Copy {
    Texture {
        texture: Texture,
        origin: [u32; 3],
        extent: [u32; 3],
        rows: u32,
        row_bytes: u32,
        offset: u64,
        length: u64,
    },
    Buffer {
        target: Buffer,
        target_offset: u64,
        offset: u64,
        size: u64,
    },
}

pub struct Upload {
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
    gather_seconds: f64,
}

impl Default for Upload {
    fn default() -> Self {
        Self::new()
    }
}

impl Upload {
    pub fn new() -> Self {
        Self {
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
            gather_seconds: 0.0,
        }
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
        let payload = stride * columns.len();
        let row_bytes = payload.next_multiple_of(ALIGNMENT);
        let length = row_bytes * rows;
        let offset = self.reserve(length);
        self.payload += (payload * rows) as u64;
        self.commanded += 1;
        let task = row_bytes * (GATHER_BYTES / row_bytes).max(1);
        let timer = std::time::Instant::now();
        self.bytes[offset..offset + length]
            .par_chunks_mut(task)
            .enumerate()
            .for_each(|(index, band)| {
                let base = index * (task / row_bytes);
                for (position, held_row) in band.chunks_mut(row_bytes).enumerate() {
                    let line = base + position;
                    for (column, source) in columns.iter().enumerate() {
                        held_row[column * stride..(column + 1) * stride]
                            .copy_from_slice(&source[line * stride..(line + 1) * stride]);
                    }
                }
            });
        self.gather_seconds += timer.elapsed().as_secs_f64();
        self.copies.push(Copy::Texture {
            texture: texture.clone(),
            origin,
            extent: [
                side * u32::try_from(columns.len()).expect("a brick run fits u32 columns"),
                side,
                side,
            ],
            rows: side,
            row_bytes: u32::try_from(row_bytes).expect("a brick row fits u32"),
            offset: offset as u64,
            length: length as u64,
        });
    }

    pub fn buffer(&mut self, target: &Buffer, target_offset: u64, bytes: &[u8]) {
        assert!(
            target_offset.is_multiple_of(4) && bytes.len().is_multiple_of(4),
            "an uploaded buffer run keeps the copy alignment"
        );
        if bytes.is_empty() {
            return;
        }
        let offset = self.reserve(bytes.len());
        self.bytes[offset..offset + bytes.len()].copy_from_slice(bytes);
        self.payload += bytes.len() as u64;
        self.commanded += 1;
        self.copies.push(Copy::Buffer {
            target: target.clone(),
            target_offset,
            offset: offset as u64,
            size: bytes.len() as u64,
        });
    }

    pub fn texture(
        &mut self,
        texture: &Texture,
        origin: [u32; 3],
        extent: [u32; 3],
        texel: u32,
        bytes: &[u8],
    ) {
        assert!(
            extent.iter().all(|side| *side > 0),
            "an uploaded texture region covers a positive volume"
        );
        let stride = texel as usize;
        let row = stride * extent[0] as usize;
        let rows = extent[1] as usize * extent[2] as usize;
        assert_eq!(
            bytes.len(),
            row * rows,
            "an uploaded texture region covers every texel of its rows"
        );
        let row_bytes = row.next_multiple_of(ALIGNMENT);
        let length = row_bytes * rows;
        let offset = self.reserve(length);
        self.payload += bytes.len() as u64;
        self.textures += 1;
        self.commanded += 1;
        if row_bytes == row {
            self.bytes[offset..offset + bytes.len()].copy_from_slice(bytes);
        } else {
            let task = row_bytes * (GATHER_BYTES / row_bytes).max(1);
            self.bytes[offset..offset + length]
                .par_chunks_mut(task)
                .enumerate()
                .for_each(|(index, band)| {
                    let base = index * (task / row_bytes);
                    for (position, held_row) in band.chunks_mut(row_bytes).enumerate() {
                        let line = base + position;
                        if line >= rows {
                            break;
                        }
                        held_row[..row].copy_from_slice(&bytes[line * row..(line + 1) * row]);
                    }
                });
        }
        self.copies.push(Copy::Texture {
            texture: texture.clone(),
            origin,
            extent,
            rows: extent[1],
            row_bytes: u32::try_from(row_bytes).expect("a texture row fits u32"),
            offset: offset as u64,
            length: length as u64,
        });
    }

    pub fn pending(&self) -> Counters {
        self.counters()
    }

    fn counters(&self) -> Counters {
        Counters {
            copies: self.commanded,
            textures: self.textures,
            columns: self.columns,
            bricks: self.bricks,
            chunks: self.chunks,
            staged: self.staged,
            payload: self.payload,
        }
    }

    pub fn flush(&mut self, queue: &Queue) -> Counters {
        let flush_started = std::time::Instant::now();
        for copy in &self.copies {
            match copy {
                Copy::Texture {
                    texture,
                    origin,
                    extent,
                    rows,
                    row_bytes,
                    offset,
                    length,
                } => {
                    let start = *offset as usize;
                    queue.write_texture(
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
                        &self.bytes[start..start + *length as usize],
                        TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(*row_bytes),
                            rows_per_image: Some(*rows),
                        },
                        Extent3d {
                            width: extent[0],
                            height: extent[1],
                            depth_or_array_layers: extent[2],
                        },
                    );
                    self.staged += *length;
                    self.chunks += 1;
                }
                Copy::Buffer {
                    target,
                    target_offset,
                    offset,
                    size,
                } => {
                    let start = *offset as usize;
                    queue.write_buffer(
                        target,
                        *target_offset,
                        &self.bytes[start..start + *size as usize],
                    );
                    self.staged += *size;
                    self.chunks += 1;
                }
            }
        }
        if std::env::var_os("GRANA_TRACE").is_some() {
            eprintln!(
                "flush total={:.1}ms gather={:.1}ms bytes={:.1}MiB payload={:.1}MiB copies={}",
                flush_started.elapsed().as_secs_f64() * 1.0e3,
                self.gather_seconds * 1.0e3,
                self.staged as f64 / (1u64 << 20) as f64,
                self.payload as f64 / (1u64 << 20) as f64,
                self.commanded
            );
        }
        self.gather_seconds = 0.0;
        let counters = self.counters();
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
        self.filled = 0;
        self.commanded = 0;
        self.textures = 0;
        self.columns = 0;
        self.bricks = 0;
        self.chunks = 0;
        self.staged = 0;
        self.payload = 0;
        self.gather_seconds = 0.0;
    }

    fn reserve(&mut self, len: usize) -> usize {
        let offset = self.filled;
        let end = offset + len;
        if self.bytes.len() < end {
            self.bytes.resize(end, 0);
        }
        self.filled = end;
        offset
    }
}
