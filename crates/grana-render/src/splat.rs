use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable, bytes_of, cast_slice};
use grana_gpu::Pipelines;
use grana_gpu::{InstanceCommands, storage_buffer};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BlendState, Buffer, BufferDescriptor,
    BufferUsages, ColorTargetState, ColorWrites, CommandEncoder, CompareFunction, ComputePipeline,
    ComputePipelineDescriptor, Device, FragmentState, LoadOp, MultisampleState, Operations,
    PrimitiveState, Queue, RenderPass, RenderPassColorAttachment, RenderPassDepthStencilAttachment,
    RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor, ShaderModuleDescriptor,
    ShaderSource, StoreOp, VertexState,
};

use crate::frame::{CullKey, FrameData};
use crate::layout::Layouts;
use crate::renderer::SliceTargets;
use crate::target::{PICK_FORMAT, SCENE_FORMAT};
use crate::volume::depth_state;

const CULL_SHADER: &str = concat!(
    include_str!("shader/scene.wgsl"),
    "\n",
    include_str!("shader/splat_cull.wgsl")
);
const SPLAT_SHADER: &str = concat!(
    include_str!("shader/scene.wgsl"),
    "\n",
    include_str!("shader/oit_key.wgsl"),
    "\n",
    include_str!("shader/oit.wgsl"),
    "\n",
    include_str!("shader/opaque.wgsl"),
    "\n",
    include_str!("shader/splat.wgsl")
);

fn splat_shader() -> String {
    format!("{}{}", crate::oit::prelude(), SPLAT_SHADER)
}

const CULL_WORKGROUP: u32 = 64;
const VERTEX_COUNT: u32 = 6;

pub const SPLAT_LEVELS: u8 = 5;

pub const SPLAT_INSTANCE_BYTES: u64 =
    size_of::<SplatGeometry>() as u64 + size_of::<SplatStyle>() as u64 + size_of::<u32>() as u64;

pub const SPLAT_SLOT_BYTES: u64 = 2 * size_of::<[u32; 4]>() as u64;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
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
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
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

    pub fn len(&self) -> usize {
        self.geometry.len()
    }

    pub fn is_empty(&self) -> bool {
        self.geometry.is_empty()
    }

    pub fn bytes(&self) -> u64 {
        SPLAT_SLOT_BYTES + self.geometry.len() as u64 * SPLAT_INSTANCE_BYTES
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

    pub fn is_pickable(&self) -> bool {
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
        queue: &Queue,
        layouts: &Layouts,
        base: u32,
        capacity: usize,
        data: &SplatLevel,
        scratch: &mut Vec<SplatGeometry>,
    ) -> Self {
        assert!(
            capacity >= data.len() && capacity > 0,
            "a splat slot holds every one of its instances"
        );
        let geometry = storage_buffer::<SplatGeometry>(device, "grana.splat.geometry", capacity);
        let style = storage_buffer::<SplatStyle>(device, "grana.splat.style", capacity);
        let order = storage_buffer::<u32>(device, "grana.splat.order", capacity);
        let args = InstanceCommands::new(device, "grana.splat.args");
        let base_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("grana.splat.base"),
            size: size_of::<Base>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(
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
        slot.write(queue, data, scratch);
        slot
    }

    fn bytes(&self) -> u64 {
        SPLAT_SLOT_BYTES + self.capacity as u64 * SPLAT_INSTANCE_BYTES
    }

    fn write(&mut self, queue: &Queue, data: &SplatLevel, scratch: &mut Vec<SplatGeometry>) {
        assert!(
            data.len() <= self.capacity,
            "a splat level fits the resident slot it writes"
        );
        if self.geometry_stamp != data.geometry_stamp() {
            scratch.clear();
            scratch.extend_from_slice(data.geometry());
            for cell in scratch.iter_mut() {
                cell.center[3] = self.base as f32;
            }
            queue.write_buffer(&self.geometry, 0, cast_slice(scratch));
            self.geometry_stamp = data.geometry_stamp();
        }
        if self.style_stamp != data.style_stamp() {
            queue.write_buffer(&self.style, 0, cast_slice(data.style()));
            self.style_stamp = data.style_stamp();
        }
        if self.len != data.len() {
            queue.write_buffer(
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
    scratch: Vec<SplatGeometry>,
    epoch: u64,
    cull_key: Option<CullKey>,
    cull: ComputePipeline,
    slice: RenderPipeline,
    key: RenderPipeline,
    pick: RenderPipeline,
    slice_pick: RenderPipeline,
}

impl SplatPasses {
    pub fn new(device: &Device, layouts: &Layouts, pipelines: &Pipelines) -> Self {
        let cull_module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.splat.cull"),
            source: ShaderSource::Wgsl(CULL_SHADER.into()),
        });
        let cull = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("grana.splat.cull.volume"),
            layout: Some(&layouts.splat_cull_pipeline),
            module: &cull_module,
            entry_point: Some("splat_cull_volume"),
            compilation_options: Default::default(),
            cache: pipelines.cache(),
        });
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.splat"),
            source: ShaderSource::Wgsl(splat_shader().into()),
        });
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
        let key = device.create_render_pipeline(&RenderPipelineDescriptor {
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
                entry_point: Some("fs_oit"),
                compilation_options: Default::default(),
                targets: &crate::oit::residual_targets(),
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
            scratch: Vec::new(),
            epoch: 0,
            cull_key: None,
            cull,
            slice,
            key,
            pick,
            slice_pick,
        }
    }

    pub fn clear(&mut self) {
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

    pub fn set(
        &mut self,
        device: &Device,
        queue: &Queue,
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
            let fitted = self.slots.get(&entry).is_some_and(|slot| {
                chunk.len() <= slot.capacity && chunk.len().saturating_mul(2) >= slot.capacity
            });
            if fitted {
                if let Some(slot) = self.slots.get_mut(&entry) {
                    slot.write(queue, chunk.data(), &mut self.scratch);
                }
            } else {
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
                    queue,
                    layouts,
                    base,
                    chunk.len(),
                    chunk.data(),
                    &mut self.scratch,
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

    pub fn ranges(&self) -> Vec<Range> {
        self.ranges.clone()
    }

    pub fn resolve(ranges: &[Range], index: u32) -> Option<(u64, u8, u32)> {
        let (start, _, key, level) = ranges
            .iter()
            .find(|(start, end, ..)| index >= *start && index < *end)?;
        Some((*key, *level, index - start))
    }

    pub fn rewind(&self, queue: &Queue) {
        for entry in &self.active {
            let slot = &self.slots[entry];
            slot.args.reset(queue, VERTEX_COUNT);
        }
    }

    pub fn count(&self) -> u32 {
        self.count
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn instances(&self) -> u64 {
        self.instances
    }

    pub fn cull_volume(
        &mut self,
        queue: &Queue,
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
        self.rewind(queue);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("grana.splat.cull.volume.pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.cull);
        pass.set_bind_group(0, scene, &[]);
        for entry in &self.active {
            let slot = &self.slots[entry];
            pass.set_bind_group(1, &slot.cull, &[]);
            pass.dispatch_workgroups((slot.len as u32).div_ceil(CULL_WORKGROUP), 1, 1);
        }
    }

    pub fn draw_slice(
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

    pub fn draw_oit<'a>(
        &'a self,
        pass: &mut RenderPass<'a>,
        scene: &'a BindGroup,
        oit: &'a BindGroup,
        depth: &'a BindGroup,
    ) {
        if self.active.is_empty() {
            return;
        }
        pass.set_pipeline(&self.key);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(4, oit, &[]);
        pass.set_bind_group(6, depth, &[]);
        for entry in &self.active {
            let slot = &self.slots[entry];
            pass.set_bind_group(1, &slot.rows, &[]);
            pass.draw_indirect(slot.args.buffer(), 0);
        }
    }

    pub fn draw_pick<'a>(&'a self, pass: &mut RenderPass<'a>, scene: &'a BindGroup) {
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

    pub fn draw_pick_slice<'a>(&'a self, pass: &mut RenderPass<'a>, scene: &'a BindGroup) {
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

#[cfg(test)]
mod test {
    use super::place;

    #[test]
    fn packs_resident_instances_into_the_first_gap() {
        assert_eq!(place(&mut [], 3), 0);
        assert_eq!(place(&mut [(4, 9), (0, 2)], 2), 2);
        assert_eq!(place(&mut [(0, 10), (20, 25)], 10), 10);
        assert_eq!(place(&mut [(0, 10), (20, 25)], 12), 25);
    }
}
