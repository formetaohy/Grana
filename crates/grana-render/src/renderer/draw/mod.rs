use super::plan::ShadowPlan;
use super::shadow::Shadow;
use super::*;
use crate::brick::BrickTable;
use crate::profile::Marks;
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
    pub(super) sweep: bool,
    pub(super) shade: bool,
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
    pub(super) bricks: &'a [Option<BrickTable>],
    pub(super) volume_pass: &'a mut VolumePass,
    pub(super) pipelines: &'a Pipelines,
    pub(super) surface: &'a crate::surface::Pipeline,
    pub(super) oit_resolve: &'a OitResolve,
    pub(super) meshes: Option<&'a MeshPasses>,
    pub(super) splats: Option<&'a SplatPasses>,
    pub(super) sections: &'a Sections,
    pub(super) data: &'a FrameData,
    pub(super) shadow_data: &'a FrameData,
    pub(super) peak: &'a BindGroup,
    pub(super) peak_read: &'a BindGroup,
    pub(super) features: Features,
    pub(super) sample: u32,
    pub(super) dummy_ao: &'a BindGroup,
    pub(super) dummy_oit: &'a Oit,
    pub(super) dummy_normal: &'a TextureView,
    pub(super) dummy_volume: &'a crate::target::Unreached,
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
        bricks,
        volume_pass,
        pipelines,
        surface,
        oit_resolve,
        meshes,
        splats,
        sections,
        data,
        shadow_data,
        peak,
        peak_read,
        features,
        sample,
        dummy_ao,
        dummy_oit,
        dummy_normal,
        dummy_volume,
    } = stage;
    let Groups {
        level,
        atlas,
        occupancy,
    } = groups;
    shadow::encode(shadow::Stage {
        encoder,
        queue,
        scene,
        table,
        keys,
        shadow: shadow.as_deref_mut(),
        meshes,
        level,
        atlas,
        occupancy,
        data: shadow_data,
        features,
        bricks,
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
            shadow: shadow_group,
            volume_pass: &mut *volume_pass,
            pipelines,
            surface,
            meshes,
            data,
            peak,
            features,
            sample,
            dummy_normal,
            dummy_volume,
        },
        marks,
    );
    marks.at(encoder);
    if features.shade {
        shading::encode(shading::Stage {
            encoder,
            target,
            table,
            shadow: shadow_group,
            volume_pass: &*volume_pass,
            meshes,
            splats,
            data,
            peak: peak_read,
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
            volume_pass: &*volume_pass,
            features,
        });
        marks.at(encoder);
    }
}
