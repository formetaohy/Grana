use bytemuck::{Pod, Zeroable};
use wgpu::{
    AddressMode, BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout,
    BindGroupLayoutDescriptor, BindGroupLayoutEntry, BindingResource, BindingType, BlendComponent,
    BlendFactor, BlendOperation, BlendState, Buffer, BufferBindingType, BufferDescriptor,
    BufferUsages, ColorTargetState, ColorWrites, CommandEncoder, Device, Extent3d, FilterMode,
    FragmentState, LoadOp, MipmapFilterMode, Operations as PassOperations,
    PipelineLayoutDescriptor, PrimitiveState, Queue, RenderPassColorAttachment,
    RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor, Sampler, SamplerDescriptor,
    ShaderModule, ShaderModuleDescriptor, ShaderSource, ShaderStages, StoreOp, TexelCopyBufferInfo,
    TexelCopyBufferLayout, TexelCopyTextureInfo, Texture, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages, TextureView, TextureViewDescriptor, VertexState,
};

use crate::atlas::Atlas;
use crate::element::Layer;
use crate::image::ImageAtlas;
use crate::paint::{Instance, LayerBuffer};
use grana_gpu::Pipelines;
use grana_gpu::layout;

const BLIT_SHADER: &str = include_str!("shader/blit.wgsl");
const UI_SHADER: &str = include_str!("shader/ui.wgsl");
const MINIMUM_INSTANCES: usize = 512;
const OVERLAY_SLOT: usize = Layer::ALL.len();
const SLOTS: usize = OVERLAY_SLOT + 1;
const READBACK_ALIGNMENT: u32 = 256;

const PREMULTIPLIED: BlendState = BlendState {
    color: BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::OneMinusSrcAlpha,
        operation: BlendOperation::Add,
    },
    alpha: BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::OneMinusSrcAlpha,
        operation: BlendOperation::Add,
    },
};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Uniforms {
    viewport: [f32; 2],
    scale: f32,
    padding: f32,
}

pub struct Figure<'a> {
    pub target: &'a TextureView,
    pub size: [u32; 2],
    pub scale: f32,
    pub instances: &'a [Instance],
}

#[derive(Clone, Copy)]
pub(crate) struct Atlases<'a> {
    pub glyphs: &'a Atlas,
    pub images: &'a ImageAtlas,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Damage {
    None,
    Regions {
        rects: [[u32; 4]; crate::paint::DAMAGE_REGIONS],
        len: u8,
    },
    Full,
}

impl Damage {
    fn scissors(
        self,
        clip: impl Fn([u32; 4]) -> [u32; 4],
        full: [u32; 4],
    ) -> ([[u32; 4]; crate::paint::DAMAGE_REGIONS], usize) {
        let mut scissors = [[0u32; 4]; crate::paint::DAMAGE_REGIONS];
        match self {
            Self::None => (scissors, 0),
            Self::Full => {
                scissors[0] = full;
                (scissors, 1)
            }
            Self::Regions { rects, len } => {
                let mut count = 0;
                for rect in &rects[..usize::from(len)] {
                    let rect = clip(*rect);
                    if rect[2] == 0 || rect[3] == 0 {
                        continue;
                    }
                    scissors[count] = rect;
                    count += 1;
                }
                (scissors, count)
            }
        }
    }
}

pub(crate) struct Layers<'a> {
    pub content: &'a LayerBuffer,
    pub chrome: &'a LayerBuffer,
    pub popup: &'a LayerBuffer,
    pub hud: &'a LayerBuffer,
    pub overlay: &'a LayerBuffer,
}

impl<'a> Layers<'a> {
    fn all(&self) -> [&'a LayerBuffer; SLOTS] {
        [
            self.content,
            self.chrome,
            self.popup,
            self.hud,
            self.overlay,
        ]
    }
}

pub(crate) struct PaintFrame<'a> {
    pub target: &'a TextureView,
    pub scenes: &'a [Option<&'a TextureView>],
    pub scene_changed: bool,
    pub reset: bool,
    pub damage: Damage,
    pub atlases: Atlases<'a>,
    pub layers: Layers<'a>,
}

struct InstanceBuffer {
    buffer: Buffer,
    capacity: usize,
    generation: u64,
}

impl InstanceBuffer {
    fn new(device: &Device, label: &str) -> Self {
        Self {
            buffer: instance_buffer(device, label, MINIMUM_INSTANCES),
            capacity: MINIMUM_INSTANCES,
            generation: 0,
        }
    }

    fn upload(&mut self, device: &Device, queue: &Queue, label: &str, layer: &LayerBuffer) {
        if layer.material.is_empty() {
            return;
        }
        let mut grown = false;
        if self.capacity < layer.material.len() {
            self.capacity = layer
                .material
                .len()
                .next_power_of_two()
                .max(MINIMUM_INSTANCES);
            self.buffer = instance_buffer(device, label, self.capacity);
            self.generation = self.generation.wrapping_add(1);
            grown = true;
        }
        let total = layer.material.len();
        match layer.dirty {
            Some((start, end)) if !grown && end > start && end - start < total => {
                queue.write_buffer(
                    &self.buffer,
                    (start * size_of::<Instance>()) as u64,
                    bytemuck::cast_slice(&layer.material[start..end]),
                );
            }
            _ => {
                queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&layer.material));
            }
        }
    }
}

struct Buffers {
    buffers: [InstanceBuffer; SLOTS],
}

impl Buffers {
    fn new(device: &Device) -> Self {
        Self {
            buffers: std::array::from_fn(|index| {
                let label = match index {
                    0 => "grana.ui.instances.content",
                    1 => "grana.ui.instances.chrome",
                    2 => "grana.ui.instances.popup",
                    3 => "grana.ui.instances.hud",
                    _ => "grana.ui.instances.overlay",
                };
                InstanceBuffer::new(device, label)
            }),
        }
    }
}

pub struct Renderer {
    device: Device,
    queue: Queue,
    format: TextureFormat,
    size: [u32; 2],
    scale: f32,
    canvas: Option<Canvas>,
    canvas_stale: bool,
    dummy: TextureView,
    blit: RenderPipeline,
    erase: RenderPipeline,
    ui: RenderPipeline,
    scene: RenderPipeline,
    figure: RenderPipeline,
    ui_layout: BindGroupLayout,
    blit_layout: BindGroupLayout,
    sampler: Sampler,
    uniforms: Buffer,
    buffers: Buffers,
    figure_instances: Buffer,
    figure_capacity: usize,
    figure_uniforms: Buffer,
    revisions: [u64; SLOTS],
    uniform_state: Option<(f32, [u32; 2])>,
    canvas_generation: u64,
    blit_cache: Option<(u64, BindGroup)>,
    ui_groups: [Option<(u64, BindGroup)>; SLOTS],
    filtered: Filtered,
    scene_instances: Buffer,
    scene_capacity: usize,
    scene_groups: std::collections::HashMap<(usize, usize), BindGroup>,
}

#[derive(Default)]
struct Filtered {
    revision: u64,
    content: Vec<Instance>,
    scenes: Vec<Instance>,
    order: Vec<Run>,
    uploaded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Run {
    Content { first: u32, end: u32 },
    Scene { pane: usize, first: u32, end: u32 },
}

fn partition(material: &[Instance]) -> (Vec<Instance>, Vec<Instance>, Vec<Run>) {
    let mut content: Vec<Instance> = Vec::new();
    let mut scenes: Vec<Instance> = Vec::new();
    let mut order: Vec<Run> = Vec::new();
    for instance in material {
        if instance.meta[0] == crate::paint::KIND_SCENE {
            let pane = instance.meta[2] as usize;
            let first = scenes.len() as u32;
            scenes.push(*instance);
            match order.last_mut() {
                Some(Run::Scene {
                    pane: held, end, ..
                }) if *held == pane => *end = first + 1,
                _ => order.push(Run::Scene {
                    pane,
                    first,
                    end: first + 1,
                }),
            }
        } else {
            let first = content.len() as u32;
            content.push(*instance);
            match order.last_mut() {
                Some(Run::Content { end, .. }) => *end = first + 1,
                _ => order.push(Run::Content {
                    first,
                    end: first + 1,
                }),
            }
        }
    }
    (content, scenes, order)
}

struct Canvas {
    texture: Texture,
    view: TextureView,
}

impl Canvas {
    fn new(device: &Device, size: [u32; 2], format: TextureFormat) -> Self {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("grana.ui.canvas"),
            size: Extent3d {
                width: size[0].max(1),
                height: size[1].max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        Self { texture, view }
    }
}

impl Renderer {
    pub fn new(
        device: &Device,
        queue: &Queue,
        format: TextureFormat,
        pipelines: &Pipelines,
    ) -> Self {
        assert!(
            !format.is_srgb(),
            "the interface paints display space bytes into a linear surface"
        );
        let ui_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.ui.layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::VERTEX_FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::VERTEX_FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(2),
                sampler_entry(3),
                texture_entry(4),
                sampler_entry(5),
                texture_entry(6),
                sampler_entry(7),
            ],
        });
        let blit_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.ui.blit.layout"),
            entries: &[texture_entry(0)],
        });
        let ui_pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.ui.pipeline_layout"),
            bind_group_layouts: &[Some(&ui_layout)],
            immediate_size: 0,
        });
        let blit_pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.ui.blit.pipeline_layout"),
            bind_group_layouts: &[Some(&blit_layout)],
            immediate_size: 0,
        });
        let blit_shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.ui.blit"),
            source: ShaderSource::Wgsl(BLIT_SHADER.into()),
        });
        let ui_shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.ui"),
            source: ShaderSource::Wgsl(UI_SHADER.into()),
        });
        let blit = fullscreen_pipeline(
            device,
            "grana.ui.blit",
            &blit_pipeline_layout,
            &blit_shader,
            "fs_copy",
            format,
            pipelines,
        );
        let erase_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.ui.erase.pipeline_layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let erase = fullscreen_pipeline(
            device,
            "grana.ui.erase",
            &erase_layout,
            &blit_shader,
            "fs_clear",
            format,
            pipelines,
        );
        let ui = instance_pipeline(
            device,
            "grana.ui.instances",
            &ui_pipeline_layout,
            &ui_shader,
            format,
            PREMULTIPLIED,
            pipelines,
        );
        let scene = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.ui.scene"),
            layout: Some(&ui_pipeline_layout),
            vertex: VertexState {
                module: &ui_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &ui_shader,
                entry_point: Some("fs_scene"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format,
                    blend: Some(PREMULTIPLIED),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        let figure = instance_pipeline(
            device,
            "grana.ui.figure",
            &ui_pipeline_layout,
            &ui_shader,
            format,
            PREMULTIPLIED,
            pipelines,
        );
        let uniforms = device.create_buffer(&BufferDescriptor {
            label: Some("grana.ui.uniforms"),
            size: size_of::<Uniforms>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("grana.ui.sampler"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            ..Default::default()
        });
        Self {
            device: device.clone(),
            queue: queue.clone(),
            format,
            size: [0, 0],
            scale: 1.0,
            canvas: None,
            canvas_stale: true,
            dummy: dummy(device),
            blit,
            erase,
            ui,
            scene,
            figure,
            ui_layout,
            blit_layout,
            sampler,
            uniforms,
            buffers: Buffers::new(device),
            figure_instances: instance_buffer(
                device,
                "grana.ui.instances.figure",
                MINIMUM_INSTANCES,
            ),
            figure_capacity: MINIMUM_INSTANCES,
            figure_uniforms: device.create_buffer(&BufferDescriptor {
                label: Some("grana.ui.figure.uniforms"),
                size: size_of::<Uniforms>() as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            revisions: [u64::MAX; SLOTS],
            uniform_state: None,
            canvas_generation: 0,
            blit_cache: None,
            ui_groups: std::array::from_fn(|_| None),
            filtered: Filtered::default(),
            scene_instances: instance_buffer(device, "grana.ui.instances.scene", MINIMUM_INSTANCES),
            scene_capacity: MINIMUM_INSTANCES,
            scene_groups: std::collections::HashMap::new(),
        }
    }

    pub fn resize(&mut self, size: [u32; 2]) -> bool {
        let size = [size[0].max(1), size[1].max(1)];
        if size == self.size {
            return false;
        }
        self.size = size;
        self.canvas = Some(Canvas::new(&self.device, size, self.format));
        self.canvas_stale = true;
        self.canvas_generation = self.canvas_generation.wrapping_add(1);
        self.blit_cache = None;
        self.ui_groups = std::array::from_fn(|_| None);
        true
    }

    pub fn queue(&self) -> &Queue {
        &self.queue
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn write_uniforms(&mut self, scale: f32) {
        self.scale = scale;
        if self.uniform_state == Some((scale, self.size)) {
            return;
        }
        self.uniform_state = Some((scale, self.size));
        let uniforms = Uniforms {
            viewport: [self.size[0] as f32, self.size[1] as f32],
            scale,
            padding: 0.0,
        };
        self.queue
            .write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
    }

    pub(crate) fn paint(&mut self, encoder: &mut CommandEncoder, frame: PaintFrame<'_>) {
        let PaintFrame {
            target: target_view,
            scenes,
            scene_changed,
            reset,
            damage,
            atlases,
            layers,
        } = frame;
        assert!(
            self.size[0] > 0 && self.size[1] > 0,
            "the UI renderer needs a sized target"
        );
        let layers = layers.all();
        let reupload = self.upload(&layers);
        let damage = if reset || (scene_changed || reupload) && matches!(damage, Damage::None) {
            Damage::Full
        } else {
            damage
        };
        let (scissors, count) = damage.scissors(|rect| self.clip(rect), self.region());
        self.prepare_groups(atlases);
        self.prepare_scenes(scenes, atlases);
        let groups = self.layer_groups(&layers);
        if matches!(damage, Damage::Full) {
            self.paint_whole(encoder, target_view, scenes, &groups);
            self.canvas_stale = true;
            return;
        }
        let canvas = self.canvas.as_ref().expect("the renderer is sized");
        if self.canvas_stale {
            self.paint_whole(encoder, &canvas.view, scenes, &groups);
            self.canvas_stale = false;
        } else if count > 0 {
            self.paint_layers(
                encoder,
                &canvas.view,
                scenes,
                &[groups[Layer::Content.index()]],
                &scissors[..count],
                true,
            );
            self.paint_layers(
                encoder,
                &canvas.view,
                scenes,
                &groups[1..],
                &scissors[..count],
                false,
            );
        }
        if self
            .blit_cache
            .as_ref()
            .is_none_or(|(generation, _)| *generation != self.canvas_generation)
        {
            let group = self.blit_group(&canvas.view);
            self.blit_cache = Some((self.canvas_generation, group));
        }
        let group = &self
            .blit_cache
            .as_ref()
            .expect("the blit group is cached")
            .1;
        fullscreen(
            encoder,
            &self.blit,
            group,
            target_view,
            LoadOp::Clear(wgpu::Color::BLACK),
        );
    }

    pub(crate) fn capture(
        &mut self,
        encoder: &mut CommandEncoder,
        atlases: Atlases<'_>,
        layers: Layers<'_>,
        scenes: &[Option<&TextureView>],
    ) -> Texture {
        assert!(
            self.size[0] > 0 && self.size[1] > 0,
            "the UI renderer needs a sized target"
        );
        let layers = layers.all();
        self.upload(&layers);
        self.prepare_groups(atlases);
        self.prepare_scenes(scenes, atlases);
        let image = Canvas::new(&self.device, self.size, self.format);
        let groups = self.layer_groups(&layers);
        self.paint_whole(encoder, &image.view, scenes, &groups);
        image.texture
    }

    pub(crate) fn read_color(
        &self,
        mut encoder: CommandEncoder,
        texture: &Texture,
    ) -> Result<(Vec<u8>, [u32; 2], TextureFormat), String> {
        let [width, height] = self.size;
        let padded = (width * 4).div_ceil(READBACK_ALIGNMENT) * READBACK_ALIGNMENT;
        let bytes = u64::from(padded) * u64::from(height);
        let limit = self.device.limits().max_buffer_size;
        if bytes > limit {
            return Err(format!(
                "the interface readback needs {:.1} MiB and the device limits one buffer to {:.1} MiB",
                bytes as f64 / (1u64 << 20) as f64,
                limit as f64 / (1u64 << 20) as f64
            ));
        }
        let buffer = self.device.create_buffer(&BufferDescriptor {
            label: Some("grana.ui.readback"),
            size: bytes,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            TexelCopyBufferInfo {
                buffer: &buffer,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let submitted = self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        grana_gpu::drain(&self.device, Some(submitted))?;
        match receiver.recv() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                return Err(format!(
                    "the graphics device dropped the interface staging buffer: {error}"
                ));
            }
            Err(_) => return Err("the interface mapping callback reported no result".to_string()),
        }
        let Ok(data) = slice.get_mapped_range() else {
            return Err("the graphics device dropped the interface readback".to_string());
        };
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height {
            let start = (row * padded) as usize;
            pixels.extend_from_slice(&data[start..start + (width * 4) as usize]);
        }
        drop(data);
        buffer.unmap();
        Ok((pixels, [width, height], self.format))
    }

    fn upload(&mut self, layers: &[&LayerBuffer; SLOTS]) -> bool {
        self.filter_content(layers[0]);
        let mut changed = false;
        for index in 0..SLOTS {
            if self.revisions[index] == layers[index].revision {
                continue;
            }
            if index == 0 {
                self.upload_content();
            } else {
                self.buffers.buffers[index].upload(
                    &self.device,
                    &self.queue,
                    "grana.ui.instances",
                    layers[index],
                );
            }
            self.revisions[index] = layers[index].revision;
            changed = true;
        }
        changed
    }

    fn upload_content(&mut self) {
        if self.filtered.content.is_empty() {
            return;
        }
        let total = self.filtered.content.len();
        if self.buffers.buffers[0].capacity < total {
            self.buffers.buffers[0].capacity = total.next_power_of_two().max(MINIMUM_INSTANCES);
            self.buffers.buffers[0].buffer = instance_buffer(
                &self.device,
                "grana.ui.instances.content",
                self.buffers.buffers[0].capacity,
            );
            self.buffers.buffers[0].generation = self.buffers.buffers[0].generation.wrapping_add(1);
        }
        self.queue.write_buffer(
            &self.buffers.buffers[0].buffer,
            0,
            bytemuck::cast_slice(&self.filtered.content),
        );
    }

    fn layer_groups<'a>(
        &'a self,
        layers: &[&LayerBuffer; SLOTS],
    ) -> [(&'a BindGroup, usize); SLOTS] {
        std::array::from_fn(|index| {
            let group = &self.ui_groups[index]
                .as_ref()
                .expect("the interface group is cached")
                .1;
            let count = match index {
                0 => self.filtered.content.len(),
                _ => layers[index].material.len(),
            };
            (group, count)
        })
    }

    fn paint_whole(
        &self,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        scenes: &[Option<&TextureView>],
        layers: &[(&BindGroup, usize)],
    ) {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("grana.ui.whole.pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: PassOperations {
                    load: LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        let (content, rest) = layers
            .split_first()
            .expect("the content layer heads the stack");
        self.paint_content(&mut pass, scenes, content.0);
        pass.set_pipeline(&self.ui);
        for (group, count) in rest {
            if *count == 0 {
                continue;
            }
            pass.set_bind_group(0, *group, &[]);
            pass.draw(0..6, 0..*count as u32);
        }
    }

    fn prepare_groups(&mut self, atlases: Atlases<'_>) {
        for slot in 0..SLOTS {
            let key = group_key(0, self.buffers.buffers[slot].generation, atlases);
            if self.ui_groups[slot]
                .as_ref()
                .is_some_and(|(held, _)| *held == key)
            {
                continue;
            }
            let group = self.ui_group(
                atlases,
                &self.dummy.clone(),
                &self.buffers.buffers[slot].buffer,
                &self.uniforms,
            );
            self.ui_groups[slot] = Some((key, group));
        }
    }

    fn filter_content(&mut self, content: &LayerBuffer) {
        if self.filtered.revision == content.revision {
            return;
        }
        self.filtered.revision = content.revision;
        let (content_instances, scene_instances, order) = partition(&content.material);
        self.filtered.content = content_instances;
        self.filtered.scenes = scene_instances;
        self.filtered.order = order;
        self.filtered.uploaded = false;
    }

    fn prepare_scenes(&mut self, scenes: &[Option<&TextureView>], atlases: Atlases<'_>) {
        if self.filtered.scenes.is_empty() {
            self.scene_groups.clear();
            return;
        }
        if self.scene_capacity < self.filtered.scenes.len() {
            self.scene_capacity = self
                .filtered
                .scenes
                .len()
                .next_power_of_two()
                .max(MINIMUM_INSTANCES);
            self.scene_instances = instance_buffer(
                &self.device,
                "grana.ui.instances.scene",
                self.scene_capacity,
            );
            self.scene_groups.clear();
        }
        self.queue.write_buffer(
            &self.scene_instances,
            0,
            bytemuck::cast_slice(&self.filtered.scenes),
        );
        let live = self
            .filtered
            .scenes
            .iter()
            .map(|instance| {
                let pane = instance.meta[2] as usize;
                let view = scenes.get(pane).copied().flatten();
                (
                    pane,
                    view.map_or(0, |view| view as *const TextureView as usize),
                )
            })
            .collect::<std::collections::HashSet<_>>();
        self.scene_groups.retain(|key, _| live.contains(key));
        for (pane, view_id) in live {
            if self.scene_groups.contains_key(&(pane, view_id)) {
                continue;
            }
            let view = scenes.get(pane).copied().flatten().unwrap_or(&self.dummy);
            let group = self.ui_group(atlases, view, &self.scene_instances, &self.uniforms);
            self.scene_groups.insert((pane, view_id), group);
        }
    }

    fn paint_content<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        scenes: &[Option<&TextureView>],
        content: &BindGroup,
    ) {
        for run in &self.filtered.order {
            match *run {
                Run::Content { first, end } => {
                    pass.set_pipeline(&self.ui);
                    pass.set_bind_group(0, content, &[]);
                    pass.draw(0..6, first..end);
                }
                Run::Scene { pane, first, end } => {
                    let view = scenes.get(pane).copied().flatten();
                    let view_id = view.map_or(0, |view| view as *const TextureView as usize);
                    let Some(group) = self.scene_groups.get(&(pane, view_id)) else {
                        continue;
                    };
                    pass.set_pipeline(&self.scene);
                    pass.set_bind_group(0, group, &[]);
                    pass.draw(0..6, first..end);
                }
            }
        }
    }

    fn region(&self) -> [u32; 4] {
        [0, 0, self.size[0], self.size[1]]
    }

    fn clip(&self, rect: [u32; 4]) -> [u32; 4] {
        let x = rect[0].min(self.size[0]);
        let y = rect[1].min(self.size[1]);
        let width = rect[2].min(self.size[0] - x);
        let height = rect[3].min(self.size[1] - y);
        [x, y, width, height]
    }

    fn paint_layers(
        &self,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        scenes: &[Option<&TextureView>],
        layers: &[(&BindGroup, usize)],
        scissors: &[[u32; 4]],
        erase: bool,
    ) {
        if !erase && layers.iter().all(|(_, count)| *count == 0) && self.filtered.scenes.is_empty()
        {
            return;
        }
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("grana.ui.pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: PassOperations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        for scissor in scissors {
            if erase {
                pass.set_pipeline(&self.erase);
                pass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
                pass.draw(0..3, 0..1);
            }
            pass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
            let (content, rest) = layers
                .split_first()
                .expect("the content layer heads the stack");
            self.paint_content(&mut pass, scenes, content.0);
            pass.set_pipeline(&self.ui);
            for (group, count) in rest {
                if *count == 0 {
                    continue;
                }
                pass.set_bind_group(0, *group, &[]);
                pass.draw(0..6, 0..*count as u32);
            }
        }
    }

    pub fn paint_figure(
        &mut self,
        encoder: &mut CommandEncoder,
        figure: Figure<'_>,
        atlas: &Atlas,
        images: &ImageAtlas,
    ) {
        let Figure {
            target: target_view,
            size,
            scale,
            instances,
        } = figure;
        if instances.is_empty() {
            return;
        }
        if self.figure_capacity < instances.len() {
            self.figure_capacity = instances.len().next_power_of_two().max(MINIMUM_INSTANCES);
            self.figure_instances = instance_buffer(
                &self.device,
                "grana.ui.instances.figure",
                self.figure_capacity,
            );
        }
        self.queue
            .write_buffer(&self.figure_instances, 0, bytemuck::cast_slice(instances));
        let uniforms = Uniforms {
            viewport: [size[0] as f32, size[1] as f32],
            scale,
            padding: 0.0,
        };
        self.queue
            .write_buffer(&self.figure_uniforms, 0, bytemuck::bytes_of(&uniforms));
        let scene = &self.dummy;
        let group = self.ui_group(
            Atlases {
                glyphs: atlas,
                images,
            },
            scene,
            &self.figure_instances,
            &self.figure_uniforms,
        );
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("grana.ui.figure.pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target_view,
                depth_slice: None,
                resolve_target: None,
                ops: PassOperations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.figure);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..6, 0..instances.len() as u32);
    }

    fn blit_group(&self, source: &TextureView) -> BindGroup {
        self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.ui.blit.group"),
            layout: &self.blit_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(source),
            }],
        })
    }

    fn ui_group(
        &self,
        atlases: Atlases<'_>,
        scene: &TextureView,
        instances: &Buffer,
        uniforms: &Buffer,
    ) -> BindGroup {
        self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.ui.group"),
            layout: &self.ui_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: instances.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::TextureView(scene),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::Sampler(&self.sampler),
                },
                BindGroupEntry {
                    binding: 4,
                    resource: BindingResource::TextureView(atlases.glyphs.view()),
                },
                BindGroupEntry {
                    binding: 5,
                    resource: BindingResource::Sampler(atlases.glyphs.sampler()),
                },
                BindGroupEntry {
                    binding: 6,
                    resource: BindingResource::TextureView(atlases.images.view()),
                },
                BindGroupEntry {
                    binding: 7,
                    resource: BindingResource::Sampler(atlases.images.sampler()),
                },
            ],
        })
    }
}

fn group_key(scene: usize, instances: u64, atlases: Atlases<'_>) -> u64 {
    let mut key = 0xcbf2_9ce4_8422_2325u64;
    for value in [
        scene as u64,
        instances,
        atlases.glyphs.view() as *const TextureView as usize as u64,
        atlases.images.generation(),
    ] {
        key = (key ^ value).wrapping_mul(0x0000_0100_0000_01b3);
    }
    key
}

fn texture_entry(binding: u32) -> BindGroupLayoutEntry {
    layout::texture(binding, ShaderStages::FRAGMENT)
}

fn sampler_entry(binding: u32) -> BindGroupLayoutEntry {
    layout::sampler(binding, ShaderStages::FRAGMENT)
}

fn instance_buffer(device: &Device, label: &str, capacity: usize) -> Buffer {
    grana_gpu::storage_buffer::<Instance>(device, label, capacity)
}

fn dummy(device: &Device) -> TextureView {
    device
        .create_texture(&TextureDescriptor {
            label: Some("grana.ui.dummy"),
            size: Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&TextureViewDescriptor::default())
}

fn fullscreen(
    encoder: &mut CommandEncoder,
    pipeline: &RenderPipeline,
    group: &BindGroup,
    target: &TextureView,
    load: LoadOp<wgpu::Color>,
) {
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some("grana.ui.fullscreen.pass"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: PassOperations {
                load,
                store: StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}

fn fullscreen_pipeline(
    device: &Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &ShaderModule,
    fragment: &str,
    format: TextureFormat,
    pipelines: &Pipelines,
) -> RenderPipeline {
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: pipelines.cache(),
    })
}

fn instance_pipeline(
    device: &Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &ShaderModule,
    format: TextureFormat,
    blend: BlendState,
    pipelines: &Pipelines,
) -> RenderPipeline {
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format,
                blend: Some(blend),
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: pipelines.cache(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(kind: u32, pane: u32) -> Instance {
        Instance {
            rect: [0.0; 4],
            corners: [0.0; 4],
            color: [1.0; 4],
            color2: [0.0; 4],
            uv: [0.0; 4],
            clip: [0.0; 4],
            clip_corners: [0.0; 4],
            meta: [kind, 0, pane, 0],
            extra: [0.0; 4],
        }
    }

    #[test]
    fn partition_keeps_scene_runs_between_the_content_that_frames_them() {
        let surface = crate::paint::KIND_SURFACE;
        let scene = crate::paint::KIND_SCENE;
        let material = [
            instance(surface, 0),
            instance(scene, 0),
            instance(scene, 0),
            instance(surface, 0),
            instance(scene, 1),
            instance(surface, 0),
        ];
        let (content, scenes, order) = partition(&material);
        assert_eq!(
            content.len(),
            3,
            "the backdrop and its successors stay content"
        );
        assert_eq!(scenes.len(), 3, "every pane quad stays a scene");
        assert_eq!(
            order,
            [
                Run::Content { first: 0, end: 1 },
                Run::Scene {
                    pane: 0,
                    first: 0,
                    end: 2
                },
                Run::Content { first: 1, end: 2 },
                Run::Scene {
                    pane: 1,
                    first: 2,
                    end: 3
                },
                Run::Content { first: 2, end: 3 },
            ],
            "a scene draws after the backdrop that precedes it and before what follows"
        );
    }
}
