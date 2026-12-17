use std::path::Path;
use std::sync::Arc;

use grana_sync::{Cancel, Mutex, MutexGuard};

use grana_display::OutputSize;
use grana_offline::{Offline, Outcome, Task};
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
        cancel: &Cancel,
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
        let plan = match request.kind {
            CaptureKind::Still { time } => crate::capture_plan::image(
                path.to_path_buf(),
                size,
                request.transparent,
                time,
                camera,
                scene.region,
            ),
            CaptureKind::Movie => crate::capture_plan::movie(
                path.to_path_buf(),
                size,
                request.transparent,
                &request.view.timeline,
                scene.region,
            )
            .ok_or_else(|| grana_i18n::Fault::TimelineEmpty {
                path: path.display().to_string(),
            })?,
            CaptureKind::Sequence => crate::capture_plan::sequence(
                path.to_path_buf(),
                grana_session::slug(scene.dataset.name()),
                size,
                request.transparent,
                scene.frame_count(),
                camera,
                scene.region,
            )
            .ok_or_else(|| grana_i18n::Fault::NoFrameRender {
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
            language: grana_i18n::Language::from_environment()
                .unwrap_or_else(grana_i18n::Language::system),
        };
        match offline.run(task, cancel, &mut |_, _| {}) {
            Outcome::Complete { .. } => Ok(()),
            Outcome::Picture { .. } => Err(grana_i18n::Fault::InternalFault {
                subject: "the offline capture".to_string(),
                detail: "a capture task returned a bare picture".to_string(),
            }),
            Outcome::Failed { detail } => Err(detail),
            Outcome::Cancelled => Err(grana_i18n::Fault::Cancelled),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Once};
    use std::time::Duration;

    use grana_animation::{Keyframe, Timeline};
    use grana_display::{Camera, OutputSize, Slice};
    use grana_exec::Poll;
    use grana_image::{Image, Source};
    use grana_offline::{Event, Outcome, Plan, Task, Worker};
    use grana_pipeline::{Capture, CaptureKind, CaptureRequest, Channels};
    use grana_project::{Export, ViewState};
    use grana_scene::{Dataset, Scene};
    use grana_sync::Cancel;

    use super::OfflineCapture;

    fn cache_ledger() {
        static INIT: Once = Once::new();
        INIT.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
    }

    fn fixture(file: &str) -> Option<(Arc<Image>, Scene)> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("assets/data")
            .join(file);
        if !path.is_file() {
            return None;
        }
        let image = Arc::new(Image::open(&Source::file(path)).ok()?);
        let name = image.name().to_string();
        let pyramid = image.pyramid().clone();
        let dataset = match Path::new(file).extension().and_then(|value| value.to_str()) {
            Some(extension) if extension.eq_ignore_ascii_case("lif") => Dataset::lif(name, pyramid),
            Some(extension) if extension.eq_ignore_ascii_case("czi") => Dataset::czi(name, pyramid),
            Some(extension) if extension.eq_ignore_ascii_case("nd2") => Dataset::nd2(name, pyramid),
            _ => Dataset::tiff(name, pyramid),
        };
        Some((image, Scene::new(dataset)))
    }

    fn camera(scene: &Scene, aspect: f32) -> grana_display::CameraState {
        let mut camera = Camera::new(35.0);
        camera.fit(scene.dataset.world_size(), aspect);
        camera.state()
    }

    fn timeline(key_camera: grana_display::CameraState) -> Timeline {
        let mut timeline = Timeline::new(8, 0.25);
        timeline.insert(Keyframe {
            at: 0.0,
            time: 0,
            camera: key_camera,
        });
        let mut second = Camera::new(35.0);
        second.restore(key_camera);
        second.orbit(glam::Vec2::new(0.35, -0.15));
        timeline.insert(Keyframe {
            at: 0.25,
            time: 1,
            camera: second.state(),
        });
        timeline
    }

    fn view(camera: grana_display::CameraState) -> ViewState {
        ViewState {
            camera,
            timeline: timeline(camera),
            export: Export::NATIVE,
        }
    }

    fn interactive(worker: &mut Worker, plan: Plan, image: &Arc<Image>, scene: &Scene) {
        let rendered = Arc::new(Channels::render(Arc::clone(image), scene));
        let surfaces = Arc::new(crate::surfaces::Traced::new(Arc::new(
            grana_pipeline::surface::Cache::new(Arc::clone(&rendered), scene)
                .expect("the interactive surface cache builds"),
        )));
        let task = Task {
            plan,
            scene: scene.snapshot().into_scene(),
            bricks: Arc::new(crate::bricks::ImageBricks::new(rendered)),
            surfaces,
            language: grana_i18n::Language::from_environment()
                .unwrap_or_else(grana_i18n::Language::system),
        };
        let handle = worker.submit(task);
        loop {
            match handle.poll() {
                Poll::Event(Event::Progress { .. }) => {}
                Poll::Event(Event::Finished { outcome }) => match outcome {
                    Outcome::Complete { .. } => return,
                    Outcome::Picture { .. } => {
                        panic!("an interactive export returned a bare picture")
                    }
                    Outcome::Failed { detail } => panic!("the interactive export failed: {detail}"),
                    Outcome::Cancelled => panic!("an uncancelled interactive export was cancelled"),
                },
                Poll::Empty => std::thread::sleep(Duration::from_millis(2)),
                Poll::Closed => panic!("the interactive export worker closed"),
            }
        }
    }

    fn same(left: &Path, right: &Path, what: &str) {
        let left = std::fs::read(left)
            .unwrap_or_else(|error| panic!("{what}: {}: {error}", left.display()));
        let right = std::fs::read(right)
            .unwrap_or_else(|error| panic!("{what}: {}: {error}", right.display()));
        assert_eq!(left, right, "{what} export byte for byte");
    }

    fn same_sequence(left: &Path, right: &Path, what: &str) {
        let names = |path: &Path| -> Vec<String> {
            let mut names = std::fs::read_dir(path)
                .unwrap_or_else(|error| panic!("{what}: {}: {error}", path.display()))
                .map(|entry| {
                    entry
                        .expect("the sequence entry reads")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect::<Vec<_>>();
            names.sort();
            names
        };
        let left_names = names(left);
        assert_eq!(left_names, names(right), "{what} sequence names match");
        assert!(!left_names.is_empty(), "{what} sequence holds frames");
        for name in left_names {
            same(
                &left.join(&name),
                &right.join(&name),
                &format!("{what} sequence frame {name}"),
            );
        }
    }

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "grana-app-capture-parity-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the parity root is created");
        root
    }

    fn request(
        view: &ViewState,
        size: [u32; 2],
        transparent: bool,
        kind: CaptureKind,
    ) -> CaptureRequest {
        CaptureRequest {
            view: view.clone(),
            size,
            transparent,
            kind,
        }
    }

    fn batch(
        capture: &OfflineCapture,
        channels: &Arc<Channels>,
        scene: &Scene,
        request: CaptureRequest,
        path: &Path,
    ) {
        capture
            .capture(channels, scene, &request, &Cancel::new(), path)
            .unwrap_or_else(|fault| panic!("the batch capture failed: {fault}"));
    }

    #[test]
    fn batch_and_interactive_stills_agree_on_real_corpora() {
        cache_ledger();
        let fixtures = [("leica_timelapse.lif", "LIF"), ("zeiss_tzyx.czi", "CZI")];
        for (file, label) in fixtures {
            let Some((image, scene)) = fixture(file) else {
                return;
            };
            let capture = OfflineCapture::new();
            if capture.open().is_err() {
                return;
            }
            let root = root(&format!("stills-{}", label.to_lowercase()));
            let channels = Arc::new(Channels::render(Arc::clone(&image), &scene));
            let mut worker = Worker::spawn();
            let aspect = 64.0 / 64.0;
            let normal = camera(&scene, aspect);
            let mut sliced = Camera::new(35.0);
            sliced.fit(scene.dataset.world_size(), aspect);
            sliced.set_slice(Slice::new(2, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.5));
            let views = [
                (view(normal), false, 0, 64, 64),
                (view(sliced.state()), true, 1, 80, 64),
            ];
            for (index, (view, transparent, time, width, height)) in views.iter().enumerate() {
                let batch_path = root.join(format!("{}-batch-{index}.png", label));
                let interactive_path = root.join(format!("{}-interactive-{index}.png", label));
                let batch_kind = CaptureKind::Still { time: *time };
                batch(
                    &capture,
                    &channels,
                    &scene,
                    request(view, [*width, *height], *transparent, batch_kind),
                    &batch_path,
                );
                let plan = crate::capture_plan::image(
                    interactive_path.clone(),
                    OutputSize::of(*width, *height),
                    *transparent,
                    *time,
                    view.camera,
                    scene.region,
                );
                interactive(&mut worker, plan, &image, &scene);
                same(
                    &batch_path,
                    &interactive_path,
                    &format!("{label} still {index}"),
                );
            }
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn batch_and_interactive_movies_and_sequences_agree() {
        cache_ledger();
        let Some((image, scene)) = fixture("leica_timelapse.lif") else {
            return;
        };
        let capture = OfflineCapture::new();
        if capture.open().is_err() {
            return;
        }
        let root = root("movies");
        let channels = Arc::new(Channels::render(Arc::clone(&image), &scene));
        let mut worker = Worker::spawn();
        let camera = camera(&scene, 1.0);
        let view = view(camera);
        for transparent in [false, true] {
            let extension = if transparent { "mov" } else { "mp4" };
            let batch_path = root.join(format!("batch-{extension}.{extension}"));
            let interactive_path = root.join(format!("interactive-{extension}.{extension}"));
            batch(
                &capture,
                &channels,
                &scene,
                request(&view, [64, 64], transparent, CaptureKind::Movie),
                &batch_path,
            );
            let plan = crate::capture_plan::movie(
                interactive_path.clone(),
                OutputSize::of(64, 64),
                transparent,
                &view.timeline,
                scene.region,
            )
            .expect("the movie timeline carries keyframes");
            interactive(&mut worker, plan, &image, &scene);
            same(
                &batch_path,
                &interactive_path,
                &format!("transparent={transparent} movie"),
            );
        }
        for transparent in [false, true] {
            let suffix = if transparent { "transparent" } else { "opaque" };
            let batch_dir = root.join(format!("batch-sequence-{suffix}"));
            let interactive_dir = root.join(format!("interactive-sequence-{suffix}"));
            batch(
                &capture,
                &channels,
                &scene,
                request(&view, [64, 64], transparent, CaptureKind::Sequence),
                &batch_dir,
            );
            let plan = crate::capture_plan::sequence(
                interactive_dir.clone(),
                grana_session::slug(scene.dataset.name()),
                OutputSize::of(64, 64),
                transparent,
                scene.frame_count(),
                view.camera,
                scene.region,
            )
            .expect("the fixture holds frames");
            interactive(&mut worker, plan, &image, &scene);
            same_sequence(
                &batch_dir,
                &interactive_dir,
                &format!("transparent={transparent} sequence"),
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
