use grana_gpu::Pipelines;
use wgpu::{
    BindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState, ColorTargetState,
    ColorWrites, CommandEncoder, CompareFunction, ComputePassDescriptor, ComputePipeline,
    ComputePipelineDescriptor, DepthStencilState, Device, FragmentState, LoadOp, MultisampleState,
    Operations, PipelineLayout, PrimitiveState, RenderPass, RenderPassColorAttachment,
    RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor, ShaderModuleDescriptor,
    ShaderSource, StencilState, StoreOp, TextureView, VertexState,
};

use crate::layout::Layouts;
use crate::target::{DEPTH_FORMAT, PICK_FORMAT, SCENE_FORMAT};

const MARCH_CORE: &str = concat!(
    include_str!("shader/screen.wgsl"),
    "\n",
    include_str!("shader/sobol.wgsl"),
    "\n",
    include_str!("shader/scene.wgsl"),
    "\n",
    include_str!("shader/color.wgsl"),
    "\n",
    include_str!("shader/settle_constants.wgsl"),
    "\n",
    include_str!("shader/settle.wgsl"),
    "\n",
    include_str!("shader/brdf.wgsl"),
    "\n",
    include_str!("shader/project.wgsl"),
    "\n",
    include_str!("shader/geometry.wgsl"),
    "\n",
    include_str!("shader/brick.wgsl"),
    "\n",
    include_str!("shader/volume_sample.wgsl"),
    "\n",
    include_str!("shader/occupancy.wgsl"),
    "\n",
    include_str!("shader/volume_walk.wgsl"),
    "\n",
    include_str!("shader/ray.wgsl"),
    "\n",
    include_str!("shader/march.wgsl")
);

fn march_compute_shader() -> String {
    format!(
        "enable wgpu_binding_array;\n{}{}{}",
        MARCH_CORE,
        include_str!("shader/wavefront_control.wgsl"),
        include_str!("shader/march_compute.wgsl")
    )
}

fn march_pick_shader() -> String {
    format!(
        "enable wgpu_binding_array;\n{}{}",
        MARCH_CORE,
        include_str!("shader/march_pick.wgsl")
    )
}

const WAVEFRONT: &str = concat!(
    include_str!("shader/sobol.wgsl"),
    "\n",
    include_str!("shader/scene.wgsl"),
    "\n",
    include_str!("shader/color.wgsl"),
    "\n",
    include_str!("shader/settle_constants.wgsl"),
    "\n",
    include_str!("shader/settle.wgsl"),
    "\n",
    include_str!("shader/wavefront_control.wgsl"),
    "\n",
    include_str!("shader/wavefront.wgsl")
);

const COMPOSITE: &str = concat!(
    include_str!("shader/screen.wgsl"),
    "\n",
    include_str!("shader/sobol.wgsl"),
    "\n",
    include_str!("shader/scene.wgsl"),
    "\n",
    include_str!("shader/oit_key.wgsl"),
    "\n",
    include_str!("shader/oit_layers.wgsl"),
    "\n",
    include_str!("shader/volume.wgsl")
);

fn composite_shader() -> String {
    format!("{}{}", crate::oit::prelude(), COMPOSITE)
}

const SLICE: &str = concat!(
    "enable wgpu_binding_array;\n",
    include_str!("shader/screen.wgsl"),
    "\n",
    include_str!("shader/sobol.wgsl"),
    "\n",
    include_str!("shader/scene.wgsl"),
    "\n",
    include_str!("shader/color.wgsl"),
    "\n",
    include_str!("shader/brdf.wgsl"),
    "\n",
    include_str!("shader/brick.wgsl"),
    "\n",
    include_str!("shader/volume_sample.wgsl"),
    "\n",
    include_str!("shader/project.wgsl"),
    "\n",
    include_str!("shader/slice.wgsl")
);

pub(crate) const BLEND: BlendState = BlendState {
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

pub(crate) struct VolumePass {
    fill: ComputePipeline,
    scan: ComputePipeline,
    evaluate: ComputePipeline,
    expand: ComputePipeline,
    march: ComputePipeline,
    composite: RenderPipeline,
    slice: RenderPipeline,
    pick: RenderPipeline,
}

pub(crate) struct MarchFrame<'a> {
    pub scene: &'a BindGroup,
    pub level: &'a BindGroup,
    pub atlas: &'a BindGroup,
    pub object: &'a BindGroup,
    pub occupancy: &'a BindGroup,
    pub lane: &'a BindGroup,
    pub wavefront: &'a crate::wavefront::Wavefront,
    pub march: &'a BindGroup,
}

pub(crate) struct PickFrame<'a> {
    pub scene: &'a BindGroup,
    pub level: &'a BindGroup,
    pub atlas: &'a BindGroup,
    pub object: &'a BindGroup,
    pub occupancy: &'a BindGroup,
    pub lane: &'a BindGroup,
}

pub(crate) struct CompositeFrame<'a> {
    pub target: &'a TextureView,
    pub region: [u32; 4],
    pub scene: &'a BindGroup,
    pub volume: &'a BindGroup,
    pub oit: &'a BindGroup,
    pub lane: &'a BindGroup,
}

pub(crate) struct SliceFrame<'a> {
    pub target: &'a TextureView,
    pub region: [u32; 4],
    pub scene: &'a BindGroup,
    pub level: &'a BindGroup,
    pub atlas: &'a BindGroup,
}

impl VolumePass {
    pub fn new(device: &Device, layouts: &Layouts, pipelines: &Pipelines) -> Self {
        let wavefront_module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.volume.wavefront"),
            source: ShaderSource::Wgsl(WAVEFRONT.into()),
        });
        let wavefront_pipeline = |entry: &'static str| {
            device.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&layouts.volume_wavefront),
                module: &wavefront_module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: pipelines.cache(),
            })
        };
        let fill = wavefront_pipeline("wavefront_fill");
        let scan = wavefront_pipeline("wavefront_scan");
        let evaluate = wavefront_pipeline("wavefront_evaluate");
        let expand = wavefront_pipeline("wavefront_expand");
        let march_module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.volume.march"),
            source: ShaderSource::Wgsl(march_compute_shader().into()),
        });
        let march = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("grana.volume.march"),
            layout: Some(&layouts.volume_march),
            module: &march_module,
            entry_point: Some("cs_main"),
            compilation_options: Default::default(),
            cache: pipelines.cache(),
        });
        let composite = pipeline(
            device,
            &layouts.volume_composite,
            pipelines,
            Spec {
                label: "grana.volume.composite",
                fragment: "fs_main",
                source: &composite_shader(),
                targets: &[(SCENE_FORMAT, Some(BLEND))],
                depth: None,
            },
        );
        let slice = pipeline(
            device,
            &layouts.volume_slice,
            pipelines,
            Spec {
                label: "grana.volume.slice",
                fragment: "fs_main",
                source: SLICE,
                targets: &[(SCENE_FORMAT, Some(BLEND))],
                depth: None,
            },
        );
        let pick = pipeline(
            device,
            &layouts.volume_march,
            pipelines,
            Spec {
                label: "grana.volume.pick",
                fragment: "fs_pick",
                source: &march_pick_shader(),
                targets: &[(PICK_FORMAT, None)],
                depth: Some(depth_state(true, CompareFunction::LessEqual)),
            },
        );
        Self {
            fill,
            scan,
            evaluate,
            expand,
            march,
            composite,
            slice,
            pick,
        }
    }

    pub fn fill(
        &self,
        encoder: &mut CommandEncoder,
        scene: &BindGroup,
        stats: &BindGroup,
        settle: &BindGroup,
        wavefront: &crate::wavefront::Wavefront,
    ) {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.wavefront.fill.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.fill);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, wavefront.build(), &[]);
        pass.set_bind_group(2, stats, &[]);
        pass.set_bind_group(3, settle, &[]);
        pass.dispatch_workgroups(wavefront.groups(), 1, 1);
        drop(pass);
        encoder.copy_buffer_to_buffer(
            wavefront.control(),
            0,
            wavefront.indirect(),
            0,
            crate::wavefront::CONTROL_BYTES,
        );
    }

    pub fn scan(
        &self,
        encoder: &mut CommandEncoder,
        scene: &BindGroup,
        stats: &BindGroup,
        settle: &BindGroup,
        wavefront: &crate::wavefront::Wavefront,
    ) {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.wavefront.evaluate.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.evaluate);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, wavefront.build(), &[]);
        pass.set_bind_group(2, stats, &[]);
        pass.set_bind_group(3, settle, &[]);
        pass.dispatch_workgroups(wavefront.tile_groups(), 1, 1);
        drop(pass);
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.wavefront.scan.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.scan);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, wavefront.build(), &[]);
        pass.set_bind_group(2, stats, &[]);
        pass.set_bind_group(3, settle, &[]);
        pass.dispatch_workgroups(1, 1, 1);
        drop(pass);
        encoder.copy_buffer_to_buffer(
            wavefront.control(),
            0,
            wavefront.indirect(),
            0,
            crate::wavefront::CONTROL_BYTES,
        );
        encoder.copy_buffer_to_buffer(
            wavefront.span(),
            0,
            wavefront.expanded(),
            0,
            crate::wavefront::CONTROL_BYTES,
        );
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.wavefront.expand.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.expand);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, wavefront.build(), &[]);
        pass.set_bind_group(2, stats, &[]);
        pass.set_bind_group(3, settle, &[]);
        pass.dispatch_workgroups_indirect(wavefront.expanded(), 0);
    }

    pub fn march(&self, encoder: &mut CommandEncoder, frame: MarchFrame<'_>) {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.volume.march.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.march);
        pass.set_bind_group(0, frame.scene, &[]);
        pass.set_bind_group(1, frame.level, &[]);
        pass.set_bind_group(2, frame.atlas, &[]);
        pass.set_bind_group(3, frame.object, &[]);
        pass.set_bind_group(4, frame.occupancy, &[]);
        pass.set_bind_group(5, frame.lane, &[]);
        pass.set_bind_group(6, frame.march, &[]);
        pass.dispatch_workgroups_indirect(frame.wavefront.indirect(), 0);
    }

    pub fn pick(&self, pass: &mut RenderPass<'_>, frame: PickFrame<'_>) {
        pass.set_pipeline(&self.pick);
        pass.set_bind_group(0, frame.scene, &[]);
        pass.set_bind_group(1, frame.level, &[]);
        pass.set_bind_group(2, frame.atlas, &[]);
        pass.set_bind_group(3, frame.object, &[]);
        pass.set_bind_group(4, frame.occupancy, &[]);
        pass.set_bind_group(5, frame.lane, &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn composite(&self, encoder: &mut CommandEncoder, frame: CompositeFrame<'_>) {
        let mut pass = color_pass(
            encoder,
            "grana.volume.composite.pass",
            frame.target,
            frame.region,
        );
        pass.set_pipeline(&self.composite);
        pass.set_bind_group(0, frame.scene, &[]);
        pass.set_bind_group(1, frame.volume, &[]);
        pass.set_bind_group(4, frame.oit, &[]);
        pass.set_bind_group(5, frame.lane, &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn draw_slice(&self, encoder: &mut CommandEncoder, frame: SliceFrame<'_>) {
        let mut pass = color_pass(
            encoder,
            "grana.volume.slice.pass",
            frame.target,
            frame.region,
        );
        pass.set_pipeline(&self.slice);
        pass.set_bind_group(0, frame.scene, &[]);
        pass.set_bind_group(1, frame.level, &[]);
        pass.set_bind_group(2, frame.atlas, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn color_pass<'a>(
    encoder: &'a mut CommandEncoder,
    label: &'static str,
    target: &'a TextureView,
    region: [u32; 4],
) -> wgpu::RenderPass<'a> {
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(load(target))],
        depth_stencil_attachment: None,
        ..Default::default()
    });
    crate::target::viewport(&mut pass, region);
    pass
}

fn load(view: &TextureView) -> RenderPassColorAttachment<'_> {
    RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: Operations {
            load: LoadOp::Load,
            store: StoreOp::Store,
        },
    }
}

struct Spec<'a> {
    label: &'a str,
    fragment: &'a str,
    source: &'a str,
    targets: &'a [(wgpu::TextureFormat, Option<BlendState>)],
    depth: Option<DepthStencilState>,
}

fn pipeline(
    device: &Device,
    layout: &PipelineLayout,
    pipelines: &Pipelines,
    spec: Spec<'_>,
) -> RenderPipeline {
    let Spec {
        label,
        fragment,
        source,
        targets,
        depth,
    } = spec;
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: Some(label),
        source: ShaderSource::Wgsl(source.into()),
    });
    let states = targets
        .iter()
        .map(|(format, blend)| {
            Some(ColorTargetState {
                format: *format,
                blend: *blend,
                write_mask: ColorWrites::ALL,
            })
        })
        .collect::<Vec<_>>();
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: depth,
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: &shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &states,
        }),
        multiview_mask: None,
        cache: pipelines.cache(),
    })
}

pub(crate) fn depth_state(write: bool, compare: CompareFunction) -> DepthStencilState {
    DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}
