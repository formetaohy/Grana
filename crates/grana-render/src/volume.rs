use std::num::NonZeroU64;
use std::ops::Range;

use grana_gpu::Pipelines;
use grana_sync::Mutex;
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BlendComponent, BlendFactor,
    BlendOperation, BlendState, Buffer, BufferBinding, BufferDescriptor, BufferUsages,
    ColorTargetState, ColorWrites, CommandEncoder, CompareFunction, ComputePassDescriptor,
    ComputePipeline, ComputePipelineDescriptor, DepthStencilState, Device, FragmentState, LoadOp,
    MultisampleState, Operations, PipelineLayout, PrimitiveState, Queue, RenderPass,
    RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor,
    StencilState, StoreOp, TextureView, VertexState,
};

use crate::layout::Layouts;
use crate::profile::{BAND_LIMIT, BandTimer};
use crate::shader::Part;
use crate::target::{DEPTH_FORMAT, PICK_FORMAT, SCENE_FORMAT};

const MARCH_CORE: &[Part] = &[
    Part::Fragment(crate::shader::SCREEN),
    Part::Fragment(crate::shader::SOBOL),
    Part::Fragment(crate::shader::SCENE),
    Part::Fragment(crate::shader::COLOR),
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
    Part::Fragment(crate::shader::MARCH),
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

const MARCH_TILE: u32 = 8;
const BAND_WORKGROUPS: u32 = 1024;
const BAND_DISCRETE_START: u32 = 1024;
const BAND_INTEGRATED_WORKGROUPS: u32 = 256;
const BAND_MINIMUM_WORKGROUPS: u32 = 64;
const BAND_TARGET_MS: f32 = 250.0;
const BAND_BYTES: u64 = 16;

struct Bands {
    buffer: Buffer,
    group: BindGroup,
    slots: usize,
    stride: u64,
}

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
    march: ComputePipeline,
    single: ComputePipeline,
    composite: RenderPipeline,
    slice: RenderPipeline,
    pick: RenderPipeline,
    band_layout: BindGroupLayout,
    bands: Mutex<Option<Bands>>,
    budget: u32,
    ceiling: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct MarchFrame<'a> {
    pub channels: u32,
    pub scene: &'a BindGroup,
    pub level: &'a BindGroup,
    pub atlas: &'a BindGroup,
    pub object: &'a BindGroup,
    pub occupancy: &'a BindGroup,
    pub output: &'a BindGroup,
}

pub(crate) struct PickFrame<'a> {
    pub scene: &'a BindGroup,
    pub level: &'a BindGroup,
    pub atlas: &'a BindGroup,
    pub object: &'a BindGroup,
    pub occupancy: &'a BindGroup,
}

pub(crate) struct CompositeFrame<'a> {
    pub target: &'a TextureView,
    pub region: [u32; 4],
    pub scene: &'a BindGroup,
    pub volume: &'a BindGroup,
    pub oit: &'a BindGroup,
}

pub(crate) struct SliceFrame<'a> {
    pub target: &'a TextureView,
    pub region: [u32; 4],
    pub scene: &'a BindGroup,
    pub level: &'a BindGroup,
    pub atlas: &'a BindGroup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BandTile {
    origin_x: u32,
    origin_y: u32,
    extent_x: u32,
    extent_y: u32,
    workgroups_x: u32,
    workgroups_y: u32,
}

impl BandTile {
    fn workgroups(&self) -> u32 {
        self.workgroups_x * self.workgroups_y
    }
}

pub(crate) struct MarchPlan {
    tiles: Vec<BandTile>,
}

impl MarchPlan {
    pub(crate) fn bands(&self) -> usize {
        self.tiles.len()
    }

    pub(crate) fn chunks(
        &self,
        worst: Option<f32>,
        time_budget_ms: f32,
        work_budget: u32,
    ) -> Vec<Range<usize>> {
        let count = self.tiles.len();
        if count == 0 {
            return Vec::new();
        }
        let time_limit = match worst {
            Some(millis) if millis.is_finite() && millis > 0.0 => {
                (time_budget_ms / millis).floor().max(1.0) as usize
            }
            _ => 1,
        };
        let mut chunks = Vec::new();
        let mut start = 0;
        while start < count {
            let mut end = start;
            let mut work = 0u32;
            while end < count {
                let tile = self.tiles[end];
                let next = work.saturating_add(tile.workgroups());
                if end > start && (next > work_budget || end - start >= time_limit) {
                    break;
                }
                work = next;
                end += 1;
            }
            chunks.push(start..end);
            start = end;
        }
        chunks
    }
}

pub(crate) struct MarchBands {
    group: BindGroup,
    stride: u64,
}

impl MarchBands {
    pub(crate) fn encode(
        &self,
        volume: &VolumePass,
        encoder: &mut CommandEncoder,
        frame: MarchFrame<'_>,
        plan: &MarchPlan,
        range: Range<usize>,
        mut timer: Option<&mut BandTimer<'_>>,
    ) {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("grana.volume.march.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(if frame.channels == 1 {
            &volume.single
        } else {
            &volume.march
        });
        pass.set_bind_group(0, frame.scene, &[]);
        pass.set_bind_group(1, frame.level, &[]);
        pass.set_bind_group(2, frame.atlas, &[]);
        pass.set_bind_group(3, frame.object, &[]);
        pass.set_bind_group(4, frame.occupancy, &[]);
        pass.set_bind_group(5, frame.output, &[]);
        if let Some(timer) = timer.as_mut() {
            timer.begin(&mut pass);
        }
        for slot in range {
            let tile = plan.tiles[slot];
            pass.set_bind_group(6, &self.group, &[slot as u32 * self.stride as u32]);
            pass.dispatch_workgroups(tile.workgroups_x, tile.workgroups_y, 1);
            if let Some(timer) = timer.as_mut() {
                timer.mark(&mut pass);
            }
        }
    }
}

impl VolumePass {
    pub(crate) fn new(device: &Device, layouts: &Layouts, pipelines: &Pipelines) -> Self {
        let compute = |label, lanes| {
            let parts = march_parts(lanes, crate::shader::MARCH_COMPUTE);
            let module = crate::shader::module(device, label, &parts);
            device.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&layouts.volume_march),
                module: &module,
                entry_point: Some("cs_main"),
                compilation_options: Default::default(),
                cache: pipelines.cache(),
            })
        };
        let composite = || {
            let prelude = crate::oit::prelude();
            pipeline(
                device,
                &layouts.volume_composite,
                pipelines,
                Spec {
                    label: "grana.volume.composite",
                    vertex: "vs_main",
                    fragment: "fs_main",
                    strip: false,
                    parts: &[
                        Part::Raw(&prelude),
                        Part::Fragment(crate::shader::SCREEN),
                        Part::Fragment(crate::shader::SOBOL),
                        Part::Fragment(crate::shader::SCENE),
                        Part::Fragment(crate::shader::COLOR),
                        Part::Fragment(crate::shader::PROJECT),
                        Part::Fragment(crate::shader::OIT_KEY),
                        Part::Fragment(crate::shader::OIT_LAYERS),
                        Part::Lod,
                        Part::Fragment(crate::shader::VOLUME),
                    ],
                    targets: &[(SCENE_FORMAT, Some(BLEND))],
                    depth: None,
                },
            )
        };
        let slice = || {
            pipeline(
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
            )
        };
        let pick = || {
            pipeline(
                device,
                &layouts.volume_pick,
                pipelines,
                Spec {
                    label: "grana.volume.pick",
                    vertex: "vs_main",
                    fragment: "fs_pick",
                    strip: false,
                    parts: &march_parts(MULTI, crate::shader::MARCH_PICK),
                    targets: &[(PICK_FORMAT, None)],
                    depth: Some(depth_state(true, CompareFunction::LessEqual)),
                },
            )
        };
        let ((march, single), (pick, (slice, composite))) = rayon::join(
            || {
                rayon::join(
                    || compute("grana.volume.march", MULTI),
                    || compute("grana.volume.single", SINGLE),
                )
            },
            || rayon::join(pick, || rayon::join(slice, composite)),
        );
        let discrete = matches!(
            device.adapter_info().device_type,
            wgpu::DeviceType::DiscreteGpu
        );
        let ceiling = if discrete {
            BAND_WORKGROUPS
        } else {
            BAND_INTEGRATED_WORKGROUPS
        };
        Self {
            march,
            single,
            composite,
            slice,
            pick,
            band_layout: layouts.march_band.clone(),
            bands: Mutex::new(None),
            budget: if discrete {
                BAND_DISCRETE_START
            } else {
                BAND_MINIMUM_WORKGROUPS
            },
            ceiling,
        }
    }

    pub(crate) fn plan(&self, region: [u32; 4]) -> MarchPlan {
        MarchPlan {
            tiles: plan_tiles(region, self.budget),
        }
    }

    pub(crate) fn bands(&self, device: &Device, queue: &Queue, plan: &MarchPlan) -> MarchBands {
        assert!(
            !plan.tiles.is_empty(),
            "a march plan holds at least one band"
        );
        let (group, buffer, stride) = self.band_slot(device, plan.tiles.len());
        let mut bytes = vec![0u8; plan.tiles.len() * stride as usize];
        for (slot, tile) in plan.tiles.iter().enumerate() {
            let data = [tile.origin_x, tile.origin_y, tile.extent_x, tile.extent_y];
            let words: &[u8] = bytemuck::cast_slice(&data);
            let offset = slot * stride as usize;
            bytes[offset..offset + words.len()].copy_from_slice(words);
        }
        queue.write_buffer(&buffer, 0, &bytes);
        MarchBands { group, stride }
    }

    pub(crate) fn submission_workgroups(&self) -> u32 {
        self.ceiling * 2
    }

    pub(crate) fn adapt(&mut self, worst_march: Option<f32>) {
        let Some(millis) = worst_march else {
            return;
        };
        let next = next_budget(self.budget, self.ceiling, millis);
        if next != self.budget {
            self.budget = next;
        }
    }

    fn band_slot(&self, device: &Device, count: usize) -> (BindGroup, Buffer, u64) {
        let mut held = self.bands.lock_or_reset(|slot| *slot = None);
        let ready = held.as_ref().is_some_and(|bands| bands.slots >= count);
        if !ready {
            let stride =
                u64::from(device.limits().min_uniform_buffer_offset_alignment).max(BAND_BYTES);
            let slots = count
                .max(held.as_ref().map_or(16, |bands| bands.slots * 2))
                .max(16);
            let buffer = device.create_buffer(&BufferDescriptor {
                label: Some("grana.volume.march.bands"),
                size: slots as u64 * stride,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = device.create_bind_group(&BindGroupDescriptor {
                label: Some("grana.volume.march.band"),
                layout: &self.band_layout,
                entries: &[BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(BufferBinding {
                        buffer: &buffer,
                        offset: 0,
                        size: NonZeroU64::new(BAND_BYTES),
                    }),
                }],
            });
            *held = Some(Bands {
                buffer,
                group,
                slots,
                stride,
            });
        }
        let bands = held.as_ref().expect("the band slots were prepared");
        (bands.group.clone(), bands.buffer.clone(), bands.stride)
    }

    pub(crate) fn pick(&self, pass: &mut RenderPass<'_>, frame: PickFrame<'_>) {
        pass.set_pipeline(&self.pick);
        pass.set_bind_group(0, frame.scene, &[]);
        pass.set_bind_group(1, frame.level, &[]);
        pass.set_bind_group(2, frame.atlas, &[]);
        pass.set_bind_group(3, frame.object, &[]);
        pass.set_bind_group(4, frame.occupancy, &[]);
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
        pass.draw(0..3, 0..1);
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

fn plan_tiles(region: [u32; 4], budget: u32) -> Vec<BandTile> {
    let width = region[2];
    let height = region[3];
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let workgroups_x = width.div_ceil(MARCH_TILE);
    let workgroups_y = height.div_ceil(MARCH_TILE);
    let total = u64::from(workgroups_x) * u64::from(workgroups_y);
    let limit = BAND_LIMIT as u64;
    let minimum = u32::try_from(total.div_ceil(limit).max(1)).unwrap_or(u32::MAX);
    let layout = |allowance: u32| -> (u32, u32, u32, u32) {
        let tile_width = allowance.max(1).min(workgroups_x);
        let tile_height = (allowance / tile_width).max(1).min(workgroups_y);
        let columns = workgroups_x.div_ceil(tile_width);
        let rows = workgroups_y.div_ceil(tile_height);
        (tile_width, tile_height, columns, rows)
    };
    let mut low = u64::from(budget.max(minimum).max(1));
    let mut high = total.max(low);
    while low < high {
        let middle = low + (high - low) / 2;
        let allowance = u32::try_from(middle).unwrap_or(u32::MAX);
        let (_, _, columns, rows) = layout(allowance);
        if u64::from(columns) * u64::from(rows) <= limit {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    let allowance = u32::try_from(low).unwrap_or(u32::MAX);
    let (tile_width, tile_height, columns, rows) = layout(allowance);
    let mut tiles = Vec::with_capacity((columns * rows) as usize);
    for row in 0..rows {
        for column in 0..columns {
            let origin_x = column * tile_width * MARCH_TILE;
            let origin_y = row * tile_height * MARCH_TILE;
            let extent_x = (tile_width * MARCH_TILE).min(width - origin_x);
            let extent_y = (tile_height * MARCH_TILE).min(height - origin_y);
            if extent_x == 0 || extent_y == 0 {
                continue;
            }
            tiles.push(BandTile {
                origin_x,
                origin_y,
                extent_x,
                extent_y,
                workgroups_x: extent_x.div_ceil(MARCH_TILE),
                workgroups_y: extent_y.div_ceil(MARCH_TILE),
            });
        }
    }
    tiles
}

fn next_budget(current: u32, ceiling: u32, worst_march: f32) -> u32 {
    if !worst_march.is_finite() || worst_march <= 0.0 {
        return current;
    }
    if worst_march > BAND_TARGET_MS {
        let scaled = (f64::from(current) * f64::from(BAND_TARGET_MS) / f64::from(worst_march))
            .floor()
            .clamp(f64::from(BAND_MINIMUM_WORKGROUPS), f64::from(ceiling));
        scaled as u32
    } else if worst_march < BAND_TARGET_MS / 4.0 {
        current.saturating_mul(2).min(ceiling)
    } else {
        current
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

const SINGLE: &str = "const MARCH_LANES: u32 = 1u;";
const MULTI: &str = "const MARCH_LANES: u32 = CHANNEL_LIMIT;";

fn march_parts(lanes: &'static str, entry: &'static str) -> Vec<Part<'static>> {
    let mut parts = vec![
        Part::Raw("enable wgpu_binding_array;\n"),
        Part::Fragment(lanes),
    ];
    parts.extend_from_slice(MARCH_CORE);
    parts.push(Part::Fragment(entry));
    parts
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
