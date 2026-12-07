use super::plan::ShadowPlan;
use super::*;
use crate::profile::Marks;
use crate::shadow::Shadow;
use crate::table::SceneTable;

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

pub(super) struct Groups<'a> {
    pub(super) level: &'a BindGroup,
    pub(super) atlas: &'a BindGroup,
    pub(super) occupancy: &'a BindGroup,
}

pub(super) struct Stage<'a> {
    pub(super) device: &'a Device,
    pub(super) queue: &'a Queue,
    pub(super) layouts: &'a Layouts,
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) target: &'a mut FrameTarget,
    pub(super) scene: &'a SceneFrame<'a>,
    pub(super) table: &'a SceneTable,
    pub(super) groups: Groups<'a>,
    pub(super) shadow: Option<&'a mut Shadow>,
    pub(super) keys: ShadowPlan,
    pub(super) volume_pass: &'a VolumePass,
    pub(super) surface: &'a crate::surface::Pipeline,
    pub(super) oit_resolve: &'a OitResolve,
    pub(super) meshes: Option<&'a MeshPasses>,
    pub(super) splats: Option<&'a SplatPasses>,
    pub(super) sections: &'a Sections,
    pub(super) data: &'a FrameData,
    pub(super) peak: &'a BindGroup,
    pub(super) peak_read: &'a BindGroup,
    pub(super) label: &'a BindGroup,
    pub(super) label_read: &'a BindGroup,
    pub(super) features: Features,
    pub(super) sample: u32,
    pub(super) dummy_ao: &'a BindGroup,
    pub(super) dummy_oit: &'a Oit,
}

pub(super) fn encode(stage: Stage<'_>, marks: &mut Marks<'_>) {
    let Stage {
        device,
        queue,
        layouts,
        encoder,
        target,
        scene,
        table,
        groups,
        mut shadow,
        keys,
        volume_pass,
        surface,
        oit_resolve,
        meshes,
        splats,
        sections,
        data,
        peak,
        peak_read,
        label,
        label_read,
        features,
        sample,
        dummy_ao,
        dummy_oit,
    } = stage;
    let Groups {
        level,
        atlas,
        occupancy,
    } = groups;
    shadow::encode(shadow::Stage {
        encoder,
        scene,
        keys,
        shadow: shadow.as_deref_mut(),
        meshes,
        features,
    });
    marks.at(encoder);
    let shadow_group = shadow.as_deref().map(Shadow::group);
    geometry::encode(
        geometry::Stage {
            device,
            queue,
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
            peak,
            label,
            features,
            sample,
        },
        marks,
    );
    marks.at(encoder);
    shading::encode(shading::Stage {
        encoder,
        target,
        table,
        shadow: shadow_group,
        volume_pass,
        meshes,
        splats,
        peak: peak_read,
        label: label_read,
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
