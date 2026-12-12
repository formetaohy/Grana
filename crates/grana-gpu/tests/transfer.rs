use grana_gpu::{Headless, Transfer, WRITE_BYTES, brick_run_columns};
use wgpu::{
    BufferDescriptor, BufferUsages, CommandEncoderDescriptor, Device, Extent3d, Queue,
    TexelCopyBufferInfo, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture, TextureAspect,
    TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
};

const ALIGNMENT: usize = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
const SIDE: u32 = 34;
const TEXEL: u32 = 8;

fn staged_columns(columns: usize, side: u32, texel: u32) -> usize {
    let stride = (side * texel) as usize;
    let rows = (side as usize) * (side as usize);
    (stride * columns).next_multiple_of(ALIGNMENT) * rows
}

#[test]
fn brick_run_columns_bounds_a_single_write() {
    assert_eq!(
        WRITE_BYTES % ALIGNMENT,
        0,
        "a write bound keeps copy alignment"
    );
    for (side, texel) in [(34, 8), (34, 2), (32, 4), (16, 16), (1, 1), (34, 1)] {
        let columns = brick_run_columns(side, texel);
        assert!(columns >= 1, "a brick run writes at least one column");
        assert!(
            staged_columns(columns, side, texel) <= WRITE_BYTES,
            "side={side} texel={texel} columns={columns} stages {} bytes",
            staged_columns(columns, side, texel)
        );
        assert!(
            staged_columns(columns + 1, side, texel) > WRITE_BYTES,
            "side={side} texel={texel} columns={columns} is the largest fitting run"
        );
    }
    assert_eq!(brick_run_columns(34, 8), 26);
    assert!(brick_run_columns(34, 2) > brick_run_columns(34, 8));
}

fn headless() -> Option<(Device, Queue)> {
    let headless = Headless::shared().ok()?;
    Some((headless.device.clone(), headless.queue.clone()))
}

fn read_texture(
    device: &Device,
    queue: &Queue,
    texture: &Texture,
    size: [u32; 3],
    texel: u32,
) -> Vec<u8> {
    let row = (size[0] * texel) as usize;
    let stride = row.next_multiple_of(ALIGNMENT);
    let bytes = (stride * size[1] as usize * size[2] as usize) as u64;
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("grana.transfer.test.readback"),
        size: bytes,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
        label: Some("grana.transfer.test.copy"),
    });
    encoder.copy_texture_to_buffer(
        TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: TextureAspect::All,
        },
        TexelCopyBufferInfo {
            buffer: &buffer,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(u32::try_from(stride).expect("a test row fits u32")),
                rows_per_image: Some(size[1]),
            },
        },
        Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: size[2],
        },
    );
    let submitted = queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    grana_gpu::drain(device, Some(submitted)).expect("the test copy drains");
    receiver
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("the test copy reports")
        .expect("the test copy maps");
    let mapped = slice
        .get_mapped_range()
        .expect("the test buffer stays mapped");
    let mut rows = Vec::with_capacity(row * size[1] as usize * size[2] as usize);
    for line in 0..(size[1] * size[2]) as usize {
        rows.extend_from_slice(&mapped[line * stride..line * stride + row]);
    }
    drop(mapped);
    buffer.unmap();
    rows
}

fn read_buffer(device: &Device, queue: &Queue, target: &wgpu::Buffer, bytes: u64) -> Vec<u8> {
    let readback = device.create_buffer(&BufferDescriptor {
        label: Some("grana.transfer.test.buffer.readback"),
        size: bytes,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
        label: Some("grana.transfer.test.buffer.copy"),
    });
    encoder.copy_buffer_to_buffer(target, 0, &readback, 0, bytes);
    let submitted = queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    grana_gpu::drain(device, Some(submitted)).expect("the test copy drains");
    receiver
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("the test copy reports")
        .expect("the test copy maps");
    let mapped = slice
        .get_mapped_range()
        .expect("the test buffer stays mapped");
    let bytes = mapped.to_vec();
    drop(mapped);
    readback.unmap();
    bytes
}

#[test]
fn bricks_transfer_in_bounded_writes_and_round_trip() {
    let Some((device, queue)) = headless() else {
        return;
    };
    let columns = 40usize;
    let stride = (SIDE * TEXEL) as usize;
    let rows = (SIDE * SIDE) as usize;
    let data = (0..columns)
        .map(|column| {
            (0..stride * rows)
                .map(|index| ((column * 131 + index * 17 + 7) % 251) as u8)
                .collect::<Vec<u8>>()
        })
        .collect::<Vec<Vec<u8>>>();
    let width = SIDE * columns as u32;
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("grana.transfer.test.bricks"),
        size: Extent3d {
            width,
            height: SIDE,
            depth_or_array_layers: SIDE,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D3,
        format: TextureFormat::Rgba16Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut transfer = Transfer::new(&device);
    let slices = data.iter().map(Vec::as_slice).collect::<Vec<_>>();
    transfer.bricks(&texture, [0, 0, 0], SIDE, TEXEL, &slices);
    let pending = transfer.pending();
    assert_eq!(pending.bricks, columns as u64);
    assert_eq!(pending.columns, columns as u64);
    assert!(
        pending.copies >= 2,
        "a {}-column run splits into bounded writes, commanded {}",
        columns,
        pending.copies
    );
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
        label: Some("grana.transfer.test.bricks.encode"),
    });
    transfer.encode(&mut encoder);
    let counters = transfer.finish(&encoder);
    assert_eq!(counters.bricks, columns as u64);
    assert_eq!(counters.copies, pending.copies);
    assert_eq!(
        transfer.pending(),
        grana_gpu::Counters::default(),
        "a finished transfer counts nothing pending"
    );
    queue.submit([encoder.finish()]);
    let read = read_texture(&device, &queue, &texture, [width, SIDE, SIDE], TEXEL);
    let row_bytes = (SIDE * TEXEL) as usize;
    for layer in 0..SIDE as usize {
        for line in 0..SIDE as usize {
            let source_row = layer * SIDE as usize + line;
            let target = (layer * SIDE as usize + line) * (width as usize) * TEXEL as usize;
            for (column, held) in data.iter().enumerate() {
                let start = target + column * row_bytes;
                assert_eq!(
                    &read[start..start + row_bytes],
                    &held[source_row * row_bytes..(source_row + 1) * row_bytes],
                    "brick column {column} layer {layer} line {line} survives the transfer"
                );
            }
        }
    }
}

#[test]
fn bricks_recycle_across_submissions() {
    let Some((device, queue)) = headless() else {
        return;
    };
    let stride = (SIDE * TEXEL) as usize;
    let rows = (SIDE * SIDE) as usize;
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("grana.transfer.test.recycle"),
        size: Extent3d {
            width: SIDE * 2,
            height: SIDE,
            depth_or_array_layers: SIDE,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D3,
        format: TextureFormat::Rgba16Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut transfer = Transfer::new(&device);
    for round in 0..3u32 {
        let data = (0..stride * rows)
            .map(|index| ((round as usize * 131 + index * 17 + 7) % 251) as u8)
            .collect::<Vec<u8>>();
        transfer.bricks(
            &texture,
            [(round % 2) * SIDE, 0, 0],
            SIDE,
            TEXEL,
            &[data.as_slice()],
        );
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("grana.transfer.test.recycle.encode"),
        });
        transfer.encode(&mut encoder);
        transfer.finish(&encoder);
        queue.submit([encoder.finish()]);
        let read = read_texture(&device, &queue, &texture, [SIDE * 2, SIDE, SIDE], TEXEL);
        let offset = (round % 2) as usize * SIDE as usize * TEXEL as usize;
        for line in 0..rows {
            let target = line * (SIDE * 2) as usize * TEXEL as usize + offset;
            assert_eq!(
                &read[target..target + stride],
                &data[line * stride..(line + 1) * stride],
                "round {round} line {line} survives a recycled belt"
            );
        }
    }
}

#[test]
fn buffer_transfer_round_trips() {
    let Some((device, queue)) = headless() else {
        return;
    };
    let total = WRITE_BYTES * 2 + 12344;
    let data = (0..total)
        .map(|index| ((index * 31 + 7) % 251) as u8)
        .collect::<Vec<u8>>();
    let target = device.create_buffer(&BufferDescriptor {
        label: Some("grana.transfer.test.buffer"),
        size: total as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let mut transfer = Transfer::new(&device);
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
        label: Some("grana.transfer.test.buffer.encode"),
    });
    transfer.buffer(&mut encoder, &target, 0, &data);
    let counters = transfer.finish(&encoder);
    assert_eq!(counters.copies, 1, "the belt carries a large run whole");
    assert_eq!(counters.payload, total as u64);
    queue.submit([encoder.finish()]);
    assert_eq!(read_buffer(&device, &queue, &target, total as u64), data);
}

#[test]
fn texture_transfer_round_trips() {
    let Some((device, queue)) = headless() else {
        return;
    };
    let (width, height, texel) = (4096u32, 1024u32, 4u32);
    let row = (width * texel) as usize;
    let data = (0..row * height as usize)
        .map(|index| ((index * 13 + 3) % 251) as u8)
        .collect::<Vec<u8>>();
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("grana.transfer.test.texture"),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut transfer = Transfer::new(&device);
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
        label: Some("grana.transfer.test.texture.encode"),
    });
    transfer.texture(
        &mut encoder,
        &texture,
        [0, 0, 0],
        [width, height, 1],
        texel,
        &data,
    );
    transfer.finish(&encoder);
    queue.submit([encoder.finish()]);
    let read = read_texture(&device, &queue, &texture, [width, height, 1], texel);
    assert_eq!(read, data);
}

#[test]
fn padded_texture_rows_round_trip() {
    let Some((device, queue)) = headless() else {
        return;
    };
    let (width, height, texel) = (17u32, 13u32, 4u32);
    let row = (width * texel) as usize;
    assert_ne!(
        row % ALIGNMENT,
        0,
        "a padded test row misses the copy alignment"
    );
    let data = (0..row * height as usize)
        .map(|index| ((index * 13 + 3) % 251) as u8)
        .collect::<Vec<u8>>();
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("grana.transfer.test.padded"),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut transfer = Transfer::new(&device);
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
        label: Some("grana.transfer.test.padded.encode"),
    });
    transfer.texture(
        &mut encoder,
        &texture,
        [0, 0, 0],
        [width, height, 1],
        texel,
        &data,
    );
    transfer.finish(&encoder);
    queue.submit([encoder.finish()]);
    let read = read_texture(&device, &queue, &texture, [width, height, 1], texel);
    assert_eq!(read, data);
}

#[test]
fn discard_drops_staged_copies() {
    let Some((device, queue)) = headless() else {
        return;
    };
    let stride = (SIDE * TEXEL) as usize;
    let rows = (SIDE * SIDE) as usize;
    let data = vec![0xABu8; stride * rows];
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("grana.transfer.test.discard"),
        size: Extent3d {
            width: SIDE,
            height: SIDE,
            depth_or_array_layers: SIDE,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D3,
        format: TextureFormat::Rgba16Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut transfer = Transfer::new(&device);
    transfer.bricks(&texture, [0, 0, 0], SIDE, TEXEL, &[data.as_slice()]);
    assert!(transfer.pending().copies > 0);
    transfer.discard();
    assert_eq!(transfer.pending(), grana_gpu::Counters::default());
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
        label: Some("grana.transfer.test.discard.encode"),
    });
    transfer.encode(&mut encoder);
    transfer.finish(&encoder);
    queue.submit([encoder.finish()]);
    let read = read_texture(&device, &queue, &texture, [SIDE, SIDE, SIDE], TEXEL);
    assert!(
        read.iter().all(|byte| *byte == 0),
        "a discarded brick copy never reaches the texture"
    );
}
