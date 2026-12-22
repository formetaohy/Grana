use std::collections::HashMap;

use grana_graphics::font::{Fonts, GlyphRaster, GlyphStyle};
use wgpu::{
    Device, FilterMode, Queue, Sampler, SamplerDescriptor, Texture, TextureDescriptor,
    TextureDimension, TextureFormat, TextureUsages, TextureView, TextureViewDescriptor,
};

const PADDING: u32 = 1;
const SIZE: u32 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GlyphKey {
    face: u16,
    id: u16,
    pixels: u16,
    weight: u16,
    width: u16,
    grade: i16,
    fill: u16,
    hint: bool,
    subpixel_x: u8,
    subpixel_y: u8,
}

impl GlyphKey {
    fn new(face: usize, id: u16, style: GlyphStyle, pixels_per_point: f32) -> Self {
        let pixels = (style.size * pixels_per_point * 4.0)
            .round()
            .clamp(1.0, 65535.0) as u16;
        let weight = (style.weight * 4.0).round().clamp(0.0, 65535.0) as u16;
        let width = (style.width * 4.0).round().clamp(0.0, 65535.0) as u16;
        let grade = (style.grade * 4.0).round().clamp(-32768.0, 32767.0) as i16;
        let fill = (style.fill * 1000.0).round().clamp(0.0, 65535.0) as u16;
        Self {
            face: face as u16,
            id,
            pixels,
            weight,
            width,
            grade,
            fill,
            hint: style.hint,
            subpixel_x: 0,
            subpixel_y: 0,
        }
    }

    fn with_subpixel(mut self, x: u8, y: u8) -> Self {
        self.subpixel_x = x;
        self.subpixel_y = y;
        self
    }
}

pub struct GlyphRequest {
    pub face: usize,
    pub id: u16,
    pub style: GlyphStyle,
    pub pixels_per_point: f32,
    pub position: (f32, f32),
}

#[derive(Clone, Copy, Debug)]
pub struct GlyphSlot {
    pub(crate) uv: [f32; 4],
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug)]
struct Shelf {
    top: u32,
    height: u32,
    cursor: u32,
}

struct Upload {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    data: Vec<u8>,
}

pub struct Atlas {
    texture: Texture,
    view: TextureView,
    sampler: Sampler,
    shelves: Vec<Shelf>,
    slots: HashMap<GlyphKey, GlyphSlot>,
    uploads: Vec<Upload>,
    used: u64,
    generation: u64,
}

impl Atlas {
    pub fn new(device: &Device) -> Self {
        let (texture, view, sampler) = create(device);
        Self {
            texture,
            view,
            sampler,
            shelves: Vec::new(),
            slots: HashMap::new(),
            uploads: Vec::new(),
            used: 0,
            generation: 0,
        }
    }

    pub fn view(&self) -> &TextureView {
        &self.view
    }

    pub fn sampler(&self) -> &Sampler {
        &self.sampler
    }

    pub fn size(&self) -> u32 {
        SIZE
    }

    pub(crate) fn saturated(&self) -> bool {
        self.used * 8 >= u64::from(SIZE) * u64::from(SIZE) * 7
    }

    pub fn reset(&mut self) {
        self.shelves.clear();
        self.slots.clear();
        self.uploads.clear();
        self.used = 0;
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn slot(&mut self, fonts: &mut Fonts, request: GlyphRequest) -> Option<GlyphSlot> {
        let fraction_x = request.position.0.rem_euclid(1.0);
        let fraction_y = request.position.1.rem_euclid(1.0);
        let quantized_x = ((fraction_x * 4.0).round() as u8).min(3);
        let quantized_y = ((fraction_y * 4.0).round() as u8).min(3);
        let key = GlyphKey::new(
            request.face,
            request.id,
            request.style,
            request.pixels_per_point,
        )
        .with_subpixel(quantized_x, quantized_y);
        if let Some(slot) = self.slots.get(&key) {
            return Some(*slot);
        }
        let raster = fonts.rasterize(
            request.face,
            request.id,
            request.style,
            request.pixels_per_point,
            [quantized_x as f32 / 4.0, quantized_y as f32 / 4.0],
        )?;
        let slot = self.insert(&raster)?;
        self.slots.insert(key, slot);
        Some(slot)
    }

    fn insert(&mut self, raster: &GlyphRaster) -> Option<GlyphSlot> {
        let width = raster.width + PADDING * 2;
        let height = raster.height + PADDING * 2;
        if width > SIZE || height > SIZE {
            return None;
        }
        let (x, y) = match self.allocate(width, height) {
            Some(position) => position,
            None => {
                self.reset();
                self.allocate(width, height)
                    .expect("a glyph that fits an empty atlas fits after a reset")
            }
        };
        self.used += u64::from(width) * u64::from(height);
        let mut data = vec![0u8; (width * height) as usize];
        for row in 0..raster.height {
            let source = (row * raster.width) as usize;
            let destination = ((row + PADDING) * width + PADDING) as usize;
            data[destination..destination + raster.width as usize]
                .copy_from_slice(&raster.data[source..source + raster.width as usize]);
        }
        self.uploads.push(Upload {
            x,
            y,
            width,
            height,
            data,
        });
        Some(GlyphSlot {
            uv: [
                (x + PADDING) as f32 / SIZE as f32,
                (y + PADDING) as f32 / SIZE as f32,
                (x + PADDING + raster.width) as f32 / SIZE as f32,
                (y + PADDING + raster.height) as f32 / SIZE as f32,
            ],
            left: raster.left,
            top: raster.top,
            width: raster.width,
            height: raster.height,
        })
    }

    fn allocate(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        let mut best: Option<usize> = None;
        for (index, shelf) in self.shelves.iter().enumerate() {
            if shelf.height >= height
                && shelf.cursor + width + PADDING <= SIZE
                && best.is_none_or(|held| shelf.height < self.shelves[held].height)
            {
                best = Some(index);
            }
        }
        if let Some(index) = best {
            let shelf = &mut self.shelves[index];
            let x = shelf.cursor;
            shelf.cursor += width + PADDING;
            return Some((x, shelf.top));
        }
        let top = self
            .shelves
            .last()
            .map_or(0, |shelf| shelf.top + shelf.height);
        if top + height > SIZE {
            return None;
        }
        self.shelves.push(Shelf {
            top,
            height,
            cursor: width + PADDING,
        });
        Some((0, top))
    }

    pub fn flush(&mut self, queue: &Queue) {
        for upload in self.uploads.drain(..) {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: upload.x,
                        y: upload.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &upload.data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(upload.width),
                    rows_per_image: Some(upload.height),
                },
                wgpu::Extent3d {
                    width: upload.width,
                    height: upload.height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
}

fn create(device: &Device) -> (Texture, TextureView, Sampler) {
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("grana.ui.atlas"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::R8Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&TextureViewDescriptor::default());
    let sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("grana.ui.atlas.sampler"),
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..Default::default()
    });
    (texture, view, sampler)
}
