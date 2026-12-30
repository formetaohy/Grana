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
    pub(super) region: [u32; 4],
    pub(super) valid: bool,
    pub(super) dirty: Option<(&'a [u32], [u32; 2])>,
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
    pub(super) region: [u32; 4],
    pub(super) exposure: f32,
    pub(super) transparent: bool,
    pub(super) direct: bool,
}

pub(super) fn accumulate(stage: Accumulate<'_>) {
    let Accumulate {
        device,
        transfer,
        encoder,
        temporal: temporal_pass,
        scene,
        target,
        region,
        valid,
        dirty,
    } = stage;
    let history = target
        .temporal
        .as_ref()
        .expect("an accumulating frame holds its history");
    temporal_pass.write(transfer, encoder, history, temporal::State { valid, dirty });
    let group = target.temporal_bind(device, temporal_pass);
    temporal_pass.encode(encoder, [scene, &group], region);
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
        region,
        exposure,
        transparent,
        direct,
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
        coverage(region, target.size),
        direct,
    );
    pass.present(encoder, surface, &target.present_group, region);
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
