use std::num::NonZeroU32;

use grana_render::{FrameInfo, Refinement};

use super::frame::Stream;

pub(super) struct Gate {
    pub(super) placed: bool,
    pub(super) animating: bool,
    pub(super) stream: Stream,
    pub(super) requested: bool,
    pub(super) loaded: bool,
    pub(super) traced: bool,
    pub(super) samples: Option<NonZeroU32>,
    pub(super) info: FrameInfo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Blocker {
    Placement,
    Animation,
    Stream(Stream),
    Loading,
    Trace,
    Frame,
    Truncated,
    Spent,
    Ready,
}

impl Blocker {
    pub(super) fn describe(self) -> &'static str {
        match self {
            Self::Placement => "the window is still being placed",
            Self::Animation => "the interface is still animating",
            Self::Stream(stream) => stream.describe(),
            Self::Loading => "the dataset still loading",
            Self::Trace => "the surfaces are still traced",
            Self::Frame => "the frame has not refined",
            Self::Truncated => "the residency cannot hold the detail this capture promises",
            Self::Spent => "the frame spent its sample budget without converging",
            Self::Ready => "the frame is ready",
        }
    }
}

impl Gate {
    pub(super) fn blocker(&self) -> Blocker {
        if !self.placed {
            return Blocker::Placement;
        }
        if self.animating {
            return Blocker::Animation;
        }
        if self.stream.flows() {
            return Blocker::Stream(self.stream);
        }
        if !self.loaded {
            return match self.requested {
                true => Blocker::Loading,
                false => Blocker::Ready,
            };
        }
        if !self.traced {
            return Blocker::Trace;
        }
        if self.info.truncated {
            return Blocker::Truncated;
        }
        match (self.info.presentable(), self.samples, self.info.refinement) {
            (false, ..) | (true, None, Refinement::Refining { .. }) => Blocker::Frame,
            (true, None, Refinement::Spent { .. }) => Blocker::Spent,
            (true, ..) => Blocker::Ready,
        }
    }

    pub(super) fn allows(&self) -> bool {
        self.blocker() == Blocker::Ready
    }
}
