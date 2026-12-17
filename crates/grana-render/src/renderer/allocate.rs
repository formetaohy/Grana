use super::*;

use crate::fragment;

pub(super) fn targets(
    device: &Device,
    layouts: &Layouts,
    gtao: &crate::ao::AoPipeline,
    target: &mut FrameTarget,
    size: [u32; 2],
    shot: super::render::Shot,
    layers: u64,
) -> Result<(), String> {
    let demand = shot.demand();
    let surfaces = demand.surfaces && !shot.slice;
    let volume = demand.volume && !shot.slice;
    let translucent = demand.transparent && !shot.slice;
    if surfaces {
        if target.normal.is_none() {
            target.normal = Some(crate::target::NormalTarget::new(device, size));
            target.ao = Some(crate::ao::Ao::new(device, layouts, gtao, size));
            target.surface = Some(crate::surface::Target::new(device, layouts, size));
        }
    } else if target.normal.is_some() {
        target.normal = None;
        target.ao = None;
        target.surface = None;
        target.objects = None;
    }
    if volume {
        if target.volume.is_none() {
            let volume = crate::target::Volume::new(device, layouts, size);
            target.volume = Some(volume);
        }
    } else {
        target.volume = None;
    }
    if translucent {
        let allowance = fragment::layered(size, layers.max(fragment::LAYER_MIN));
        let plan = fragment::fit(size, allowance, &device.limits(), layers)?;
        if target.oit.as_ref().is_none_or(|oit| !oit.fits(plan)) {
            target.oit = Some(Oit::new(device, layouts, plan));
        }
    } else {
        target.oit = None;
    }
    Ok(())
}
