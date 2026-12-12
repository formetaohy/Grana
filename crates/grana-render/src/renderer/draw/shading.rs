use super::super::*;
use super::Features;
use crate::table::SceneTable;
use crate::volume::CompositeFrame;

pub(super) struct Stage<'a> {
    pub(super) device: &'a Device,
    pub(super) layouts: &'a Layouts,
    pub(super) encoder: &'a mut CommandEncoder,
    pub(super) target: &'a mut FrameTarget,
    pub(super) table: &'a SceneTable,
    pub(super) shadow: Option<&'a BindGroup>,
    pub(super) volume_pass: &'a VolumePass,
    pub(super) meshes: Option<&'a MeshPasses>,
    pub(super) splats: Option<&'a SplatPasses>,
    pub(super) lane: &'a BindGroup,
    pub(super) features: Features,
    pub(super) slot: usize,
    pub(super) dummy_ao: &'a BindGroup,
    pub(super) dummy_oit: &'a Oit,
}

pub(super) fn encode(stage: Stage<'_>) {
    let Stage {
        device,
        layouts,
        encoder,
        target,
        table,
        shadow,
        volume_pass,
        meshes,
        splats,
        lane,
        features,
        slot,
        dummy_ao,
        dummy_oit,
    } = stage;
    let region = features.region;
    if features.translucent {
        target
            .oit
            .as_mut()
            .map(|oit| oit.begin(encoder))
            .expect("the fragment store is ready");
    }
    let staged = features.volume && !features.slice && target.volume.is_some();
    let compose = match staged {
        true => Some(target.compose(device, layouts)),
        false => None,
    };
    let ao = target.ao.as_ref().map_or(dummy_ao, crate::ao::Ao::group);
    let oit = target.oit.as_ref().filter(|_| features.translucent);
    let oit_group = oit.map_or(dummy_oit.read_group(), Oit::read_group);
    let opaque = target.scene.depth_group();
    if features.surfaces
        && !features.slice
        && let Some(meshes) = meshes
    {
        meshes.draw_opaque(crate::mesh::Opaque {
            slot,
            encoder,
            region,
            color: target.scene.color(),
            depth: target.scene.depth(),
            shadow: shadow.expect("the shadow is ready"),
            ao,
        });
    }
    if let Some(oit) = oit {
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("grana.oit.keys.pass"),
                color_attachments: &[
                    Some(loaded(oit.residual_color())),
                    Some(loaded(oit.residual_moment())),
                ],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            crate::target::viewport(&mut pass, region);
            if let Some(meshes) = meshes {
                meshes.draw_oit_keys(crate::mesh::Translucent {
                    slot,
                    pass: &mut pass,
                    shadow: shadow.expect("the shadow is ready"),
                    oit: oit.write_group(),
                    depth: opaque,
                    ao,
                });
            }
            if let Some(splats) = splats {
                splats.draw_oit_keys(&mut pass, table.group(slot), oit.write_group(), opaque);
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("grana.oit.pass"),
                color_attachments: &[
                    Some(cleared(oit.residual_color())),
                    Some(cleared(oit.residual_moment())),
                ],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            crate::target::viewport(&mut pass, region);
            if let Some(meshes) = meshes {
                meshes.draw_oit(crate::mesh::Translucent {
                    slot,
                    pass: &mut pass,
                    shadow: shadow.expect("the shadow is ready"),
                    oit: oit.write_group(),
                    depth: opaque,
                    ao,
                });
            }
            if let Some(splats) = splats {
                splats.draw_oit_color(&mut pass, table.group(slot), oit.write_group(), opaque);
            }
        }
    }
    if let Some(compose) = compose {
        let group = target
            .volume
            .as_ref()
            .expect("a composited volume frame holds its depth target")
            .group()
            .clone();
        let indirect = target
            .wavefront
            .as_ref()
            .expect("a composited volume frame holds its wavefront")
            .indirect()
            .clone();
        volume_pass.composite(
            encoder,
            CompositeFrame {
                target: target.scene.color(),
                region,
                scene: table.group(slot),
                volume: &group,
                oit: oit_group,
                lane,
                compose: &compose,
                indirect: &indirect,
            },
        );
    }
}

fn cleared(view: &TextureView) -> RenderPassColorAttachment<'_> {
    RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: Operations {
            load: LoadOp::Clear(wgpu::Color::TRANSPARENT),
            store: StoreOp::Store,
        },
    }
}

fn loaded(view: &TextureView) -> RenderPassColorAttachment<'_> {
    RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: Operations {
            load: LoadOp::Load,
            store: StoreOp::Store,
        },
    }
}
