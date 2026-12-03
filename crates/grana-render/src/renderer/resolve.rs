use super::*;
use crate::schema::Overlay;

pub(super) struct Present<'a> {
    pub(super) device: &'a Device,
    pub(super) queue: &'a Queue,
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) pass: &'a crate::present::Present,
    pub(super) target: &'a mut FrameTarget,
    pub(super) overlay: &'a mut Overlays,
    pub(super) overlays: &'a [Overlay<'a>],
    pub(super) surface: &'a TextureView,
    pub(super) fade: Option<f32>,
    pub(super) region: [u32; 4],
    pub(super) exposure: f32,
    pub(super) transparent: bool,
}

pub(super) fn present(stage: Present<'_>) {
    let Present {
        device,
        queue,
        encoder,
        pass,
        target,
        overlay,
        overlays,
        surface,
        fade,
        region,
        exposure,
        transparent,
    } = stage;
    let current = target.camera.expect("the presented frame names its camera");
    overlay.prepare(device, queue, overlays, current);
    overlay.draw(encoder, target.resolved(), region);
    pass.write(
        queue,
        exposure,
        transparent,
        fade,
        coverage(region, target.size),
    );
    if fade.is_some() {
        let group = target.fade_group(device, pass);
        pass.present(encoder, surface, group, region);
    } else {
        pass.present(encoder, surface, &target.present_group, region);
    }
}

pub(super) fn coverage(region: [u32; 4], size: [u32; 2]) -> [f32; 4] {
    let width = size[0].max(1) as f32;
    let height = size[1].max(1) as f32;
    [
        region[0] as f32 / width,
        region[1] as f32 / height,
        region[2] as f32 / width,
        region[3] as f32 / height,
    ]
}
