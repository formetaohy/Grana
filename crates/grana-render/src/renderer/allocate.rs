use super::*;

use crate::fragment;

pub(super) fn targets(
    device: &Device,
    layouts: &Layouts,
    gtao: &crate::ao::AoPipeline,
    target: &mut FrameTarget,
    manifest: crate::budget::Manifest,
) -> Result<(), String> {
    let size = target.size;
    assert_eq!(
        size, manifest.size,
        "an allocated frame target covers the size its manifest prices"
    );
    if manifest.surfaces {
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
    if manifest.temporal && !target.evacuated {
        if target.wavefront.is_none() {
            target.wavefront = Some(crate::wavefront::Wavefront::new(device, layouts, size));
        }
    } else if !manifest.temporal {
        target.wavefront = None;
    }
    if manifest.volume && !target.evacuated {
        if target.volume.is_none() {
            let volume = crate::target::Volume::new(device, &layouts.volume_read, size);
            target.volume = Some(volume);
        }
    } else if !manifest.volume {
        target.volume = None;
    }
    if manifest.temporal && !target.evacuated {
        let lanes = manifest.lanes.max(1);
        let stale = target
            .lane
            .as_ref()
            .is_none_or(|lane| lane.lanes() != lanes || lane.rays() != manifest.rays);
        if stale {
            target.lane = Some(crate::lane::Lanes::new(
                device,
                layouts,
                size,
                lanes,
                manifest.rays,
            ));
        }
    } else if !manifest.temporal {
        target.lane = None;
    }
    if manifest.translucent {
        let allowance = fragment::layered(size, manifest.layers.max(fragment::LAYER_MIN));
        let plan = fragment::fit(size, allowance, &device.limits(), manifest.layers)?;
        if target.oit.as_ref().is_none_or(|oit| !oit.fits(plan)) {
            target.oit = Some(Oit::new(device, layouts, plan));
        }
    } else {
        target.oit = None;
    }
    Ok(())
}

pub(super) fn rematerialize(
    device: &Device,
    layouts: &Layouts,
    target: &mut FrameTarget,
    manifest: crate::budget::Manifest,
) {
    if !target.evacuated {
        return;
    }
    let size = target.size;
    if manifest.temporal {
        target.wavefront = Some(crate::wavefront::Wavefront::new(device, layouts, size));
        target
            .temporal
            .as_mut()
            .expect("an evacuated frame keeps its temporal history")
            .rematerialize(device);
    }
    if manifest.volume {
        target.volume = Some(crate::target::Volume::new(
            device,
            &layouts.volume_read,
            size,
        ));
    }
    if manifest.temporal {
        target.lane = Some(crate::lane::Lanes::new(
            device,
            layouts,
            size,
            manifest.lanes.max(1),
            manifest.rays,
        ));
    }
    target.rematerialize();
}
