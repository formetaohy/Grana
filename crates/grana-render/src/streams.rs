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
    let first = history.first();
    let second = history.second();
    let states = history.states();
    let counts = history.counts();
    let squares = history.squares();
    let total = first.size() + second.size() + states.size() + counts.size() + squares.size();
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
    for buffer in [first, second, states, counts, squares] {
        encoder.copy_buffer_to_buffer(buffer, 0, &staging, offset, buffer.size());
        offset += buffer.size();
    }
    let submitted = queue.submit([encoder.finish()]);
    map(device, &staging, submitted, |mapped| {
        let first_end = first.size() as usize;
        let second_end = first_end + second.size() as usize;
        let states_end = second_end + states.size() as usize;
        let counts_end = states_end + counts.size() as usize;
        let squares_end = counts_end + squares.size() as usize;
        Streams {
            first: floats(&mapped[..first_end]),
            second: floats(&mapped[first_end..second_end]),
            states: words(&mapped[second_end..states_end]),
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
