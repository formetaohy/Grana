use std::collections::{HashMap, HashSet};

use bytemuck::{Pod, Zeroable};
use grana_geometry::PackedMesh;
use grana_gpu::Pipelines;
use grana_gpu::{MultiDraw, Table};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, Buffer, BufferUsages,
    ColorTargetState, ColorWrites, CommandEncoder, CompareFunction, ComputePipeline,
    ComputePipelineDescriptor, Device, FragmentState, IndexFormat, LoadOp, MultisampleState,
    Operations, PipelineLayoutDescriptor, PrimitiveState, RenderPass, RenderPassColorAttachment,
    RenderPassDepthStencilAttachment, RenderPassDescriptor, RenderPipeline,
    RenderPipelineDescriptor, StoreOp, TextureView, VertexAttribute, VertexBufferLayout,
    VertexFormat, VertexState, VertexStepMode, util::DeviceExt,
};

use crate::frame::CullKey;
use crate::layout::Layouts;
use crate::schema::{Layer, LayerKey, SceneFrame, Style};
use crate::shader::Part;
use crate::target::{NORMAL_FORMAT, PICK_FORMAT, SCENE_FORMAT};
use crate::volume::depth_state;
use grana_display::Shading;
use grana_volume::srgb_to_linear;

const CULL_PARTS: &[Part] = &[
    Part::Fragment(crate::shader::SOBOL),
    Part::Scene,
    Part::Fragment(crate::shader::MESH_CULL),
];
const NORMAL_PARTS: &[Part] = &[
    Part::Fragment(crate::shader::MESH_BINDING),
    Part::Fragment(crate::shader::MESH_BINDING_OBJECTS),
    Part::Fragment(crate::shader::OCTAHEDRAL),
    Part::Fragment(crate::shader::MESH_COMMON),
    Part::Fragment(crate::shader::MESH_VERTEX),
    Part::Fragment(crate::shader::MESH_NORMAL),
];
const OPAQUE: usize = 0;
const LAYER: usize = 1;
const PICK: usize = 2;
const SHADOW: usize = 3;
const REGIONS: usize = 4;
const UNIT: f32 = 65535.0;
const TILE: u32 = 256;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct PointData {
    position: [u16; 4],
    normal: [u16; 2],
    object: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ObjectData {
    center_radius: [f32; 4],
    minimum: [f32; 4],
    extent: [f32; 4],
    first_index: u32,
    index_count: u32,
    reserved: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct StyleData {
    color: [f32; 4],
    flags: [f32; 4],
    surface: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct MeshUniforms {
    view_projection: [[f32; 4]; 4],
    inverse_view_projection: [[f32; 4]; 4],
    eye: [f32; 4],
    light: [f32; 4],
    shading: [f32; 4],
    region_center: [f32; 4],
    region_axis: [[f32; 4]; 3],
    jitter: [f32; 4],
    light_view: [[f32; 4]; 4],
    light_reach: [f32; 4],
    shadow: [f32; 4],
    viewport: [f32; 4],
    oit: [u32; 4],
    clip: [f32; 4],
    forward: [f32; 4],
    projection: [f32; 4],
    lens: [f32; 4],
}

const _: () = {
    assert!(size_of::<PointData>() == 16);
    assert!(size_of::<ObjectData>() == 64);
    assert!(size_of::<StyleData>() == 48);
    assert!(size_of::<MeshUniforms>() == 448);
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct GeometryKey {
    owner: u64,
    part: u32,
    geometry: u64,
    detail: u16,
}

impl GeometryKey {
    fn of(layer: &Layer) -> Self {
        Self {
            owner: layer.key.owner(),
            part: layer.key.part(),
            geometry: layer.geometry,
            detail: layer.key.detail(),
        }
    }
}

pub(crate) fn surface_bytes(layers: &[Layer]) -> u64 {
    let mut geometries = HashSet::new();
    let mut total = 0u64;
    for layer in layers {
        let key = GeometryKey::of(layer);
        if geometries.insert(key) {
            total = total.saturating_add(MeshGeometry::planned_bytes(&layer.mesh));
        }
        total = total.saturating_add(MeshRows::planned_bytes(layer.objects()));
    }
    total
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurfaceInfo {
    requested: usize,
    drawn: usize,
    dropped: usize,
    version: u64,
}

impl SurfaceInfo {
    pub fn absent(requested: usize) -> Self {
        Self {
            requested,
            ..Self::default()
        }
    }

    pub fn requested(self) -> usize {
        self.requested
    }

    pub fn drawn(self) -> usize {
        self.drawn
    }

    pub fn dropped(self) -> usize {
        self.dropped
    }

    pub fn version(self) -> u64 {
        self.version
    }

    pub fn complete(self) -> bool {
        self.drawn == self.requested && self.dropped == 0
    }
}

pub(crate) struct MeshPasses {
    geometries: HashMap<GeometryKey, MeshGeometry>,
    rows: HashMap<LayerKey, MeshRows>,
    active: Vec<(GeometryKey, LayerKey)>,
    order: u64,
    budget: u64,
    resident: u64,
    surface: SurfaceInfo,
    epoch: u64,
    cull_key: Option<CullKey>,
    cull: ComputePipeline,
    compact: ComputePipeline,
    normal_pipeline: RenderPipeline,
    opaque_pipeline: RenderPipeline,
    oit_pipeline: RenderPipeline,
    oit_key_pipeline: RenderPipeline,
    pick_pipeline: RenderPipeline,
    shadow_pipeline: RenderPipeline,
    uniforms: Buffer,
    uniform_groups: Vec<BindGroup>,
    stride: u64,
}

pub(crate) struct Opaque<'a, 'b> {
    pub slot: usize,
    pub encoder: &'a mut CommandEncoder,
    pub region: [u32; 4],
    pub color: &'b TextureView,
    pub depth: &'b TextureView,
    pub shadow: &'b BindGroup,
    pub ao: &'b BindGroup,
}

pub(crate) struct Translucent<'a, 'b> {
    pub slot: usize,
    pub pass: &'b mut RenderPass<'a>,
    pub shadow: &'a BindGroup,
    pub oit: &'a BindGroup,
    pub depth: &'a BindGroup,
    pub ao: &'a BindGroup,
}

impl MeshPasses {
    pub(crate) fn new(
        device: &Device,
        layouts: &Layouts,
        budget: u64,
        pipelines: &Pipelines,
    ) -> Self {
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("grana.mesh.uniform.layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let oit_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.mesh.oit.pipeline_layout"),
            bind_group_layouts: &[
                Some(&uniform_layout),
                Some(&layouts.objects),
                Some(&layouts.styles),
                Some(&layouts.shadow),
                Some(&layouts.oit_write),
                None,
                Some(&layouts.depth),
                Some(&layouts.ao_read),
            ],
            immediate_size: 0,
        });
        let normal_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.mesh.normal.pipeline_layout"),
            bind_group_layouts: &[Some(&uniform_layout), Some(&layouts.objects)],
            immediate_size: 0,
        });
        let opaque_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.mesh.opaque.pipeline_layout"),
            bind_group_layouts: &[
                Some(&uniform_layout),
                Some(&layouts.objects),
                Some(&layouts.styles),
                Some(&layouts.shadow),
                None,
                None,
                None,
                Some(&layouts.ao_read),
            ],
            immediate_size: 0,
        });
        let shadow_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.mesh.shadow.pipeline_layout"),
            bind_group_layouts: &[
                Some(&uniform_layout),
                Some(&layouts.objects),
                Some(&layouts.styles),
            ],
            immediate_size: 0,
        });
        let pick_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.mesh.pick.pipeline_layout"),
            bind_group_layouts: &[
                Some(&uniform_layout),
                Some(&layouts.objects),
                None,
                None,
                None,
                Some(&layouts.pick),
            ],
            immediate_size: 0,
        });
        let cull_module = crate::shader::module(device, "grana.mesh.cull", CULL_PARTS);
        let cull = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("grana.mesh.cull"),
            layout: Some(&layouts.mesh_cull_pipeline),
            module: &cull_module,
            entry_point: Some("mesh_tally"),
            compilation_options: Default::default(),
            cache: pipelines.cache(),
        });
        let compact = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("grana.mesh.compact"),
            layout: Some(&layouts.mesh_cull_pipeline),
            module: &cull_module,
            entry_point: Some("mesh_compact"),
            compilation_options: Default::default(),
            cache: pipelines.cache(),
        });
        let normal_module = crate::shader::module(device, "grana.mesh.normal", NORMAL_PARTS);
        let prelude = crate::oit::prelude();
        let forward_module = crate::shader::module(
            device,
            "grana.mesh.forward",
            &[
                Part::Raw(&prelude),
                Part::Fragment(crate::shader::MESH_BINDING),
                Part::Fragment(crate::shader::MESH_BINDING_OBJECTS),
                Part::Fragment(crate::shader::OCTAHEDRAL),
                Part::Fragment(crate::shader::BRDF),
                Part::Fragment(crate::shader::MESH_SHADOW_SAMPLE),
                Part::Fragment(crate::shader::OIT_KEY),
                Part::Fragment(crate::shader::OIT),
                Part::Fragment(crate::shader::OPAQUE),
                Part::Fragment(crate::shader::MESH_COMMON),
                Part::Fragment(crate::shader::MESH_SHADE),
                Part::Fragment(crate::shader::MESH_VERTEX),
                Part::Fragment(crate::shader::MESH_SHADOW),
                Part::Fragment(crate::shader::MESH_FORWARD),
            ],
        );
        let normal_pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.mesh.normal"),
            layout: Some(&normal_layout),
            vertex: VertexState {
                module: &normal_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout())],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: Some(depth_state(true, CompareFunction::LessEqual)),
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &normal_module,
                entry_point: Some("fs_normal"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: NORMAL_FORMAT,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        let opaque_pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.mesh.opaque"),
            layout: Some(&opaque_layout),
            vertex: VertexState {
                module: &forward_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout())],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: Some(depth_state(false, CompareFunction::LessEqual)),
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &forward_module,
                entry_point: Some("fs_opaque"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: SCENE_FORMAT,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        let shadow_pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.mesh.shadow"),
            layout: Some(&shadow_layout),
            vertex: VertexState {
                module: &forward_module,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout())],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: Some(depth_state(true, CompareFunction::Less)),
            multisample: MultisampleState::default(),
            fragment: None,
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        let oit_pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.mesh.oit"),
            layout: Some(&oit_layout),
            vertex: VertexState {
                module: &forward_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout())],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &forward_module,
                entry_point: Some("fs_oit_color"),
                compilation_options: Default::default(),
                targets: &crate::oit::residual_targets(),
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        let oit_key_pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.mesh.oit.keys"),
            layout: Some(&oit_layout),
            vertex: VertexState {
                module: &forward_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout())],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &forward_module,
                entry_point: Some("fs_oit_keys"),
                compilation_options: Default::default(),
                targets: &crate::oit::key_targets(),
            }),
            multiview_mask: None,
            cache: pipelines.cache(),
        });
        let pick_pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("grana.mesh.pick"),
            layout: Some(&pick_layout),
            vertex: VertexState {
                module: &forward_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout())],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: Some(depth_state(true, CompareFunction::LessEqual)),
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &forward_module,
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
        let stride = (size_of::<MeshUniforms>() as u64).next_multiple_of(256);
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grana.mesh.uniforms"),
            size: stride * crate::table::SAMPLE_SLOTS as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_groups = (0..crate::table::SAMPLE_SLOTS)
            .map(|slot| {
                device.create_bind_group(&BindGroupDescriptor {
                    label: Some("grana.mesh.uniform.group"),
                    layout: &uniform_layout,
                    entries: &[BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &uniforms,
                            offset: slot as u64 * stride,
                            size: wgpu::BufferSize::new(size_of::<MeshUniforms>() as u64),
                        }),
                    }],
                })
            })
            .collect();
        Self {
            geometries: HashMap::new(),
            rows: HashMap::new(),
            active: Vec::new(),
            order: 0,
            budget,
            resident: 0,
            surface: SurfaceInfo::default(),
            epoch: 0,
            cull_key: None,
            cull,
            compact,
            normal_pipeline,
            opaque_pipeline,
            oit_pipeline,
            oit_key_pipeline,
            pick_pipeline,
            shadow_pipeline,
            uniforms,
            uniform_groups,
            stride,
        }
    }

    pub(crate) fn set_budget(&mut self, budget: u64) {
        self.budget = budget;
    }

    pub(crate) fn clear(&mut self) {
        self.geometries.clear();
        self.rows.clear();
        self.active.clear();
        self.resident = 0;
        self.surface = SurfaceInfo::default();
        self.epoch = self.epoch.wrapping_add(1);
        self.cull_key = None;
    }

    pub(crate) fn surface(&self) -> SurfaceInfo {
        self.surface
    }

    pub(crate) fn set(
        &mut self,
        device: &Device,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        layouts: &Layouts,
        scene: &SceneFrame<'_>,
    ) -> SurfaceInfo {
        self.active.clear();
        self.order += 1;
        let order = self.order;
        let mut keys = HashSet::new();
        let mut accepted = Vec::new();
        let mut active_bytes = 0u64;
        let mut active_geometries = HashSet::new();
        let mut dropped = 0usize;
        for layer in scene.layers {
            let geometry_key = GeometryKey::of(layer);
            let geometry_bytes = if active_geometries.contains(&geometry_key) {
                0
            } else {
                MeshGeometry::planned_bytes(&layer.mesh)
            };
            let bytes = geometry_bytes + MeshRows::planned_bytes(layer.objects());
            if active_bytes.saturating_add(bytes) <= self.budget {
                active_bytes += bytes;
                active_geometries.insert(geometry_key);
                accepted.push(layer);
            } else {
                dropped += 1;
                grana_log::warn!(
                    target: "grana::render",
                    bytes,
                    budget = self.budget,
                    active_bytes,
                    "a mesh layer does not fit the surface budget and is not drawn"
                );
            }
        }
        for layer in accepted {
            assert!(
                !layer.mesh.is_empty(),
                "a mesh layer carries packed geometry"
            );
            assert_eq!(
                layer.objects(),
                layer.mesh.object_count(),
                "every mesh object carries one style"
            );
            assert!(keys.insert(layer.key), "a scene names each mesh layer once");
            let geometry_key = GeometryKey::of(layer);
            let resident = self
                .geometries
                .get(&geometry_key)
                .is_some_and(|geometry| geometry.holds(&layer.mesh));
            if !resident {
                let geometry = MeshGeometry::new(device, transfer, encoder, layouts, &layer.mesh);
                self.resident += geometry.bytes;
                if let Some(held) = self.geometries.insert(geometry_key, geometry) {
                    self.resident = self.resident.saturating_sub(held.bytes);
                }
            }
            let geometry = self
                .geometries
                .get_mut(&geometry_key)
                .expect("the mesh geometry is resident");
            geometry.touch(order);
            let fitted = self
                .rows
                .get(&layer.key)
                .is_some_and(|rows| rows.holds(layer));
            if !fitted {
                let rows = MeshRows::new(device, layouts, layer.objects(), layer.geometry);
                self.resident += rows.bytes;
                if let Some(held) = self.rows.insert(layer.key, rows) {
                    self.resident = self.resident.saturating_sub(held.bytes);
                }
            }
            let rows = self
                .rows
                .get_mut(&layer.key)
                .expect("the mesh rows are resident");
            rows.touch(order);
            rows.write_styles(transfer, encoder, &layer.styles);
            rows.write_pick(transfer, encoder, layer.pick_base);
            self.active.push((geometry_key, layer.key));
        }
        self.evict();
        self.epoch = self.epoch.wrapping_add(1);
        self.surface = SurfaceInfo {
            requested: scene.layers.len(),
            drawn: self.active.len(),
            dropped,
            version: scene.versions.topology(),
        };
        self.surface
    }

    fn evict(&mut self) {
        while self.resident > self.budget {
            let held = self
                .geometries
                .iter()
                .filter(|(key, _)| !self.active.iter().any(|active| active.0 == **key))
                .min_by_key(|(_, geometry)| geometry.used)
                .map(|(key, _)| *key);
            if let Some(key) = held {
                if let Some(geometry) = self.geometries.remove(&key) {
                    self.resident = self.resident.saturating_sub(geometry.bytes);
                }
                continue;
            }
            let held = self
                .rows
                .iter()
                .filter(|(key, _)| !self.active.iter().any(|active| active.1 == **key))
                .min_by_key(|(_, rows)| rows.used)
                .map(|(key, _)| *key);
            let Some(key) = held else {
                break;
            };
            if let Some(rows) = self.rows.remove(&key) {
                self.resident = self.resident.saturating_sub(rows.bytes);
            }
        }
    }

    pub(crate) fn write_uniforms(
        &mut self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        slot: usize,
        frame: &crate::frame::FrameData,
        shading: Shading,
    ) {
        let uniforms = MeshUniforms {
            view_projection: frame.view_projection,
            inverse_view_projection: frame.inv_view_projection,
            eye: frame.eye,
            light: frame.light,
            shading: [shading.ambient, shading.diffuse, 0.0, 0.0],
            region_center: frame.region_center,
            region_axis: frame.region_axis,
            jitter: frame.jitter,
            light_view: frame.light_view,
            light_reach: frame.light_reach,
            shadow: [shading.shadows, 0.0, 0.0, 0.0],
            viewport: frame.viewport,
            oit: frame.oit,
            clip: frame.clip,
            forward: frame.forward,
            projection: frame.projection,
            lens: frame.lens,
        };
        transfer.buffer(
            encoder,
            &self.uniforms,
            (slot % crate::table::SAMPLE_SLOTS) as u64 * self.stride,
            bytemuck::bytes_of(&uniforms),
        );
    }

    pub(crate) fn uniform_group(&self, slot: usize) -> &BindGroup {
        &self.uniform_groups[slot % crate::table::SAMPLE_SLOTS]
    }

    pub(crate) fn cull(
        &mut self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        scene: &BindGroup,
        data: &crate::frame::FrameData,
    ) {
        if self.active.is_empty() {
            return;
        }
        let key = CullKey::of(data, self.epoch);
        if self.cull_key == Some(key) {
            return;
        }
        self.cull_key = Some(key);
        for (geometry, _) in &self.active {
            self.geometries[geometry].draws.reset(transfer, encoder);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("grana.mesh.tally.pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, scene, &[]);
            pass.set_pipeline(&self.cull);
            for (geometry, rows) in &self.active {
                let geometry = &self.geometries[geometry];
                let rows = &self.rows[rows];
                pass.set_bind_group(1, &geometry.object_group, &[]);
                pass.set_bind_group(2, &rows.style_group, &[]);
                pass.set_bind_group(3, &geometry.draw_group, &[]);
                pass.dispatch_workgroups(1, 1, 1);
            }
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("grana.mesh.compact.pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, scene, &[]);
            pass.set_pipeline(&self.compact);
            for (geometry, rows) in &self.active {
                let geometry = &self.geometries[geometry];
                let rows = &self.rows[rows];
                pass.set_bind_group(1, &geometry.object_group, &[]);
                pass.set_bind_group(2, &rows.style_group, &[]);
                pass.set_bind_group(3, &geometry.draw_group, &[]);
                pass.dispatch_workgroups(geometry.object_count.div_ceil(TILE), 1, 1);
            }
        }
    }

    pub(crate) fn draw_normal(
        &self,
        slot: usize,
        encoder: &mut CommandEncoder,
        region: [u32; 4],
        normal: &crate::target::NormalTarget,
        depth: &TextureView,
    ) {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("grana.mesh.normal.pass"),
            color_attachments: &[Some(load(normal.view()))],
            depth_stencil_attachment: Some(depth_attachment(depth)),
            ..Default::default()
        });
        crate::target::viewport(&mut pass, region);
        pass.set_pipeline(&self.normal_pipeline);
        pass.set_bind_group(0, self.uniform_group(slot), &[]);
        for (geometry, _) in &self.active {
            let geometry = &self.geometries[geometry];
            pass.set_bind_group(1, &geometry.object_group, &[]);
            geometry.draw(&mut pass, OPAQUE);
        }
    }

    pub(crate) fn draw_opaque(&self, opaque: Opaque<'_, '_>) {
        let Opaque {
            slot,
            encoder,
            region,
            color,
            depth,
            shadow,
            ao,
        } = opaque;
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("grana.mesh.opaque.pass"),
            color_attachments: &[Some(load(color))],
            depth_stencil_attachment: Some(depth_attachment(depth)),
            ..Default::default()
        });
        crate::target::viewport(&mut pass, region);
        pass.set_pipeline(&self.opaque_pipeline);
        pass.set_bind_group(0, self.uniform_group(slot), &[]);
        pass.set_bind_group(3, shadow, &[]);
        pass.set_bind_group(7, ao, &[]);
        for (geometry, rows) in &self.active {
            self.shade(&mut pass, geometry, rows, OPAQUE);
        }
    }

    pub(crate) fn draw_shadow(
        &self,
        slot: usize,
        encoder: &mut CommandEncoder,
        target: &TextureView,
    ) {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("grana.mesh.shadow.pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(depth_attachment(target)),
            ..Default::default()
        });
        pass.set_pipeline(&self.shadow_pipeline);
        pass.set_bind_group(0, self.uniform_group(slot), &[]);
        for (geometry, rows) in &self.active {
            self.shade(&mut pass, geometry, rows, SHADOW);
        }
    }

    pub(crate) fn draw_oit<'a>(&'a self, translucent: Translucent<'a, '_>) {
        self.oit_layer(&self.oit_pipeline, translucent);
    }

    pub(crate) fn draw_oit_keys<'a>(&'a self, translucent: Translucent<'a, '_>) {
        self.oit_layer(&self.oit_key_pipeline, translucent);
    }

    fn oit_layer<'a>(&'a self, pipeline: &RenderPipeline, translucent: Translucent<'a, '_>) {
        let Translucent {
            slot,
            pass,
            shadow,
            oit,
            depth,
            ao,
        } = translucent;
        if self.active.is_empty() {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, self.uniform_group(slot), &[]);
        pass.set_bind_group(3, shadow, &[]);
        pass.set_bind_group(4, oit, &[]);
        pass.set_bind_group(6, depth, &[]);
        pass.set_bind_group(7, ao, &[]);
        for (geometry, rows) in &self.active {
            self.shade(pass, geometry, rows, LAYER);
        }
    }

    pub(crate) fn draw_pick<'a>(&'a self, slot: usize, pass: &mut RenderPass<'a>) {
        if self.active.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pick_pipeline);
        pass.set_bind_group(0, self.uniform_group(slot), &[]);
        for (geometry, rows) in &self.active {
            let geometry = &self.geometries[geometry];
            let rows = &self.rows[rows];
            pass.set_bind_group(1, &geometry.object_group, &[]);
            pass.set_bind_group(5, &rows.pick_group, &[]);
            geometry.draw(pass, PICK);
        }
    }

    fn shade<'a>(
        &'a self,
        pass: &mut RenderPass<'a>,
        geometry: &'a GeometryKey,
        rows: &'a LayerKey,
        region: usize,
    ) {
        let geometry = &self.geometries[geometry];
        let rows = &self.rows[rows];
        pass.set_bind_group(1, &geometry.object_group, &[]);
        pass.set_bind_group(2, &rows.style_group, &[]);
        geometry.draw(pass, region);
    }
}

struct MeshGeometry {
    vertices: Buffer,
    indices: Buffer,
    object_group: BindGroup,
    draw_group: BindGroup,
    draws: MultiDraw,
    tallies: Buffer,
    object_count: u32,
    vertex_count: usize,
    index_count: usize,
    bytes: u64,
    used: u64,
}

impl MeshGeometry {
    fn planned_bytes(mesh: &PackedMesh) -> u64 {
        let objects = mesh.object_count() as u64;
        let indices = mesh.narrow().len() + mesh.wide().len();
        let index_bytes = if indices > 0 {
            indices as u64 * size_of::<u32>() as u64
        } else {
            size_of::<u32>() as u64
        };
        mesh.vertex_count() as u64 * size_of::<PointData>() as u64
            + index_bytes
            + objects * size_of::<ObjectData>() as u64
            + MultiDraw::bytes_for(REGIONS, mesh.object_count() as u32)
            + tally_bytes(mesh.object_count() as u32)
    }

    fn new(
        device: &Device,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        layouts: &Layouts,
        mesh: &PackedMesh,
    ) -> Self {
        let object_count = mesh.object_count();
        assert!(object_count > 0, "a mesh slot carries an object");
        let object_count = u32::try_from(object_count).expect("a mesh holds u32 objects");
        let mut points = Vec::with_capacity(mesh.vertex_count());
        let mut objects = Vec::with_capacity(object_count as usize);
        let mut indices = Vec::with_capacity(mesh.narrow().len() + mesh.wide().len());
        for (object, group) in mesh.groups().iter().enumerate() {
            let first = group.first_vertex() as usize;
            let end = first + group.vertex_count() as usize;
            for vertex in &mesh.vertices()[first..end] {
                points.push(PointData {
                    position: [
                        vertex.position()[0],
                        vertex.position()[1],
                        vertex.position()[2],
                        0,
                    ],
                    normal: vertex.normal(),
                    object: object as u32,
                });
            }
            let extent = [0, 1, 2].map(|axis| group.scale()[axis] * UNIT);
            let low = group.min();
            let center = [0, 1, 2].map(|axis| low[axis] + 0.5 * extent[axis]);
            let radius = 0.5 * glam::Vec3::new(extent[0], extent[1], extent[2]).length();
            let base = group.first_vertex();
            let first_index = indices.len() as u32;
            let start = group.first_index() as usize;
            let stop = start + group.index_count() as usize;
            if group.wide() {
                indices.extend(mesh.wide()[start..stop].iter().map(|index| index + base));
            } else {
                indices.extend(
                    mesh.narrow()[start..stop]
                        .iter()
                        .map(|index| u32::from(*index) + base),
                );
            }
            objects.push(ObjectData {
                center_radius: [center[0], center[1], center[2], radius],
                minimum: [low[0], low[1], low[2], 0.0],
                extent: [extent[0], extent[1], extent[2], 0.0],
                first_index,
                index_count: group.index_count(),
                reserved: [0; 2],
            });
        }
        assert_eq!(
            points.len(),
            mesh.vertex_count(),
            "every packed vertex reaches the gpu"
        );
        let index_count = mesh.narrow().len() + mesh.wide().len();
        assert_eq!(
            indices.len(),
            index_count,
            "every packed index reaches the gpu"
        );
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grana.mesh.vertices"),
            contents: bytemuck::cast_slice(&points),
            usage: BufferUsages::VERTEX,
        });
        let indices = if index_count > 0 {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("grana.mesh.indices"),
                contents: bytemuck::cast_slice(&indices),
                usage: BufferUsages::INDEX,
            })
        } else {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("grana.mesh.indices"),
                size: size_of::<u32>() as u64,
                usage: BufferUsages::INDEX,
                mapped_at_creation: false,
            })
        };
        let mut object_table =
            Table::with_capacity(device, "grana.mesh.objects", object_count as usize);
        let grown = object_table.write(device, transfer, encoder, &objects);
        assert!(!grown, "the object table holds every mesh object");
        let object_group = bind_group(device, &layouts.objects, object_table.buffer());
        let draws = MultiDraw::new(device, "grana.mesh.draw", REGIONS, object_count);
        let tallies = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grana.mesh.tallies"),
            size: tally_bytes(object_count),
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let draw_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.mesh.draw.group"),
            layout: &layouts.mesh_draw,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: draws.args().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: draws.counts().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: tallies.as_entire_binding(),
                },
            ],
        });
        let bytes = (points.len() * size_of::<PointData>()
            + indices.size() as usize
            + object_count as usize * size_of::<ObjectData>()) as u64
            + draws.bytes()
            + tally_bytes(object_count);
        Self {
            vertices,
            indices,
            object_group,
            draw_group,
            draws,
            tallies,
            object_count,
            vertex_count: mesh.vertex_count(),
            index_count,
            bytes,
            used: 0,
        }
    }

    fn holds(&self, mesh: &PackedMesh) -> bool {
        assert_eq!(
            self.tallies.size(),
            tally_bytes(self.object_count),
            "the tally table covers every block of objects"
        );
        self.object_count as usize == mesh.object_count()
            && self.vertex_count == mesh.vertex_count()
            && self.index_count == mesh.narrow().len() + mesh.wide().len()
    }

    fn touch(&mut self, order: u64) {
        self.used = order;
    }

    fn draw<'a>(&'a self, pass: &mut RenderPass<'a>, region: usize) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), IndexFormat::Uint32);
        pass.multi_draw_indexed_indirect_count(
            self.draws.args(),
            self.draws.region(region),
            self.draws.counts(),
            self.draws.count(region),
            self.draws.capacity(),
        );
    }
}

struct MeshRows {
    objects: usize,
    geometry: u64,
    styles: Table<StyleData>,
    style_group: BindGroup,
    pick: Table<u32>,
    pick_group: BindGroup,
    cached_styles: Vec<StyleData>,
    cached_source: Vec<Style>,
    cached_pick_base: Option<u32>,
    bytes: u64,
    used: u64,
}

impl MeshRows {
    fn planned_bytes(objects: usize) -> u64 {
        (objects * size_of::<StyleData>() + objects * size_of::<u32>()) as u64
    }

    fn new(device: &Device, layouts: &Layouts, objects: usize, geometry: u64) -> Self {
        assert!(objects > 0, "a mesh layer carries an object");
        let styles = Table::with_capacity(device, "grana.mesh.styles", objects);
        let style_group = bind_group(device, &layouts.styles, styles.buffer());
        let pick = Table::with_capacity(device, "grana.mesh.pick", objects);
        let pick_group = bind_group(device, &layouts.pick, pick.buffer());
        let bytes = Self::planned_bytes(objects);
        Self {
            objects,
            geometry,
            styles,
            style_group,
            pick,
            pick_group,
            cached_styles: Vec::new(),
            cached_source: Vec::new(),
            cached_pick_base: None,
            bytes,
            used: 0,
        }
    }

    fn holds(&self, layer: &Layer) -> bool {
        self.objects == layer.objects() && self.geometry == layer.geometry
    }

    fn touch(&mut self, order: u64) {
        self.used = order;
    }

    fn write_styles(
        &mut self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        styles: &[Style],
    ) {
        assert_eq!(
            styles.len(),
            self.objects,
            "every mesh object carries one style"
        );
        if self.cached_source.as_slice() == styles {
            return;
        }
        if self.cached_styles.len() != styles.len() {
            self.cached_styles = vec![StyleData::zeroed(); styles.len()];
        }
        let mut run: Option<usize> = None;
        for (row, style) in styles.iter().enumerate() {
            if self.cached_source.get(row) == Some(style) {
                if let Some(first) = run.take() {
                    transfer.buffer(
                        encoder,
                        self.styles.buffer(),
                        (first * size_of::<StyleData>()) as u64,
                        bytemuck::cast_slice(&self.cached_styles[first..row]),
                    );
                }
                continue;
            }
            let data = style_data(*style);
            let dirty = self.cached_styles[row] != data;
            if dirty {
                self.cached_styles[row] = data;
                run.get_or_insert(row);
            } else if let Some(first) = run.take() {
                transfer.buffer(
                    encoder,
                    self.styles.buffer(),
                    (first * size_of::<StyleData>()) as u64,
                    bytemuck::cast_slice(&self.cached_styles[first..row]),
                );
            }
        }
        if let Some(first) = run {
            transfer.buffer(
                encoder,
                self.styles.buffer(),
                (first * size_of::<StyleData>()) as u64,
                bytemuck::cast_slice(&self.cached_styles[first..]),
            );
        }
        self.cached_source = styles.to_vec();
    }

    fn write_pick(
        &mut self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        pick_base: u32,
    ) {
        if self.cached_pick_base == Some(pick_base) {
            return;
        }
        let first = pick_base.checked_add(1).expect("a style row fits u32");
        let rows = (0..self.objects)
            .map(|index| first + index as u32)
            .collect::<Vec<_>>();
        assert_eq!(
            rows.len(),
            self.pick.capacity(),
            "the pick table holds one row per mesh object"
        );
        transfer.buffer(encoder, self.pick.buffer(), 0, bytemuck::cast_slice(&rows));
        self.cached_pick_base = Some(pick_base);
    }
}

fn tally_bytes(object_count: u32) -> u64 {
    u64::from(object_count.div_ceil(TILE)) * 4 * size_of::<u32>() as u64
}

pub(crate) fn style_data(style: Style) -> StyleData {
    let [red, green, blue] = srgb_to_linear(style.color());
    StyleData {
        color: [red, green, blue, style.opacity()],
        flags: [
            if style.visible() { 1.0 } else { 0.0 },
            if style.selected() { 1.0 } else { 0.0 },
            if style.transparent() { 0.0 } else { 1.0 },
            0.0,
        ],
        surface: [style.roughness(), style.metallic(), 0.0, 0.0],
    }
}

fn bind_group(device: &Device, layout: &BindGroupLayout, buffer: &Buffer) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("grana.mesh.group"),
        layout,
        entries: &[BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    })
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

fn depth_attachment(view: &TextureView) -> RenderPassDepthStencilAttachment<'_> {
    RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(Operations {
            load: LoadOp::Load,
            store: StoreOp::Store,
        }),
        stencil_ops: None,
    }
}

fn vertex_layout() -> VertexBufferLayout<'static> {
    VertexBufferLayout {
        array_stride: size_of::<PointData>() as u64,
        step_mode: VertexStepMode::Vertex,
        attributes: &[
            VertexAttribute {
                format: VertexFormat::Unorm16x4,
                offset: 0,
                shader_location: 0,
            },
            VertexAttribute {
                format: VertexFormat::Unorm16x2,
                offset: 8,
                shader_location: 1,
            },
            VertexAttribute {
                format: VertexFormat::Uint32,
                offset: 12,
                shader_location: 2,
            },
        ],
    }
}
