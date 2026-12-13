use rayon::prelude::*;
use wgpu::util::StagingBelt;
use wgpu::{
    Buffer, CommandEncoder, Device, Extent3d, Origin3d, TexelCopyBufferInfo, TexelCopyBufferLayout,
    TexelCopyTextureInfo, Texture, TextureAspect,
};

const ALIGNMENT: usize = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;

const GATHER_BYTES: usize = 128 << 10;

const CHUNK_BYTES: u64 = 4 << 20;

pub const WRITE_BYTES: usize = 8 << 20;

pub const FRAME_STAGING_BYTES: u64 = 8 << 20;

pub fn brick_run_columns(side: u32, texel: u32) -> usize {
    assert!(
        side > 0 && texel > 0,
        "a brick run has a positive side and texel"
    );
    let rows = (side as usize) * (side as usize);
    let stride = (side * texel) as usize;
    let bound = (WRITE_BYTES / rows / ALIGNMENT) * ALIGNMENT;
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

struct Copy {
    texture: Texture,
    origin: [u32; 3],
    extent: [u32; 3],
    rows: u32,
    row_bytes: u32,
    buffer: Buffer,
    offset: u64,
}

pub struct Transfer {
    belt: StagingBelt,
    copies: Vec<Copy>,
    counters: Counters,
    gather_seconds: f64,
}

impl Transfer {
    pub fn new(device: &Device) -> Self {
        Self {
            belt: StagingBelt::new(device.clone(), CHUNK_BYTES),
            copies: Vec::new(),
            counters: Counters::default(),
            gather_seconds: 0.0,
        }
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
        self.belt
            .write_buffer(
                encoder,
                target,
                target_offset,
                wgpu::BufferSize::new(bytes.len() as u64)
                    .expect("a transferred buffer run is nonempty"),
            )
            .copy_from_slice(bytes);
        self.counters.copies += 1;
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
        let row_bytes = row.next_multiple_of(ALIGNMENT);
        let length = row_bytes * rows;
        let slice = self.belt.allocate(
            wgpu::BufferSize::new(length as u64).expect("a texture region is nonempty"),
            wgpu::BufferSize::new(ALIGNMENT as u64).expect("the copy alignment is nonzero"),
        );
        let buffer = slice.buffer().clone();
        let offset = slice.offset();
        {
            let mut view = slice
                .get_mapped_range_mut()
                .expect("an allocated belt slice stays mapped");
            if row_bytes == row {
                view.slice(..length).copy_from_slice(bytes);
            } else {
                let task = row_bytes * (GATHER_BYTES / row_bytes).max(1);
                let bands = split(view.slice(..length), task);
                bands
                    .into_par_iter()
                    .enumerate()
                    .for_each(|(index, mut band)| {
                        let band = &mut band.0;
                        let base = index * (task / row_bytes);
                        let lines = band.len() / row_bytes;
                        for line in base..base + lines {
                            let at = line - base;
                            band.slice(at * row_bytes..at * row_bytes + row)
                                .copy_from_slice(&bytes[line * row..(line + 1) * row]);
                        }
                    });
            }
        }
        encoder.copy_buffer_to_texture(
            TexelCopyBufferInfo {
                buffer: &buffer,
                layout: TexelCopyBufferLayout {
                    offset,
                    bytes_per_row: Some(u32::try_from(row_bytes).expect("a texture row fits u32")),
                    rows_per_image: Some(extent[1]),
                },
            },
            TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: Origin3d {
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
        );
        self.counters.copies += 1;
        self.counters.chunks += 1;
        self.counters.textures += 1;
        self.counters.payload += bytes.len() as u64;
        self.counters.staged += length as u64;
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
        self.counters.columns += columns.len() as u64;
        self.counters.bricks += columns.len() as u64;
        self.counters.textures += 1;
        let rows = extent * extent;
        let width = brick_run_columns(side, texel);
        let timer = std::time::Instant::now();
        let mut start = 0usize;
        while start < columns.len() {
            let count = width.min(columns.len() - start);
            let run = &columns[start..start + count];
            let row_bytes = (stride * count).next_multiple_of(ALIGNMENT);
            let length = row_bytes * rows;
            let slice = self.belt.allocate(
                wgpu::BufferSize::new(length as u64).expect("a brick run is nonempty"),
                wgpu::BufferSize::new(ALIGNMENT as u64).expect("the copy alignment is nonzero"),
            );
            let buffer = slice.buffer().clone();
            let offset = slice.offset();
            {
                let mut view = slice
                    .get_mapped_range_mut()
                    .expect("an allocated belt slice stays mapped");
                let task = row_bytes * (GATHER_BYTES / row_bytes).max(1);
                let bands = split(view.slice(..length), task);
                bands
                    .into_par_iter()
                    .enumerate()
                    .for_each(|(index, mut band)| {
                        let band = &mut band.0;
                        let base = index * (task / row_bytes);
                        let lines = band.len() / row_bytes;
                        for line in base..base + lines {
                            let at = line - base;
                            for (column, source) in run.iter().enumerate() {
                                band.slice(
                                    at * row_bytes + column * stride
                                        ..at * row_bytes + (column + 1) * stride,
                                )
                                .copy_from_slice(&source[line * stride..(line + 1) * stride]);
                            }
                        }
                    });
            }
            self.counters.payload += (stride * count * rows) as u64;
            self.counters.staged += length as u64;
            self.counters.copies += 1;
            self.counters.chunks += 1;
            self.copies.push(Copy {
                texture: texture.clone(),
                origin: [origin[0] + (start as u32) * side, origin[1], origin[2]],
                extent: [
                    side * u32::try_from(count).expect("a brick run fits u32 columns"),
                    side,
                    side,
                ],
                rows: side,
                row_bytes: u32::try_from(row_bytes).expect("a brick row fits u32"),
                buffer,
                offset,
            });
            start += count;
        }
        self.gather_seconds += timer.elapsed().as_secs_f64();
    }

    pub fn encode(&mut self, encoder: &mut CommandEncoder) {
        for copy in self.copies.drain(..) {
            encoder.copy_buffer_to_texture(
                TexelCopyBufferInfo {
                    buffer: &copy.buffer,
                    layout: TexelCopyBufferLayout {
                        offset: copy.offset,
                        bytes_per_row: Some(copy.row_bytes),
                        rows_per_image: Some(copy.rows),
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
                    width: copy.extent[0],
                    height: copy.extent[1],
                    depth_or_array_layers: copy.extent[2],
                },
            );
        }
    }

    pub fn finish(&mut self, encoder: &CommandEncoder) -> Counters {
        assert!(
            self.copies.is_empty(),
            "every staged texture copy is encoded before the belt finishes"
        );
        self.belt.finish_and_recall_on_submit(encoder);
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

    pub fn discard(&mut self) {
        self.copies.clear();
        self.counters = Counters::default();
        self.gather_seconds = 0.0;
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
