use super::super::*;
use super::Features;
use crate::profile::Marks;
use crate::table::SceneTable;
use crate::volume::MarchFrame;

const AMBIENT_REACH: f32 = 40.0;
const AMBIENT_STRENGTH: f32 = 0.9;

pub(super) struct Stage<'a> {
    pub(super) device: &'a Device,
    pub(super) transfer: &'a mut grana_gpu::Transfer,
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
    pub(super) slot: usize,
}

pub(super) fn encode(stage: Stage<'_>, marks: &mut Marks<'_>) {
    let Stage {
        device,
        transfer,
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
        slot,
    } = stage;
    let region = features.region;
    let surfacing = features.surfaces && !features.slice && target.normal.is_some();
    if features.depth {
        crate::clear::scene(encoder, target.scene.color(), target.scene.depth());
        if surfacing && let Some(meshes) = meshes {
            meshes.draw_normal(
                slot,
                encoder,
                region,
                target.normal.as_ref().expect("the normal target is ready"),
                target.scene.depth(),
            );
        }
    }
    marks.at(encoder);
    if features.march
        && features.volume
        && !features.slice
        && let Some(volume) = target.volume.as_ref()
    {
        let wavefront = target
            .wavefront
            .as_ref()
            .expect("a marched volume holds its wavefront");
        let history = target
            .temporal
            .as_ref()
            .expect("a marched volume holds its temporal history");
        let lanes = target
            .lane
            .as_ref()
            .expect("a marched volume holds its lanes");
        let marched = wavefront.march(device, layouts, history.states(), volume.depth(), lanes);
        volume_pass.march(
            encoder,
            MarchFrame {
                scene: table.group(slot),
                level,
                atlas,
                object: target.scene.depth_group(),
                occupancy,
                lane,
                wavefront,
                march: &marched,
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
        ao.evaluate(crate::ao::Evaluate {
            transfer,
            slot,
            encoder,
            frame: data,
            resolution,
            ambient: crate::ao::Ambient::new(AMBIENT_REACH, AMBIENT_STRENGTH, sample),
            surface: resolved.read(),
        });
    }
}
