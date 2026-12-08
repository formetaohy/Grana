use super::*;
use crate::schema::Overlay;
use crate::temporal;
use glam::{Mat4, Vec3};

pub(super) struct Accumulate<'a> {
    pub(super) device: &'a Device,
    pub(super) upload: &'a mut grana_gpu::Upload,
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) layouts: &'a Layouts,
    pub(super) temporal: &'a temporal::Resolve,
    pub(super) residual: &'a mut crate::residual::Residual,
    pub(super) scene: &'a BindGroup,
    pub(super) target: &'a mut FrameTarget,
    pub(super) data: &'a FrameData,
    pub(super) region: [u32; 4],
    pub(super) depth: u32,
    pub(super) changed: bool,
    pub(super) reset: bool,
    pub(super) clamp: bool,
    pub(super) reach: f32,
    pub(super) settling: bool,
    pub(super) measure: bool,
    pub(super) freezing: bool,
    pub(super) exposure: f32,
    pub(super) codes: f32,
    pub(super) stream: bool,
    pub(super) dummy_normal: &'a TextureView,
    pub(super) dummy_volume: &'a crate::target::Unreached,
}

pub(super) struct Present<'a> {
    pub(super) device: &'a Device,
    pub(super) upload: &'a mut grana_gpu::Upload,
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

pub(super) fn accumulate(stage: Accumulate<'_>) -> bool {
    let Accumulate {
        device,
        upload,
        encoder,
        layouts,
        temporal: temporal_pass,
        residual,
        scene,
        target,
        data,
        region,
        depth,
        changed,
        reset,
        clamp,
        reach,
        settling,
        measure,
        freezing,
        exposure,
        codes,
        stream,
        dummy_normal,
        dummy_volume,
    } = stage;
    let current = Mat4::from_cols_array_2d(&data.view_projection);
    let eye = Vec3::new(data.eye[0], data.eye[1], data.eye[2]);
    let history = target
        .temporal
        .as_ref()
        .expect("an accumulated frame holds its history");
    let intact = history.intact() && !reset;
    let previous = history.camera().unwrap_or(current);
    let held = history.reach();
    let shift = (eye - history.eye().unwrap_or(eye)).length();
    if !intact || changed {
        residual.invalidate();
    }
    temporal_pass.write(
        upload,
        temporal::State {
            previous,
            eye,
            intact,
            clamp,
            ceiling: depth as f32,
            reach,
            history: held,
            shift,
            settling,
            measure,
            freezing,
            exposure,
            codes,
            stream,
        },
    );
    let geometry = target.geometry(device, layouts, dummy_normal, dummy_volume);
    let history = target
        .temporal
        .as_ref()
        .expect("an accumulated frame holds its history");
    let group = temporal_pass.bind(device, target.scene.color(), history);
    temporal_pass.encode(encoder, [scene, &geometry, &group], history, region);
    target
        .temporal
        .as_mut()
        .expect("an accumulated frame holds its history")
        .advance(current, eye, reach);
    intact
}

pub(super) fn present(stage: Present<'_>) {
    let Present {
        device,
        upload,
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
    overlay.prepare(device, upload, overlays, current);
    overlay.draw(encoder, target.resolved(), region);
    pass.write(
        upload,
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
