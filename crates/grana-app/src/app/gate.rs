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

#[cfg(test)]
mod tests {
    use grana_render::{SurfaceInfo, ViewInfo};

    use super::*;

    fn settled() -> Gate {
        Gate {
            warmed: true,
            animating: false,
            streaming: false,
            requested: true,
            loaded: true,
            traced: true,
            info: FrameInfo {
                view: ViewInfo {
                    level: 0,
                    visible: 1,
                    demand: 1,
                    resident: 1,
                    unavailable: 0,
                    capacity: 1,
                },
                drawn: true,
                settled: true,
                converged: true,
                ..FrameInfo::default()
            },
        }
    }

    #[test]
    fn a_capture_waits_for_the_frame_it_writes() {
        assert!(settled().allows(), "a settled frame allows the capture");

        let mut loading = settled();
        loading.loaded = false;
        loading.requested = true;
        assert!(
            !loading.allows(),
            "a requested dataset that has not opened blocks the capture"
        );

        let mut startup = loading;
        startup.requested = false;
        assert!(
            startup.allows(),
            "the startup screen is the capture when no dataset was requested"
        );

        let mut missing = settled();
        missing.info.settled = false;
        assert!(
            !missing.allows(),
            "a frame that still misses a brick is never captured"
        );

        let mut refining = settled();
        refining.info.converged = false;
        assert!(
            !refining.allows(),
            "a frame that still refines is never captured"
        );

        let mut streaming = settled();
        streaming.streaming = true;
        assert!(
            !streaming.allows(),
            "a capture waits for the stream the frame needs"
        );

        let mut tracing = settled();
        tracing.traced = false;
        assert!(
            !tracing.allows(),
            "a capture waits for the surfaces the scene asks for"
        );

        let mut coarse = settled();
        coarse.info.surfaces = SurfaceInfo::absent(1);
        assert!(
            !coarse.allows(),
            "a frame without the surface layers its scene carries is never captured"
        );
    }
}
