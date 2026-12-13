use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable, bytes_of, cast_slice};
use grana_gpu::Pipelines;
use grana_gpu::{InstanceCommands, storage_buffer};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BlendState, Buffer, BufferDescriptor,
    BufferUsages, ColorTargetState, ColorWrites, CommandEncoder, CompareFunction, ComputePipeline,
    ComputePipelineDescriptor, Device, FragmentState, LoadOp, MultisampleState, Operations,
    PrimitiveState, RenderPass, RenderPassColorAttachment, RenderPassDepthStencilAttachment,
    RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor, StoreOp, VertexState,
};

use crate::frame::{CullKey, FrameData};
use crate::layout::Layouts;
use crate::renderer::SliceTargets;
use crate::shader::Part;
use crate::target::{PICK_FORMAT, SCENE_FORMAT};
use crate::volume::depth_state;

const CULL_PARTS: &[Part] = &[
    Part::Fragment(crate::shader::SOBOL),
    Part::Scene,
    Part::Fragment(crate::shader::SPLAT_CULL),
];

const CULL_TILE: u64 = 256;
const VERTEX_COUNT: u32 = 6;

pub const SPLAT_LEVELS: u8 = 5;

const INSTANCE_BYTES: u64 =
    size_of::<SplatGeometry>() as u64 + size_of::<SplatStyle>() as u64 + size_of::<u32>() as u64;

const SLOT_BYTES: u64 = 2 * size_of::<[u32; 4]>() as u64;

fn tally_slots(instances: u64) -> u64 {
    instances.div_ceil(CULL_TILE)
}

fn tally_bytes(instances: u64) -> u64 {
    tally_slots(instances) * size_of::<u32>() as u64
}

fn blocks(instances: usize) -> u32 {
    u32::try_from(tally_slots(instances as u64)).expect("a splat chunk fits the dispatch grid")
}

pub fn splat_bytes(instances: u64) -> u64 {
    SLOT_BYTES + instances * INSTANCE_BYTES + tally_bytes(instances)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SplatGeometry {
    center: [f32; 4],
    sigma: [f32; 4],
}

impl SplatGeometry {
    pub fn gaussian(center: [f32; 3], sigma: [f32; 3]) -> Self {
        assert!(
            center.iter().all(|value| value.is_finite()),
            "a splat center must be finite"
        );
        assert!(
            sigma.iter().all(|value| value.is_finite() && *value > 0.0),
            "a splat sigma is a positive length on every axis"
        );
        Self {
            center: [center[0], center[1], center[2], 0.0],
            sigma: [sigma[0], sigma[1], sigma[2], 0.0],
        }
    }

    pub fn center(&self) -> [f32; 3] {
        [self.center[0], self.center[1], self.center[2]]
    }

    pub fn sigma(&self) -> [f32; 3] {
        [self.sigma[0], self.sigma[1], self.sigma[2]]
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SplatStyle {
    color: [f32; 4],
}

impl SplatStyle {
    pub fn new(radiance: [f32; 3], alpha: f32) -> Self {
        assert!(
            radiance.iter().all(|value| (0.0..=1.0).contains(value)),
            "a splat radiance is a linear triple"
        );
        assert!(
            (0.0..=1.0).contains(&alpha),
            "a splat alpha lies in the unit interval"
        );
        Self {
            color: [radiance[0], radiance[1], radiance[2], alpha],
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Splat {
    geometry: SplatGeometry,
    style: SplatStyle,
}

impl Splat {
    pub fn gaussian(center: [f32; 3], sigma: [f32; 3], radiance: [f32; 3], alpha: f32) -> Self {
        assert!(
            radiance.iter().all(|value| (0.0..=1.0).contains(value)),
            "a splat radiance is a linear triple"
        );
        Self {
            geometry: SplatGeometry::gaussian(center, sigma),
            style: SplatStyle::new(radiance, alpha),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SplatLevel {
    geometry_stamp: u64,
    style_stamp: u64,
    geometry: Arc<Vec<SplatGeometry>>,
    style: Arc<Vec<SplatStyle>>,
}

impl SplatLevel {
    pub fn new(
        geometry_stamp: u64,
        style_stamp: u64,
        geometry: Arc<Vec<SplatGeometry>>,
        style: Arc<Vec<SplatStyle>>,
    ) -> Self {
        assert_eq!(
            geometry.len(),
            style.len(),
            "a splat level styles every one of its instances"
        );
        Self {
            geometry_stamp,
            style_stamp,
            geometry,
            style,
        }
    }

    pub fn of(stamp: u64, splats: Vec<Splat>) -> Self {
        let mut geometry = Vec::with_capacity(splats.len());
        let mut style = Vec::with_capacity(splats.len());
        for splat in splats {
            geometry.push(splat.geometry);
            style.push(splat.style);
        }
        Self::new(stamp, stamp, Arc::new(geometry), Arc::new(style))
    }

    pub fn geometry_stamp(&self) -> u64 {
        self.geometry_stamp
    }

    pub fn style_stamp(&self) -> u64 {
        self.style_stamp
    }

    pub fn geometry(&self) -> &[SplatGeometry] {
        &self.geometry
    }

    pub fn style(&self) -> &[SplatStyle] {
        &self.style
    }

    pub(crate) fn styles(&self) -> &Arc<Vec<SplatStyle>> {
        &self.style
    }

    pub fn len(&self) -> usize {
        self.geometry.len()
    }

    pub fn is_empty(&self) -> bool {
        self.geometry.is_empty()
    }

    pub fn bytes(&self) -> u64 {
        splat_bytes(self.geometry.len() as u64)
    }
}

#[derive(Clone, Debug)]
pub struct SplatChunk {
    key: u64,
    level: u8,
    active: bool,
    pickable: bool,
    data: SplatLevel,
}

impl SplatChunk {
    pub fn new(key: u64, level: u8, active: bool, data: SplatLevel) -> Self {
        assert!(
            level < SPLAT_LEVELS,
            "a splat chunk names one of its resident levels"
        );
        Self {
            key,
            level,
            active,
            pickable: true,
            data,
        }
    }

    pub fn pickable(mut self, pickable: bool) -> Self {
        self.pickable = pickable;
        self
    }

    pub(crate) fn is_pickable(&self) -> bool {
        self.pickable
    }

    pub fn single(key: u64, stamp: u64, splats: Vec<Splat>) -> Self {
        Self::new(key, 0, true, SplatLevel::of(stamp, splats))
    }

    pub fn key(&self) -> u64 {
        self.key
    }

    pub fn level(&self) -> u8 {
        self.level
    }

    pub fn active(&self) -> bool {
        self.active
    }

    pub fn data(&self) -> &SplatLevel {
        &self.data
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn bytes(&self) -> u64 {
        self.data.bytes()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Splats<'a> {
    chunks: &'a [SplatChunk],
}

impl<'a> Splats<'a> {
    pub fn empty() -> Self {
        Self { chunks: &[] }
    }

    pub fn new(chunks: &'a [SplatChunk]) -> Self {
        Self { chunks }
    }

    pub fn chunks(self) -> &'a [SplatChunk] {
        self.chunks
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub fn len(self) -> usize {
        self.chunks
            .iter()
            .filter(|chunk| chunk.active)
            .map(SplatChunk::len)
            .sum()
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Base {
    slot: [u32; 4],
}

struct SplatSlot {
    base: u32,
    len: usize,
    capacity: usize,
    geometry_stamp: u64,
    style_stamp: u64,
    geometry: Buffer,
    style: Buffer,
    base_buffer: Buffer,
    args: InstanceCommands,
    rows: BindGroup,
    cull: BindGroup,
    pick: BindGroup,
}

impl SplatSlot {
    fn new(
        device: &Device,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        layouts: &Layouts,
        base: u32,
        capacity: usize,
        data: &SplatLevel,
    ) -> Self {
        assert!(
            capacity >= data.len() && capacity > 0,
            "a splat slot holds every one of its instances"
        );
        let geometry = storage_buffer::<SplatGeometry>(device, "grana.splat.geometry", capacity);
        let style = storage_buffer::<SplatStyle>(device, "grana.splat.style", capacity);
        let order = storage_buffer::<u32>(device, "grana.splat.order", capacity);
        let tallies = storage_buffer::<u32>(
            device,
            "grana.splat.tallies",
            tally_slots(capacity as u64) as usize,
        );
        let args = InstanceCommands::new(device, "grana.splat.args");
        let base_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.splat.base"),
            size: size_of::<Base>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        transfer.buffer(
            encoder,
            &base_buffer,
            0,
            bytes_of(&Base {
                slot: [base, 0, 0, 0],
            }),
        );
        let rows = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.splat.rows.group"),
            layout: &layouts.splat_rows,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: geometry.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: order.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: style.as_entire_binding(),
                },
            ],
        });
        let cull = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.splat.cull.group"),
            layout: &layouts.splat_cull,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: geometry.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: order.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: style.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: tallies.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 5,
                    resource: args.buffer().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 6,
                    resource: base_buffer.as_entire_binding(),
                },
            ],
        });
        let pick = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.splat.pick.slot.group"),
            layout: &layouts.splat_pick_slot,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: base_buffer.as_entire_binding(),
            }],
        });
        let mut slot = Self {
            base,
            len: 0,
            capacity,
            geometry_stamp: u64::MAX,
            style_stamp: u64::MAX,
            geometry,
            style,
            base_buffer,
            args,
            rows,
            cull,
            pick,
        };
        slot.write(transfer, encoder, data);
        slot
    }

    fn bytes(&self) -> u64 {
        splat_bytes(self.capacity as u64)
    }

    fn write(
        &mut self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        data: &SplatLevel,
    ) {
        assert!(
            data.len() <= self.capacity,
            "a splat level fits the resident slot it writes"
        );
        if self.geometry_stamp != data.geometry_stamp() {
            transfer.buffer(encoder, &self.geometry, 0, cast_slice(data.geometry()));
            self.geometry_stamp = data.geometry_stamp();
        }
        if self.style_stamp != data.style_stamp() {
            transfer.buffer(encoder, &self.style, 0, cast_slice(data.style()));
            self.style_stamp = data.style_stamp();
        }
        if self.len != data.len() {
            transfer.buffer(
                encoder,
                &self.base_buffer,
                0,
                bytes_of(&Base {
                    slot: [
                        self.base,
                        u32::try_from(data.len()).expect("a splat chunk fits the instance space"),
                        0,
                        0,
                    ],
                }),
            );
        }
        self.len = data.len();
    }
}

pub(crate) type Range = (u32, u32, u64, u8);

pub(crate) struct SplatPasses {
    slots: HashMap<(u64, u8), SplatSlot>,
    active: Vec<(u64, u8)>,
    pickable: Vec<(u64, u8)>,
    ranges: Vec<Range>,
    seen: HashSet<(u64, u8)>,
    count: u32,
    bytes: u64,
    instances: u64,
    epoch: u64,
    cull_key: Option<CullKey>,
    cull: Cull,
    slice: RenderPipeline,
    residual: RenderPipeline,
    key: RenderPipeline,
    pick: RenderPipeline,
    slice_pick: RenderPipeline,
}

struct Cull {
    count: ComputePipeline,
    scan: ComputePipeline,
    compact: ComputePipeline,
}

impl SplatPasses {
    pub(crate) fn new(device: &Device, layouts: &Layouts, pipelines: &Pipelines) -> Self {
        let cull_module = crate::shader::module(device, "grana.splat.cull", CULL_PARTS);
        let cull_pipeline = |label: &'static str, entry: &'static str| {
            device.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&layouts.splat_cull_pipeline),
                module: &cull_module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: pipelines.cache(),
            })
        };
        let cull = Cull {
            count: cull_pipeline("grana.splat.count", "splat_count"),
            scan: cull_pipeline("grana.splat.scan", "splat_scan"),
            compact: cull_pipeline("grana.splat.compact", "splat_compact"),
        };
        let prelude = crate::oit::prelude();
        let module = crate::shader::module(
            device,
            "grana.splat",
            &[
                Part::Raw(&prelude),
                Part::Fragment(crate::shader::SOBOL),
                Part::Scene,
                Part::Fragment(crate::shader::OIT_KEY),
                Part::Fragment(crate::shader::OIT),
                Part::Fragment(crate::shader::OPAQUE),
                Part::Fragment(crate::shader::SPLAT),
            ],
        );
        let slice = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.splat.slice"),
            layout: Some(&layouts.splat_slice),
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(depth_state(false, CompareFunction::LessEqual)),
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs_slice"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: SCENE_FORMAT,
                    blend: Some(BlendState::ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        let residual = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.splat.oit"),
            layout: Some(&layouts.splat_oit),
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs_oit_color"),
                compilation_options: Default::default(),
                targets: &crate::oit::residual_targets(),
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        let key = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.splat.oit.keys"),
            layout: Some(&layouts.splat_oit),
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs_oit_keys"),
                compilation_options: Default::default(),
                targets: &crate::oit::key_targets(),
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        let pick = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.splat.pick"),
            layout: Some(&layouts.splat_pick),
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(depth_state(true, CompareFunction::Less)),
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs_pick"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: PICK_FORMAT,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        let slice_pick = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.splat.pick.slice"),
            layout: Some(&layouts.splat_pick),
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(depth_state(true, CompareFunction::LessEqual)),
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs_pick_slice"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: PICK_FORMAT,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        Self {
            slots: HashMap::new(),
            active: Vec::new(),
            pickable: Vec::new(),
            ranges: Vec::new(),
            seen: HashSet::new(),
            count: 0,
            bytes: 0,
            instances: 0,
            epoch: 0,
            cull_key: None,
            cull,
            slice,
            residual,
            key,
            pick,
            slice_pick,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.active.clear();
        self.pickable.clear();
        self.ranges.clear();
        self.seen.clear();
        self.count = 0;
        self.bytes = 0;
        self.instances = 0;
        self.epoch = self.epoch.wrapping_add(1);
        self.cull_key = None;
    }

    pub(crate) fn set(
        &mut self,
        device: &Device,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        layouts: &Layouts,
        splats: Splats<'_>,
        budget: u64,
    ) {
        let requested = splats
            .chunks()
            .iter()
            .filter(|chunk| !chunk.is_empty())
            .map(SplatChunk::bytes)
            .sum::<u64>();
        assert!(
            requested <= budget,
            "the splat chunks of a frame hold {requested} bytes but the splat residency keeps {budget}"
        );
        self.seen.clear();
        self.active.clear();
        self.pickable.clear();
        let mut count = 0usize;
        for chunk in splats.chunks() {
            if chunk.is_empty() {
                continue;
            }
            let entry = (chunk.key(), chunk.level());
            self.seen.insert(entry);
            count = count.max(chunk.len());
            let fitted = self.slots.get_mut(&entry).is_some_and(|slot| {
                let fits =
                    chunk.len() <= slot.capacity && chunk.len().saturating_mul(2) >= slot.capacity;
                if fits {
                    slot.write(transfer, encoder, chunk.data());
                }
                fits
            });
            if !fitted {
                self.slots.remove(&entry);
                let mut occupied = self
                    .slots
                    .values()
                    .map(|slot| (slot.base, slot.base.saturating_add(slot.capacity as u32)))
                    .collect::<Vec<_>>();
                let len =
                    u32::try_from(chunk.len()).expect("a splat chunk fits the instance space");
                let base = place(&mut occupied, len);
                let slot = SplatSlot::new(
                    device,
                    transfer,
                    encoder,
                    layouts,
                    base,
                    chunk.len(),
                    chunk.data(),
                );
                self.slots.insert(entry, slot);
            }
            if chunk.active() {
                self.active.push(entry);
                if chunk.is_pickable() {
                    self.pickable.push(entry);
                }
            }
        }
        let Self { slots, seen, .. } = self;
        slots.retain(|entry, _| seen.contains(entry));
        self.count = count as u32;
        self.bytes = self.slots.values().map(SplatSlot::bytes).sum();
        self.instances = self
            .active
            .iter()
            .map(|entry| self.slots[entry].len as u64)
            .sum();
        self.ranges.clear();
        for (entry, slot) in &self.slots {
            self.ranges
                .push((slot.base, slot.base + slot.len as u32, entry.0, entry.1));
        }
        self.ranges.sort_unstable();
        self.epoch = self.epoch.wrapping_add(1);
    }

    pub(crate) fn ranges(&self) -> Vec<Range> {
        self.ranges.clone()
    }

    pub(crate) fn resolve(ranges: &[Range], index: u32) -> Option<(u64, u8, u32)> {
        let candidate = ranges.partition_point(|(start, ..)| *start <= index);
        let (start, end, key, level) = ranges.get(candidate.checked_sub(1)?)?;
        (index < *end).then_some((*key, *level, index - start))
    }

    pub(crate) fn rewind(&self, transfer: &mut grana_gpu::Transfer, encoder: &mut CommandEncoder) {
        for entry in &self.active {
            let slot = &self.slots[entry];
            slot.args.reset(transfer, encoder, VERTEX_COUNT);
        }
    }

    pub(crate) fn count(&self) -> u32 {
        self.count
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn instances(&self) -> u64 {
        self.instances
    }

    pub(crate) fn cull_volume(
        &mut self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        scene: &BindGroup,
        data: &FrameData,
    ) {
        if self.active.is_empty() {
            return;
        }
        let key = CullKey::of(data, self.epoch);
        if self.cull_key == Some(key) {
            return;
        }
        self.cull_key = Some(key);
        self.rewind(transfer, encoder);
        self.cull_pass(encoder, scene, &self.cull.count, |slot| blocks(slot.len));
        self.cull_pass(encoder, scene, &self.cull.scan, |_| 1);
        self.cull_pass(encoder, scene, &self.cull.compact, |slot| blocks(slot.len));
    }

    fn cull_pass(
        &self,
        encoder: &mut CommandEncoder,
        scene: &BindGroup,
        pipeline: &ComputePipeline,
        groups: impl Fn(&SplatSlot) -> u32,
    ) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("grana.splat.cull.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, scene, &[]);
        for entry in &self.active {
            let slot = &self.slots[entry];
            pass.set_bind_group(1, &slot.cull, &[]);
            pass.dispatch_workgroups(groups(slot), 1, 1);
        }
    }

    pub(crate) fn draw_slice(
        &self,
        encoder: &mut CommandEncoder,
        targets: SliceTargets<'_>,
        region: [u32; 4],
        scene: &BindGroup,
    ) {
        if self.active.is_empty() {
            return;
        }
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("grana.splat.slice.pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: targets.color,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: targets.depth,
                depth_ops: Some(Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        crate::target::viewport(&mut pass, region);
        pass.set_pipeline(&self.slice);
        pass.set_bind_group(0, scene, &[]);
        for entry in &self.active {
            let slot = &self.slots[entry];
            pass.set_bind_group(1, &slot.rows, &[]);
            pass.draw_indirect(slot.args.buffer(), 0);
        }
    }

    pub(crate) fn draw_oit_keys<'a>(
        &'a self,
        pass: &mut RenderPass<'a>,
        scene: &'a BindGroup,
        oit: &'a BindGroup,
        depth: &'a BindGroup,
    ) {
        self.draw_oit(pass, &self.key, scene, oit, depth);
    }

    pub(crate) fn draw_oit_color<'a>(
        &'a self,
        pass: &mut RenderPass<'a>,
        scene: &'a BindGroup,
        oit: &'a BindGroup,
        depth: &'a BindGroup,
    ) {
        self.draw_oit(pass, &self.residual, scene, oit, depth);
    }

    fn draw_oit<'a>(
        &'a self,
        pass: &mut RenderPass<'a>,
        pipeline: &RenderPipeline,
        scene: &'a BindGroup,
        oit: &'a BindGroup,
        depth: &'a BindGroup,
    ) {
        if self.active.is_empty() {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(4, oit, &[]);
        pass.set_bind_group(6, depth, &[]);
        for entry in &self.active {
            let slot = &self.slots[entry];
            pass.set_bind_group(1, &slot.rows, &[]);
            pass.draw_indirect(slot.args.buffer(), 0);
        }
    }

    pub(crate) fn draw_pick<'a>(&'a self, pass: &mut RenderPass<'a>, scene: &'a BindGroup) {
        if self.pickable.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pick);
        pass.set_bind_group(0, scene, &[]);
        for entry in &self.pickable {
            let slot = &self.slots[entry];
            pass.set_bind_group(1, &slot.rows, &[]);
            pass.set_bind_group(2, &slot.pick, &[]);
            pass.draw_indirect(slot.args.buffer(), 0);
        }
    }

    pub(crate) fn draw_pick_slice<'a>(&'a self, pass: &mut RenderPass<'a>, scene: &'a BindGroup) {
        if self.pickable.is_empty() {
            return;
        }
        pass.set_pipeline(&self.slice_pick);
        pass.set_bind_group(0, scene, &[]);
        for entry in &self.pickable {
            let slot = &self.slots[entry];
            pass.set_bind_group(1, &slot.rows, &[]);
            pass.set_bind_group(2, &slot.pick, &[]);
            pass.draw_indirect(slot.args.buffer(), 0);
        }
    }
}

fn place(occupied: &mut [(u32, u32)], len: u32) -> u32 {
    assert!(
        len > 0,
        "a splat instance range holds at least one instance"
    );
    occupied.sort_unstable();
    let mut base = 0u32;
    for (start, end) in occupied.iter().copied() {
        if end <= base {
            continue;
        }
        if start >= base.saturating_add(len) {
            break;
        }
        base = end;
    }
    base
}
