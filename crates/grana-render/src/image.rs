use std::sync::mpsc;

use wgpu::{
    Buffer, BufferDescriptor, BufferUsages, CommandEncoder, Device, Extent3d, MapMode, Origin3d,
    Queue, TexelCopyBufferInfo, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture,
    TextureAspect, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
};

const COPY_ALIGNMENT: u64 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64;

const PICTURE_FORMAT: TextureFormat = crate::target::WIDE_FORMAT;

const PICTURE_BYTES: u32 = 16;

pub struct Pixels<'a> {
    bytes: &'a [u8],
    size: [u32; 2],
    stride: usize,
}

impl<'a> Pixels<'a> {
    pub fn new(bytes: &'a [u8], size: [u32; 2], stride: usize) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a displayed picture covers at least one pixel"
        );
        let row = row(size[0]) as usize;
        assert!(
            stride >= row && bytes.len() >= stride * size[1] as usize,
            "a displayed picture covers every pixel of its rows"
        );
        Self {
            bytes,
            size,
            stride,
        }
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn blank(&self) -> bool {
        blank(self.bytes, self.size, self.stride, PICTURE_BYTES)
    }

    pub fn row(&self, line: u32) -> &'a [u8] {
        assert!(
            line < self.size[1],
            "a displayed picture row lies inside the picture"
        );
        let start = line as usize * self.stride;
        &self.bytes[start..start + row(self.size[0]) as usize]
    }
}

pub fn blank(bytes: &[u8], size: [u32; 2], stride: usize, texel: u32) -> bool {
    assert!(
        size[0] > 0 && size[1] > 0 && texel > 0,
        "a displayed frame covers at least one texel"
    );
    let row = size[0] as usize * texel as usize;
    assert!(
        stride >= row && bytes.len() >= stride * size[1] as usize,
        "a displayed frame covers every texel of its rows"
    );
    (0..size[1] as usize).all(|line| {
        let start = line * stride;
        bytes[start..start + row].iter().all(|byte| *byte == 0)
    })
}

fn row(width: u32) -> u64 {
    u64::from(width) * u64::from(PICTURE_BYTES)
}

pub fn stride(width: u32) -> u64 {
    assert!(width > 0, "a picture holds at least one column");
    row(width).div_ceil(COPY_ALIGNMENT) * COPY_ALIGNMENT
}

pub fn bytes(size: [u32; 2]) -> u64 {
    assert!(
        size[0] > 0 && size[1] > 0,
        "a picture target covers at least one pixel"
    );
    row(size[0]) * u64::from(size[1])
}

pub fn target(device: &Device, size: [u32; 2]) -> Texture {
    assert!(
        size[0] > 0 && size[1] > 0,
        "a picture target covers at least one pixel"
    );
    device.create_texture(&TextureDescriptor {
        label: Some("grana.picture"),
        size: Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: PICTURE_FORMAT,
        usage: TextureUsages::RENDER_ATTACHMENT
            | TextureUsages::COPY_SRC
            | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

pub(crate) fn read<R>(
    device: &Device,
    queue: &Queue,
    texture: &Texture,
    size: [u32; 2],
    read: impl FnOnce(Pixels<'_>) -> R,
) -> Result<R, String> {
    let stride = stride(size[0]);
    let bytes = stride
        .checked_mul(u64::from(size[1]))
        .ok_or_else(|| "the picture readback size overflows".to_string())?;
    let limit = device.limits().max_buffer_size;
    if bytes > limit {
        return Err(format!(
            "the picture readback needs {:.1} MiB and the device limits one buffer to {:.1} MiB",
            bytes as f64 / (1u64 << 20) as f64,
            limit as f64 / (1u64 << 20) as f64
        ));
    }
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("grana.image"),
        size: bytes,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("grana.image.copy"),
    });
    stage(&mut encoder, &buffer, texture, size, stride);
    let submitted = queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    let (sender, receiver) = mpsc::sync_channel(1);
    slice.map_async(MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    grana_gpu::drain(device, Some(submitted))?;
    match receiver.recv() {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            return Err(format!(
                "the graphics device dropped the image staging buffer: {error}"
            ));
        }
        Err(_) => return Err("the image mapping callback reported no result".to_string()),
    }
    let Ok(mapped) = slice.get_mapped_range() else {
        return Err("the graphics device dropped the mapped image buffer".to_string());
    };
    let value = read(Pixels::new(&mapped, size, stride as usize));
    drop(mapped);
    buffer.unmap();
    Ok(value)
}

pub(crate) fn stage(
    encoder: &mut CommandEncoder,
    buffer: &Buffer,
    texture: &Texture,
    size: [u32; 2],
    stride: u64,
) {
    encoder.copy_texture_to_buffer(
        TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: Origin3d::ZERO,
            aspect: TextureAspect::All,
        },
        TexelCopyBufferInfo {
            buffer,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(u32::try_from(stride).expect("a displayed row fits u32")),
                rows_per_image: Some(size[1]),
            },
        },
        Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::Pixels;

    #[test]
    fn blank_ignores_row_padding() {
        let stride = 32usize;
        let mut bytes = vec![0u8; stride * 2];
        bytes[20] = 9;
        let blank = Pixels::new(&bytes, [1, 2], stride);
        assert!(blank.blank(), "padding junk is not picture content");
        let mut filled = vec![0u8; stride * 2];
        filled[0] = 1;
        assert!(!Pixels::new(&filled, [1, 2], stride).blank());
        let mut narrow = vec![0u8; stride * 2];
        narrow[16] = 9;
        assert!(
            super::blank(&narrow, [1, 2], stride, 4),
            "byte pictures ignore padding too"
        );
        narrow[0] = 1;
        assert!(!super::blank(&narrow, [1, 2], stride, 4));
    }
}
