use std::collections::{HashMap, HashSet, VecDeque};

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use grana_display::Plane;
use grana_geometry::{PackedMesh, SectionCutter, SectionIndex, SectionPlane, SectionResume};
use grana_gpu::{Pipelines, Table};
use grana_volume::srgb_to_linear;
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BlendComponent, BlendFactor, BlendOperation,
    BlendState, Buffer, BufferUsages, ColorTargetState, ColorWrites, CommandEncoder, Device,
    FragmentState, IndexFormat, MultisampleState, PrimitiveState, RenderPass, RenderPipeline,
    RenderPipelineDescriptor, VertexState, util::DeviceExt,
};

use crate::layout::Layouts;
use crate::schema::{Digest, LayerKey, LayerShape, SceneFrame};
use crate::shader::Part;
use crate::target::{DEPTH_FORMAT, PICK_FORMAT, SCENE_FORMAT};

const PARTS: &[Part] = &[
    Part::Fragment(crate::shader::SOBOL),
    Part::Scene,
    Part::Fragment(crate::shader::SECTION),
];

const PAGE_QUADS: usize = 1 << 16;
const PAGE_BYTES: u64 =
    (PAGE_QUADS * 4 * size_of::<[f32; 2]>() + PAGE_QUADS * size_of::<u32>()) as u64;
const BUDGET: u64 = 256 << 20;
const ENTRY_BYTES: u64 = 128;
const INDICES: [usize; 6] = [0, 1, 2, 0, 2, 3];

const BLEND: BlendState = BlendState {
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

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct SectionStyle {
    color: [f32; 4],
    flags: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct SectionPlaneData {
    right: [f32; 4],
    up: [f32; 4],
    origin: [f32; 4],
}

#[derive(Clone, Copy)]
pub(crate) struct SectionPlacement {
    pub(crate) plane: Plane,
    pub(crate) axis: u8,
    pub(crate) index: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PlaneKey {
    axis: u8,
    index: u32,
}

impl PlaneKey {
    fn of(placement: SectionPlacement) -> Self {
        Self {
            axis: placement.axis,
            index: placement.index,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SegmentKey {
    layer: LayerKey,
    geometry: u64,
    object: u32,
    plane: PlaneKey,
    piece: u32,
}

struct OwnSlot {
    corners: Table<[f32; 2]>,
    styles: Table<u32>,
    group: BindGroup,
    quads: u32,
}

impl OwnSlot {
    fn bytes(&self) -> u64 {
        self.corners.bytes() + self.styles.bytes()
    }
}

enum Slot {
    Empty,
    Page { page: u32, offset: u32 },
    Own(Box<OwnSlot>),
}

struct Segment {
    slot: Slot,
    quads: u32,
    style: u32,
    seq: u64,
}

struct Migration {
    key: SegmentKey,
    from: u32,
    quads: u32,
    dest: usize,
    to: u32,
}

struct Page {
    corners: Table<[f32; 2]>,
    styles: Table<u32>,
    group: BindGroup,
    free: Vec<(u32, u32)>,
    live: u32,
    occupants: Vec<(u32, u32, SegmentKey)>,
}

impl Page {
    fn new(device: &Device, layouts: &Layouts) -> Self {
        let corners = Table::with_capacity(device, "grana.section.corners", PAGE_QUADS * 4);
        let styles = Table::with_capacity(device, "grana.section.quads", PAGE_QUADS);
        let group = group(
            device,
            layouts,
            &[
                BindGroupEntry {
                    binding: 0,
                    resource: corners.buffer().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: styles.buffer().as_entire_binding(),
                },
            ],
        );
        Self {
            corners,
            styles,
            group,
            free: vec![(0, PAGE_QUADS as u32)],
            live: 0,
            occupants: Vec::new(),
        }
    }

    fn best_fit(&self, quads: u32) -> Option<u32> {
        self.free
            .iter()
            .map(|(_, span)| *span)
            .filter(|span| *span >= quads)
            .min()
    }

    fn alloc(&mut self, key: SegmentKey, quads: u32) -> Option<u32> {
        let mut best: Option<(u32, usize)> = None;
        for (at, (_, span)) in self.free.iter().enumerate() {
            if *span >= quads && best.is_none_or(|(held, _)| *span < held) {
                best = Some((*span, at));
            }
        }
        let (_, at) = best?;
        let (offset, span) = self.free[at];
        if span == quads {
            self.free.remove(at);
        } else {
            self.free[at] = (offset + quads, span - quads);
        }
        self.live += quads;
        self.occupants.push((offset, quads, key));
        Some(offset)
    }

    fn alloc_at(&mut self, offset: u32, quads: u32, key: SegmentKey) {
        let at = self
            .free
            .iter()
            .position(|(held, span)| *held == offset && *span >= quads)
            .expect("a migration target span exists");
        let span = self.free[at].1;
        if span == quads {
            self.free.remove(at);
        } else {
            self.free[at] = (offset + quads, span - quads);
        }
        self.live += quads;
        self.occupants.push((offset, quads, key));
    }

    fn release(&mut self, offset: u32, quads: u32) {
        self.live -= quads;
        let held = self
            .occupants
            .iter()
            .position(|(placed, span, _)| *placed == offset && *span == quads)
            .expect("a released segment occupies the page");
        self.occupants.swap_remove(held);
        let at = self
            .free
            .iter()
            .position(|(held, _)| *held > offset)
            .unwrap_or(self.free.len());
        self.free.insert(at, (offset, quads));
        if at + 1 < self.free.len() && self.free[at].0 + self.free[at].1 == self.free[at + 1].0 {
            let next = self.free.remove(at + 1);
            self.free[at].1 += next.1;
        }
        if at > 0 && self.free[at - 1].0 + self.free[at - 1].1 == self.free[at].0 {
            let tail = self.free.remove(at);
            self.free[at - 1].1 += tail.1;
        }
    }
}

struct Gpu<'a> {
    device: &'a Device,
    transfer: &'a mut grana_gpu::Transfer,
    layouts: &'a Layouts,
    encoder: &'a mut CommandEncoder,
}

struct Piece<'a> {
    key: SegmentKey,
    corners: &'a [[f32; 2]],
    style: u32,
    quads: u32,
}

struct Draw {
    group: BindGroup,
    base_vertex: u32,
    quads: u32,
}

struct Indexed {
    index: Box<SectionIndex>,
    bytes: u64,
    seq: u64,
}

struct LayerIndex {
    axis: u8,
    geometry: u64,
    objects: Vec<Option<Indexed>>,
}

struct StyleTable {
    styles: Table<SectionStyle>,
    plane: Buffer,
    group: Option<BindGroup>,
}

impl StyleTable {
    fn new(device: &Device) -> Self {
        Self {
            styles: Table::new(device, "grana.section.styles"),
            plane: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("grana.section.plane"),
                size: size_of::<SectionPlaneData>() as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            group: None,
        }
    }

    fn write(
        &mut self,
        device: &Device,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        layouts: &Layouts,
        styles: &[SectionStyle],
    ) {
        let grown = self.styles.write(device, transfer, encoder, styles);
        if grown || self.group.is_none() {
            self.group = Some(style_group(device, layouts, self));
        }
    }

    fn write_plane(
        &self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        plane: SectionPlaneData,
    ) {
        transfer.buffer(encoder, &self.plane, 0, bytemuck::bytes_of(&plane));
    }

    fn group(&self) -> Option<&BindGroup> {
        self.group.as_ref()
    }

    fn bytes(&self) -> u64 {
        self.styles.bytes() + self.plane.size()
    }
}

pub(crate) struct Sections {
    color: RenderPipeline,
    pick: RenderPipeline,
    geometry: Option<u64>,
    styles: Option<u64>,
    indices: HashMap<LayerKey, LayerIndex>,
    segments: HashMap<SegmentKey, Segment>,
    lru: VecDeque<(u64, SegmentKey)>,
    gpu_bytes: u64,
    index_bytes: u64,
    index_count: usize,
    index_lru: VecDeque<(u64, LayerKey, u32)>,
    clock: u64,
    cutter: SectionCutter,
    scratch: Vec<[f32; 2]>,
    pages: Vec<Option<Page>>,
    free_pages: Vec<u32>,
    transient: Vec<OwnSlot>,
    draws: Vec<Draw>,
    index: Buffer,
    style: StyleTable,
    cut_seconds: f64,
    write_seconds: f64,
    hits: usize,
    misses: usize,
}

impl Sections {
    pub(crate) fn new(device: &Device, layouts: &Layouts, pipelines: &Pipelines) -> Self {
        let module = crate::shader::module(device, "grana.section", PARTS);
        let color = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.section"),
            layout: Some(&layouts.section_pipeline),
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &module,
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
        let pick = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.section.pick"),
            layout: Some(&layouts.section_pipeline),
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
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
        let indices = (0..PAGE_QUADS * 6)
            .map(|index| (index / 6 * 4 + INDICES[index % 6]) as u32)
            .collect::<Vec<_>>();
        let index = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grana.section.indices"),
            contents: bytemuck::cast_slice(&indices),
            usage: BufferUsages::INDEX,
        });
        Self {
            color,
            pick,
            geometry: None,
            styles: None,
            indices: HashMap::new(),
            segments: HashMap::new(),
            lru: VecDeque::new(),
            gpu_bytes: 0,
            index_bytes: 0,
            index_count: 0,
            index_lru: VecDeque::new(),
            clock: 0,
            cutter: SectionCutter::new(),
            scratch: Vec::new(),
            pages: Vec::new(),
            free_pages: Vec::new(),
            transient: Vec::new(),
            draws: Vec::new(),
            index,
            style: StyleTable::new(device),
            cut_seconds: 0.0,
            write_seconds: 0.0,
            hits: 0,
            misses: 0,
        }
    }

    pub(crate) fn probe(&self) -> (f64, f64, usize, usize) {
        (self.cut_seconds, self.write_seconds, self.hits, self.misses)
    }

    pub(crate) fn clear(&mut self) {
        self.geometry = None;
        self.styles = None;
        self.indices.clear();
        self.segments.clear();
        self.lru.clear();
        self.gpu_bytes = 0;
        self.index_bytes = 0;
        self.index_count = 0;
        self.index_lru.clear();
        self.pages.clear();
        self.free_pages.clear();
        self.transient.clear();
        self.draws.clear();
        self.scratch.clear();
    }

    pub(crate) fn prepare(
        &mut self,
        device: &Device,
        transfer: &mut grana_gpu::Transfer,
        layouts: &Layouts,
        encoder: &mut CommandEncoder,
        scene: &SceneFrame<'_>,
        placement: Option<SectionPlacement>,
    ) {
        let plane = placement.map(|placement| {
            SectionPlane::new(
                placement.plane.normal(),
                placement.plane.right(),
                placement.plane.offset(),
            )
        });
        let (scene_stamp, style_stamp) = stamps(scene);
        let geometry = geometry_stamp(placement.map(PlaneKey::of), scene_stamp);
        self.cut_seconds = 0.0;
        self.write_seconds = 0.0;
        self.hits = 0;
        self.misses = 0;
        if self.geometry != Some(geometry) {
            self.geometry = Some(geometry);
            self.drop_transient();
            self.draws.clear();
            if let Some(placement) = placement {
                let (cut, write) = self.cut(device, transfer, layouts, encoder, scene, placement);
                self.cut_seconds = cut;
                self.write_seconds = write;
            }
        }
        let Some(plane) = plane else {
            return;
        };
        let origin = Vec3::from(plane.normal) * plane.offset;
        self.style.write_plane(
            transfer,
            encoder,
            SectionPlaneData {
                right: Vec3::from(plane.right).extend(0.0).to_array(),
                up: Vec3::from(plane.up).extend(0.0).to_array(),
                origin: origin.extend(0.0).to_array(),
            },
        );
        if self.styles != Some(style_stamp) {
            self.styles = Some(style_stamp);
            let mut rows = Vec::new();
            let mut row = 0usize;
            for layer in scene.layers {
                assert_eq!(
                    layer.pick_base as usize, row,
                    "section rows follow scene pick bases"
                );
                for style in layer.styles.iter() {
                    let [red, green, blue] = srgb_to_linear(style.color());
                    rows.push(SectionStyle {
                        color: [red, green, blue, style.opacity()],
                        flags: [f32::from(u8::from(style.visible())), 0.0, 0.0, 0.0],
                    });
                    row += 1;
                }
            }
            self.style.write(device, transfer, encoder, layouts, &rows);
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.gpu_bytes + self.index.size() + self.style.bytes()
    }

    fn charged(&self) -> u64 {
        self.gpu_bytes + ENTRY_BYTES * self.segments.len() as u64 + self.index_bytes
    }

    fn drop_transient(&mut self) {
        for slot in self.transient.drain(..) {
            self.gpu_bytes -= slot.bytes();
        }
    }

    fn admit(
        &mut self,
        need: u64,
        pinned: &HashSet<SegmentKey>,
        pinned_index: &HashSet<(LayerKey, u32)>,
        encoder: &mut CommandEncoder,
    ) -> bool {
        while self.charged() + need > BUDGET {
            if self.retire_page(encoder, pinned) {
                continue;
            }
            if self.evict_one(pinned) {
                continue;
            }
            if self.evict_index(pinned_index) {
                continue;
            }
            return false;
        }
        true
    }

    fn admit_index(
        &mut self,
        need: u64,
        pinned_index: &HashSet<(LayerKey, u32)>,
        pinned: &HashSet<SegmentKey>,
        encoder: &mut CommandEncoder,
    ) -> bool {
        while self.charged() + need > BUDGET {
            if self.evict_index(pinned_index) {
                continue;
            }
            if self.retire_page(encoder, pinned) {
                continue;
            }
            if self.evict_one(pinned) {
                continue;
            }
            return false;
        }
        true
    }

    fn unindex(&mut self, objects: Vec<Option<Indexed>>) {
        for held in objects.into_iter().flatten() {
            self.index_bytes -= held.bytes;
            self.index_count -= 1;
        }
    }

    fn touch_index(&mut self, layer: LayerKey, object: u32) -> u64 {
        self.clock += 1;
        let seq = self.clock;
        self.index_lru.push_back((seq, layer, object));
        if self.index_lru.len() > (self.index_count * 4).max(4096) {
            let mut live = Vec::with_capacity(self.index_count);
            for (held_layer, entry) in &self.indices {
                for (object, slot) in entry.objects.iter().enumerate() {
                    if let Some(held) = slot {
                        live.push((held.seq, *held_layer, object as u32));
                    }
                }
            }
            live.sort_by_key(|(seq, _, _)| *seq);
            self.index_lru = live.into();
        }
        seq
    }

    fn evict_index(&mut self, pinned: &HashSet<(LayerKey, u32)>) -> bool {
        loop {
            let Some((seq, layer, object)) = self.index_lru.pop_front() else {
                return false;
            };
            if pinned.contains(&(layer, object)) {
                continue;
            }
            let Some(entry) = self.indices.get_mut(&layer) else {
                continue;
            };
            let Some(slot) = entry.objects.get_mut(object as usize) else {
                continue;
            };
            let held = slot.as_ref();
            if held.is_none_or(|held| held.seq != seq) {
                continue;
            }
            let held = slot.take().expect("a queued index exists");
            self.index_bytes -= held.bytes;
            self.index_count -= 1;
            return true;
        }
    }

    fn best_page(&self, quads: u32) -> Option<usize> {
        self.pages
            .iter()
            .enumerate()
            .filter_map(|(at, page)| {
                page.as_ref()
                    .and_then(|page| page.best_fit(quads))
                    .map(|span| (span, at))
            })
            .min()
            .map(|(_, at)| at)
    }

    fn take_page(&mut self, device: &Device, layouts: &Layouts) -> usize {
        let at = match self.free_pages.pop() {
            Some(at) => at as usize,
            None => {
                self.pages.push(None);
                self.pages.len() - 1
            }
        };
        assert!(
            self.pages[at].is_none(),
            "a recycled page slot holds no page"
        );
        self.pages[at] = Some(Page::new(device, layouts));
        self.gpu_bytes += PAGE_BYTES;
        at
    }

    fn retire_page(&mut self, encoder: &mut CommandEncoder, pinned: &HashSet<SegmentKey>) -> bool {
        let mut candidates = self
            .pages
            .iter()
            .enumerate()
            .filter_map(|(at, page)| {
                let page = page.as_ref()?;
                if page.live == 0
                    || page
                        .occupants
                        .iter()
                        .any(|(_, _, key)| pinned.contains(key))
                {
                    return None;
                }
                Some((page.live, at))
            })
            .collect::<Vec<_>>();
        candidates.sort();
        for (_, source_at) in candidates {
            let Some(plan) = self.plan_retire(source_at) else {
                continue;
            };
            self.execute_retire(source_at, plan, encoder);
            return true;
        }
        false
    }

    fn plan_retire(&self, source_at: usize) -> Option<Vec<Migration>> {
        let mut simulated = self
            .pages
            .iter()
            .enumerate()
            .map(|(at, page)| {
                if at == source_at {
                    Vec::new()
                } else {
                    page.as_ref()
                        .map_or_else(Vec::new, |page| page.free.clone())
                }
            })
            .collect::<Vec<_>>();
        let source = self.pages[source_at].as_ref()?;
        let mut occupants = source.occupants.clone();
        occupants.sort_by_key(|(_, quads, _)| std::cmp::Reverse(*quads));
        let mut plan = Vec::with_capacity(occupants.len());
        for (offset, quads, key) in occupants {
            let mut best: Option<(u32, usize, u32)> = None;
            for (at, spans) in simulated.iter().enumerate() {
                if at == source_at {
                    continue;
                }
                for &(span_offset, span) in spans {
                    if span >= quads && best.is_none_or(|(held, _, _)| span < held) {
                        best = Some((span, at, span_offset));
                    }
                }
            }
            let (_, dest_at, dest_offset) = best?;
            let spans = &mut simulated[dest_at];
            let at = spans
                .iter()
                .position(|(held, _)| *held == dest_offset)
                .expect("a simulated span exists");
            if spans[at].1 == quads {
                spans.remove(at);
            } else {
                spans[at] = (dest_offset + quads, spans[at].1 - quads);
            }
            plan.push(Migration {
                key,
                from: offset,
                quads,
                dest: dest_at,
                to: dest_offset,
            });
        }
        Some(plan)
    }

    fn execute_retire(
        &mut self,
        source_at: usize,
        plan: Vec<Migration>,
        encoder: &mut CommandEncoder,
    ) {
        let source = self.pages[source_at]
            .take()
            .expect("a retiring page exists");
        let held_quads: u32 = plan.iter().map(|migration| migration.quads).sum();
        assert_eq!(
            source.live, held_quads,
            "a retiring page holds exactly the migrated segments"
        );
        assert_eq!(
            source.occupants.len(),
            plan.len(),
            "a retiring page holds exactly the migrated segments"
        );
        let source_corners = source.corners.buffer().clone();
        let source_styles = source.styles.buffer().clone();
        drop(source);
        for migration in plan {
            let Migration {
                key,
                from,
                quads,
                dest,
                to,
            } = migration;
            let (dest_corners, dest_styles) = {
                let dest_page = self.pages[dest]
                    .as_ref()
                    .expect("a migration destination exists");
                (
                    dest_page.corners.buffer().clone(),
                    dest_page.styles.buffer().clone(),
                )
            };
            encoder.copy_buffer_to_buffer(
                &source_corners,
                u64::from(from) * 4 * size_of::<[f32; 2]>() as u64,
                &dest_corners,
                u64::from(to) * 4 * size_of::<[f32; 2]>() as u64,
                u64::from(quads) * 4 * size_of::<[f32; 2]>() as u64,
            );
            encoder.copy_buffer_to_buffer(
                &source_styles,
                u64::from(from) * size_of::<u32>() as u64,
                &dest_styles,
                u64::from(to) * size_of::<u32>() as u64,
                u64::from(quads) * size_of::<u32>() as u64,
            );
            self.pages[dest]
                .as_mut()
                .expect("a migration destination exists")
                .alloc_at(to, quads, key);
            let segment = self
                .segments
                .get_mut(&key)
                .expect("a migrated segment exists");
            segment.slot = Slot::Page {
                page: dest as u32,
                offset: to,
            };
        }
        self.free_pages.push(source_at as u32);
        self.gpu_bytes -= PAGE_BYTES;
    }

    fn evict_one(&mut self, pinned: &HashSet<SegmentKey>) -> bool {
        loop {
            let Some((seq, key)) = self.lru.pop_front() else {
                return false;
            };
            let Some(segment) = self.segments.get(&key) else {
                continue;
            };
            if segment.seq != seq || pinned.contains(&key) {
                continue;
            }
            let segment = self.segments.remove(&key).expect("a queued segment exists");
            match segment.slot {
                Slot::Empty => {}
                Slot::Page { page, offset } => {
                    let page = page as usize;
                    let slot = self.pages[page].as_mut().expect("a segment page exists");
                    slot.release(offset, segment.quads);
                    if slot.live == 0 {
                        self.pages[page] = None;
                        self.free_pages.push(page as u32);
                        self.gpu_bytes -= PAGE_BYTES;
                    }
                }
                Slot::Own(slot) => {
                    self.gpu_bytes -= slot.bytes();
                }
            }
            return true;
        }
    }

    fn touch(&mut self, key: SegmentKey) -> u64 {
        self.clock += 1;
        let seq = self.clock;
        self.lru.push_back((seq, key));
        if self.lru.len() > (self.segments.len() * 4).max(4096) {
            let mut live = self
                .segments
                .iter()
                .map(|(key, segment)| (segment.seq, *key))
                .collect::<Vec<_>>();
            live.sort_by_key(|(seq, _)| *seq);
            self.lru = live.into();
        }
        seq
    }

    fn own_slot(
        device: &Device,
        layouts: &Layouts,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        corners: &[[f32; 2]],
        style: u32,
    ) -> OwnSlot {
        let quads = (corners.len() / 4) as u32;
        let mut corner_table =
            Table::with_capacity(device, "grana.section.corners", corners.len().max(1));
        corner_table.write(device, transfer, encoder, corners);
        let mut style_table =
            Table::with_capacity(device, "grana.section.quads", (quads as usize).max(1));
        style_table.write(device, transfer, encoder, &vec![style; quads as usize]);
        let group = group(
            device,
            layouts,
            &[
                BindGroupEntry {
                    binding: 0,
                    resource: corner_table.buffer().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: style_table.buffer().as_entire_binding(),
                },
            ],
        );
        OwnSlot {
            corners: corner_table,
            styles: style_table,
            group,
            quads,
        }
    }

    fn insert(
        &mut self,
        gpu: Gpu<'_>,
        key: SegmentKey,
        corners: &[[f32; 2]],
        style: u32,
        pinned: &HashSet<SegmentKey>,
        pinned_index: &HashSet<(LayerKey, u32)>,
    ) {
        let Gpu {
            device,
            transfer,
            layouts,
            encoder,
        } = gpu;
        assert!(
            corners.len().is_multiple_of(4),
            "a section piece holds whole quads"
        );
        let quads = (corners.len() / 4) as u32;
        if quads == 0 {
            if self.admit(ENTRY_BYTES, pinned, pinned_index, encoder) {
                let seq = self.touch(key);
                self.segments.insert(
                    key,
                    Segment {
                        slot: Slot::Empty,
                        quads: 0,
                        style,
                        seq,
                    },
                );
            }
            return;
        }
        if (quads as usize) <= PAGE_QUADS {
            let need = ENTRY_BYTES
                + if self.best_page(quads).is_some() {
                    0
                } else {
                    PAGE_BYTES
                };
            let mut placed = false;
            if self.admit(need, pinned, pinned_index, encoder) {
                let piece = Piece {
                    key,
                    corners,
                    style,
                    quads,
                };
                match self.best_page(quads) {
                    Some(at) => {
                        self.place_page(transfer, encoder, at, &piece);
                        placed = true;
                    }
                    None => {
                        if self.admit(ENTRY_BYTES + PAGE_BYTES, pinned, pinned_index, encoder) {
                            let at = self
                                .best_page(quads)
                                .unwrap_or_else(|| self.take_page(device, layouts));
                            self.place_page(transfer, encoder, at, &piece);
                            placed = true;
                        }
                    }
                }
            }
            if placed {
                return;
            }
        }
        if self.admit(
            own_bytes(quads) + ENTRY_BYTES,
            pinned,
            pinned_index,
            encoder,
        ) {
            let slot = Self::own_slot(device, layouts, transfer, encoder, corners, style);
            self.gpu_bytes += slot.bytes();
            let seq = self.touch(key);
            self.segments.insert(
                key,
                Segment {
                    slot: Slot::Own(Box::new(slot)),
                    quads,
                    style,
                    seq,
                },
            );
            return;
        }
        let slot = Self::own_slot(device, layouts, transfer, encoder, corners, style);
        self.gpu_bytes += slot.bytes();
        self.transient.push(slot);
    }

    fn place_page(
        &mut self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        at: usize,
        piece: &Piece<'_>,
    ) {
        let Piece {
            key,
            corners,
            style,
            quads,
        } = *piece;
        let page = self.pages[at].as_mut().expect("a segment page exists");
        let offset = page
            .alloc(key, quads)
            .expect("an admitted page fits the segment");
        page.corners
            .write_at(transfer, encoder, offset as usize * 4, corners);
        page.styles.write_at(
            transfer,
            encoder,
            offset as usize,
            &vec![style; quads as usize],
        );
        let seq = self.touch(key);
        self.segments.insert(
            key,
            Segment {
                slot: Slot::Page {
                    page: at as u32,
                    offset,
                },
                quads,
                style,
                seq,
            },
        );
    }

    fn cut(
        &mut self,
        device: &Device,
        transfer: &mut grana_gpu::Transfer,
        layouts: &Layouts,
        encoder: &mut CommandEncoder,
        scene: &SceneFrame<'_>,
        placement: SectionPlacement,
    ) -> (f64, f64) {
        let plane = SectionPlane::new(
            placement.plane.normal(),
            placement.plane.right(),
            placement.plane.offset(),
        );
        let mut cut_seconds = 0.0f64;
        let mut write_seconds = 0.0f64;
        let dropped = self
            .indices
            .keys()
            .filter(|key| !scene.layers.iter().any(|layer| layer.key == **key))
            .copied()
            .collect::<Vec<_>>();
        for key in dropped {
            let entry = self.indices.remove(&key).expect("a dropped layer exists");
            self.unindex(entry.objects);
        }
        let plane_key = PlaneKey::of(placement);
        let axis = placement.axis;
        let mut pinned: HashSet<SegmentKey> = HashSet::new();
        let mut pinned_index: HashSet<(LayerKey, u32)> = HashSet::new();
        for layer in scene.layers {
            assert_eq!(
                layer.mesh.groups().len(),
                layer.styles.len(),
                "section objects and styles agree"
            );
            let key = layer.key;
            let mut stale: Vec<Option<Indexed>> = Vec::new();
            {
                let entry = self.indices.entry(key).or_insert_with(|| LayerIndex {
                    axis,
                    geometry: layer.geometry,
                    objects: Vec::new(),
                });
                if entry.axis != axis || entry.geometry != layer.geometry {
                    stale = std::mem::replace(
                        entry,
                        LayerIndex {
                            axis,
                            geometry: layer.geometry,
                            objects: Vec::new(),
                        },
                    )
                    .objects;
                }
                if entry.objects.len() != layer.mesh.groups().len() {
                    let mut replaced = std::mem::replace(
                        &mut entry.objects,
                        (0..layer.mesh.groups().len()).map(|_| None).collect(),
                    );
                    stale.append(&mut replaced);
                }
            }
            self.unindex(stale);
            for (object, style) in layer.styles.iter().enumerate() {
                if !style.visible() {
                    continue;
                }
                let style_index = layer.pick_base + object as u32;
                let mut piece = 0u32;
                let mut ephemeral: Option<Box<SectionIndex>> = None;
                let mut resume: Option<SectionResume> = None;
                loop {
                    let segment_key = SegmentKey {
                        layer: key,
                        geometry: layer.geometry,
                        object: object as u32,
                        plane: plane_key,
                        piece,
                    };
                    pinned.insert(segment_key);
                    let cached = self
                        .segments
                        .get(&segment_key)
                        .map(|segment| (segment.quads, segment.style));
                    match cached {
                        Some((quads, held_style)) => {
                            self.hits += 1;
                            let seq = self.touch(segment_key);
                            if held_style != style_index && quads > 0 {
                                let kind = match &self
                                    .segments
                                    .get(&segment_key)
                                    .expect("a cached segment exists")
                                    .slot
                                {
                                    Slot::Empty => None,
                                    Slot::Page { page, offset } => Some((*page, *offset)),
                                    Slot::Own(_) => None,
                                };
                                let values = vec![style_index; quads as usize];
                                match kind {
                                    Some((page, offset)) => {
                                        self.pages[page as usize]
                                            .as_mut()
                                            .expect("a restyled segment page exists")
                                            .styles
                                            .write_at(transfer, encoder, offset as usize, &values);
                                    }
                                    None => {
                                        let segment = self
                                            .segments
                                            .get_mut(&segment_key)
                                            .expect("a cached segment exists");
                                        if let Slot::Own(slot) = &mut segment.slot {
                                            slot.styles.write_at(transfer, encoder, 0, &values);
                                        }
                                    }
                                }
                            }
                            let segment = self
                                .segments
                                .get_mut(&segment_key)
                                .expect("a cached segment exists");
                            segment.seq = seq;
                            segment.style = style_index;
                            let segment = self
                                .segments
                                .get(&segment_key)
                                .expect("a cached segment exists");
                            push_draws(&mut self.draws, &self.pages, &segment.slot, segment.quads);
                            break;
                        }
                        None => {
                            self.misses += 1;
                            let mut corners = std::mem::take(&mut self.scratch);
                            corners.clear();
                            let polygon = layer.shape != LayerShape::Mesh;
                            let retained = if polygon {
                                false
                            } else {
                                let held = self
                                    .indices
                                    .get(&key)
                                    .expect("a layer index exists")
                                    .objects[object]
                                    .is_some();
                                if !held && ephemeral.is_none() {
                                    let fresh = Box::new(SectionIndex::new(
                                        &layer.mesh,
                                        object,
                                        plane.normal,
                                    ));
                                    let bytes = fresh.bytes();
                                    if self.admit_index(bytes, &pinned_index, &pinned, encoder) {
                                        let seq = self.touch_index(key, object as u32);
                                        let slot = &mut self
                                            .indices
                                            .get_mut(&key)
                                            .expect("a layer index exists")
                                            .objects[object];
                                        *slot = Some(Indexed {
                                            index: fresh,
                                            bytes,
                                            seq,
                                        });
                                        self.index_bytes += bytes;
                                        self.index_count += 1;
                                        pinned_index.insert((key, object as u32));
                                    } else {
                                        ephemeral = Some(fresh);
                                    }
                                }
                                self.indices
                                    .get(&key)
                                    .expect("a layer index exists")
                                    .objects[object]
                                    .is_some()
                            };
                            let cutting = std::time::Instant::now();
                            let cut = if polygon {
                                polygon_section(
                                    &layer.mesh,
                                    object,
                                    &plane,
                                    layer.shape,
                                    &mut corners,
                                )
                            } else if retained {
                                let seq = self.touch_index(key, object as u32);
                                pinned_index.insert((key, object as u32));
                                let held = self
                                    .indices
                                    .get_mut(&key)
                                    .expect("a layer index exists")
                                    .objects[object]
                                    .as_mut()
                                    .expect("a retained index exists");
                                held.seq = seq;
                                self.cutter.cut_indexed(
                                    &layer.mesh,
                                    object,
                                    &plane,
                                    &held.index,
                                    resume,
                                    &mut corners,
                                )
                            } else {
                                let index = ephemeral.as_mut().expect("an ephemeral index exists");
                                self.cutter.cut_indexed(
                                    &layer.mesh,
                                    object,
                                    &plane,
                                    index,
                                    resume,
                                    &mut corners,
                                )
                            };
                            cut_seconds += cutting.elapsed().as_secs_f64();
                            assert!(
                                corners.len().is_multiple_of(4),
                                "a cut piece holds whole quads"
                            );
                            let writing = std::time::Instant::now();
                            self.insert(
                                Gpu {
                                    device,
                                    transfer: &mut *transfer,
                                    layouts,
                                    encoder: &mut *encoder,
                                },
                                segment_key,
                                &corners,
                                style_index,
                                &pinned,
                                &pinned_index,
                            );
                            write_seconds += writing.elapsed().as_secs_f64();
                            corners.clear();
                            self.scratch = corners;
                            if let Some(segment) = self.segments.get(&segment_key) {
                                push_draws(
                                    &mut self.draws,
                                    &self.pages,
                                    &segment.slot,
                                    segment.quads,
                                );
                            } else if let Some(slot) = self.transient.last() {
                                let group = slot.group.clone();
                                let total = slot.quads;
                                let mut start = 0u32;
                                while start < total {
                                    let count = (total - start).min(PAGE_QUADS as u32);
                                    self.draws.push(Draw {
                                        group: group.clone(),
                                        base_vertex: start * 4,
                                        quads: count,
                                    });
                                    start += count;
                                }
                            }
                            resume = cut.next;
                            piece += 1;
                            if resume.is_none() {
                                break;
                            }
                        }
                    }
                }
            }
        }
        while self.charged() > BUDGET {
            if self.retire_page(encoder, &pinned) {
                continue;
            }
            if self.evict_one(&pinned) {
                continue;
            }
            if self.evict_index(&pinned_index) {
                continue;
            }
            break;
        }
        (cut_seconds, write_seconds)
    }

    pub(crate) fn draw<'a>(&'a self, pass: &mut RenderPass<'a>, scene: &'a BindGroup) {
        let Some(styles) = self.style.group() else {
            return;
        };
        pass.set_pipeline(&self.color);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(2, styles, &[]);
        pass.set_index_buffer(self.index.slice(..), IndexFormat::Uint32);
        for draw in &self.draws {
            pass.set_bind_group(1, &draw.group, &[]);
            pass.draw_indexed(0..draw.quads * 6, draw.base_vertex as i32, 0..1);
        }
    }

    pub(crate) fn draw_pick<'a>(&'a self, pass: &mut RenderPass<'a>, scene: &'a BindGroup) {
        let Some(styles) = self.style.group() else {
            return;
        };
        pass.set_pipeline(&self.pick);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(2, styles, &[]);
        pass.set_index_buffer(self.index.slice(..), IndexFormat::Uint32);
        for draw in &self.draws {
            pass.set_bind_group(1, &draw.group, &[]);
            pass.draw_indexed(0..draw.quads * 6, draw.base_vertex as i32, 0..1);
        }
    }
}

fn push_draws(draws: &mut Vec<Draw>, pages: &[Option<Page>], slot: &Slot, quads: u32) {
    if quads == 0 {
        return;
    }
    match slot {
        Slot::Empty => {}
        Slot::Page { page, offset } => {
            let group = pages[*page as usize]
                .as_ref()
                .expect("a drawn segment page exists")
                .group
                .clone();
            draws.push(Draw {
                group,
                base_vertex: offset * 4,
                quads,
            });
        }
        Slot::Own(slot) => {
            let mut start = 0u32;
            while start < quads {
                let count = PAGE_QUADS.min((quads - start) as usize) as u32;
                draws.push(Draw {
                    group: slot.group.clone(),
                    base_vertex: start * 4,
                    quads: count,
                });
                start += count;
            }
        }
    }
}

fn own_bytes(quads: u32) -> u64 {
    u64::from(quads) * (4 * size_of::<[f32; 2]>() + size_of::<u32>()) as u64
}

fn triangle_area2(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs()
}

fn polygon_section(
    mesh: &PackedMesh,
    object: usize,
    plane: &SectionPlane,
    shape: LayerShape,
    corners: &mut Vec<[f32; 2]>,
) -> grana_geometry::SectionCut {
    let before = corners.len();
    let group = &mesh.groups()[object];
    let extent = [0, 1, 2].map(|axis| group.scale()[axis] * 65535.0);
    let max_extent = extent.iter().copied().fold(0.0f32, f32::max);
    let reach = (0..3)
        .map(|axis| {
            let low = group.min()[axis].abs();
            let high = (group.min()[axis] + extent[axis]).abs();
            low.max(high)
        })
        .fold(0.0f32, f32::max);
    let tolerance = (max_extent.max(reach) * 1.0e-4).max(1.0e-6);
    let mut segments: Vec<([f32; 2], [f32; 2])> = Vec::new();
    for triangle in 0..group.index_count() as usize / 3 {
        let points = mesh.triangle(object, triangle);
        let distances = points.map(|point| plane.distance(point));
        if distances.iter().all(|value| value.abs() <= tolerance) {
            let projected = points.map(|point| plane.project(point));
            if triangle_area2(projected[0], projected[1], projected[2])
                > tolerance * tolerance * 0.01
            {
                corners.extend([projected[0], projected[1], projected[2], projected[2]]);
            }
            continue;
        }
        if shape == LayerShape::PolygonOutline {
            continue;
        }
        let mut found: Vec<[f32; 3]> = Vec::with_capacity(2);
        for edge in 0..3 {
            let next = (edge + 1) % 3;
            let from = points[edge];
            let to = points[next];
            let a = distances[edge];
            let b = distances[next];
            if !((a <= 0.0 && b > 0.0) || (b <= 0.0 && a > 0.0)) {
                continue;
            }
            let t = a / (a - b);
            let point = [
                from[0] + (to[0] - from[0]) * t,
                from[1] + (to[1] - from[1]) * t,
                from[2] + (to[2] - from[2]) * t,
            ];
            if found.iter().all(|held| {
                (0..3)
                    .map(|axis| (held[axis] - point[axis]).powi(2))
                    .sum::<f32>()
                    > tolerance * tolerance
            }) {
                found.push(point);
            }
        }
        if found.len() == 2 {
            segments.push((plane.project(found[0]), plane.project(found[1])));
        }
    }
    if !segments.is_empty() {
        let half = (max_extent * 0.02).max(tolerance);
        let (origin, direction) = {
            let (first, last) = segments[0];
            let dx = last[0] - first[0];
            let dy = last[1] - first[1];
            let length = dx.hypot(dy);
            if length > tolerance {
                (first, Some([dx / length, dy / length]))
            } else {
                (first, None)
            }
        };
        let mut emit = |from: [f32; 2], to: [f32; 2], normal: [f32; 2]| {
            if (to[0] - from[0]).hypot(to[1] - from[1]) <= tolerance {
                return;
            }
            let offset = [normal[0] * half, normal[1] * half];
            corners.extend([
                [from[0] - offset[0], from[1] - offset[1]],
                [from[0] + offset[0], from[1] + offset[1]],
                [to[0] + offset[0], to[1] + offset[1]],
                [to[0] - offset[0], to[1] - offset[1]],
            ]);
        };
        if let Some(direction) = direction {
            let normal = [-direction[1], direction[0]];
            let mut intervals = Vec::with_capacity(segments.len());
            let mut collinear = true;
            for (from, to) in &segments {
                let rx = from[0] - origin[0];
                let ry = from[1] - origin[1];
                if (rx * direction[1] - ry * direction[0]).abs() > tolerance * 4.0 {
                    collinear = false;
                    break;
                }
                let t0 = rx * direction[0] + ry * direction[1];
                let t1 = (to[0] - origin[0]) * direction[0] + (to[1] - origin[1]) * direction[1];
                intervals.push(if t0 <= t1 { (t0, t1) } else { (t1, t0) });
            }
            if collinear {
                intervals.sort_by(|left, right| left.0.total_cmp(&right.0));
                let mut merged: Vec<(f32, f32)> = Vec::new();
                for (low, high) in intervals {
                    if let Some(last) = merged.last_mut()
                        && low <= last.1 + tolerance * 2.0
                    {
                        last.1 = last.1.max(high);
                    } else {
                        merged.push((low, high));
                    }
                }
                for (low, high) in merged {
                    let from = [
                        origin[0] + direction[0] * low,
                        origin[1] + direction[1] * low,
                    ];
                    let to = [
                        origin[0] + direction[0] * high,
                        origin[1] + direction[1] * high,
                    ];
                    emit(from, to, normal);
                }
            } else {
                for (from, to) in &segments {
                    let dx = to[0] - from[0];
                    let dy = to[1] - from[1];
                    let length = dx.hypot(dy);
                    if length > tolerance {
                        emit(*from, *to, [-dy / length, dx / length]);
                    }
                }
            }
        } else {
            for (from, to) in &segments {
                let dx = to[0] - from[0];
                let dy = to[1] - from[1];
                let length = dx.hypot(dy);
                if length > tolerance {
                    emit(*from, *to, [-dy / length, dx / length]);
                }
            }
        }
    }
    grana_geometry::SectionCut {
        quads: (corners.len() - before) / 4,
        next: None,
    }
}

fn group(device: &Device, layouts: &Layouts, entries: &[BindGroupEntry<'_>]) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("grana.section.group"),
        layout: &layouts.section,
        entries,
    })
}

fn style_group(device: &Device, layouts: &Layouts, style: &StyleTable) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("grana.section.style.group"),
        layout: &layouts.section_style,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: style.plane.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 1,
                resource: style.styles.buffer().as_entire_binding(),
            },
        ],
    })
}

fn geometry_stamp(plane: Option<PlaneKey>, scene_stamp: u64) -> u64 {
    let mut digest = Digest::new();
    match plane {
        Some(key) => {
            digest.mix(u64::from(key.axis));
            digest.mix(u64::from(key.index));
            digest.mix(scene_stamp);
        }
        None => digest.mix(u64::MAX),
    }
    digest.finish()
}

fn stamps(scene: &SceneFrame<'_>) -> (u64, u64) {
    let versions = scene.versions;
    let mut scene_digest = Digest::new();
    scene_digest.mix(versions.topology());
    scene_digest.mix(versions.classification());
    for layer in scene.layers {
        scene_digest.mix(layer.key.digest());
        scene_digest.mix(u64::from(layer.pick_base));
        scene_digest.mix(layer.geometry);
    }
    let mut style_digest = Digest::new();
    style_digest.mix(versions.classification());
    style_digest.mix(versions.appearance());
    (scene_digest.finish(), style_digest.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_geometry::{Mesh, MeshVertex};

    fn square() -> PackedMesh {
        let corners = [
            [-1.0f32, -1.0, 0.0],
            [1.0, -1.0, 0.0],
            [1.0, 1.0, 0.0],
            [-1.0, 1.0, 0.0],
        ];
        let vertices = corners
            .into_iter()
            .map(|position| MeshVertex::new(position, [0.0, 0.0, 1.0], 0))
            .collect();
        PackedMesh::new(Mesh::new(vertices, vec![0, 1, 2, 0, 2, 3]))
    }

    #[test]
    fn polygon_sections_fill_coplanar_planes_and_cut_cross_sections() {
        let mesh = square();
        let mut corners = Vec::new();
        let coplanar = SectionPlane::new(Vec3::Z, Vec3::X, 0.0);
        let cut = polygon_section(&mesh, 0, &coplanar, LayerShape::PolygonFill, &mut corners);
        assert_eq!(
            cut.quads, 2,
            "the coplanar square keeps both fill triangles"
        );
        assert!(cut.next.is_none());
        corners.clear();
        let crossing = SectionPlane::new(Vec3::X, Vec3::Y, 0.0);
        let cut = polygon_section(&mesh, 0, &crossing, LayerShape::PolygonFill, &mut corners);
        assert_eq!(
            cut.quads, 1,
            "a vertical section merges the crossing triangles into one stroke"
        );
        assert!(corners.iter().flatten().all(|value| value.is_finite()));
        corners.clear();
        let outline = polygon_section(
            &mesh,
            0,
            &crossing,
            LayerShape::PolygonOutline,
            &mut corners,
        );
        assert_eq!(
            outline.quads, 0,
            "the fill layer alone draws the zero thickness cross section"
        );
        let outside = SectionPlane::new(Vec3::X, Vec3::Y, 2.0);
        let cut = polygon_section(&mesh, 0, &outside, LayerShape::PolygonFill, &mut corners);
        assert_eq!(cut.quads, 0, "a plane beyond the square cuts nothing");
    }
}
