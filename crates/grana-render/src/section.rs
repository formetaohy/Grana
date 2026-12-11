use std::collections::{HashMap, HashSet, VecDeque};

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use grana_display::Plane;
use grana_geometry::{SectionCutter, SectionIndex, SectionPlane, SectionResume};
use grana_gpu::{Pipelines, Table};
use grana_volume::srgb_to_linear;
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BlendComponent, BlendFactor, BlendOperation,
    BlendState, Buffer, BufferUsages, ColorTargetState, ColorWrites, Device, FragmentState,
    IndexFormat, MultisampleState, PrimitiveState, RenderPass, RenderPipeline,
    RenderPipelineDescriptor, VertexState, util::DeviceExt,
};

use crate::layout::Layouts;
use crate::schema::{Digest, LayerKey, SceneFrame};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PlaneKey {
    normal: [u32; 3],
    right: [u32; 3],
    offset: u32,
}

impl PlaneKey {
    fn of(plane: SectionPlane) -> Self {
        Self {
            normal: plane.normal.map(f32::to_bits),
            right: plane.right.map(f32::to_bits),
            offset: plane.offset.to_bits(),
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

struct Page {
    corners: Table<[f32; 2]>,
    styles: Table<u32>,
    group: BindGroup,
    free: Vec<(u32, u32)>,
    live: u32,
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
        }
    }

    fn fits(&self, quads: u32) -> bool {
        self.free.iter().any(|(_, span)| *span >= quads)
    }

    fn alloc(&mut self, quads: u32) -> Option<u32> {
        let at = self.free.iter().position(|(_, span)| *span >= quads)?;
        let (offset, span) = self.free[at];
        if span == quads {
            self.free.remove(at);
        } else {
            self.free[at] = (offset + quads, span - quads);
        }
        self.live += quads;
        Some(offset)
    }

    fn release(&mut self, offset: u32, quads: u32) {
        self.live -= quads;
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
    upload: &'a mut grana_gpu::Upload,
    layouts: &'a Layouts,
}

struct Draw {
    group: BindGroup,
    base_vertex: u32,
    quads: u32,
}

struct LayerIndex {
    normal: [u32; 3],
    geometry: u64,
    objects: Vec<Option<Box<SectionIndex>>>,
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
        upload: &mut grana_gpu::Upload,
        layouts: &Layouts,
        styles: &[SectionStyle],
    ) {
        let grown = self.styles.write(device, upload, styles);
        if grown || self.group.is_none() {
            self.group = Some(style_group(device, layouts, self));
        }
    }

    fn write_plane(&self, upload: &mut grana_gpu::Upload, plane: SectionPlaneData) {
        upload.buffer(&self.plane, 0, bytemuck::bytes_of(&plane));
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
        self.pages.clear();
        self.free_pages.clear();
        self.transient.clear();
        self.draws.clear();
        self.scratch.clear();
    }

    pub(crate) fn prepare(
        &mut self,
        device: &Device,
        upload: &mut grana_gpu::Upload,
        layouts: &Layouts,
        scene: &SceneFrame<'_>,
        plane: Option<Plane>,
    ) {
        let plane =
            plane.map(|plane| SectionPlane::new(plane.normal(), plane.right(), plane.offset()));
        let (scene_stamp, style_stamp) = stamps(scene);
        let geometry = geometry_stamp(plane.map(PlaneKey::of), scene_stamp);
        self.cut_seconds = 0.0;
        self.write_seconds = 0.0;
        self.hits = 0;
        self.misses = 0;
        if self.geometry != Some(geometry) {
            self.geometry = Some(geometry);
            self.drop_transient();
            self.draws.clear();
            if let Some(plane) = plane {
                let (cut, write) = self.cut(device, upload, layouts, scene, plane);
                self.cut_seconds = cut;
                self.write_seconds = write;
            }
        }
        let Some(plane) = plane else {
            return;
        };
        let origin = Vec3::from(plane.normal) * plane.offset;
        self.style.write_plane(
            upload,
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
            self.style.write(device, upload, layouts, &rows);
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.gpu_bytes + self.index.size() + self.style.bytes()
    }

    fn charged(&self) -> u64 {
        self.gpu_bytes + ENTRY_BYTES * self.segments.len() as u64
    }

    fn drop_transient(&mut self) {
        for slot in self.transient.drain(..) {
            self.gpu_bytes -= slot.bytes() + ENTRY_BYTES;
        }
    }

    fn admit(&mut self, need: u64, pinned: &HashSet<SegmentKey>) -> bool {
        while self.charged() + need > BUDGET {
            if !self.evict_one(pinned) {
                return false;
            }
        }
        true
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
            self.gpu_bytes -= ENTRY_BYTES;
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
        upload: &mut grana_gpu::Upload,
        corners: &[[f32; 2]],
        style: u32,
    ) -> OwnSlot {
        let quads = (corners.len() / 4) as u32;
        let mut corner_table =
            Table::with_capacity(device, "grana.section.corners", corners.len().max(1));
        corner_table.write(device, upload, corners);
        let mut style_table =
            Table::with_capacity(device, "grana.section.quads", (quads as usize).max(1));
        style_table.write(device, upload, &vec![style; quads as usize]);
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
    ) {
        let Gpu {
            device,
            upload,
            layouts,
        } = gpu;
        assert!(
            corners.len().is_multiple_of(4),
            "a section piece holds whole quads"
        );
        let quads = (corners.len() / 4) as u32;
        if quads == 0 {
            if self.admit(ENTRY_BYTES, pinned) {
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
            let fit = self
                .pages
                .iter()
                .position(|page| page.as_ref().is_some_and(|page| page.fits(quads)));
            let need = if fit.is_some() {
                ENTRY_BYTES
            } else {
                ENTRY_BYTES + PAGE_BYTES
            };
            if self.admit(need, pinned) {
                let at = fit
                    .or_else(|| self.pages.iter().position(|page| page.is_none()))
                    .unwrap_or_else(|| {
                        self.pages.push(None);
                        self.pages.len() - 1
                    });
                if self.pages[at].is_none() {
                    self.pages[at] = Some(Page::new(device, layouts));
                    self.gpu_bytes += PAGE_BYTES;
                }
                let page = self.pages[at].as_mut().expect("a segment page exists");
                let offset = page
                    .alloc(quads)
                    .expect("an admitted page fits the segment");
                page.corners.write_at(upload, offset as usize * 4, corners);
                page.styles
                    .write_at(upload, offset as usize, &vec![style; quads as usize]);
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
                return;
            }
        }
        if self.admit(own_bytes(quads) + ENTRY_BYTES, pinned) {
            let slot = Self::own_slot(device, layouts, upload, corners, style);
            self.gpu_bytes += slot.bytes() + ENTRY_BYTES;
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
        let slot = Self::own_slot(device, layouts, upload, corners, style);
        self.gpu_bytes += slot.bytes() + ENTRY_BYTES;
        self.transient.push(slot);
    }

    fn cut(
        &mut self,
        device: &Device,
        upload: &mut grana_gpu::Upload,
        layouts: &Layouts,
        scene: &SceneFrame<'_>,
        plane: SectionPlane,
    ) -> (f64, f64) {
        let mut cut_seconds = 0.0f64;
        let mut write_seconds = 0.0f64;
        self.indices
            .retain(|key, _| scene.layers.iter().any(|layer| layer.key == *key));
        let plane_key = PlaneKey::of(plane);
        let normal_bits = plane.normal.map(f32::to_bits);
        let mut pinned: HashSet<SegmentKey> = HashSet::new();
        for layer in scene.layers {
            assert_eq!(
                layer.mesh.groups().len(),
                layer.styles.len(),
                "section objects and styles agree"
            );
            let key = layer.key;
            let entry = self.indices.entry(key).or_insert_with(|| LayerIndex {
                normal: normal_bits,
                geometry: layer.geometry,
                objects: Vec::new(),
            });
            if entry.normal != normal_bits || entry.geometry != layer.geometry {
                *entry = LayerIndex {
                    normal: normal_bits,
                    geometry: layer.geometry,
                    objects: Vec::new(),
                };
            }
            if entry.objects.len() != layer.mesh.groups().len() {
                entry.objects = (0..layer.mesh.groups().len()).map(|_| None).collect();
            }
            for (object, style) in layer.styles.iter().enumerate() {
                if !style.visible() {
                    continue;
                }
                let style_index = layer.pick_base + object as u32;
                let mut piece = 0u32;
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
                                            .write_at(upload, offset as usize, &values);
                                    }
                                    None => {
                                        let segment = self
                                            .segments
                                            .get_mut(&segment_key)
                                            .expect("a cached segment exists");
                                        if let Slot::Own(slot) = &mut segment.slot {
                                            slot.styles.write_at(upload, 0, &values);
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
                            let index = self
                                .indices
                                .get_mut(&key)
                                .expect("a layer index exists")
                                .objects[object]
                                .get_or_insert_with(|| {
                                    Box::new(SectionIndex::new(&layer.mesh, object, plane.normal))
                                });
                            let cutting = std::time::Instant::now();
                            let cut = self.cutter.cut_indexed(
                                &layer.mesh,
                                object,
                                &plane,
                                index,
                                resume,
                                &mut corners,
                            );
                            cut_seconds += cutting.elapsed().as_secs_f64();
                            assert!(
                                corners.len().is_multiple_of(4),
                                "a cut piece holds whole quads"
                            );
                            let writing = std::time::Instant::now();
                            self.insert(
                                Gpu {
                                    device,
                                    upload: &mut *upload,
                                    layouts,
                                },
                                segment_key,
                                &corners,
                                style_index,
                                &pinned,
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
        while self.charged() > BUDGET && self.evict_one(&pinned) {}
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
            for value in key.normal.into_iter().chain(key.right).chain([key.offset]) {
                digest.mix(u64::from(value));
            }
            digest.mix(scene_stamp);
        }
        None => digest.mix(u64::MAX),
    }
    digest.finish()
}

fn stamps(scene: &SceneFrame<'_>) -> (u64, u64) {
    let mut scene_digest = Digest::new();
    let mut style_digest = Digest::new();
    for layer in scene.layers {
        scene_digest.mix(layer.key.digest());
        scene_digest.mix(u64::from(layer.pick_base));
        scene_digest.mix(layer.geometry);
        for style in layer.styles.iter() {
            scene_digest.flag(style.visible());
            for value in style.color() {
                style_digest.real(value);
            }
            style_digest.real(style.opacity());
            style_digest.flag(style.visible());
        }
    }
    (scene_digest.finish(), style_digest.finish())
}
