use std::ops::Range;

use super::plan::ShadowPlan;
use super::*;
use crate::profile::Marks;
use crate::shadow::Shadow;
use crate::table::SceneTable;
use crate::volume::{MarchBands, MarchFrame, MarchPlan};

mod finish;
mod geometry;
mod shading;
mod shadow;

#[derive(Clone, Copy)]
pub(super) struct Features {
    pub(super) region: [u32; 4],
    pub(super) slice: bool,
    pub(super) translucent: bool,
    pub(super) volume: bool,
    pub(super) surfaces: bool,
    pub(super) depth: bool,
    pub(super) march: bool,
}

pub(super) struct Prelude<'a> {
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) target: &'a mut FrameTarget,
    pub(super) scene: &'a SceneFrame<'a>,
    pub(super) shadow: Option<&'a mut Shadow>,
    pub(super) keys: ShadowPlan,
    pub(super) meshes: Option<&'a MeshPasses>,
    pub(super) features: Features,
}

pub(super) struct March<'a> {
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) target: &'a FrameTarget,
    pub(super) table: &'a SceneTable,
    pub(super) level: &'a BindGroup,
    pub(super) atlas: &'a BindGroup,
    pub(super) occupancy: &'a BindGroup,
    pub(super) volume_pass: &'a VolumePass,
    pub(super) data: &'a FrameData,
    pub(super) features: Features,
}

pub(super) struct Post<'a> {
    pub(super) device: &'a Device,
    pub(super) transfer: &'a mut grana_gpu::Transfer,
    pub(super) layouts: &'a Layouts,
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) target: &'a mut FrameTarget,
    pub(super) table: &'a SceneTable,
    pub(super) level: &'a BindGroup,
    pub(super) atlas: &'a BindGroup,
    pub(super) shadow: Option<&'a Shadow>,
    pub(super) volume_pass: &'a VolumePass,
    pub(super) surface: &'a crate::surface::Pipeline,
    pub(super) oit_resolve: &'a OitResolve,
    pub(super) meshes: Option<&'a MeshPasses>,
    pub(super) splats: Option<&'a SplatPasses>,
    pub(super) sections: &'a Sections,
    pub(super) data: &'a FrameData,
    pub(super) features: Features,
    pub(super) sample: u32,
    pub(super) dummy_ao: &'a BindGroup,
    pub(super) dummy_oit: &'a Oit,
}

pub(super) fn prelude(stage: Prelude<'_>, marks: &mut Marks<'_>) {
    let Prelude {
        encoder,
        target,
        scene,
        shadow,
        keys,
        meshes,
        features,
    } = stage;
    shadow::encode(shadow::Stage {
        encoder,
        scene,
        keys,
        shadow,
        meshes,
        features,
    });
    marks.at(encoder);
    geometry::prelude(geometry::Prelude {
        encoder,
        target,
        meshes,
        features,
    });
    marks.at(encoder);
}

pub(super) fn march(
    stage: March<'_>,
    plan: &MarchPlan,
    bands: &MarchBands,
    range: Range<usize>,
    marks: &mut Marks<'_>,
) {
    let March {
        encoder,
        target,
        table,
        level,
        atlas,
        occupancy,
        volume_pass,
        data,
        features,
    } = stage;
    if !features.march || !features.volume || features.slice {
        return;
    }
    let Some(volume) = target.volume.as_ref() else {
        return;
    };
    let frame = MarchFrame {
        channels: data.march[2] as u32,
        scene: table.group(),
        level,
        atlas,
        object: target.scene.depth_group(),
        occupancy,
        output: volume.output(),
    };
    let mut timer = marks.bands();
    bands.encode(volume_pass, encoder, frame, plan, range, timer.as_mut());
}

pub(super) fn post(stage: Post<'_>, marks: &mut Marks<'_>) {
    let Post {
        device,
        transfer,
        layouts,
        encoder,
        target,
        table,
        level,
        atlas,
        shadow,
        volume_pass,
        surface,
        oit_resolve,
        meshes,
        splats,
        sections,
        data,
        features,
        sample,
        dummy_ao,
        dummy_oit,
    } = stage;
    marks.at(encoder);
    geometry::post(geometry::Post {
        device,
        transfer,
        layouts,
        encoder,
        target,
        surface,
        data,
        features,
        sample,
    });
    marks.at(encoder);
    shading::encode(shading::Stage {
        encoder,
        target,
        table,
        shadow: shadow.map(Shadow::group),
        volume_pass,
        meshes,
        splats,
        features,
        dummy_ao,
        dummy_oit,
    });
    marks.at(encoder);
    finish::encode(finish::Stage {
        encoder,
        target,
        table,
        level,
        atlas,
        oit_resolve,
        splats,
        sections,
        volume_pass,
        features,
    });
    marks.at(encoder);
}
