use wgpu::{Device, ShaderModule, ShaderModuleDescriptor, ShaderSource};

pub(crate) const AO_COMMON: &str = include_str!("shader/ao_common.wgsl");
pub(crate) const AO_FILTER: &str = include_str!("shader/ao_filter.wgsl");
pub(crate) const BRDF: &str = include_str!("shader/brdf.wgsl");
pub(crate) const BRICK: &str = include_str!("shader/brick.wgsl");
pub(crate) const COLOR: &str = include_str!("shader/color.wgsl");
pub(crate) const GEOMETRY: &str = include_str!("shader/geometry.wgsl");
pub(crate) const GTAO: &str = include_str!("shader/gtao.wgsl");
pub(crate) const LANE: &str = include_str!("shader/lane.wgsl");
pub(crate) const MARCH: &str = include_str!("shader/march.wgsl");
pub(crate) const MARCH_COMPUTE: &str = include_str!("shader/march_compute.wgsl");
pub(crate) const MARCH_PICK: &str = include_str!("shader/march_pick.wgsl");
pub(crate) const MESH_BINDING: &str = include_str!("shader/mesh_binding.wgsl");
pub(crate) const MESH_BINDING_OBJECTS: &str = include_str!("shader/mesh_binding_objects.wgsl");
pub(crate) const MESH_COMMON: &str = include_str!("shader/mesh_common.wgsl");
pub(crate) const MESH_CULL: &str = include_str!("shader/mesh_cull.wgsl");
pub(crate) const MESH_FORWARD: &str = include_str!("shader/mesh_forward.wgsl");
pub(crate) const MESH_NORMAL: &str = include_str!("shader/mesh_normal.wgsl");
pub(crate) const MESH_SHADE: &str = include_str!("shader/mesh_shade.wgsl");
pub(crate) const MESH_SHADOW: &str = include_str!("shader/mesh_shadow.wgsl");
pub(crate) const MESH_SHADOW_SAMPLE: &str = include_str!("shader/mesh_shadow_sample.wgsl");
pub(crate) const MESH_VERTEX: &str = include_str!("shader/mesh_vertex.wgsl");
pub(crate) const OBJECT_SURFACE: &str = include_str!("shader/object_surface.wgsl");
pub(crate) const OCCUPANCY: &str = include_str!("shader/occupancy.wgsl");
pub(crate) const OCTAHEDRAL: &str = include_str!("shader/octahedral.wgsl");
pub(crate) const OIT: &str = include_str!("shader/oit.wgsl");
pub(crate) const OIT_KEY: &str = include_str!("shader/oit_key.wgsl");
pub(crate) const OIT_LAYERS: &str = include_str!("shader/oit_layers.wgsl");
pub(crate) const OIT_RESOLVE: &str = include_str!("shader/oit_resolve.wgsl");
pub(crate) const OPAQUE: &str = include_str!("shader/opaque.wgsl");
pub(crate) const OVERLAY: &str = include_str!("shader/overlay.wgsl");
pub(crate) const PRESENT: &str = include_str!("shader/present.wgsl");
pub(crate) const PROJECT: &str = include_str!("shader/project.wgsl");
pub(crate) const RAY: &str = include_str!("shader/ray.wgsl");
pub(crate) const SCENE: &str = include_str!("shader/scene.wgsl");
pub(crate) const SCREEN: &str = include_str!("shader/screen.wgsl");
pub(crate) const SECTION: &str = include_str!("shader/section.wgsl");
pub(crate) const SLICE: &str = include_str!("shader/slice.wgsl");
pub(crate) const SOBOL: &str = include_str!("shader/sobol.wgsl");
pub(crate) const SPLAT: &str = include_str!("shader/splat.wgsl");
pub(crate) const SPLAT_CULL: &str = include_str!("shader/splat_cull.wgsl");
pub(crate) const SURFACE: &str = include_str!("shader/surface.wgsl");
pub(crate) const SURFACE_COMMON: &str = include_str!("shader/surface_common.wgsl");
pub(crate) const SURFACE_OBJECTS: &str = include_str!("shader/surface_objects.wgsl");
pub(crate) const TEMPORAL: &str = include_str!("shader/temporal.wgsl");
pub(crate) const VOLUME: &str = include_str!("shader/volume.wgsl");
pub(crate) const VOLUME_SAMPLE: &str = include_str!("shader/volume_sample.wgsl");
pub(crate) const VOLUME_WALK: &str = include_str!("shader/volume_walk.wgsl");

#[derive(Clone, Copy)]
pub(crate) enum Part<'a> {
    Raw(&'a str),
    Fragment(&'static str),
    Lod,
    Occupancy,
    Scene,
}

pub(crate) fn constants_shader() -> String {
    format!(
        "const LEVEL_LIMIT: u32 = {}u;\nconst PACK: u32 = {}u;\nconst CHANNEL_LIMIT: u32 = {}u;\nconst PACK_LIMIT: u32 = CHANNEL_LIMIT;\nconst LABEL_VOXELS: u32 = {}u;\nconst LABEL_SLOT_WORDS: u32 = {}u;\nconst LABEL_RAW_FLAG: u32 = 0x80000000u;",
        crate::window::LEVEL_LIMIT,
        grana_volume::PACK as u32,
        grana_volume::CHANNEL_LIMIT as u32,
        grana_volume::LABEL_VOXELS as u32,
        grana_volume::LABEL_SLOT_WORDS,
    )
}

struct Joiner {
    source: String,
    joined: bool,
    declared: bool,
}

impl Joiner {
    fn raw(&mut self, text: &str) {
        self.source.push_str(text);
        self.joined = false;
    }

    fn fragment(&mut self, text: &str) {
        if text.starts_with("enable ") && !self.declared {
            self.source.push_str(text);
            return;
        }
        if !self.declared {
            self.source.push_str(&constants_shader());
            self.source.push('\n');
            self.declared = true;
        }
        if self.joined {
            self.source.push('\n');
        }
        self.source.push_str(text);
        self.joined = true;
    }
}

pub(crate) fn assemble(parts: &[Part]) -> String {
    let lod = grana_volume::lod_shader();
    let occupancy = grana_volume::occupancy_shader();
    let mut joiner = Joiner {
        source: String::new(),
        joined: false,
        declared: false,
    };
    for part in parts {
        match part {
            Part::Raw(text) => joiner.raw(text),
            Part::Fragment(text) => joiner.fragment(text),
            Part::Lod => joiner.fragment(&lod),
            Part::Occupancy => joiner.fragment(&occupancy),
            Part::Scene => {
                joiner.fragment(SCENE);
                joiner.fragment(&lod);
            }
        }
    }
    joiner.source
}

pub(crate) fn module(device: &Device, label: &str, parts: &[Part]) -> ShaderModule {
    device.create_shader_module(ShaderModuleDescriptor {
        label: Some(label),
        source: ShaderSource::Wgsl(assemble(parts).into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate(parts: &[Part<'_>], entry: &str) {
        let source = assemble(parts);
        let module = wgpu::naga::front::wgsl::parse_str(&source).expect("the shader parses");
        wgpu::naga::valid::Validator::new(
            wgpu::naga::valid::ValidationFlags::all(),
            wgpu::naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("the shader validates");
        assert!(
            module.entry_points.iter().any(|point| point.name == entry),
            "the shader exposes {entry}"
        );
    }

    #[test]
    fn the_temporal_resolve_shader_parses_and_validates() {
        validate(&[Part::Scene, Part::Fragment(TEMPORAL)], "cs_main");
    }
}
