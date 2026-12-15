use bytemuck::{Pod, Zeroable};
use grana_gpu::Pipelines;
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindingResource, Buffer, BufferDescriptor, BufferUsages, CommandEncoder, ComputePassDescriptor,
    ComputePipeline, ComputePipelineDescriptor, Device, PipelineLayoutDescriptor, ShaderStages,
};

use super::History;
use crate::layout::Layouts;
use crate::shader::Part;

const PARTS: &[Part] = &[Part::Scene, Part::Fragment(crate::shader::TEMPORAL)];

const TILE: u32 = 8;

#[derive(Clone, Copy)]
pub(crate) struct State<'a> {
    pub(crate) valid: bool,
    pub(crate) dirty: Option<(&'a [u32], [u32; 2])>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Uniforms {
    flags: [f32; 4],
    tiling: [u32; 4],
}

pub(crate) struct Resolve {
    pipeline: ComputePipeline,
    layout: BindGroupLayout,
    uniforms: Buffer,
}

impl Resolve {
    pub(crate) fn new(device: &Device, layouts: &Layouts, pipelines: &Pipelines) -> Self {
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.temporal.layout"),
            entries: &[
                grana_gpu::layout::uniform(0, ShaderStages::COMPUTE),
                grana_gpu::layout::texture(1, ShaderStages::COMPUTE),
                grana_gpu::layout::storage(2, ShaderStages::COMPUTE, false),
                grana_gpu::layout::storage(3, ShaderStages::COMPUTE, false),
                storage_texture(4, crate::target::SCENE_FORMAT),
                grana_gpu::layout::storage(5, ShaderStages::COMPUTE, true),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.temporal.pipeline.layout"),
            bind_group_layouts: &[Some(&layouts.scene), Some(&layout)],
            immediate_size: 0,
        });
        let module = crate::shader::module(device, "grana.temporal", PARTS);
        let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("grana.temporal.resolve"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("cs_main"),
            compilation_options: Default::default(),
            cache: pipelines.cache(),
        });
        let uniforms = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.uniforms"),
            size: size_of::<Uniforms>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            uniforms,
        }
    }

    pub(crate) fn bind(
        &self,
        device: &Device,
        current: &wgpu::TextureView,
        history: &History,
    ) -> BindGroup {
        device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.temporal.group"),
            layout: &self.layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: self.uniforms.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(current),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: history.mean().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: history.counts().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 4,
                    resource: BindingResource::TextureView(history.resolved()),
                },
                BindGroupEntry {
                    binding: 5,
                    resource: history.dirty().as_entire_binding(),
                },
            ],
        })
    }

    pub(crate) fn write(
        &self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        history: &History,
        state: State<'_>,
    ) {
        let (flags, tiling, words) = match state.dirty {
            Some((words, tiles)) => (
                [f32::from(u8::from(state.valid)), 1.0, 0.0, 0.0],
                [tiles[0], tiles[1], crate::temporal::TILE, 0],
                Some(words),
            ),
            None => (
                [f32::from(u8::from(state.valid)), 0.0, 0.0, 0.0],
                [0, 0, crate::temporal::TILE, 0],
                None,
            ),
        };
        let uniforms = Uniforms { flags, tiling };
        transfer.buffer(encoder, &self.uniforms, 0, bytemuck::bytes_of(&uniforms));
        match words {
            Some(words) => history.write_dirty(transfer, encoder, words),
            None => history.clear_dirty(transfer, encoder),
        }
    }

    pub(crate) fn encode(
        &self,
        encoder: &mut CommandEncoder,
        groups: [&BindGroup; 2],
        region: [u32; 4],
    ) {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.temporal.resolve.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        for (index, group) in groups.iter().enumerate() {
            pass.set_bind_group(index as u32, *group, &[]);
        }
        pass.dispatch_workgroups(region[2].div_ceil(TILE), region[3].div_ceil(TILE), 1);
    }
}

fn storage_texture(binding: u32, format: wgpu::TextureFormat) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    }
}
