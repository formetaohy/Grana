use std::sync::mpsc;

use wgpu::{Buffer, BufferDescriptor, BufferUsages, Device, MapMode, Queue, SubmissionIndex};

pub struct Streams {
    first: Vec<f32>,
    second: Vec<f32>,
    states: Vec<u32>,
    counts: Vec<u32>,
    squares: Vec<f32>,
    size: [u32; 2],
}

impl Streams {
    pub fn first(&self) -> &[f32] {
        &self.first
    }

    pub fn second(&self) -> &[f32] {
        &self.second
    }

    pub fn states(&self) -> &[u32] {
        &self.states
    }

    pub fn counts(&self) -> &[u32] {
        &self.counts
    }

    pub fn squares(&self) -> &[f32] {
        &self.squares
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn pixels(&self) -> usize {
        self.size[0] as usize * self.size[1] as usize
    }
}

const MEAN_ROW_BYTES: u32 = 16;

fn padded(width: u32) -> u64 {
    let row = u64::from(width) * u64::from(MEAN_ROW_BYTES);
    row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64
}

fn map<R>(
    device: &Device,
    buffer: &Buffer,
    submission: SubmissionIndex,
    read: impl FnOnce(&[u8]) -> R,
) -> Result<R, String> {
    let slice = buffer.slice(..);
    let (sender, receiver) = mpsc::sync_channel(1);
    slice.map_async(MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    grana_gpu::drain(device, Some(submission))?;
    match receiver.recv() {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            return Err(format!(
                "the graphics device dropped the stream staging buffer: {error}"
            ));
        }
        Err(_) => return Err("the stream mapping callback reported no result".to_string()),
    }
    let Ok(mapped) = slice.get_mapped_range() else {
        return Err("the graphics device dropped the mapped stream buffer".to_string());
    };
    let value = read(&mapped);
    drop(mapped);
    buffer.unmap();
    Ok(value)
}

pub(crate) fn read(
    device: &Device,
    queue: &Queue,
    history: &crate::temporal::History,
    size: [u32; 2],
) -> Result<Streams, String> {
    let stride = padded(size[0]);
    let states = history.states();
    let counts = history.counts();
    let squares = history.squares();
    let total = stride * u64::from(size[1]) * 2 + states.size() + counts.size() + squares.size();
    let staging = device.create_buffer(&BufferDescriptor {
        label: Some("grana.streams.staging"),
        size: total,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("grana.streams.copy"),
    });
    let mut offset = 0u64;
    for texture in [history.first_texture(), history.second_texture()] {
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset,
                    bytes_per_row: Some(u32::try_from(stride).expect("a stream row fits u32")),
                    rows_per_image: Some(size[1]),
                },
            },
            wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
        );
        offset += stride * u64::from(size[1]);
    }
    encoder.copy_buffer_to_buffer(states, 0, &staging, offset, states.size());
    offset += states.size();
    encoder.copy_buffer_to_buffer(counts, 0, &staging, offset, counts.size());
    offset += counts.size();
    encoder.copy_buffer_to_buffer(squares, 0, &staging, offset, squares.size());
    let submitted = queue.submit([encoder.finish()]);
    map(device, &staging, submitted, |mapped| {
        let row = size[0] as usize * MEAN_ROW_BYTES as usize;
        let pixels = row * size[1] as usize;
        let section = stride as usize * size[1] as usize;
        let unpack = |base: usize| {
            let mut bytes = Vec::with_capacity(pixels);
            for line in 0..size[1] as usize {
                let start = base + line * stride as usize;
                bytes.extend_from_slice(&mapped[start..start + row]);
            }
            bytes
        };
        let first = unpack(0);
        let second = unpack(section);
        let states_start = section * 2;
        let states_end = states_start + states.size() as usize;
        let counts_end = states_end + counts.size() as usize;
        let squares_end = counts_end + squares.size() as usize;
        Streams {
            first: floats(&first),
            second: floats(&second),
            states: words(&mapped[states_start..states_end]),
            counts: words(&mapped[states_end..counts_end]),
            squares: floats(&mapped[counts_end..squares_end]),
            size,
        }
    })
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| f32::from_ne_bytes(*word))
        .collect()
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_ne_bytes(*word))
        .collect()
}
