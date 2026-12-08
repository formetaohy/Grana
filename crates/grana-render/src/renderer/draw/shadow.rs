use super::super::plan::ShadowPlan;
use super::super::*;
use super::Features;

pub(super) struct Stage<'a> {
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) scene: &'a SceneFrame<'a>,
    pub(super) keys: ShadowPlan,
    pub(super) shadow: Option<&'a mut Shadow>,
    pub(super) meshes: Option<&'a MeshPasses>,
    pub(super) features: Features,
    pub(super) slot: usize,
}

pub(super) fn encode(stage: Stage<'_>) {
    let Stage {
        encoder,
        scene,
        keys,
        shadow,
        meshes,
        features,
        slot,
    } = stage;
    let Some(shadow) = shadow.filter(|_| !features.slice && scene.shading.shadows > 0.0) else {
        return;
    };
    let Some(meshes) = meshes else {
        return;
    };
    let object = keys.objects();
    if shadow.object_key() != Some(object) {
        shadow.set_object_key(object);
        shadow.clear_objects(encoder);
        meshes.draw_shadow(slot, encoder, shadow.objects());
    }
}
