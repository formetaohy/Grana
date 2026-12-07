use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use grana_gpu::Pipelines;
use grana_gpu::layout::{sampler, texture};
use wgpu::{
    AddressMode, BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout,
    BindGroupLayoutDescriptor, BlendComponent, BlendFactor, BlendOperation, BlendState, Buffer,
    BufferUsages, ColorTargetState, ColorWrites, CommandEncoder, Device, Extent3d, FilterMode,
    FragmentState, LoadOp, MultisampleState, Operations, Origin3d, PipelineLayoutDescriptor,
    PrimitiveState, Queue, RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline,
    RenderPipelineDescriptor, Sampler, SamplerDescriptor, ShaderModuleDescriptor, ShaderSource,
    ShaderStages, StoreOp, TexelCopyBufferLayout, TexelCopyTextureInfo, TextureDescriptor,
    TextureDimension, TextureFormat, TextureUsages, TextureView, TextureViewDescriptor,
    VertexBufferLayout, VertexState, VertexStepMode,
};

use crate::schema::{Digest, Overlay};
use crate::target::SCENE_FORMAT;

const SHADER: &str = include_str!("shader/overlay.wgsl");

const SHEET_FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;

const ROW_ALIGNMENT: u32 = 256;

const UVS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

const CORNERS: [usize; 6] = [0, 1, 2, 0, 2, 3];

const ADDITIVE: BlendState = BlendState {
    color: BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::One,
        operation: BlendOperation::Add,
    },
    alpha: BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::One,
        operation: BlendOperation::Add,
    },
};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Vertex {
    position: [f32; 3],
    uv: [f32; 2],
    tint: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Camera {
    view_projection: [[f32; 4]; 4],
}

const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x4];

struct Sheet {
    group: BindGroup,
    bytes: u64,
}

struct Draw {
    sheet: u64,
    first: u32,
}

pub(crate) struct Overlays {
    pipeline: RenderPipeline,
    layout: BindGroupLayout,
    sampler: Sampler,
    sheets: HashMap<u64, Sheet>,
    draws: Vec<Draw>,
    vertices: Vec<Vertex>,
    buffer: Option<Buffer>,
    capacity: usize,
    stamp: u64,
    camera: Buffer,
    camera_group: BindGroup,
}

impl Overlays {
    pub fn new(device: &Device, pipelines: &Pipelines) -> Self {
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.overlay.layout"),
            entries: &[
                texture(0, ShaderStages::FRAGMENT),
                sampler(1, ShaderStages::FRAGMENT),
            ],
        });
        let camera_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.overlay.camera.layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.overlay.pipeline.layout"),
            bind_group_layouts: &[Some(&layout), Some(&camera_layout)],
            immediate_size: 0,
        });
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grana.overlay.camera"),
            size: size_of::<Camera>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.overlay.camera.group"),
            layout: &camera_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            }],
        });
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.overlay"),
            source: ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.overlay"),
            layout: Some(&pipeline_layout),
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(VertexBufferLayout {
                    array_stride: size_of::<Vertex>() as u64,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &ATTRIBUTES,
                })],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: SCENE_FORMAT,
                    blend: Some(ADDITIVE),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("grana.overlay.sampler"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        Self {
            pipeline,
            layout,
            sampler,
            sheets: HashMap::new(),
            draws: Vec::new(),
            vertices: Vec::new(),
            buffer: None,
            capacity: 0,
            stamp: 0,
            camera,
            camera_group,
        }
    }

    pub fn prepare(
        &mut self,
        device: &Device,
        queue: &Queue,
        upload: &mut crate::upload::Upload,
        overlays: &[Overlay<'_>],
        view_projection: Mat4,
    ) {
        upload.buffer(
            &self.camera,
            0,
            bytemuck::bytes_of(&Camera {
                view_projection: view_projection.to_cols_array_2d(),
            }),
        );
        let stamp = stamp(overlays);
        if self.stamp == stamp {
            return;
        }
        self.stamp = stamp;
        self.vertices.clear();
        self.draws.clear();
        if overlays.is_empty() {
            self.sheets.clear();
            return;
        }
        let layout = &self.layout;
        let sampler = &self.sampler;
        let mut kept = Vec::with_capacity(overlays.len());
        for overlay in overlays {
            let key = overlay.key();
            self.sheets
                .entry(key)
                .or_insert_with(|| sheet(device, queue, layout, sampler, overlay));
            kept.push(key);
            let first = u32::try_from(self.vertices.len()).expect("an overlay holds u32 vertices");
            let tint = [
                overlay.tint()[0],
                overlay.tint()[1],
                overlay.tint()[2],
                overlay.opacity(),
            ];
            for corner in CORNERS {
                self.vertices.push(Vertex {
                    position: overlay.corners()[corner],
                    uv: UVS[corner],
                    tint,
                });
            }
            self.draws.push(Draw { sheet: key, first });
        }
        self.sheets.retain(|key, _| kept.contains(key));
        let bytes = bytemuck::cast_slice(&self.vertices);
        if self.capacity < bytes.len() {
            self.capacity = bytes.len().next_power_of_two();
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("grana.overlay.vertices"),
                size: self.capacity as u64,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let buffer = self.buffer.as_ref().expect("the overlay buffer is sized");
        upload.buffer(buffer, 0, bytes);
    }

    pub fn bytes(&self) -> u64 {
        let sheets = self.sheets.values().map(|sheet| sheet.bytes).sum::<u64>();
        let vertices = self.buffer.as_ref().map_or(0, Buffer::size);
        self.camera.size() + vertices + sheets
    }

    pub fn draw(&self, encoder: &mut CommandEncoder, target: &TextureView, viewport: [u32; 4]) {
        let Some(buffer) = self.buffer.as_ref().filter(|_| !self.draws.is_empty()) else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("grana.overlay.pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        crate::target::viewport(&mut pass, viewport);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(1, &self.camera_group, &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        for draw in &self.draws {
            let Some(sheet) = self.sheets.get(&draw.sheet) else {
                continue;
            };
            pass.set_bind_group(0, &sheet.group, &[]);
            pass.draw(draw.first..draw.first + CORNERS.len() as u32, 0..1);
        }
    }
}

fn stamp(overlays: &[Overlay<'_>]) -> u64 {
    let mut digest = Digest::new();
    digest.mix(overlays.len() as u64);
    for overlay in overlays {
        digest.mix(overlay.digest());
    }
    digest.finish()
}

fn sheet(
    device: &Device,
    queue: &Queue,
    layout: &BindGroupLayout,
    sampler: &Sampler,
    overlay: &Overlay<'_>,
) -> Sheet {
    let [width, height] = overlay.size();
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("grana.overlay.sheet"),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: SHEET_FORMAT,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let row = width * 4;
    let stride = row.div_ceil(ROW_ALIGNMENT) * ROW_ALIGNMENT;
    let layout_of = |stride: u32| TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(stride),
        rows_per_image: Some(height),
    };
    let extent = Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let write = TexelCopyTextureInfo {
        texture: &texture,
        mip_level: 0,
        origin: Origin3d::ZERO,
        aspect: wgpu::TextureAspect::All,
    };
    if stride == row {
        queue.write_texture(write, overlay.pixels(), layout_of(row), extent);
    } else {
        let mut padded = vec![0u8; stride as usize * height as usize];
        for line in 0..height as usize {
            let from = line * row as usize;
            let to = line * stride as usize;
            padded[to..to + row as usize]
                .copy_from_slice(&overlay.pixels()[from..from + row as usize]);
        }
        queue.write_texture(write, &padded, layout_of(stride), extent);
    }
    let view = texture.create_view(&TextureViewDescriptor::default());
    let group = device.create_bind_group(&BindGroupDescriptor {
        label: Some("grana.overlay.group"),
        layout,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    Sheet {
        group,
        bytes: crate::target::bytes(SHEET_FORMAT, [width, height]),
    }
}
