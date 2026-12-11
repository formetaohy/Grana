use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use grana_sync::{Mutex, MutexGuard};

use grana_display::OutputSize;
use grana_offline::{Destination, Offline, Outcome, Plan, Pose, Task};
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

    fn state(&self) -> Result<MutexGuard<'_, Option<Offline>>, grana_i18n::Fault> {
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

    fn lock_state(&self) -> Result<MutexGuard<'_, Option<Offline>>, grana_i18n::Fault> {
        self.state
            .lock()
            .map_err(|_| grana_i18n::Fault::InternalFault {
                subject: "the offline capture".to_string(),
                detail: "the capture lock was poisoned by a panicked holder".to_string(),
            })
    }
}

impl Capture for OfflineCapture {
    fn open(&self) -> Result<(), grana_i18n::Fault> {
        self.state().map(|_| ())
    }

    fn capture(
        &self,
        channels: &Channels,
        scene: &Scene,
        request: &CaptureRequest,
        cancel: &AtomicBool,
        path: &Path,
    ) -> Result<(), grana_i18n::Fault> {
        let mut slot = self.state()?;
        let offline = match slot.as_mut() {
            Some(offline) => offline,
            None => {
                return Err(grana_i18n::Fault::InternalFault {
                    subject: "the offline capture".to_string(),
                    detail: "the offline context is not ready".to_string(),
                });
            }
        };
        let size = OutputSize::of(request.size[0], request.size[1]);
        let size = match request.kind {
            CaptureKind::Movie => size.even(),
            CaptureKind::Still { .. } | CaptureKind::Sequence => size,
        };
        let camera = request.view.camera;
        let rendered = Arc::new(Channels::render(channels.image_shared(), scene));
        let (destination, poses, fps) = match request.kind {
            CaptureKind::Still { time } => (
                Destination::Image {
                    path: path.to_path_buf(),
                },
                vec![Pose { time, camera }],
                0,
            ),
            CaptureKind::Movie => {
                let poses = grana_offline::poses(&request.view.timeline);
                if poses.is_empty() {
                    return Err(grana_i18n::Fault::TimelineEmpty {
                        path: path.display().to_string(),
                    });
                }
                (
                    Destination::Movie {
                        path: path.to_path_buf(),
                    },
                    poses,
                    request.view.timeline.fps(),
                )
            }
            CaptureKind::Sequence => {
                let frames = scene.frame_count();
                if frames == 0 {
                    return Err(grana_i18n::Fault::NoFrameRender {
                        path: path.display().to_string(),
                    });
                }
                let poses = (0..frames).map(|time| Pose { time, camera }).collect();
                (
                    Destination::Sequence {
                        directory: path.to_path_buf(),
                        stem: grana_session::slug(scene.dataset.name()),
                    },
                    poses,
                    0,
                )
            }
        };
        let surfaces = Arc::new(crate::surfaces::Traced::new(Arc::new(
            grana_pipeline::surface::Cache::new(Arc::clone(&rendered), scene)?,
        )));
        let task = Task {
            plan: Plan {
                destination,
                size,
                transparent: request.transparent,
                poses,
                fps,
                region: scene.region,
                samples: grana_offline::SAMPLES,
            },
            scene: scene.snapshot().into_scene(),
            bricks: Arc::new(ImageBricks::new(rendered)),
            surfaces,
            language: grana_i18n::Language::from_environment()
                .unwrap_or_else(grana_i18n::Language::system),
        };
        match offline.run(task, cancel, &mut |_, _| {}) {
            Outcome::Complete { .. } => Ok(()),
            Outcome::Failed { detail } => Err(detail),
            Outcome::Cancelled => Err(grana_i18n::Fault::Cancelled),
        }
    }
}
