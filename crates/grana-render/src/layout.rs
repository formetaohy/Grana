use std::num::NonZeroU32;

use grana_gpu::layout::{sampler, storage, storage_texture, texture, uniform};
use wgpu::{
    BindGroupLayout, BindGroupLayoutDescriptor, BindGroupLayoutEntry, BindingType, Device,
    PipelineLayout, PipelineLayoutDescriptor, SamplerBindingType, ShaderStages, TextureSampleType,
    TextureViewDimension,
};

use grana_volume::PACK_LIMIT;

pub(crate) struct Layouts {
    pub scene: BindGroupLayout,
    pub level: BindGroupLayout,
    pub atlas: BindGroupLayout,
    pub depth: BindGroupLayout,
    pub shadow: BindGroupLayout,
    pub styles: BindGroupLayout,
    pub objects: BindGroupLayout,
    pub pick: BindGroupLayout,
    pub mesh_draw: BindGroupLayout,
    pub splat_cull: BindGroupLayout,
    pub splat_rows: BindGroupLayout,
    pub splat_pick_slot: BindGroupLayout,
    pub oit_write: BindGroupLayout,
    pub oit_read: BindGroupLayout,
    pub ao_read: BindGroupLayout,
    pub ao_data: BindGroupLayout,
    pub ao_filter: BindGroupLayout,
    pub surface: BindGroupLayout,
    pub object_surface: BindGroupLayout,
    pub occupancy: BindGroupLayout,
    pub volume_read: BindGroupLayout,
    pub lane: BindGroupLayout,
    pub lane_read: BindGroupLayout,
    pub wavefront_build: BindGroupLayout,
    pub wavefront_read: BindGroupLayout,
    pub wavefront_stats: BindGroupLayout,
    pub wavefront_settle: BindGroupLayout,
    pub wavefront_march: BindGroupLayout,
    pub wavefront_compose: BindGroupLayout,
    pub volume_march: PipelineLayout,
    pub volume_pick: PipelineLayout,
    pub volume_wavefront: PipelineLayout,
    pub volume_composite: PipelineLayout,
    pub volume_slice: PipelineLayout,
    pub mesh_cull_pipeline: PipelineLayout,
    pub splat_slice: PipelineLayout,
    pub splat_oit: PipelineLayout,
    pub splat_pick: PipelineLayout,
    pub splat_cull_pipeline: PipelineLayout,
    pub ao_pipeline: PipelineLayout,
    pub ao_filter_pipeline: PipelineLayout,
    pub surface_objects: PipelineLayout,
    pub section: BindGroupLayout,
    pub section_style: BindGroupLayout,
    pub section_pipeline: PipelineLayout,
    pub oit_resolve: PipelineLayout,
}

impl Layouts {
    pub(crate) fn new(device: &Device) -> Self {
        let scene = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.scene.layout"),
            entries: &[
                uniform(
                    0,
                    ShaderStages::VERTEX_FRAGMENT.union(ShaderStages::COMPUTE),
                ),
                uniform(
                    1,
                    ShaderStages::VERTEX_FRAGMENT.union(ShaderStages::COMPUTE),
                ),
                storage(2, ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE), true),
                storage(4, ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE), true),
                storage(6, ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE), true),
            ],
        });
        let level = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.level.layout"),
            entries: &[
                storage(0, ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE), true),
                storage(
                    1,
                    ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE),
                    false,
                ),
            ],
        });
        let occupancy = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.occupancy.layout"),
            entries: &[storage(
                0,
                ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE),
                true,
            )],
        });
        let atlas = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.atlas.layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE),
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: NonZeroU32::new(PACK_LIMIT as u32),
                },
                sampler(1, ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE)),
            ],
        });
        let shadow = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.shadow.layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Depth,
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let depth = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.depth.layout"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE),
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Depth,
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let styles = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.styles.layout"),
            entries: &[storage(
                0,
                ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE),
                true,
            )],
        });
        let objects = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.objects.layout"),
            entries: &[storage(
                0,
                ShaderStages::VERTEX.union(ShaderStages::COMPUTE),
                true,
            )],
        });
        let mesh_draw = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.mesh.draw.layout"),
            entries: &[
                storage(0, ShaderStages::COMPUTE, false),
                storage(1, ShaderStages::COMPUTE, false),
                storage(2, ShaderStages::COMPUTE, false),
            ],
        });
        let pick = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.pick.layout"),
            entries: &[storage(0, ShaderStages::FRAGMENT, true)],
        });
        let splat_cull = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.splat.cull.layout"),
            entries: &[
                storage(0, ShaderStages::COMPUTE, true),
                storage(1, ShaderStages::COMPUTE, false),
                storage(2, ShaderStages::COMPUTE, true),
                storage(3, ShaderStages::COMPUTE, false),
                storage(5, ShaderStages::COMPUTE, false),
                uniform(6, ShaderStages::COMPUTE),
            ],
        });
        let splat_rows = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.splat.rows.layout"),
            entries: &[
                storage(0, ShaderStages::VERTEX, true),
                storage(1, ShaderStages::VERTEX, true),
                storage(2, ShaderStages::VERTEX, true),
            ],
        });
        let splat_pick_slot = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.splat.pick.slot.layout"),
            entries: &[uniform(0, ShaderStages::FRAGMENT)],
        });
        let oit_write = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.oit.write.layout"),
            entries: &[
                storage(0, ShaderStages::FRAGMENT, false),
                storage(1, ShaderStages::FRAGMENT, false),
            ],
        });
        let oit_read = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.oit.read.layout"),
            entries: &[
                storage(0, ShaderStages::FRAGMENT, true),
                storage(1, ShaderStages::FRAGMENT, true),
                texture(3, ShaderStages::FRAGMENT),
                texture(4, ShaderStages::FRAGMENT),
            ],
        });
        let ao_read = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.ao.read.layout"),
            entries: &[texture(0, ShaderStages::FRAGMENT)],
        });
        let ao_data = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.ao.data.layout"),
            entries: &[
                uniform(0, ShaderStages::FRAGMENT),
                storage(1, ShaderStages::FRAGMENT, true),
            ],
        });
        let ao_filter = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.ao.filter.layout"),
            entries: &[
                uniform(0, ShaderStages::FRAGMENT),
                texture(1, ShaderStages::FRAGMENT),
            ],
        });
        let surface = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.surface.layout"),
            entries: &[unfiltered(0)],
        });
        let object_surface = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.object.surface.layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Depth,
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                unfiltered(1),
            ],
        });
        let volume_read = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.volume.read.layout"),
            entries: &[unfiltered(0)],
        });
        let lane = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.lane.layout"),
            entries: &[storage(
                0,
                ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE),
                false,
            )],
        });
        let lane_read = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.lane.read.layout"),
            entries: &[storage(0, ShaderStages::FRAGMENT, true)],
        });
        let wavefront_build = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.wavefront.build.layout"),
            entries: &[
                storage(0, ShaderStages::COMPUTE, false),
                storage(1, ShaderStages::COMPUTE, false),
                storage(2, ShaderStages::COMPUTE, false),
                storage(3, ShaderStages::COMPUTE, false),
                storage(4, ShaderStages::COMPUTE, false),
            ],
        });
        let wavefront_compose = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.wavefront.compose.layout"),
            entries: &[
                storage(0, ShaderStages::VERTEX_FRAGMENT, true),
                storage(1, ShaderStages::VERTEX_FRAGMENT, true),
                storage(2, ShaderStages::VERTEX_FRAGMENT, true),
                storage(3, ShaderStages::VERTEX_FRAGMENT, true),
            ],
        });
        let wavefront_read = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.wavefront.read.layout"),
            entries: &[
                storage(1, ShaderStages::COMPUTE, true),
                storage(2, ShaderStages::COMPUTE, true),
            ],
        });
        let wavefront_stats = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.wavefront.stats.layout"),
            entries: &[
                storage(0, ShaderStages::COMPUTE, false),
                storage(1, ShaderStages::COMPUTE, false),
                storage(2, ShaderStages::COMPUTE, false),
                storage(3, ShaderStages::COMPUTE, false),
            ],
        });
        let wavefront_settle = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.wavefront.settle.layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: false },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: false },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let wavefront_march = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.wavefront.march.layout"),
            entries: &[
                storage(0, ShaderStages::COMPUTE, false),
                storage(1, ShaderStages::COMPUTE, true),
                storage(2, ShaderStages::COMPUTE, true),
                storage_texture(3, ShaderStages::COMPUTE),
                storage(4, ShaderStages::COMPUTE, false),
                storage(5, ShaderStages::COMPUTE, false),
            ],
        });
        let volume_march = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.volume.march.layout"),
            bind_group_layouts: &[
                Some(&scene),
                Some(&level),
                Some(&atlas),
                Some(&depth),
                Some(&occupancy),
                Some(&lane),
                Some(&wavefront_march),
            ],
            immediate_size: 0,
        });
        let volume_pick = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.volume.pick.layout"),
            bind_group_layouts: &[
                Some(&scene),
                Some(&level),
                Some(&atlas),
                Some(&depth),
                Some(&occupancy),
                Some(&lane),
            ],
            immediate_size: 0,
        });
        let volume_wavefront = pipeline_layout(
            device,
            "grana.volume.wavefront.layout",
            &[
                &scene,
                &wavefront_build,
                &wavefront_stats,
                &wavefront_settle,
            ],
        );
        let volume_composite = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.volume.composite.layout"),
            bind_group_layouts: &[
                Some(&scene),
                Some(&volume_read),
                None,
                None,
                Some(&oit_read),
                Some(&lane_read),
                Some(&wavefront_compose),
            ],
            immediate_size: 0,
        });
        let volume_slice = pipeline_layout(
            device,
            "grana.volume.slice.layout",
            &[&scene, &level, &atlas],
        );
        let mesh_cull_pipeline = pipeline_layout(
            device,
            "grana.mesh.cull.pipeline.layout",
            &[&scene, &objects, &styles, &mesh_draw],
        );
        let splat_slice = pipeline_layout(device, "grana.splat.layout", &[&scene, &splat_rows]);
        let splat_oit = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.splat.oit.layout"),
            bind_group_layouts: &[
                Some(&scene),
                Some(&splat_rows),
                None,
                None,
                Some(&oit_write),
                None,
                Some(&depth),
            ],
            immediate_size: 0,
        });
        let splat_pick = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.splat.pick.layout"),
            bind_group_layouts: &[Some(&scene), Some(&splat_rows), Some(&splat_pick_slot)],
            immediate_size: 0,
        });
        let splat_cull_pipeline = pipeline_layout(
            device,
            "grana.splat.cull.pipeline.layout",
            &[&scene, &splat_cull],
        );
        let ao_pipeline =
            pipeline_layout(device, "grana.ao.pipeline.layout", &[&ao_data, &surface]);
        let ao_filter_pipeline = pipeline_layout(
            device,
            "grana.ao.filter.pipeline.layout",
            &[&ao_filter, &surface],
        );
        let surface_objects = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.surface.objects.pipeline.layout"),
            bind_group_layouts: &[None, Some(&object_surface)],
            immediate_size: 0,
        });
        let section = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.section.layout"),
            entries: &[
                storage(0, ShaderStages::VERTEX, true),
                storage(1, ShaderStages::VERTEX, true),
            ],
        });
        let section_style = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.section.style.layout"),
            entries: &[
                uniform(0, ShaderStages::VERTEX),
                storage(1, ShaderStages::VERTEX, true),
            ],
        });
        let section_pipeline = pipeline_layout(
            device,
            "grana.section.pipeline.layout",
            &[&scene, &section, &section_style],
        );
        let oit_resolve = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.oit.resolve.layout"),
            bind_group_layouts: &[Some(&scene), None, None, None, Some(&oit_read)],
            immediate_size: 0,
        });
        Self {
            scene,
            level,
            atlas,
            depth,
            shadow,
            styles,
            objects,
            pick,
            mesh_draw,
            splat_cull,
            splat_rows,
            splat_pick_slot,
            oit_write,
            oit_read,
            ao_read,
            ao_data,
            ao_filter,
            surface,
            object_surface,
            occupancy,
            volume_read,
            lane,
            lane_read,
            wavefront_build,
            wavefront_read,
            wavefront_stats,
            wavefront_settle,
            wavefront_march,
            wavefront_compose,
            volume_march,
            volume_pick,
            volume_wavefront,
            volume_composite,
            volume_slice,
            mesh_cull_pipeline,
            splat_slice,
            splat_oit,
            splat_pick,
            splat_cull_pipeline,
            ao_pipeline,
            ao_filter_pipeline,
            surface_objects,
            section,
            section_style,
            section_pipeline,
            oit_resolve,
        }
    }
}

fn pipeline_layout(device: &Device, label: &str, layouts: &[&BindGroupLayout]) -> PipelineLayout {
    device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &layouts
            .iter()
            .map(|layout| Some(*layout))
            .collect::<Vec<_>>(),
        immediate_size: 0,
    })
}

fn unfiltered(binding: u32) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT.union(ShaderStages::COMPUTE),
        ty: BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: false },
            view_dimension: TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}
