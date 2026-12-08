use super::super::*;
use super::Features;
use crate::profile::Marks;
use crate::table::SceneTable;
use crate::volume::MarchFrame;

const AMBIENT_REACH: f32 = 40.0;
const AMBIENT_STRENGTH: f32 = 0.9;

pub(super) struct Stage<'a> {
    pub(super) device: &'a Device,
    pub(super) upload: &'a mut grana_gpu::Upload,
    pub(super) layouts: &'a Layouts,
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) target: &'a mut FrameTarget,
    pub(super) table: &'a SceneTable,
    pub(super) level: &'a BindGroup,
    pub(super) atlas: &'a BindGroup,
    pub(super) occupancy: &'a BindGroup,
    pub(super) volume_pass: &'a VolumePass,
    pub(super) surface: &'a crate::surface::Pipeline,
    pub(super) meshes: Option<&'a MeshPasses>,
    pub(super) data: &'a FrameData,
    pub(super) lane: &'a BindGroup,
    pub(super) features: Features,
    pub(super) sample: u32,
}

pub(super) fn encode(stage: Stage<'_>, marks: &mut Marks<'_>) {
    let Stage {
        device,
        upload,
        layouts,
        encoder,
        target,
        table,
        level,
        atlas,
        occupancy,
        volume_pass,
        surface,
        meshes,
        data,
        lane,
        features,
        sample,
    } = stage;
    let region = features.region;
    let surfacing = features.surfaces && !features.slice && target.normal.is_some();
    if features.depth {
        crate::clear::scene(encoder, target.scene.color(), target.scene.depth());
        if surfacing && let Some(meshes) = meshes {
            meshes.draw_normal(
                encoder,
                region,
                target.normal.as_ref().expect("the normal target is ready"),
                target.scene.depth(),
            );
        }
    }
    marks.at(encoder);
    if features.march && features.volume && !features.slice && target.volume.is_some() {
        let held = target.temporal.as_ref().map_or_else(
            || target.scene.color(),
            crate::temporal::History::read_statistics,
        );
        let statistics = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grana.march.statistics.group"),
            layout: &layouts.statistics,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(held),
            }],
        });
        volume_pass.march(
            encoder,
            MarchFrame {
                scene: table.group(),
                level,
                atlas,
                object: target.scene.depth_group(),
                occupancy,
                lane,
                statistics: &statistics,
                wavefront: target
                    .wavefront
                    .as_ref()
                    .expect("a marched volume holds its wavefront"),
                full: data.jitter[2] < 0.5,
            },
        );
    }
    marks.at(encoder);
    if surfacing && target.ao.is_some() && target.surface.is_some() {
        let resolution = target.size;
        let objects = target.objects(device, layouts);
        let ao = target.ao.as_ref().expect("the ambient occlusion is ready");
        let resolved = target.surface.as_ref().expect("the scene surface is ready");
        surface.resolve(
            encoder,
            resolved,
            region,
            crate::surface::Source::Objects(&objects),
        );
        ao.evaluate(
            upload,
            encoder,
            data,
            resolution,
            crate::ao::Ambient::new(AMBIENT_REACH, AMBIENT_STRENGTH, sample),
            resolved.read(),
        );
    }
}
