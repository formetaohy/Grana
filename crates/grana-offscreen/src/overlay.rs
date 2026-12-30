use grana_render as render;
use grana_scene::Scene;

fn build(overlay: &grana_graphics::Overlay) -> render::Overlay<'_> {
    let bitmap = overlay.bitmap();
    render::Overlay::new(
        bitmap.identity(),
        bitmap.size(),
        bitmap.pixels(),
        overlay.corners(),
        overlay.tint(),
        overlay.opacity(),
    )
}

pub(crate) fn overlays(scene: &Scene) -> Vec<render::Overlay<'_>> {
    let mut collected = scene
        .overlays
        .iter()
        .filter(|(set, _)| {
            scene
                .objects
                .get(*set)
                .is_some_and(|object| scene.shown(object))
        })
        .map(|(_, overlay)| build(overlay))
        .collect::<Vec<_>>();
    collected.extend(scene.overlays.free().iter().map(build));
    collected
}
