use std::path::Path;
use std::sync::Arc;

use grana_base::sync::{Cancel, Mutex, MutexGuard};

use grana_display::OutputSize;
use grana_offscreen::{Offline, Outcome, Task};
use grana_pipeline::{Capture, CaptureKind, CaptureRequest, Channels};
use grana_scene::Scene;

use crate::bricks::ImageBricks;

pub(crate) struct OfflineCapture {
    state: Mutex<Option<Offline>>,
}

impl Default for OfflineCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl OfflineCapture {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(None),
        }
    }

    fn state(&self) -> Result<MutexGuard<'_, Option<Offline>>, grana_base::fault::Fault> {
        {
            let state = self.lock_state()?;
            if state.is_some() {
                return Ok(state);
            }
        }
        let offline = Offline::headless()?;
        let mut state = self.lock_state()?;
        if state.is_none() {
            *state = Some(offline);
        }
        Ok(state)
    }

    fn lock_state(&self) -> Result<MutexGuard<'_, Option<Offline>>, grana_base::fault::Fault> {
        self.state
            .lock()
            .map_err(|_| grana_base::fault::Fault::InternalFault {
                subject: "the offline capture".to_string(),
                detail: "the capture lock was poisoned by a panicked holder".to_string(),
            })
    }
}

impl Capture for OfflineCapture {
    fn open(&self) -> Result<(), grana_base::fault::Fault> {
        self.state().map(|_| ())
    }

    fn capture(
        &self,
        channels: &Channels,
        scene: &Scene,
        request: &CaptureRequest,
        cancel: &Cancel,
        path: &Path,
    ) -> Result<(), grana_base::fault::Fault> {
        let mut slot = self.state()?;
        let offline = match slot.as_mut() {
            Some(offline) => offline,
            None => {
                return Err(grana_base::fault::Fault::InternalFault {
                    subject: "the offline capture".to_string(),
                    detail: "the offline context is not ready".to_string(),
                });
            }
        };
        let size = OutputSize::of(request.size[0], request.size[1]);
        let size = match request.kind {
            CaptureKind::Movie => size.even(),
            CaptureKind::Still { .. } | CaptureKind::Sequence | CaptureKind::Panel { .. } => size,
        };
        let camera = request.view.camera;
        let rendered = Arc::new(Channels::render(channels.image_shared(), scene));
        let plan = match request.kind {
            CaptureKind::Still { time } => crate::capture_plan::image(
                path.to_path_buf(),
                size,
                request.transparent,
                time,
                camera,
                scene.region,
            ),
            CaptureKind::Panel { time } => {
                crate::capture_plan::panel(path.to_path_buf(), size, time, camera, scene.region)
            }
            CaptureKind::Movie => crate::capture_plan::movie(
                path.to_path_buf(),
                size,
                request.transparent,
                &request.view.timeline,
                scene.frame_count(),
                camera,
                scene.region,
            )
            .ok_or_else(|| grana_base::fault::Fault::NoFrameRender {
                path: path.display().to_string(),
            })?,
            CaptureKind::Sequence => crate::capture_plan::sequence(
                path.to_path_buf(),
                crate::app::workspace::slug(scene.dataset.name()),
                size,
                request.transparent,
                scene.frame_count(),
                camera,
                scene.region,
            )
            .ok_or_else(|| grana_base::fault::Fault::NoFrameRender {
                path: path.display().to_string(),
            })?,
        };
        let surfaces = Arc::new(crate::surfaces::Traced::new(Arc::new(
            grana_pipeline::surface::Cache::new(Arc::clone(&rendered), scene)?,
        )));
        let task = Task {
            plan,
            scene: scene.snapshot().into_scene(),
            bricks: Arc::new(ImageBricks::new(rendered)),
            surfaces,
            budget: None,
            memory: None,
            jobs: None,
        };
        match offline.run(task, cancel, &mut |_, _| {}) {
            Outcome::Complete { .. } => Ok(()),
            Outcome::Picture { .. } => Err(grana_base::fault::Fault::InternalFault {
                subject: "the offline capture".to_string(),
                detail: "a capture task returned a bare picture".to_string(),
            }),
            Outcome::Failed { detail } => Err(detail),
            Outcome::Cancelled => Err(grana_base::fault::Fault::Cancelled),
        }
    }
}
