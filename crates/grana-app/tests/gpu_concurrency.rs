use std::num::NonZeroU32;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use grana_display::{Camera, OutputSize};
use grana_engine::Engine;
use grana_exec::Cancel;
use grana_gpu::{Consumer, Headless, health};
use grana_image::{Image, Source};
use grana_offline::{Bricks, NoSurfaces, Offline, Outcome, Plan, Pose, Task};
use grana_optics::{KernelBank, PsfParams};
use grana_pipeline::Channels;
use grana_restore::{Job, Restorer};
use grana_scene::{Dataset, Scene};
use grana_volume::{BrickData, BrickRequest, NoData, PackedBrick, RequestSet, Spacing};
use grana_warp::Warps;

fn cache_ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn graphics() -> std::sync::MutexGuard<'static, ()> {
    static GPU: Mutex<()> = Mutex::new(());
    GPU.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct ImageBricks {
    channels: Arc<Channels>,
}

impl Bricks for ImageBricks {
    fn read(
        &self,
        request: BrickRequest,
        warps: &Warps,
        cancel: &Cancel,
    ) -> Result<BrickData, String> {
        self.channels
            .read_brick(
                request.time,
                request.level,
                request.coord,
                warps,
                request.channels,
                cancel,
            )
            .map_err(|error| error.to_string())
    }

    fn empty(&self, request: BrickRequest, warps: &Warps) -> Result<Option<NoData>, String> {
        self.channels
            .empty(request.time, request.level, request.coord, warps)
            .map_err(|error| error.to_string())
    }

    fn hollow(&self, level: usize, time: u32) -> Option<Vec<u64>> {
        self.channels.hollow(level, time)
    }

    fn save_hollow(&self, level: usize, time: u32, words: &[u64]) {
        self.channels.save_hollow(level, time, words)
    }
}

fn fixture() -> Option<PathBuf> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/data/nikon_brightfield.nd2");
    path.is_file().then_some(path)
}

fn open(path: &Path) -> Option<(Arc<Image>, Scene)> {
    let image = Arc::new(Image::open(&Source::file(path.to_path_buf())).ok()?);
    let name = image.name().to_string();
    let pyramid = image.pyramid().clone();
    let scene = Scene::new(Dataset::nd2(name, pyramid));
    Some((image, scene))
}

fn fitted_camera(scene: &Scene) -> Camera {
    let mut camera = Camera::new(35.0);
    camera.fit(scene.dataset.world_size(), 1.0);
    camera
}

fn ledger_claims(ledger: &grana_gpu::Ledger) -> u64 {
    [
        Consumer::Render,
        Consumer::Inference,
        Consumer::Export,
        Consumer::Restore,
    ]
    .into_iter()
    .map(|consumer| ledger.claimed(consumer))
    .sum()
}

fn bank() -> KernelBank {
    KernelBank::new(
        PsfParams::new(1.4, 0.52, 1.515, 1.33, 0.0),
        Spacing::new(1.0, 1.0, 1.0),
        1,
    )
}

#[test]
fn interactive_export_and_restore_share_the_device_under_pressure() {
    let _guard = graphics();
    cache_ledger();
    let Some(path) = fixture() else {
        return;
    };
    let Ok(headless) = Headless::shared() else {
        return;
    };
    let ledger = Arc::clone(headless.ledger());
    let Some((image, scene)) = open(&path) else {
        return;
    };
    let mut engine = Engine::new(
        &headless.device,
        &headless.queue,
        headless.format(),
        &ledger,
        headless.pipelines(),
    )
    .expect("the interactive engine starts");
    let size = [128, 128];
    engine
        .set_dataset(
            &headless.device,
            &scene,
            Some(Arc::clone(&image)),
            ledger.total(),
            size,
        )
        .expect("the interactive engine holds the fixture dataset");
    let camera = fitted_camera(&scene);
    let done = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));
    let export_done = Arc::clone(&done);
    let export_failed = Arc::clone(&failed);
    let export_ledger = Arc::clone(&ledger);
    let export_path = path.clone();
    let exporter = std::thread::spawn(move || {
        let Some((image, scene)) = open(&export_path) else {
            export_failed.store(true, Ordering::Relaxed);
            return;
        };
        let channels = Arc::new(Channels::render(Arc::clone(&image), &scene));
        let camera = fitted_camera(&scene);
        let mut offline = match Offline::headless() {
            Ok(offline) => offline,
            Err(_) => {
                export_failed.store(true, Ordering::Relaxed);
                return;
            }
        };
        for _ in 0..3 {
            let task = Task {
                plan: Plan::picture(
                    OutputSize::of(128, 128),
                    Pose {
                        time: 0,
                        camera: camera.state(),
                    },
                    scene.region,
                    NonZeroU32::new(4).expect("a picture draws samples"),
                ),
                scene: scene.snapshot().into_scene(),
                bricks: Arc::new(ImageBricks {
                    channels: Arc::clone(&channels),
                }),
                surfaces: Arc::new(NoSurfaces),
                language: grana_i18n::Language::English,
            };
            match offline.run(task, &Cancel::new(), &mut |_, _| {}) {
                Outcome::Picture { pixels, .. } if pixels.iter().any(|value| *value != 0) => {}
                _ => export_failed.store(true, Ordering::Relaxed),
            }
            if export_ledger.claimed(Consumer::Export) != 0 {
                export_failed.store(true, Ordering::Relaxed);
            }
            if health().is_some() {
                export_failed.store(true, Ordering::Relaxed);
                break;
            }
        }
        export_done.store(true, Ordering::Relaxed);
    });
    let restore_done = Arc::new(AtomicBool::new(false));
    let restore_failed = Arc::new(AtomicBool::new(false));
    let restore_done_flag = Arc::clone(&restore_done);
    let restore_failed_flag = Arc::clone(&restore_failed);
    let restore_ledger = Arc::clone(&ledger);
    let restorer = std::thread::spawn(move || {
        let Ok(restorer) = Restorer::graphics() else {
            restore_failed_flag.store(true, Ordering::Relaxed);
            return;
        };
        let bank = bank();
        let dims = [24, 24, 8];
        let source = vec![0.1f32; dims[0] as usize * dims[1] as usize * dims[2] as usize];
        let jobs = [Job {
            dims,
            source: &source,
            first_plane: 0,
            iterations: 3,
        }];
        let cancel = Cancel::new();
        for _ in 0..4 {
            if restorer.restore_batch(&bank, &jobs, &cancel).is_err() {
                restore_failed_flag.store(true, Ordering::Relaxed);
            }
            if restore_ledger.claimed(Consumer::Restore) != 0 {
                restore_failed_flag.store(true, Ordering::Relaxed);
            }
            if health().is_some() {
                restore_failed_flag.store(true, Ordering::Relaxed);
                break;
            }
        }
        restore_done_flag.store(true, Ordering::Relaxed);
    });
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut frames = 0u32;
    while (!done.load(Ordering::Relaxed) || !restore_done.load(Ordering::Relaxed))
        && Instant::now() < deadline
    {
        if let Some(requests) = engine.poll_requests(&RequestSet::new(), &RequestSet::new()) {
            let mut uploads = Vec::new();
            for request in requests.volume.iter().chain(&requests.prefetch) {
                if let Ok(data) = image.read_brick(
                    request.time,
                    request.level,
                    request.coord,
                    &Warps::default(),
                ) {
                    uploads.push((
                        *request,
                        PackedBrick::of(&data, image.pyramid(), request.channels),
                    ));
                }
            }
            engine.upload(&uploads);
        }
        let overlays = grana_engine::overlays(&scene);
        engine
            .draw(
                &headless.device,
                &headless.queue,
                grana_engine::View {
                    slot: grana_render::SlotId::PRIMARY,
                    scene: &scene,
                    camera: &camera,
                    size,
                    delivery: grana_render::Delivery::IMMEDIATE,
                    overlays: &overlays,
                },
            )
            .expect("the interactive viewport draws while export and restore run");
        frames += 1;
        let held = ledger_claims(&ledger);
        assert!(
            held <= ledger.total(),
            "the shared ledger never overcommits: {held} > {}",
            ledger.total()
        );
        assert!(
            ledger.claimed(Consumer::Restore) <= ledger.total(),
            "the restore claim stays inside the allowance"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(frames > 0, "the interactive viewport rendered frames");
    exporter.join().expect("the export thread finishes");
    restorer.join().expect("the restore thread finishes");
    assert!(
        !failed.load(Ordering::Relaxed),
        "the concurrent exports complete"
    );
    assert!(
        !restore_failed.load(Ordering::Relaxed),
        "the concurrent restores complete"
    );
    assert_eq!(ledger.claimed(Consumer::Export), 0);
    assert_eq!(ledger.claimed(Consumer::Restore), 0);
    assert!(health().is_none(), "the shared device stays healthy");
}

#[test]
fn a_cancelled_export_beside_interactive_rendering_releases_its_claim() {
    let _guard = graphics();
    cache_ledger();
    let Some(path) = fixture() else {
        return;
    };
    let Ok(headless) = Headless::shared() else {
        return;
    };
    let ledger = Arc::clone(headless.ledger());
    let Some((image, scene)) = open(&path) else {
        return;
    };
    let mut engine = Engine::new(
        &headless.device,
        &headless.queue,
        headless.format(),
        &ledger,
        headless.pipelines(),
    )
    .expect("the interactive engine starts");
    let size = [128, 128];
    engine
        .set_dataset(
            &headless.device,
            &scene,
            Some(Arc::clone(&image)),
            ledger.total(),
            size,
        )
        .expect("the interactive engine holds the fixture dataset");
    let camera = fitted_camera(&scene);
    let cancel = Cancel::new();
    let cancel_thread = cancel.clone();
    let path_clone = path.clone();
    let export_ledger = Arc::clone(&ledger);
    let done = Arc::new(AtomicBool::new(false));
    let export_done = Arc::clone(&done);
    let exporter = std::thread::spawn(move || {
        let Some((image, scene)) = open(&path_clone) else {
            export_done.store(true, Ordering::Relaxed);
            return None;
        };
        let channels = Arc::new(Channels::render(Arc::clone(&image), &scene));
        let camera = fitted_camera(&scene);
        let mut offline = Offline::headless().ok()?;
        let task = Task {
            plan: Plan::picture(
                OutputSize::of(512, 512),
                Pose {
                    time: 0,
                    camera: camera.state(),
                },
                scene.region,
                NonZeroU32::new(16).expect("a picture draws samples"),
            ),
            scene: scene.snapshot().into_scene(),
            bricks: Arc::new(ImageBricks { channels }),
            surfaces: Arc::new(NoSurfaces),
            language: grana_i18n::Language::English,
        };
        let outcome = Some(offline.run(task, &cancel_thread, &mut |_, _| {}));
        export_done.store(true, Ordering::Relaxed);
        let _ = export_ledger.claimed(Consumer::Export);
        outcome
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut triggered = false;
    while !done.load(Ordering::Relaxed) && Instant::now() < deadline {
        let overlays = grana_engine::overlays(&scene);
        engine
            .draw(
                &headless.device,
                &headless.queue,
                grana_engine::View {
                    slot: grana_render::SlotId::PRIMARY,
                    scene: &scene,
                    camera: &camera,
                    size,
                    delivery: grana_render::Delivery::IMMEDIATE,
                    overlays: &overlays,
                },
            )
            .expect("the interactive viewport draws");
        let held = ledger_claims(&ledger);
        assert!(held <= ledger.total());
        if !triggered && ledger.claimed(Consumer::Export) != 0 {
            cancel.trigger();
            triggered = true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    cancel.trigger();
    let outcome = exporter.join().expect("the export thread finishes");
    assert!(
        matches!(
            outcome,
            Some(Outcome::Cancelled | Outcome::Complete { .. } | Outcome::Picture { .. })
        ),
        "the concurrent export finished or was cancelled cleanly"
    );
    assert_eq!(ledger.claimed(Consumer::Export), 0);
    assert!(
        health().is_none(),
        "the cancelled export keeps the device healthy"
    );
}
