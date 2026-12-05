use grana_gpu::Pipelines;
use wgpu::{
    BindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState, ColorTargetState,
    ColorWrites, CommandEncoder, CompareFunction, DepthStencilState, Device, FragmentState, LoadOp,
    MultisampleState, Operations, PipelineLayout, PrimitiveState, RenderPass,
    RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor,
    ShaderModuleDescriptor, ShaderSource, StencilState, StoreOp, TextureView, VertexState,
};

use crate::layout::Layouts;
use crate::target::{
    DEPTH_FORMAT, PICK_FORMAT, SCENE_FORMAT, VOLUME_AMBIENT_FORMAT, VOLUME_NORMAL_FORMAT,
    VOLUME_RADIANCE_FORMAT, VOLUME_SURFACE_FORMAT,
};

const MARCH: &str = concat!(
    include_str!("shader/screen.wgsl"),
    "\n",
    include_str!("shader/scene.wgsl"),
    "\n",
    include_str!("shader/color.wgsl"),
    "\n",
    include_str!("shader/geometry.wgsl"),
    "\n",
    include_str!("shader/brdf.wgsl"),
    "\n",
    include_str!("shader/brick.wgsl"),
    "\n",
    include_str!("shader/volume_sample.wgsl"),
    "\n",
    include_str!("shader/tau_codec.wgsl"),
    "\n",
    include_str!("shader/shadow_sample.wgsl"),
    "\n",
    include_str!("shader/optical.wgsl"),
    "\n",
    include_str!("shader/peak.wgsl"),
    "\n",
    include_str!("shader/solid.wgsl"),
    "\n",
    include_str!("shader/shade.wgsl"),
    "\n",
    include_str!("shader/occupancy.wgsl"),
    "\n",
    include_str!("shader/volume_walk.wgsl"),
    "\n",
    include_str!("shader/ray.wgsl"),
    "\n",
    include_str!("shader/march.wgsl"),
    "\n",
    include_str!("shader/volume_carry.wgsl"),
    "\n",
    include_str!("shader/volume_sweep.wgsl")
);

fn march_shader(mip: bool) -> String {
    format!(
        "enable wgpu_binding_array;\nconst MIP: bool = {mip};\nconst SAMPLE_PRIOR: f32 = {:.1};\n{MARCH}",
        crate::sweep::SAMPLE_PRIOR as f32
    )
}

const COMPOSITE: &str = concat!(
    include_str!("shader/screen.wgsl"),
    "\n",
    include_str!("shader/scene.wgsl"),
    "\n",
    include_str!("shader/peak.wgsl"),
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
    include_str!("shader/scene.wgsl"),
    "\n",
    include_str!("shader/brick.wgsl"),
    "\n",
    include_str!("shader/volume_sample.wgsl"),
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
    march: RenderPipeline,
    sweep: RenderPipeline,
    sweep_projection: Option<RenderPipeline>,
    projection: Option<RenderPipeline>,
    composite: RenderPipeline,
    slice: RenderPipeline,
    pick: RenderPipeline,
}

#[derive(Clone, Copy)]
pub(crate) enum March {
    Assured,
    Sweep,
}

pub(crate) struct MarchFrame<'a> {
    pub radiance: &'a TextureView,
    pub ambient: &'a TextureView,
    pub surface: &'a TextureView,
    pub normal: &'a TextureView,
    pub scene: &'a BindGroup,
    pub level: &'a BindGroup,
    pub atlas: &'a BindGroup,
    pub object: &'a BindGroup,
    pub occupancy: &'a BindGroup,
    pub shadow: &'a BindGroup,
    pub carry: &'a BindGroup,
    pub peak: &'a BindGroup,
    pub march: March,
    pub projection: bool,
}

pub(crate) struct PickFrame<'a> {
    pub scene: &'a BindGroup,
    pub level: &'a BindGroup,
    pub atlas: &'a BindGroup,
    pub object: &'a BindGroup,
    pub occupancy: &'a BindGroup,
    pub shadow: &'a BindGroup,
    pub carry: &'a BindGroup,
    pub peak: &'a BindGroup,
}

pub(crate) struct CompositeFrame<'a> {
    pub target: &'a TextureView,
    pub region: [u32; 4],
    pub scene: &'a BindGroup,
    pub volume: &'a BindGroup,
    pub occlusion: &'a BindGroup,
    pub oit: &'a BindGroup,
    pub peak: &'a BindGroup,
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
        let march = pipeline(
            device,
            &layouts.volume_march,
            pipelines,
            Spec {
                label: "grana.volume.march",
                fragment: "fs_main",
                source: &march_shader(false),
                targets: &[
                    (VOLUME_RADIANCE_FORMAT, None),
                    (VOLUME_SURFACE_FORMAT, None),
                    (VOLUME_NORMAL_FORMAT, None),
                    (VOLUME_AMBIENT_FORMAT, None),
                ],
                depth: None,
            },
        );
        let projection = None;
        let sweep_projection = None;
        let sweep = pipeline(
            device,
            &layouts.volume_march,
            pipelines,
            Spec {
                label: "grana.volume.sweep",
                fragment: "fs_sweep",
                source: &march_shader(false),
                targets: &[
                    (VOLUME_RADIANCE_FORMAT, None),
                    (VOLUME_SURFACE_FORMAT, None),
                    (VOLUME_NORMAL_FORMAT, None),
                    (VOLUME_AMBIENT_FORMAT, None),
                ],
                depth: None,
            },
        );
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
                source: &march_shader(false),
                targets: &[(PICK_FORMAT, None)],
                depth: Some(depth_state(true, CompareFunction::LessEqual)),
            },
        );
        Self {
            march,
            sweep,
            sweep_projection,
            projection,
            composite,
            slice,
            pick,
        }
    }

    pub fn projection(&mut self, device: &Device, layouts: &Layouts, pipelines: &Pipelines) {
        if self.projection.is_some() {
            return;
        }
        self.projection = Some(pipeline(
            device,
            &layouts.volume_march,
            pipelines,
            Spec {
                label: "grana.volume.projection",
                fragment: "fs_main",
                source: &march_shader(true),
                targets: &[
                    (VOLUME_RADIANCE_FORMAT, None),
                    (VOLUME_SURFACE_FORMAT, None),
                    (VOLUME_NORMAL_FORMAT, None),
                    (VOLUME_AMBIENT_FORMAT, None),
                ],
                depth: None,
            },
        ));
        self.sweep_projection = Some(pipeline(
            device,
            &layouts.volume_march,
            pipelines,
            Spec {
                label: "grana.volume.sweep.projection",
                fragment: "fs_sweep",
                source: &march_shader(true),
                targets: &[
                    (VOLUME_RADIANCE_FORMAT, None),
                    (VOLUME_SURFACE_FORMAT, None),
                    (VOLUME_NORMAL_FORMAT, None),
                    (VOLUME_AMBIENT_FORMAT, None),
                ],
                depth: None,
            },
        ));
    }

    pub fn march(&self, encoder: &mut CommandEncoder, region: [u32; 4], frame: MarchFrame<'_>) {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("grana.volume.march.pass"),
            color_attachments: &[
                Some(load(frame.radiance)),
                Some(load(frame.surface)),
                Some(load(frame.normal)),
                Some(load(frame.ambient)),
            ],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        crate::target::viewport(&mut pass, region);
        pass.set_pipeline(match (frame.march, frame.projection) {
            (March::Sweep, true) => self
                .sweep_projection
                .as_ref()
                .expect("a projection sweep builds its own pipeline"),
            (March::Sweep, false) => &self.sweep,
            (March::Assured, true) => self
                .projection
                .as_ref()
                .expect("a projection frame builds its own pipeline"),
            (March::Assured, false) => &self.march,
        });
        pass.set_bind_group(0, frame.scene, &[]);
        pass.set_bind_group(1, frame.level, &[]);
        pass.set_bind_group(2, frame.atlas, &[]);
        pass.set_bind_group(3, frame.object, &[]);
        pass.set_bind_group(4, frame.carry, &[]);
        pass.set_bind_group(5, frame.occupancy, &[]);
        pass.set_bind_group(6, frame.shadow, &[]);
        pass.set_bind_group(7, frame.peak, &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn pick(&self, pass: &mut RenderPass<'_>, frame: PickFrame<'_>) {
        pass.set_pipeline(&self.pick);
        pass.set_bind_group(0, frame.scene, &[]);
        pass.set_bind_group(1, frame.level, &[]);
        pass.set_bind_group(2, frame.atlas, &[]);
        pass.set_bind_group(3, frame.object, &[]);
        pass.set_bind_group(4, frame.carry, &[]);
        pass.set_bind_group(5, frame.occupancy, &[]);
        pass.set_bind_group(6, frame.shadow, &[]);
        pass.set_bind_group(7, frame.peak, &[]);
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
        pass.set_bind_group(2, frame.occlusion, &[]);
        pass.set_bind_group(4, frame.oit, &[]);
        pass.set_bind_group(5, frame.peak, &[]);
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
