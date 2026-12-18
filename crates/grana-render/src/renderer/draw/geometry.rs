use super::super::*;
use super::Features;

const AMBIENT_REACH: f32 = 40.0;
const AMBIENT_STRENGTH: f32 = 0.9;

pub(super) struct Prelude<'a> {
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) target: &'a mut FrameTarget,
    pub(super) meshes: Option<&'a MeshPasses>,
    pub(super) features: Features,
}

pub(super) fn prelude(stage: Prelude<'_>) {
    let Prelude {
        encoder,
        target,
        meshes,
        features,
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
}

pub(super) struct Post<'a> {
    pub(super) device: &'a Device,
    pub(super) transfer: &'a mut grana_gpu::Transfer,
    pub(super) layouts: &'a Layouts,
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) target: &'a mut FrameTarget,
    pub(super) surface: &'a crate::surface::Pipeline,
    pub(super) data: &'a FrameData,
    pub(super) features: Features,
    pub(super) sample: u32,
}

pub(super) fn post(stage: Post<'_>) {
    let Post {
        device,
        transfer,
        layouts,
        encoder,
        target,
        surface,
        data,
        features,
        sample,
    } = stage;
    let region = features.region;
    let surfacing = features.surfaces && !features.slice && target.normal.is_some();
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
            encoder,
            frame: data,
            resolution,
            ambient: crate::ao::Ambient::new(AMBIENT_REACH, AMBIENT_STRENGTH, sample),
            surface: resolved.read(),
        });
    }
}
