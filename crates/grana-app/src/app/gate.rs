use grana_render::FrameInfo;

pub(super) struct Gate {
    pub(super) warmed: bool,
    pub(super) animating: bool,
    pub(super) streaming: bool,
    pub(super) requested: bool,
    pub(super) loaded: bool,
    pub(super) traced: bool,
    pub(super) info: FrameInfo,
}

impl Gate {
    pub(super) fn allows(&self) -> bool {
        if !self.warmed || self.animating || self.streaming {
            return false;
        }
        if !self.loaded {
            return !self.requested;
        }
        self.traced && self.info.presentable()
    }
}
