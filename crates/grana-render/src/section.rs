use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use grana_display::Plane;
use grana_geometry::{PackedMesh, SectionCutter, SectionIndex, SectionPlane};
use grana_gpu::{Pipelines, Table};
use grana_volume::srgb_to_linear;
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BlendComponent, BlendFactor, BlendOperation,
    BlendState, Buffer, BufferUsages, ColorTargetState, ColorWrites, Device, FragmentState,
    IndexFormat, MultisampleState, PrimitiveState, RenderPass, RenderPipeline,
    RenderPipelineDescriptor, VertexState, util::DeviceExt,
};

use crate::layout::Layouts;
use crate::schema::{Digest, Layer, LayerKey, SceneFrame};
use crate::shader::Part;
use crate::target::{DEPTH_FORMAT, PICK_FORMAT, SCENE_FORMAT};

const PARTS: &[Part] = &[
    Part::Fragment(crate::shader::SOBOL),
    Part::Scene,
    Part::Fragment(crate::shader::SECTION),
];

const CHUNK_QUADS: usize = 1 << 16;
const SEGMENT_BUDGET: u64 = 256 << 20;
const SEGMENT_LIMIT: usize = 1 << 20;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Visibility {
    version: u64,
    structure: u64,
    geometry: u64,
    styles: u64,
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

struct Indices {
    geometry: u64,
    normal: [u32; 3],
    objects: Vec<SectionIndex>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SegmentKey {
    layer: LayerKey,
    geometry: u64,
    object: u32,
    plane: PlaneKey,
}

struct Segment {
    corners: Arc<Vec<[f32; 2]>>,
    seq: u64,
}

struct Chunk {
    corners: Table<[f32; 2]>,
    styles: Table<u32>,
    group: Option<BindGroup>,
    quads: u32,
}

impl Chunk {
    fn new(device: &Device) -> Self {
        Self {
            corners: Table::new(device, "grana.section.corners"),
            styles: Table::new(device, "grana.section.quads"),
            group: None,
            quads: 0,
        }
    }

    fn bytes(&self) -> u64 {
        self.corners.bytes() + self.styles.bytes()
    }

    fn write(
        &mut self,
        device: &Device,
        upload: &mut grana_gpu::Upload,
        layouts: &Layouts,
        corners: &[[f32; 2]],
        styles: &[u32],
    ) {
        let grown = self.corners.write(device, upload, corners);
        let grown = self.styles.write(device, upload, styles) || grown;
        if grown || self.group.is_none() {
            self.group = Some(group(
                device,
                layouts,
                &[
                    BindGroupEntry {
                        binding: 0,
                        resource: self.corners.buffer().as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: self.styles.buffer().as_entire_binding(),
                    },
                ],
            ));
        }
        self.quads = u32::try_from(styles.len()).expect("a section chunk holds u32 quads");
    }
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
    visibility: Option<Visibility>,
    styles: Option<(u64, u64)>,
    indices: HashMap<LayerKey, Indices>,
    segments: HashMap<SegmentKey, Segment>,
    segment_bytes: u64,
    clock: u64,
    cutter: SectionCutter,
    chunks: Vec<Chunk>,
    index: Buffer,
    style: StyleTable,
    corners: Vec<[f32; 2]>,
    quad_styles: Vec<u32>,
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
        let indices = (0..CHUNK_QUADS * 6)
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
            visibility: None,
            styles: None,
            indices: HashMap::new(),
            segments: HashMap::new(),
            segment_bytes: 0,
            clock: 0,
            cutter: SectionCutter::new(),
            chunks: Vec::new(),
            index,
            style: StyleTable::new(device),
            corners: Vec::new(),
            quad_styles: Vec::new(),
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
        self.visibility = None;
        self.styles = None;
        self.indices.clear();
        self.segments.clear();
        self.segment_bytes = 0;
        for chunk in &mut self.chunks {
            chunk.quads = 0;
        }
        self.corners.clear();
        self.quad_styles.clear();
    }

    pub(crate) fn prepare(
        &mut self,
        device: &Device,
        upload: &mut grana_gpu::Upload,
        layouts: &Layouts,
        scene: &SceneFrame<'_>,
        plane: Option<Plane>,
    ) {
        let plane = plane.map(|plane| {
            let normal = plane.normal();
            SectionPlane::new(normal, normal.any_orthonormal_vector(), plane.offset())
        });
        let key = plane.map(PlaneKey::of);
        let visibility = self.visibility(scene);
        let geometry = geometry_stamp(key, visibility);
        self.cut_seconds = 0.0;
        self.write_seconds = 0.0;
        self.hits = 0;
        self.misses = 0;
        if self.geometry != Some(geometry) {
            self.geometry = Some(geometry);
            self.corners.clear();
            self.quad_styles.clear();
            let cut_started = std::time::Instant::now();
            if let Some(plane) = plane {
                self.cut(scene, plane);
            }
            self.cut_seconds = cut_started.elapsed().as_secs_f64();
            let write_started = std::time::Instant::now();
            self.write_geometry(device, upload, layouts);
            self.write_seconds = write_started.elapsed().as_secs_f64();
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
        let styles = self.style_key(scene);
        if self.styles != Some(styles) {
            self.styles = Some(styles);
            let rows = scene
                .layers
                .iter()
                .flat_map(|layer| layer.styles.iter())
                .map(|style| {
                    let [red, green, blue] = srgb_to_linear(style.color());
                    SectionStyle {
                        color: [red, green, blue, style.opacity()],
                        flags: [f32::from(u8::from(style.visible())), 0.0, 0.0, 0.0],
                    }
                })
                .collect::<Vec<_>>();
            self.style.write(device, upload, layouts, &rows);
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        let chunks = self.chunks.iter().map(Chunk::bytes).sum::<u64>();
        self.index.size() + chunks + self.style.bytes()
    }

    fn visibility(&mut self, scene: &SceneFrame<'_>) -> Visibility {
        let mut structure = Digest::new();
        let mut geometry = Digest::new();
        for layer in scene.layers {
            structure.mix(layer.key.digest());
            structure.mix(u64::from(layer.pick_base));
            geometry.mix(layer.geometry);
        }
        let structure = structure.finish();
        let geometry = geometry.finish();
        let version = scene.versions.classification();
        if let Some(held) = self.visibility
            && held.version == version
            && held.structure == structure
        {
            return Visibility { geometry, ..held };
        }
        let mut digest = Digest::new();
        for layer in scene.layers {
            for style in layer.styles.iter() {
                digest.flag(style.visible());
            }
        }
        let held = Visibility {
            version,
            structure,
            geometry,
            styles: digest.finish(),
        };
        self.visibility = Some(held);
        held
    }

    fn style_key(&self, scene: &SceneFrame<'_>) -> (u64, u64) {
        let version = scene.versions.appearance();
        match self.styles {
            Some(held) if held.0 == version => held,
            _ => (version, style_stamp(scene.layers)),
        }
    }

    fn cut(&mut self, scene: &SceneFrame<'_>, plane: SectionPlane) {
        self.indices
            .retain(|key, _| scene.layers.iter().any(|layer| layer.key == *key));
        let plane_key = PlaneKey::of(plane);
        let mut quads = Vec::new();
        let mut pinned: HashSet<SegmentKey> = HashSet::new();
        for layer in scene.layers {
            let indices = self
                .indices
                .entry(layer.key)
                .and_modify(|indices| {
                    if indices.normal != plane.normal.map(f32::to_bits)
                        || indices.geometry != layer.geometry
                    {
                        *indices = Indices::new(&layer.mesh, plane.normal, layer.geometry);
                    }
                })
                .or_insert_with(|| Indices::new(&layer.mesh, plane.normal, layer.geometry));
            for (object, index) in indices.objects.iter().enumerate() {
                if !layer.styles[object].visible() {
                    continue;
                }
                let key = SegmentKey {
                    layer: layer.key,
                    geometry: layer.geometry,
                    object: object as u32,
                    plane: plane_key,
                };
                pinned.insert(key);
                let corners = match self.segments.get(&key) {
                    Some(segment) => {
                        self.hits += 1;
                        let corners = Arc::clone(&segment.corners);
                        self.clock += 1;
                        let seq = self.clock;
                        if let Some(segment) = self.segments.get_mut(&key) {
                            segment.seq = seq;
                        }
                        corners
                    }
                    None => {
                        self.misses += 1;
                        quads.clear();
                        self.cutter
                            .cut_indexed(&layer.mesh, object, &plane, index, &mut quads);
                        if quads.is_empty() {
                            Arc::new(Vec::new())
                        } else {
                            let corners = Arc::new(quads.clone());
                            self.clock += 1;
                            let seq = self.clock;
                            self.segment_bytes += (corners.len() * size_of::<[f32; 2]>()) as u64;
                            self.segments.insert(
                                key,
                                Segment {
                                    corners: Arc::clone(&corners),
                                    seq,
                                },
                            );
                            corners
                        }
                    }
                };
                let style_index = layer.pick_base + object as u32;
                self.corners.extend_from_slice(&corners);
                self.quad_styles
                    .resize(self.quad_styles.len() + corners.len() / 4, style_index);
            }
        }
        self.evict(&pinned);
    }

    fn evict(&mut self, pinned: &HashSet<SegmentKey>) {
        while self.segment_bytes > SEGMENT_BUDGET || self.segments.len() > SEGMENT_LIMIT {
            let victim = self
                .segments
                .iter()
                .filter(|(key, _)| !pinned.contains(*key))
                .min_by_key(|(_, segment)| segment.seq)
                .map(|(key, _)| *key);
            let Some(key) = victim else {
                break;
            };
            let segment = self
                .segments
                .remove(&key)
                .expect("an evicted segment exists");
            self.segment_bytes -= (segment.corners.len() * size_of::<[f32; 2]>()) as u64;
        }
    }

    fn write_geometry(
        &mut self,
        device: &Device,
        upload: &mut grana_gpu::Upload,
        layouts: &Layouts,
    ) {
        let quads = self.quad_styles.len();
        let chunks = quads.div_ceil(CHUNK_QUADS);
        while self.chunks.len() < chunks {
            self.chunks.push(Chunk::new(device));
        }
        for (index, chunk) in self.chunks.iter_mut().enumerate() {
            let start = index * CHUNK_QUADS;
            let end = ((index + 1) * CHUNK_QUADS).min(quads);
            if start >= end {
                chunk.quads = 0;
                continue;
            }
            chunk.write(
                device,
                upload,
                layouts,
                &self.corners[start * 4..end * 4],
                &self.quad_styles[start..end],
            );
        }
    }

    pub(crate) fn draw<'a>(&'a self, pass: &mut RenderPass<'a>, scene: &'a BindGroup) {
        let Some(styles) = self.style.group() else {
            return;
        };
        pass.set_pipeline(&self.color);
        pass.set_bind_group(0, scene, &[]);
        pass.set_bind_group(2, styles, &[]);
        pass.set_index_buffer(self.index.slice(..), IndexFormat::Uint32);
        for chunk in &self.chunks {
            let Some(group) = chunk.group.as_ref() else {
                continue;
            };
            if chunk.quads == 0 {
                continue;
            }
            pass.set_bind_group(1, group, &[]);
            pass.draw_indexed(0..chunk.quads * 6, 0, 0..1);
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
        for chunk in &self.chunks {
            let Some(group) = chunk.group.as_ref() else {
                continue;
            };
            if chunk.quads == 0 {
                continue;
            }
            pass.set_bind_group(1, group, &[]);
            pass.draw_indexed(0..chunk.quads * 6, 0, 0..1);
        }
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

fn geometry_stamp(plane: Option<PlaneKey>, visibility: Visibility) -> u64 {
    let mut digest = Digest::new();
    match plane {
        Some(key) => {
            for value in key.normal.into_iter().chain(key.right).chain([key.offset]) {
                digest.mix(u64::from(value));
            }
            digest.mix(visibility.structure);
            digest.mix(visibility.geometry);
            digest.mix(visibility.styles);
        }
        None => digest.mix(u64::MAX),
    }
    digest.finish()
}

fn style_stamp(layers: &[Layer]) -> u64 {
    let mut digest = Digest::new();
    for layer in layers {
        for style in layer.styles.iter() {
            for value in style.color() {
                digest.real(value);
            }
            digest.real(style.opacity());
            digest.flag(style.visible());
        }
    }
    digest.finish()
}

impl Indices {
    fn new(mesh: &PackedMesh, normal: [f32; 3], geometry: u64) -> Self {
        let objects = (0..mesh.groups().len())
            .map(|object| SectionIndex::new(mesh, object, normal))
            .collect();
        Self {
            geometry,
            normal: normal.map(f32::to_bits),
            objects,
        }
    }
}
