use super::*;

use wgpu::Buffer;

use crate::fragment;

pub(super) struct Needed {
    pub(super) surfaces: bool,
    pub(super) slice: bool,
    pub(super) volume: bool,
    pub(super) sweep: Option<Buffer>,
    pub(super) carry: bool,
    pub(super) peaks: bool,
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
    dummy_sweep: &Buffer,
    needed: Needed,
) -> Result<(), String> {
    let size = target.size;
    let surfacing = (needed.surfaces || needed.volume) && !needed.slice;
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
            let volume =
                crate::target::Volume::new(device, &layouts.volume_read, dummy_sweep, size);
            crate::clear::volume(
                encoder,
                volume.radiance(),
                volume.surface(),
                volume.normal(),
                volume.ambient(),
            );
            target.volume = Some(volume);
        }
        let volume = target.volume.as_mut().expect("the volume target is ready");
        match needed.carry {
            true => volume.reserve_carry(device, &layouts.volume_read),
            false => volume.drop_carry(),
        }
        match needed.sweep.as_ref() {
            Some(tau) => volume.reserve_sweep(device, &layouts.volume_read, tau),
            None => volume.drop_sweep(device, &layouts.volume_read, dummy_sweep),
        }
    } else if !needed.volume && target.volume.is_some() {
        target.volume = None;
        target.geometry = None;
    }
    if needed.peaks {
        let lanes = needed.lanes.max(1);
        let stale = target
            .peak
            .as_ref()
            .is_none_or(|peak| peak.bytes() < crate::peak::bytes_of(size, lanes));
        if stale {
            target.peak = Some(crate::peak::Peak::new(device, layouts, size, lanes));
        }
    } else if target.peak.is_some() {
        target.peak = None;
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
