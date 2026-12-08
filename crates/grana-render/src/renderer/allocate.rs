use super::*;

use crate::fragment;

pub(super) struct Needed {
    pub(super) surfaces: bool,
    pub(super) slice: bool,
    pub(super) volume: bool,
    pub(super) lanes: usize,
    pub(super) layers: Option<u64>,
    pub(super) fragments: u64,
}

pub(super) fn targets(
    device: &Device,
    layouts: &Layouts,
    gtao: &crate::ao::AoPipeline,
    encoder: &mut CommandEncoder,
    target: &mut FrameTarget,
    needed: Needed,
) -> Result<(), String> {
    let size = target.size;
    let surfacing = needed.surfaces && !needed.slice;
    if surfacing {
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
        target.geometry = None;
    }
    if needed.volume && !needed.slice {
        if target.volume.is_none() {
            let volume = crate::target::Volume::new(device, &layouts.volume_read, size);
            target.volume = Some(volume);
        }
        if target.wavefront.is_none() {
            let depth = target
                .volume
                .as_ref()
                .expect("a volume target precedes its wavefront")
                .depth();
            target.wavefront = Some(crate::wavefront::Wavefront::new(
                device, layouts, size, depth,
            ));
        }
        let lanes = needed.lanes.max(1);
        let stale = target.lane.as_ref().is_none_or(|lane| lane.lanes() < lanes);
        if stale {
            let records = crate::lane::Lanes::new(device, layouts, size, lanes);
            records.clear(encoder);
            target.lane = Some(records);
        }
    } else {
        target.volume = None;
        target.lane = None;
        target.wavefront = None;
        target.geometry = None;
    }
    if let Some(layers) = needed.layers {
        let plan = fragment::fit(size, needed.fragments, &device.limits(), layers)?;
        if target.oit.as_ref().is_none_or(|oit| !oit.fits(plan)) {
            target.oit = Some(Oit::new(device, layouts, plan));
        }
    } else {
        target.oit = None;
    }
    Ok(())
}
