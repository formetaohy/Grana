use super::*;
use crate::window::Window;
use glam::Mat4;

pub(super) struct Begin<'a> {
    pub(super) target: &'a mut FrameTarget,
    pub(super) window: Window,
    pub(super) classification: u64,
    pub(super) appearance: u64,
    pub(super) splats: u64,
    pub(super) lens: u64,
    pub(super) camera: Mat4,
    pub(super) exporting: bool,
    pub(super) assured: bool,
    pub(super) fade: &'a mut Option<Fade>,
}

#[derive(Clone, Copy)]
pub(super) struct Started {
    pub(super) restaged: bool,
    pub(super) restyled: bool,
    pub(super) resplatted: bool,
    pub(super) snapshot: bool,
}

pub(super) fn begin(begin: Begin<'_>) -> Started {
    let Begin {
        target,
        window,
        classification,
        appearance,
        splats,
        lens,
        camera,
        exporting,
        assured,
        fade,
    } = begin;
    let moved = target.camera.is_some_and(|held| held != camera);
    let changed = target.lens != Some(lens);
    if moved || changed {
        *fade = None;
    }
    let snapshot = target.window.is_some_and(|previous| previous != window)
        && !moved
        && !exporting
        && !assured
        && target.camera.is_some();
    target.window = Some(window);
    let restaged = target.classification != Some(classification);
    let restyled = target.appearance != Some(appearance);
    let resplatted = target.splats != Some(splats);
    target.classification = Some(classification);
    target.appearance = Some(appearance);
    target.splats = Some(splats);
    target.lens = Some(lens);
    target.camera = Some(camera);
    Started {
        restaged,
        restyled,
        resplatted,
        snapshot,
    }
}

pub(super) fn fade(fade: &mut Option<Fade>) -> Option<f32> {
    let active = fade.as_mut()?;
    active.weight += 1.0 / FADE_DRAWS;
    if active.weight >= 1.0 {
        *fade = None;
        return None;
    }
    Some(active.weight)
}
