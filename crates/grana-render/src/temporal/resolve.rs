use bytemuck::{Pod, Zeroable};
use grana_gpu::Pipelines;
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindingResource, Buffer,
    BufferDescriptor, BufferUsages, CommandEncoder, ComputePassDescriptor, ComputePipeline,
    ComputePipelineDescriptor, Device, PipelineLayoutDescriptor, ShaderModuleDescriptor,
    ShaderSource, ShaderStages,
};

use super::History;
use crate::layout::Layouts;

const SHADER: &str = concat!(
    include_str!("../shader/color.wgsl"),
    "\n",
    include_str!("../shader/settle_constants.wgsl"),
    "\n",
    include_str!("../shader/settle.wgsl"),
    "\n",
    include_str!("../shader/scene.wgsl"),
    "\n",
    include_str!("../shader/wavefront_control.wgsl"),
    "\n",
    include_str!("../shader/temporal.wgsl")
);

#[derive(Clone, Copy)]
pub(crate) struct State {
    pub(crate) valid: bool,
    pub(crate) measure: bool,
    pub(crate) ceiling: u32,
    pub(crate) exposure: f32,
    pub(crate) codes: f32,
    pub(crate) stream: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Uniforms {
    flags: [f32; 4],
    settle: [f32; 4],
    limit: [f32; 4],
    stream: [f32; 4],
}

pub(crate) struct Resolve {
    pipeline: ComputePipeline,
    layout: BindGroupLayout,
    uniforms: Buffer,
    stride: u64,
}

impl Resolve {
    pub(crate) fn new(device: &Device, layouts: &Layouts, pipelines: &Pipelines) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("grana.temporal.layout"),
            entries: &[
                grana_gpu::layout::uniform(0, ShaderStages::COMPUTE),
                grana_gpu::layout::texture(1, ShaderStages::COMPUTE),
                grana_gpu::layout::texel(2, ShaderStages::COMPUTE),
                storage_texture(3, wgpu::TextureFormat::Rgba32Float),
                grana_gpu::layout::texel(4, ShaderStages::COMPUTE),
                storage_texture(5, wgpu::TextureFormat::Rgba32Float),
                storage_texture(6, crate::target::SCENE_FORMAT),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.temporal.pipeline.layout"),
            bind_group_layouts: &[
                Some(&layouts.scene),
                Some(&layout),
                Some(&layouts.wavefront_stats),
                Some(&layouts.wavefront_read),
            ],
            immediate_size: 0,
        });
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.temporal"),
            source: ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("grana.temporal.resolve"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("cs_main"),
            compilation_options: Default::default(),
            cache: pipelines.cache(),
        });
        let stride = (size_of::<Uniforms>() as u64).next_multiple_of(256);
        let uniforms = device.create_buffer(&BufferDescriptor {
            label: Some("grana.temporal.uniforms"),
            size: stride * crate::table::SAMPLE_SLOTS as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            uniforms,
            stride,
        }
    }

    pub(crate) fn bind(
        &self,
        device: &Device,
        slot: usize,
        current: &wgpu::TextureView,
        history: &History,
    ) -> BindGroup {
        device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.temporal.group"),
            layout: &self.layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniforms,
                        offset: (slot % crate::table::SAMPLE_SLOTS) as u64 * self.stride,
                        size: wgpu::BufferSize::new(size_of::<Uniforms>() as u64),
                    }),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(current),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::TextureView(history.read_first()),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::TextureView(history.write_first()),
                },
                BindGroupEntry {
                    binding: 4,
                    resource: BindingResource::TextureView(history.read_second()),
                },
                BindGroupEntry {
                    binding: 5,
                    resource: BindingResource::TextureView(history.write_second()),
                },
                BindGroupEntry {
                    binding: 6,
                    resource: BindingResource::TextureView(history.resolved()),
                },
            ],
        })
    }

    pub(crate) fn write(&self, upload: &mut grana_gpu::Upload, slot: usize, state: State) {
        let uniforms = Uniforms {
            flags: [f32::from(u8::from(state.valid)), 0.0, 0.0, 0.0],
            settle: [
                f32::from(u8::from(state.measure)),
                state.exposure,
                state.codes,
                crate::residual::TARGET,
            ],
            limit: [state.ceiling as f32, crate::residual::TARGET, 0.0, 0.0],
            stream: [f32::from(u8::from(state.stream)), 0.0, 0.0, 0.0],
        };
        upload.buffer(
            &self.uniforms,
            (slot % crate::table::SAMPLE_SLOTS) as u64 * self.stride,
            bytemuck::bytes_of(&uniforms),
        );
    }

    pub(crate) fn encode(
        &self,
        encoder: &mut CommandEncoder,
        groups: [&BindGroup; 4],
        wavefront: &crate::wavefront::Wavefront,
    ) {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.temporal.resolve.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        for (index, group) in groups.iter().enumerate() {
            pass.set_bind_group(index as u32, *group, &[]);
        }
        pass.dispatch_workgroups_indirect(wavefront.indirect(), 0);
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
