use super::*;
use crate::window::Window;
use glam::Mat4;

pub(super) struct Begin<'a> {
    pub(super) target: &'a mut FrameTarget,
    pub(super) window: Window,
    pub(super) switched: bool,
    pub(super) content: u64,
    pub(super) generation: u64,
    pub(super) march: u64,
    pub(super) composite: u64,
    pub(super) shadowing: u64,
    pub(super) splats: u64,
    pub(super) lens: u64,
    pub(super) camera: Mat4,
}

#[derive(Clone, Copy)]
pub(super) struct Started {
    pub(super) refresh: bool,
    pub(super) remarched: bool,
    pub(super) recomposited: bool,
    pub(super) reshadowed: bool,
    pub(super) resplatted: bool,
    pub(super) moved: bool,
    pub(super) changed: bool,
    pub(super) windowed: bool,
    pub(super) regenerated: bool,
}

impl Started {
    pub(super) fn resets_accumulation(self) -> bool {
        self.refresh
            || self.changed
            || self.moved
            || self.windowed
            || self.recomposited
            || self.reshadowed
            || self.resplatted
            || self.regenerated
    }
}

pub(super) fn begin(begin: Begin<'_>) -> Started {
    let Begin {
        target,
        window,
        switched,
        content,
        generation,
        march,
        composite,
        shadowing,
        splats,
        lens,
        camera,
    } = begin;
    let moved = target.camera.is_some_and(|held| held != camera);
    let changed = target.lens != Some(lens);
    let windowed = target.window.is_some_and(|previous| previous != window);
    target.window = Some(window);
    let remarched = target.march != Some(march);
    let recomposited = target.composite != Some(composite);
    let reshadowed = target.shadowing != Some(shadowing);
    let resplatted = target.splats != Some(splats);
    let refilled = target.content != Some(content);
    let regenerated = target.generation != Some(generation);
    let refresh = switched || refilled || remarched;
    target.content = Some(content);
    target.generation = Some(generation);
    target.march = Some(march);
    target.composite = Some(composite);
    target.shadowing = Some(shadowing);
    target.splats = Some(splats);
    target.lens = Some(lens);
    target.camera = Some(camera);
    if refresh || changed || windowed {
        target.phase = 0;
    }
    Started {
        refresh,
        remarched,
        recomposited,
        reshadowed,
        resplatted,
        moved,
        changed,
        windowed,
        regenerated,
    }
}
