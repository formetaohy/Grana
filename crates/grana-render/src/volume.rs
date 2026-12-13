use grana_gpu::Pipelines;
use wgpu::{
    BindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState, ColorTargetState,
    ColorWrites, CommandEncoder, CompareFunction, ComputePassDescriptor, ComputePipeline,
    ComputePipelineDescriptor, DepthStencilState, Device, FragmentState, LoadOp, MultisampleState,
    Operations, PipelineLayout, PrimitiveState, RenderPass, RenderPassColorAttachment,
    RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor, StencilState, StoreOp,
    TextureView, VertexState,
};

use crate::layout::Layouts;
use crate::shader::Part;
use crate::target::{DEPTH_FORMAT, PICK_FORMAT, SCENE_FORMAT};

const MARCH_CORE: &[Part] = &[
    Part::Fragment(crate::shader::SCREEN),
    Part::Fragment(crate::shader::SOBOL),
    Part::Fragment(crate::shader::SCENE),
    Part::Fragment(crate::shader::COLOR),
    Part::Fragment(crate::shader::SETTLE_CONSTANTS),
    Part::Fragment(crate::shader::SETTLE),
    Part::Fragment(crate::shader::BRDF),
    Part::Fragment(crate::shader::PROJECT),
    Part::Fragment(crate::shader::LANE),
    Part::Fragment(crate::shader::GEOMETRY),
    Part::Lod,
    Part::Fragment(crate::shader::BRICK),
    Part::Occupancy,
    Part::Fragment(crate::shader::VOLUME_SAMPLE),
    Part::Fragment(crate::shader::OCCUPANCY),
    Part::Fragment(crate::shader::VOLUME_WALK),
    Part::Fragment(crate::shader::RAY),
    Part::Fragment(crate::shader::WAVEFRONT_CONTROL),
    Part::Fragment(crate::shader::MARCH),
];

const WAVEFRONT_PARTS: &[Part] = &[
    Part::Fragment(crate::shader::SOBOL),
    Part::Fragment(crate::shader::SCENE),
    Part::Fragment(crate::shader::COLOR),
    Part::Fragment(crate::shader::SETTLE_CONSTANTS),
    Part::Fragment(crate::shader::SETTLE),
    Part::Fragment(crate::shader::WAVEFRONT_CONTROL),
    Part::Lod,
    Part::Fragment(crate::shader::WAVEFRONT),
];

const SLICE_PARTS: &[Part] = &[
    Part::Fragment("enable wgpu_binding_array;\n"),
    Part::Fragment(crate::shader::SCREEN),
    Part::Fragment(crate::shader::SOBOL),
    Part::Fragment(crate::shader::SCENE),
    Part::Fragment(crate::shader::COLOR),
    Part::Fragment(crate::shader::BRDF),
    Part::Lod,
    Part::Fragment(crate::shader::BRICK),
    Part::Occupancy,
    Part::Fragment(crate::shader::VOLUME_SAMPLE),
    Part::Fragment(crate::shader::PROJECT),
    Part::Fragment(crate::shader::SLICE),
];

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
    reset: ComputePipeline,
    compact: ComputePipeline,
    finalize: ComputePipeline,
    invalidate: ComputePipeline,
    reunite: ComputePipeline,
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
    pub compose: &'a BindGroup,
    pub indirect: &'a wgpu::Buffer,
}

pub(crate) struct SliceFrame<'a> {
    pub target: &'a TextureView,
    pub region: [u32; 4],
    pub scene: &'a BindGroup,
    pub level: &'a BindGroup,
    pub atlas: &'a BindGroup,
}

impl VolumePass {
    pub(crate) fn new(device: &Device, layouts: &Layouts, pipelines: &Pipelines) -> Self {
        let wavefront_module =
            crate::shader::module(device, "grana.volume.wavefront", WAVEFRONT_PARTS);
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
        let reset = wavefront_pipeline("wavefront_reset");
        let compact = wavefront_pipeline("wavefront_compact");
        let finalize = wavefront_pipeline("wavefront_finalize");
        let invalidate = wavefront_pipeline("wavefront_invalidate");
        let reunite = wavefront_pipeline("wavefront_reunite");
        let mut march_parts = vec![Part::Raw("enable wgpu_binding_array;\n")];
        march_parts.extend_from_slice(MARCH_CORE);
        march_parts.extend_from_slice(&[Part::Raw(crate::shader::MARCH_COMPUTE)]);
        let march_module = crate::shader::module(device, "grana.volume.march", &march_parts);
        let march = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("grana.volume.march"),
            layout: Some(&layouts.volume_march),
            module: &march_module,
            entry_point: Some("cs_main"),
            compilation_options: Default::default(),
            cache: pipelines.cache(),
        });
        let prelude = crate::oit::prelude();
        let composite = pipeline(
            device,
            &layouts.volume_composite,
            pipelines,
            Spec {
                label: "grana.volume.composite",
                vertex: "vs_compose",
                fragment: "fs_main",
                strip: true,
                parts: &[
                    Part::Raw(&prelude),
                    Part::Fragment(crate::shader::SCREEN),
                    Part::Fragment(crate::shader::SOBOL),
                    Part::Fragment(crate::shader::SCENE),
                    Part::Fragment(crate::shader::COLOR),
                    Part::Fragment(crate::shader::SETTLE_CONSTANTS),
                    Part::Fragment(crate::shader::PROJECT),
                    Part::Fragment(crate::shader::LANE),
                    Part::Fragment(crate::shader::OIT_KEY),
                    Part::Fragment(crate::shader::OIT_LAYERS),
                    Part::Lod,
                    Part::Fragment(crate::shader::WAVEFRONT_CONTROL),
                    Part::Fragment(crate::shader::VOLUME),
                ],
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
                vertex: "vs_main",
                fragment: "fs_main",
                strip: false,
                parts: SLICE_PARTS,
                targets: &[(SCENE_FORMAT, Some(BLEND))],
                depth: None,
            },
        );
        let mut pick_parts = vec![Part::Raw("enable wgpu_binding_array;\n")];
        pick_parts.extend_from_slice(MARCH_CORE);
        pick_parts.push(Part::Raw(crate::shader::MARCH_PICK));
        let pick = pipeline(
            device,
            &layouts.volume_pick,
            pipelines,
            Spec {
                label: "grana.volume.pick",
                vertex: "vs_main",
                fragment: "fs_pick",
                strip: false,
                parts: &pick_parts,
                targets: &[(PICK_FORMAT, None)],
                depth: Some(depth_state(true, CompareFunction::LessEqual)),
            },
        );
        Self {
            fill,
            reset,
            compact,
            finalize,
            invalidate,
            reunite,
            march,
            composite,
            slice,
            pick,
        }
    }

    pub(crate) fn reunite(
        &self,
        encoder: &mut CommandEncoder,
        scene: &BindGroup,
        stats: &BindGroup,
        settle: &BindGroup,
        wavefront: &crate::wavefront::Wavefront,
    ) {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.wavefront.reunite.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.reunite);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, wavefront.build(), &[]);
        pass.set_bind_group(2, stats, &[]);
        pass.set_bind_group(3, settle, &[]);
        pass.dispatch_workgroups(wavefront.pixel_groups(), 1, 1);
    }

    pub(crate) fn invalidate(
        &self,
        encoder: &mut CommandEncoder,
        scene: &BindGroup,
        stats: &BindGroup,
        settle: &BindGroup,
        wavefront: &crate::wavefront::Wavefront,
    ) {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.wavefront.invalidate.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.invalidate);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, wavefront.build(), &[]);
        pass.set_bind_group(2, stats, &[]);
        pass.set_bind_group(3, settle, &[]);
        pass.dispatch_workgroups(wavefront.tile_groups(), 1, 1);
    }

    pub(crate) fn fill(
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
        pass.dispatch_workgroups(1, 1, 1);
        drop(pass);
        wavefront.publish(encoder);
    }

    pub(crate) fn scan(
        &self,
        encoder: &mut CommandEncoder,
        scene: &BindGroup,
        stats: &BindGroup,
        settle: &BindGroup,
        wavefront: &crate::wavefront::Wavefront,
    ) {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.wavefront.reset.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.reset);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, wavefront.build(), &[]);
        pass.set_bind_group(2, stats, &[]);
        pass.set_bind_group(3, settle, &[]);
        pass.dispatch_workgroups(1, 1, 1);
        drop(pass);
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.wavefront.compact.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.compact);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, wavefront.build(), &[]);
        pass.set_bind_group(2, stats, &[]);
        pass.set_bind_group(3, settle, &[]);
        pass.dispatch_workgroups(wavefront.tile_groups(), 1, 1);
        drop(pass);
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.wavefront.finalize.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.finalize);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(1, wavefront.build(), &[]);
        pass.set_bind_group(2, stats, &[]);
        pass.set_bind_group(3, settle, &[]);
        pass.dispatch_workgroups(1, 1, 1);
        drop(pass);
        wavefront.publish(encoder);
    }

    pub(crate) fn march(&self, encoder: &mut CommandEncoder, frame: MarchFrame<'_>) {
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

    pub(crate) fn pick(&self, pass: &mut RenderPass<'_>, frame: PickFrame<'_>) {
        pass.set_pipeline(&self.pick);
        pass.set_bind_group(0, frame.scene, &[]);
        pass.set_bind_group(1, frame.level, &[]);
        pass.set_bind_group(2, frame.atlas, &[]);
        pass.set_bind_group(3, frame.object, &[]);
        pass.set_bind_group(4, frame.occupancy, &[]);
        pass.set_bind_group(5, frame.lane, &[]);
        pass.draw(0..3, 0..1);
    }

    pub(crate) fn composite(&self, encoder: &mut CommandEncoder, frame: CompositeFrame<'_>) {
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
        pass.set_bind_group(6, frame.compose, &[]);
        pass.draw_indirect(frame.indirect, crate::wavefront::DRAW_OFFSET);
    }

    pub(crate) fn draw_slice(&self, encoder: &mut CommandEncoder, frame: SliceFrame<'_>) {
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
    vertex: &'a str,
    fragment: &'a str,
    strip: bool,
    parts: &'a [Part<'a>],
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
        vertex,
        fragment,
        strip,
        parts,
        targets,
        depth,
    } = spec;
    let shader = crate::shader::module(device, label, parts);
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
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: PrimitiveState {
            topology: match strip {
                true => wgpu::PrimitiveTopology::TriangleStrip,
                false => wgpu::PrimitiveTopology::TriangleList,
            },
            ..PrimitiveState::default()
        },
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
