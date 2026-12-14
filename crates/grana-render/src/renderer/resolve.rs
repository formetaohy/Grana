use super::*;
use crate::schema::Overlay;
use crate::temporal;

pub(super) struct Accumulate<'a> {
    pub(super) device: &'a Device,
    pub(super) transfer: &'a mut grana_gpu::Transfer,
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) temporal: &'a temporal::Resolve,
    pub(super) scene: &'a BindGroup,
    pub(super) target: &'a mut FrameTarget,
    pub(super) slot: usize,
    pub(super) valid: bool,
}

pub(super) struct Present<'a> {
    pub(super) device: &'a Device,
    pub(super) transfer: &'a mut grana_gpu::Transfer,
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

pub(super) fn accumulate(stage: Accumulate<'_>) {
    let Accumulate {
        device,
        transfer,
        encoder,
        temporal: temporal_pass,
        scene,
        target,
        slot,
        valid,
    } = stage;
    temporal_pass.write(transfer, encoder, slot, temporal::State { valid });
    let group = target.temporal_bind(device, temporal_pass, slot);
    let wavefront = target
        .wavefront
        .as_ref()
        .expect("an accumulated frame holds its wavefront");
    temporal_pass.encode(encoder, [scene, &group], wavefront);
}

pub(super) fn present(stage: Present<'_>) {
    let Present {
        device,
        transfer,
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
    let current = target
        .camera
        .expect("the presented frame names the camera it drew");
    overlay.prepare(device, transfer, encoder, overlays, current);
    overlay.draw(encoder, target.resolved(), region);
    pass.write(
        transfer,
        encoder,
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
