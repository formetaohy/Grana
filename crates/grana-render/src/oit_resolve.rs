use grana_gpu::Pipelines;
use wgpu::{
    BindGroup, ColorTargetState, ColorWrites, CommandEncoder, Device, FragmentState, LoadOp,
    MultisampleState, Operations, PrimitiveState, RenderPassColorAttachment, RenderPassDescriptor,
    RenderPipeline, RenderPipelineDescriptor, ShaderModuleDescriptor, ShaderSource, StoreOp,
    TextureView, VertexState,
};

use crate::layout::Layouts;
use crate::target::SCENE_FORMAT;
use crate::volume::BLEND;

fn resolve_core() -> String {
    [
        include_str!("shader/sobol.wgsl"),
        include_str!("shader/scene.wgsl"),
        &grana_volume::lod_shader(),
        include_str!("shader/oit_key.wgsl"),
        include_str!("shader/oit_layers.wgsl"),
        include_str!("shader/oit_resolve.wgsl"),
    ]
    .join("\n")
}

fn resolve_shader() -> String {
    format!("{}{}", crate::oit::prelude(), resolve_core())
}

pub(crate) struct OitResolve {
    pipeline: RenderPipeline,
}

impl OitResolve {
    pub fn new(device: &Device, layouts: &Layouts, pipelines: &Pipelines) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.oit.resolve"),
            source: ShaderSource::Wgsl(resolve_shader().into()),
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.oit.resolve"),
            layout: Some(&layouts.oit_resolve),
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: SCENE_FORMAT,
                    blend: Some(BLEND),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        Self { pipeline }
    }

    pub fn draw(
        &self,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        region: [u32; 4],
        scene: &BindGroup,
        oit: &BindGroup,
    ) {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("grana.oit.resolve.pass"),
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
        crate::target::viewport(&mut pass, region);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(4, oit, &[]);
        pass.draw(0..3, 0..1);
    }
}
