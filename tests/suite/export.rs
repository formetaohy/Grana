use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use glam::Vec3;
use grana_display::{Camera, OutputSize, Slice};
use grana_offline::{Bricks, Destination, NoSurfaces, Offline, Outcome, Plan, Pose, Task};
use grana_scene::{Dataset, ObjectFrame, ObjectKind, Scene};
use grana_volume::{
    BrickData, BrickGrid, BrickRequest, Calibration, ChannelInfo, Extent, Intensity, Level, NoData,
    PADDED_SIDE, Pyramid, Region, Spacing, Statistics, Volume, VoxelData, VoxelFormat,
    VoxelSemantics,
};
use wgpu::TextureFormat;

use crate::support::{Gpu, Temp, gpu, spheres};

const ASPECT: f32 = 0.7;
const WIDTH: u32 = 800;

struct VolumeBricks {
    volume: Volume,
    pyramid: Pyramid,
}

impl Bricks for VolumeBricks {
    fn read(&self, request: BrickRequest, _warps: &grana_warp::Warps) -> Result<BrickData, String> {
        let grid = BrickGrid::new(self.pyramid.level(request.level).extent());
        Ok(self.volume.brick(&grid, request.coord))
    }

    fn empty(
        &self,
        _request: BrickRequest,
        _warps: &grana_warp::Warps,
    ) -> Result<Option<NoData>, String> {
        Ok(None)
    }
}

struct RecordingSurfaces {
    inner: Arc<dyn grana_offline::Surfaces>,
    prefetched: Mutex<Vec<u32>>,
}

impl grana_offline::Surfaces for RecordingSurfaces {
    fn frame(
        &self,
        scene: &Scene,
        time: u32,
        cancel: &AtomicBool,
    ) -> Result<Vec<(usize, ObjectFrame)>, String> {
        self.inner.frame(scene, time, cancel)
    }

    fn prefetch(&self, scene: &Scene, time: u32) {
        self.prefetched
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(time);
        self.inner.prefetch(scene, time);
    }
}

struct EmptyBricks {
    channels: usize,
    reads: AtomicUsize,
}

impl Bricks for EmptyBricks {
    fn read(
        &self,
        _request: BrickRequest,
        _warps: &grana_warp::Warps,
    ) -> Result<BrickData, String> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let voxels = (PADDED_SIDE as usize).pow(3);
        Ok(BrickData::new(
            (0..self.channels)
                .map(|_| VoxelData::U16(vec![0u16; voxels]))
                .collect(),
        ))
    }

    fn empty(
        &self,
        _request: BrickRequest,
        _warps: &grana_warp::Warps,
    ) -> Result<Option<NoData>, String> {
        Ok(Some(NoData::U16(0)))
    }
}

fn export_volume() -> Volume {
    let extent = Extent::new(128, 128, 64);
    let spacing = Spacing::new(0.5, 0.5, 1.0);
    spheres(
        extent,
        spacing,
        &[([64.0, 64.0, 32.0], 22.0), ([30.0, 40.0, 24.0], 12.0)],
        60_000,
    )
}

fn output(width: u32, even: bool) -> OutputSize {
    let height = ((width as f32 * ASPECT).round() as u32).max(1);
    let size = OutputSize::of(width, height);
    if even { size.even() } else { size }
}

fn aspect(size: OutputSize) -> f32 {
    size.width() as f32 / size.height().max(1) as f32
}

fn offline(gpu: &Gpu) -> Offline {
    Offline::new(
        gpu.device().clone(),
        gpu.queue().clone(),
        TextureFormat::Rgba8Unorm,
        &crate::support::ledger(),
        512 << 20,
        gpu.pipelines(),
    )
}

fn task(volume: Volume, plan: Plan) -> Task {
    let pyramid = volume.pyramid();
    let scene = Scene::new(Dataset::synthetic("export", pyramid.clone()));
    Task {
        plan,
        scene,
        bricks: Arc::new(VolumeBricks { volume, pyramid }),
        surfaces: std::sync::Arc::new(NoSurfaces),
    }
}

fn export_image(gpu: &Gpu, destination: Destination, transparent: bool) -> [u32; 2] {
    let volume = export_volume();
    let pyramid = volume.pyramid();
    let scene = Scene::new(Dataset::synthetic("export", pyramid.clone()));
    let size = output(WIDTH, false);
    let mut camera = Camera::new(35.0);
    camera.fit(scene.dataset.world_size(), aspect(size));
    let plan = Plan {
        destination,
        size,
        transparent,
        poses: vec![Pose {
            time: 0,
            camera: camera.state(),
        }],
        fps: 0,
        region: Region::none(),
    };
    let mut context = offline(gpu);
    match context.run(task(volume, plan), &AtomicBool::new(false), &mut |_, _| {}) {
        Outcome::Complete { .. } => size.to_array(),
        Outcome::Failed { detail } => panic!("the export failed: {detail}"),
        Outcome::Cancelled => panic!("the export was cancelled"),
    }
}

fn noise_volume() -> Volume {
    let extent = Extent::new(128, 128, 64);
    let spacing = Spacing::new(0.5, 0.5, 1.0);
    let mut values = vec![0u16; extent.voxel_count() as usize];
    for z in 0..extent.z() {
        for y in 0..extent.y() {
            for x in 0..extent.x() {
                let point = [x as f32, y as f32, z as f32];
                let inside = (0..3)
                    .map(|axis| (point[axis] - [64.0, 64.0, 32.0][axis]).powi(2))
                    .sum::<f32>()
                    <= 24.0 * 24.0;
                if !inside {
                    continue;
                }
                let mut hash = x.wrapping_mul(0x8da6_b343)
                    ^ y.wrapping_mul(0xd816_3841)
                    ^ z.wrapping_mul(0xcb1a_b31f);
                hash ^= hash >> 15;
                hash = hash.wrapping_mul(0x9e37_79b9);
                hash ^= hash >> 13;
                values[extent.index(x, y, z) as usize] = (hash % 8192) as u16 + 40_000;
            }
        }
    }
    Volume::new(
        extent,
        spacing,
        vec![grana_volume::Channel::new(
            "signal",
            [0.3, 0.6, 1.0],
            VoxelData::U16(values),
        )],
    )
}

#[test]
fn reproduces_an_export_byte_for_byte() {
    let Some(gpu) = gpu() else {
        return;
    };
    let temp = Temp::new("grana-export-determinism");
    let mut images = Vec::new();
    for run in 0..2 {
        let volume = noise_volume();
        let pyramid = volume.pyramid();
        let scene = Scene::new(Dataset::synthetic("export", pyramid.clone()));
        let size = output(WIDTH, false);
        let mut camera = Camera::new(35.0);
        camera.fit(scene.dataset.world_size(), aspect(size));
        let path = temp.path().join(format!("determinism-{run}.png"));
        let plan = Plan {
            destination: Destination::Image { path: path.clone() },
            size,
            transparent: false,
            poses: vec![Pose {
                time: 0,
                camera: camera.state(),
            }],
            fps: 0,
            region: Region::none(),
        };
        match offline(&gpu).run(task(volume, plan), &AtomicBool::new(false), &mut |_, _| {}) {
            Outcome::Complete { .. } => {}
            Outcome::Failed { detail } => panic!("the export failed: {detail}"),
            Outcome::Cancelled => panic!("the export was cancelled"),
        }
        images.push(std::fs::read(&path).expect("the export wrote its image"));
    }
    assert!(
        !images[0].is_empty(),
        "the export wrote pixels into its image"
    );
    assert_eq!(
        images[0], images[1],
        "two exports of the same scene differ byte for byte"
    );
}

#[test]
fn exports_vector_figures_as_svg_and_pdf() {
    let Some(gpu) = gpu() else {
        return;
    };
    let temp = Temp::new("grana-export-figure");
    let svg = temp.path().join("figure.svg");
    export_image(&gpu, Destination::Figure { path: svg.clone() }, false);
    let markup = std::fs::read_to_string(&svg).expect("the vector figure reads as text");
    assert!(markup.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"));
    assert!(markup.contains("<svg "));
    assert!(markup.contains("<image "));
    assert!(markup.contains("<path d=\"M "));
    assert!(
        !markup.contains("<text"),
        "the figure letters are stored as outlines"
    );
    assert!(markup.contains("fill-opacity=\"0.6\""));
    let pdf = temp.path().join("figure.pdf");
    export_image(&gpu, Destination::Figure { path: pdf.clone() }, false);
    let bytes = std::fs::read(&pdf).expect("the vector figure reads as bytes");
    assert!(bytes.starts_with(b"%PDF-1.7\n"));
    assert!(bytes.ends_with(b"%%EOF\n"));
    assert!(find(&bytes, b"/Subtype /Image").is_some());
    assert!(find(&bytes, b"/MediaBox [0 0 800 560]").is_some());
    let start = find(&bytes, b"startxref\n").expect("the cross reference table is announced") + 10;
    let text = std::str::from_utf8(&bytes[start..])
        .expect("the cross reference offset is written in ascii")
        .lines()
        .next()
        .expect("the cross reference offset stands on its own line")
        .trim()
        .parse::<usize>()
        .expect("the cross reference offset is a number");
    assert_eq!(&bytes[text..text + 4], b"xref");
    let transparent = temp.path().join("figure-transparent.pdf");
    export_image(
        &gpu,
        Destination::Figure {
            path: transparent.clone(),
        },
        true,
    );
    let bytes = std::fs::read(&transparent).expect("the transparent figure reads as bytes");
    assert!(
        find(&bytes, b"/SMask").is_some(),
        "a transparent figure masks the backdrop"
    );
}

fn find(bytes: &[u8], needle: &[u8]) -> Option<usize> {
    bytes
        .windows(needle.len())
        .rposition(|window| window == needle)
}

#[test]
fn cancels_an_export_without_leaving_a_partial_file() {
    let Some(gpu) = gpu() else {
        return;
    };
    let temp = Temp::new("grana-export-cancel");
    let path = temp.path().join("movie.mp4");
    let volume = export_volume();
    let pyramid = volume.pyramid();
    let scene = Scene::new(Dataset::synthetic("export", pyramid.clone()));
    let size = output(WIDTH, true);
    let mut camera = Camera::new(35.0);
    camera.fit(scene.dataset.world_size(), aspect(size));
    let view = camera.state();
    let plan = Plan {
        destination: Destination::Movie { path: path.clone() },
        size,
        transparent: false,
        poses: vec![
            Pose {
                time: 0,
                camera: view,
            },
            Pose {
                time: 0,
                camera: view,
            },
        ],
        fps: 30,
        region: Region::none(),
    };
    let cancel = AtomicBool::new(true);
    let mut context = offline(&gpu);
    match context.run(task(volume, plan), &cancel, &mut |_, _| {}) {
        Outcome::Cancelled => {}
        Outcome::Complete { .. } => panic!("the export was not cancelled"),
        Outcome::Failed { detail } => panic!("the export failed: {detail}"),
    }
    assert!(
        !path.exists(),
        "a cancelled movie leaves no partial file behind"
    );
    let staging = std::fs::read_dir(temp.path())
        .expect("the temporary directory lists")
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".part"))
        .count();
    assert_eq!(
        staging, 0,
        "a cancelled movie leaves no staging file behind"
    );
}

#[test]
fn paints_the_scene_overlay_in_an_export() {
    let Some(gpu) = gpu() else {
        return;
    };
    let volume = export_volume();
    let pyramid = volume.pyramid();
    let mut scene = Scene::new(Dataset::synthetic("export", pyramid.clone()));
    let set = scene.add_object(ObjectKind::Spots, 0);
    let size = output(WIDTH, false);
    let mut camera = Camera::new(35.0);
    camera.fit(scene.dataset.world_size(), aspect(size));
    let half = 0.5 * scene.dataset.world_size();
    let corners = [
        [-half.x, -half.y, 0.0],
        [half.x, -half.y, 0.0],
        [half.x, half.y, 0.0],
        [-half.x, half.y, 0.0],
    ];
    let pixels = Arc::from(vec![255u8; 64 * 64 * 4]);
    let bitmap = grana_raster::Bitmap::new([64, 64], pixels);
    let overlay = grana_raster::Overlay::new(bitmap, corners, [1.0, 0.0, 0.0], 1.0);
    assert!(
        scene.overlays.set(set, overlay),
        "the scene holds the overlay it was given"
    );
    let temp = Temp::new("grana-export-overlay");
    let path = temp.path().join("overlay.png");
    let plan = Plan {
        destination: Destination::Image { path: path.clone() },
        size,
        transparent: false,
        poses: vec![Pose {
            time: 0,
            camera: camera.state(),
        }],
        fps: 0,
        region: Region::none(),
    };
    let task = Task {
        plan,
        scene: scene.snapshot().into_scene(),
        bricks: Arc::new(VolumeBricks { volume, pyramid }),
        surfaces: std::sync::Arc::new(NoSurfaces),
    };
    match offline(&gpu).run(task, &AtomicBool::new(false), &mut |_, _| {}) {
        Outcome::Complete { .. } => {}
        Outcome::Failed { detail } => panic!("the overlay export failed: {detail}"),
        Outcome::Cancelled => panic!("the overlay export was cancelled"),
    }
    let image = grana_raster::read(&path).expect("the overlay export writes an image");
    let total = (image.width() * image.height()) as usize;
    let red = image
        .pixels()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| {
            i32::from(pixel[0]) > 120
                && i32::from(pixel[0]) > i32::from(pixel[1]) + 40
                && i32::from(pixel[0]) > i32::from(pixel[2]) + 40
        })
        .count();
    assert!(
        red > total / 50,
        "the export paints {red} of {total} pixels with the overlay"
    );
}

#[test]
fn exports_a_slice_view() {
    let Some(gpu) = gpu() else {
        return;
    };
    let volume = export_volume();
    let pyramid = volume.pyramid();
    let scene = Scene::new(Dataset::synthetic("export", pyramid.clone()));
    let size = output(WIDTH, false);
    let level = pyramid.level(0);
    let frame = level.slice_frame(2);
    let mut camera = Camera::new(35.0);
    camera.set_slice(Slice::new(2, frame.right(), frame.up(), frame.step()));
    camera.fit_slice(
        Vec3::from(level.slice_center(2, 32)),
        frame.half_width(),
        frame.half_height(),
        aspect(size),
    );
    let temp = Temp::new("grana-export-slice");
    let path = temp.path().join("slice.png");
    let plan = Plan {
        destination: Destination::Image { path: path.clone() },
        size,
        transparent: false,
        poses: vec![Pose {
            time: 0,
            camera: camera.state(),
        }],
        fps: 0,
        region: Region::none(),
    };
    let task = Task {
        plan,
        scene,
        bricks: Arc::new(VolumeBricks { volume, pyramid }),
        surfaces: std::sync::Arc::new(NoSurfaces),
    };
    match offline(&gpu).run(task, &AtomicBool::new(false), &mut |_, _| {}) {
        Outcome::Complete { .. } => {}
        Outcome::Failed { detail } => panic!("the slice export failed: {detail}"),
        Outcome::Cancelled => panic!("the slice export was cancelled"),
    }
    let image = grana_raster::read(&path).expect("the slice export writes an image");
    assert_eq!(image.size(), size.to_array());
    let [width, height] = size.to_array();
    let total = (width * height) as usize;
    let bright = |pixel: &[u8]| pixel[..3].iter().any(|value| *value > 120);
    let painted = image
        .pixels()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| bright(&pixel[..]))
        .count();
    assert!(
        painted > total / 200,
        "the slice export paints {painted} of {total} pixels"
    );
    assert!(
        painted < total / 2,
        "the slice export paints {painted} of {total} pixels"
    );
    let centre = 4 * ((height / 2) * width + width / 2) as usize;
    assert!(
        bright(&image.pixels()[centre..]),
        "the slice export misses the middle of the volume"
    );
    assert!(
        !bright(&image.pixels()[..4]),
        "the slice export fills the corner of the frame"
    );
}

#[test]
fn reserves_only_the_memory_an_export_uses() {
    let Some(gpu) = gpu() else {
        return;
    };
    let volume = export_volume();
    let pyramid = volume.pyramid();
    let scene = Scene::new(Dataset::synthetic("export", pyramid.clone()));
    let size = output(WIDTH, false);
    let mut camera = Camera::new(35.0);
    camera.fit(scene.dataset.world_size(), aspect(size));
    let directory = Temp::new("export-claim");
    let path = directory.path().join("claim.tif");
    let plan = Plan {
        destination: Destination::Image { path },
        size,
        transparent: false,
        poses: vec![Pose {
            time: 0,
            camera: camera.state(),
        }],
        fps: 0,
        region: Region::none(),
    };
    let ledger = Arc::new(grana_gpu::Ledger::new(1 << 30));
    let mut context = Offline::new(
        gpu.device().clone(),
        gpu.queue().clone(),
        TextureFormat::Rgba8Unorm,
        &ledger,
        512 << 20,
        gpu.pipelines(),
    );
    match context.run(task(volume, plan), &AtomicBool::new(false), &mut |_, _| {}) {
        Outcome::Complete { .. } => {}
        Outcome::Failed { detail } => {
            panic!("the export claims more memory than the residency it fills: {detail}")
        }
        Outcome::Cancelled => panic!("the export was cancelled"),
    }
    assert_eq!(
        ledger.claimed(grana_gpu::Consumer::Export),
        0,
        "an export releases the textures it claimed"
    );
}

#[test]
fn refuses_an_export_whose_textures_exceed_the_device_allowance() {
    let Some(gpu) = gpu() else {
        return;
    };
    let volume = export_volume();
    let pyramid = volume.pyramid();
    let scene = Scene::new(Dataset::synthetic("export", pyramid.clone()));
    let size = OutputSize::of(2048, 2048);
    let mut camera = Camera::new(35.0);
    camera.fit(scene.dataset.world_size(), aspect(size));
    let directory = Temp::new("export-refused");
    let path = directory.path().join("refused.png");
    let plan = Plan {
        destination: Destination::Image { path },
        size,
        transparent: false,
        poses: vec![Pose {
            time: 0,
            camera: camera.state(),
        }],
        fps: 0,
        region: Region::none(),
    };
    let ledger = Arc::new(grana_gpu::Ledger::new(128 << 20));
    let mut context = Offline::new(
        gpu.device().clone(),
        gpu.queue().clone(),
        TextureFormat::Rgba8Unorm,
        &ledger,
        64 << 20,
        gpu.pipelines(),
    );
    match context.run(task(volume, plan), &AtomicBool::new(false), &mut |_, _| {}) {
        Outcome::Failed { detail } => {
            assert!(
                detail.contains("2048 × 2048")
                    && detail.contains("export textures")
                    && detail.contains("MiB"),
                "the refusal names the export size and the bytes it needs: {detail}"
            );
        }
        Outcome::Complete { .. } => panic!("an export larger than the device allowance completed"),
        Outcome::Cancelled => panic!("the export was cancelled"),
    }
    assert_eq!(
        ledger.claimed(grana_gpu::Consumer::Export),
        0,
        "a refused export releases the textures it claimed"
    );
}

#[test]
fn claims_the_bricks_an_empty_volume_holds_rather_than_the_bricks_the_view_covers() {
    let Some(gpu) = gpu() else {
        return;
    };
    let level = Level::new(Extent::new(1024, 1024, 64), Spacing::new(1.0, 1.0, 1.0));
    let pyramid = Pyramid::new(
        vec![level],
        1,
        vec![ChannelInfo::new(
            "signal",
            [1.0, 1.0, 1.0],
            Statistics::declared(Intensity::new(0.0, 1.0), VoxelSemantics::Scalar),
            VoxelFormat::U16,
        )],
        1,
        1.0,
        Calibration::Recorded,
    );
    let scene = Scene::new(Dataset::synthetic("empty", pyramid.clone()));
    let size = OutputSize::of(320, 224);
    let mut camera = Camera::new(35.0);
    camera.fit(scene.dataset.world_size(), aspect(size));
    let held = grana_render::residency(&pyramid, &camera, size.to_array(), Region::none());
    assert!(
        held.detail.bricks > 1000,
        "the fitted view covers {} of the 2048 bricks of the level",
        held.detail.bricks
    );
    let probed = grana_render::visible(&pyramid, &camera, size.to_array(), Region::none());
    assert_eq!(
        probed.bricks.len(),
        held.detail.bricks,
        "the bricks an export probes are the bricks its claim counts"
    );
    let temp = Temp::new("grana-export-empty");
    let path = temp.path().join("empty.png");
    let plan = Plan {
        destination: Destination::Image { path: path.clone() },
        size,
        transparent: false,
        poses: vec![Pose {
            time: 0,
            camera: camera.state(),
        }],
        fps: 0,
        region: Region::none(),
    };
    let ledger = Arc::new(grana_gpu::Ledger::new(200 << 20));
    let mut context = Offline::new(
        gpu.device().clone(),
        gpu.queue().clone(),
        TextureFormat::Rgba8Unorm,
        &ledger,
        100 << 20,
        gpu.pipelines(),
    );
    let bricks = Arc::new(EmptyBricks {
        channels: 1,
        reads: AtomicUsize::new(0),
    });
    let task = Task {
        plan,
        scene,
        bricks: Arc::clone(&bricks) as Arc<dyn Bricks>,
        surfaces: std::sync::Arc::new(NoSurfaces),
    };
    match context.run(task, &AtomicBool::new(false), &mut |_, _| {}) {
        Outcome::Complete { .. } => {}
        Outcome::Failed { detail } => {
            panic!("an empty volume needs no brick residency to export: {detail}")
        }
        Outcome::Cancelled => panic!("the export was cancelled"),
    }
    assert!(path.exists(), "the empty export writes its frame");
    assert_eq!(
        bricks.reads.load(Ordering::Relaxed),
        0,
        "the export decodes the bricks the storage reports as empty"
    );
}

struct Stage<'a> {
    gpu: &'a Gpu,
    scene: &'a Scene,
    bricks: Arc<dyn Bricks>,
    size: OutputSize,
    camera: grana_display::CameraState,
}

fn sequence(
    stage: &Stage<'_>,
    surfaces: Arc<dyn grana_offline::Surfaces>,
    directory: std::path::PathBuf,
    stem: &str,
) -> Vec<grana_raster::Raster> {
    let plan = Plan {
        destination: Destination::Sequence {
            directory: directory.clone(),
            stem: stem.to_string(),
        },
        size: stage.size,
        transparent: false,
        poses: (0..2)
            .map(|time| Pose {
                time,
                camera: stage.camera,
            })
            .collect(),
        fps: 0,
        region: Region::none(),
    };
    let task = Task {
        plan,
        scene: stage.scene.snapshot().into_scene(),
        bricks: Arc::clone(&stage.bricks),
        surfaces,
    };
    match offline(stage.gpu).run(task, &AtomicBool::new(false), &mut |_, _| {}) {
        Outcome::Complete { .. } => {}
        Outcome::Failed { detail } => panic!("the export failed: {detail}"),
        Outcome::Cancelled => panic!("the export was cancelled"),
    }
    (0..2)
        .map(|time| {
            let path = directory.join(frame_name(stem, time));
            grana_raster::read(&path).expect("the export wrote its frame")
        })
        .collect()
}

fn frame_name(stem: &str, time: u32) -> String {
    format!("{stem}-{time:04}-t{time:04}.png")
}

fn painted(surface: &grana_raster::Raster, empty: &grana_raster::Raster) -> Vec<[u32; 2]> {
    let mut pixels = Vec::new();
    for y in 0..surface.height() {
        for x in 0..surface.width() {
            if surface.pixel(x, y) != empty.pixel(x, y) {
                pixels.push([x, y]);
            }
        }
    }
    pixels
}

#[test]
fn paints_each_frame_surface_where_that_frame_labels_lie() {
    let Some(gpu) = gpu() else {
        return;
    };
    let temp = Temp::new("grana-export-surface-frames");
    let root = temp.path().join("labels");
    crate::support::labelled_frames(&root);
    let mut session = grana_session::Session::new();
    crate::support::open_path(&mut session, root);
    crate::support::wait_for_scene(&mut session, 2);
    let scene = session.scene().expect("the dataset opens");
    let cache = session
        .surface_cache()
        .expect("the indexed channel traces a surface");
    let image = session.image().expect("the dataset decodes");
    let bricks = Arc::new(grana_app::ImageBricks::new(Arc::new(
        grana_pipeline::Channels::render(image, scene),
    ))) as Arc<dyn Bricks>;
    let size = OutputSize::of(320, 160);
    let mut camera = Camera::new(35.0);
    camera.fit(scene.dataset.world_size(), aspect(size));
    let mut state = camera.state();
    state.yaw = 0.0;
    state.pitch = 0.0;
    state.aperture = 0.0;
    state.projection = grana_display::CameraProjection::Orthographic;
    camera.restore(state);
    let level = scene.dataset.pyramid().level(0);
    let boxed = |first: u32| [[first, 2, 1], [first + 4, 6, 3]];
    let rect = |corner: [[u32; 3]; 2]| {
        let spread = [0, 1, 2].map(|axis| {
            [
                corner[0][axis].saturating_sub(1) as f32,
                (corner[1][axis] + 1) as f32,
            ]
        });
        let mut points = Vec::new();
        for mask in 0..8 {
            let index = [0, 1, 2].map(|axis| {
                if mask & (1 << axis) == 0 {
                    spread[axis][0]
                } else {
                    spread[axis][1]
                }
            });
            points.push(project(&camera, level.corner(index), size));
        }
        [
            points
                .iter()
                .map(|point| point[0])
                .min()
                .unwrap_or(0)
                .saturating_sub(3),
            points
                .iter()
                .map(|point| point[1])
                .min()
                .unwrap_or(0)
                .saturating_sub(3),
            points
                .iter()
                .map(|point| point[0])
                .max()
                .unwrap_or(0)
                .saturating_add(3),
            points
                .iter()
                .map(|point| point[1])
                .max()
                .unwrap_or(0)
                .saturating_add(3),
        ]
    };
    let rects = [rect(boxed(2)), rect(boxed(10))];
    assert!(
        rects[0][2] < rects[1][0] || rects[1][2] < rects[0][0],
        "the two frames place their labels far apart: {rects:?}"
    );
    let stage = Stage {
        gpu: &gpu,
        scene,
        bricks,
        size,
        camera: camera.state(),
    };
    let traced_source = Arc::new(RecordingSurfaces {
        inner: Arc::new(grana_app::Traced::new(Arc::clone(&cache))),
        prefetched: Mutex::new(Vec::new()),
    });
    let traced = sequence(
        &stage,
        traced_source.clone(),
        temp.path().join("traced"),
        "labels",
    );
    assert!(
        traced_source
            .prefetched
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(&1),
        "the export traces the next frame while the current frame renders"
    );
    let mut invisible_scene = scene.snapshot().into_scene();
    invisible_scene.channels[0].opacity = 0.0;
    let empty_stage = Stage {
        gpu: &gpu,
        scene: &invisible_scene,
        bricks: Arc::clone(&stage.bricks),
        size,
        camera: camera.state(),
    };
    let empty = sequence(
        &empty_stage,
        Arc::new(grana_app::Traced::new(Arc::clone(&cache))),
        temp.path().join("empty"),
        "labels",
    );
    for (time, rect) in rects.iter().enumerate() {
        let pixels = painted(&traced[time], &empty[time]);
        assert!(
            pixels.len() > 32,
            "frame {time} paints the labels of its indexed channel: {} pixels",
            pixels.len()
        );
        let out = pixels
            .iter()
            .filter(|point| {
                point[0] < rect[0] || point[1] < rect[1] || point[0] > rect[2] || point[1] > rect[3]
            })
            .count();
        assert_eq!(
            out,
            0,
            "frame {time} paints {} of its {} label pixels away from the labels it holds: {rect:?}",
            out,
            pixels.len()
        );
    }
}

#[test]
fn reopens_a_traced_surface_from_disk_and_invalidates_rewritten_data() {
    let temp = Temp::new("grana-surface-disk-cache");
    let root = temp.path().join("labels.ome.zarr");
    crate::support::sparse_labelled_frames_at(&root, 2, 10);
    let server = crate::support::Server::serve(&root);
    let source = grana_image::Source::remote(server.url().to_string());
    let surface_cache = temp.path().join("surface-cache");
    let open = || {
        let image = Arc::new(
            grana_image::Image::open_with_cache(&source, None).expect("the remote labels open"),
        );
        let mut scene = Scene::new(Dataset::synthetic("labels", image.pyramid().clone()));
        scene
            .add_derived(grana_scene::DerivedSpec::ratio(
                1,
                0,
                "signal ratio",
                [0.4, 0.5, 0.9],
                Intensity::new(0.0, 16.0),
            ))
            .expect("the signal ratio derives from the fixture channels");
        let channels = Arc::new(grana_pipeline::Channels::render(image, &scene));
        (scene, channels)
    };
    let cancel = AtomicBool::new(false);
    let mut progress = |_, _| {};
    let (scene, channels) = open();
    let first_cache = grana_pipeline::surface::Cache::with_disk_cache(
        channels,
        &scene,
        Some(surface_cache.clone()),
    );
    let first = match first_cache.get(0, 0, &cancel, &mut progress) {
        Ok(grana_pipeline::surface::Outcome::Traced(surface)) => surface,
        _ => panic!("the first open traces the label surface"),
    };
    let first_stats = first_cache.statistics();
    assert_eq!(first_stats.traced(), 1);
    assert_eq!(first_stats.disk_hits(), 0);
    let set = first.surface_set();
    assert_eq!(
        set.ids()
            .as_slice()
            .iter()
            .map(|id| id.raw())
            .collect::<Vec<_>>(),
        vec![1],
        "the traced label becomes its stable object id"
    );
    assert_eq!(set.object_count(), 1);
    let statistics = set
        .object(0)
        .expect("the traced label carries measurements");
    assert_eq!(statistics.voxel_count(), 32);
    assert_eq!(statistics.centroid(), [-4.0, 0.0, 14.0]);
    assert_eq!(statistics.bounds().min(), [-6.0, -2.0, 13.0]);
    assert_eq!(statistics.bounds().max(), [-2.0, 2.0, 15.0]);
    assert!(
        statistics.volume() > 0.0 && statistics.enclosed() > 0.0 && statistics.area() > 0.0,
        "the traced label carries positive volume and area"
    );
    assert!(
        statistics.shape().is_some(),
        "a traced label carries the shape its measurements read"
    );
    let intensities = set.intensities();
    assert_eq!(intensities.channels(), 3);
    let labels = intensities
        .object(0, 0)
        .expect("the label channel carries intensity statistics");
    assert_eq!(labels.mean(), 1.0);
    assert_eq!(labels.minimum(), 1.0);
    assert_eq!(labels.maximum(), 1.0);
    assert_eq!(labels.sum(), 32.0);
    let signal = intensities
        .object(0, 1)
        .expect("the signal channel carries intensity statistics");
    assert_eq!(signal.mean(), 3.5);
    assert_eq!(signal.minimum(), 2.0);
    assert_eq!(signal.maximum(), 5.0);
    assert_eq!(signal.sum(), 112.0);
    assert!(
        (signal.deviation() - 1.25f32.sqrt()).abs() < 1.0e-5,
        "the signal deviation is measured over the label voxels"
    );
    let ratio = intensities
        .object(0, 2)
        .expect("the derived ratio channel carries intensity statistics");
    assert_eq!(ratio.mean(), signal.mean());
    assert_eq!(ratio.minimum(), signal.minimum());
    assert_eq!(ratio.maximum(), signal.maximum());
    assert_eq!(ratio.sum(), signal.sum());
    let first_mesh = first
        .surface_set()
        .geometry()
        .expect("the traced mesh loads");
    let mut colored = scene;
    let object = colored
        .traced_object(0)
        .expect("the indexed channel owns a traced object set");
    colored.install(
        object,
        0,
        grana_scene::ObjectFrame::Surfaces(first.surface_set().clone()),
    );
    assert_eq!(
        colored
            .objects
            .get(object)
            .expect("the traced object set exists")
            .measured_channels(),
        3,
        "the lazily traced frame measures the derived channel layout"
    );
    assert_eq!(
        colored
            .object_colors(
                colored
                    .objects
                    .get(object)
                    .expect("the traced object set exists")
            )
            .expect("the traced objects use their label palette"),
        vec![[0.2, 0.6, 0.2]],
        "the traced label keeps its exact palette color"
    );
    colored
        .remove_derived(2)
        .expect("a regenerable traced surface does not pin its derived measurement channel");
    drop(first_cache);
    drop(colored);

    let (scene, channels) = open();
    let second_cache = grana_pipeline::surface::Cache::with_disk_cache(
        channels,
        &scene,
        Some(surface_cache.clone()),
    );
    let second = match second_cache.get(0, 0, &cancel, &mut progress) {
        Ok(grana_pipeline::surface::Outcome::Traced(surface)) => surface,
        _ => panic!("the second open reads the label surface from disk"),
    };
    let second_stats = second_cache.statistics();
    assert_eq!(second_stats.traced(), 0);
    assert_eq!(second_stats.disk_hits(), 1);
    assert_eq!(
        second
            .surface_set()
            .geometry()
            .expect("the cached mesh loads")
            .as_ref(),
        first_mesh.as_ref()
    );
    assert_eq!(second.surface_set().ids(), first.surface_set().ids());
    assert_eq!(second.objects(), first.objects());
    assert_eq!(
        second.surface_set().intensities(),
        first.surface_set().intensities(),
        "the cached surface restores every channel intensity"
    );
    drop(second_cache);
    drop(scene);

    remove_entries(&surface_cache, "surface");
    let (scene, channels) = open();
    let sparse_cache = grana_pipeline::surface::Cache::with_disk_cache(
        channels,
        &scene,
        Some(surface_cache.clone()),
    );
    let sparse = match sparse_cache.get(0, 0, &cancel, &mut progress) {
        Ok(grana_pipeline::surface::Outcome::Traced(surface)) => surface,
        _ => panic!("the occupancy summary lets a missing mesh trace again"),
    };
    let sparse_stats = sparse_cache.statistics();
    assert_eq!(sparse_stats.disk_hits(), 0);
    assert_eq!(sparse_stats.traced(), 1);
    assert_eq!(sparse_stats.occupancy_hits(), 1);
    assert_eq!(
        sparse_stats.skipped_planes(),
        38,
        "the two whole-background planes are not decoded"
    );
    assert_eq!(
        sparse
            .surface_set()
            .geometry()
            .expect("the sparse mesh loads")
            .as_ref(),
        first_mesh.as_ref(),
        "skipping empty planes keeps the traced mesh byte-identical"
    );
    assert_eq!(sparse.objects(), first.objects());
    assert_eq!(
        sparse.surface_set().intensities(),
        first.surface_set().intensities(),
        "skipping empty planes keeps every channel intensity identical"
    );
    drop(sparse_cache);
    drop(scene);

    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::remove_dir_all(&root).expect("the first label fixture leaves the rewrite path");
    crate::support::sparse_labelled_frames_at(&root, 3, 11);
    let (scene, channels) = open();
    let rewritten_cache = grana_pipeline::surface::Cache::with_disk_cache(
        channels,
        &scene,
        Some(surface_cache.clone()),
    );
    let rewritten = match rewritten_cache.get(0, 0, &cancel, &mut progress) {
        Ok(grana_pipeline::surface::Outcome::Traced(surface)) => surface,
        _ => panic!("the rewritten labels trace a new surface"),
    };
    let rewritten_stats = rewritten_cache.statistics();
    assert_eq!(rewritten_stats.disk_hits(), 0);
    assert_eq!(rewritten_stats.traced(), 1);
    assert_ne!(
        rewritten
            .surface_set()
            .geometry()
            .expect("the rewritten mesh loads")
            .as_ref(),
        first_mesh.as_ref()
    );
    let rewritten_signal = rewritten
        .surface_set()
        .intensities()
        .object(0, 1)
        .expect("the rewritten signal is measured");
    assert_eq!(rewritten_signal.mean(), 4.5);
    assert_eq!(rewritten_signal.sum(), 144.0);
    drop(rewritten_cache);
    drop(scene);

    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::remove_dir_all(&root).expect("the rewritten fixture leaves the signal rewrite path");
    crate::support::sparse_labelled_frames_with_offset(&root, 3, 11, 8);
    let (scene, channels) = open();
    let signal_cache =
        grana_pipeline::surface::Cache::with_disk_cache(channels, &scene, Some(surface_cache));
    let signal = match signal_cache.get(0, 0, &cancel, &mut progress) {
        Ok(grana_pipeline::surface::Outcome::Traced(surface)) => surface,
        _ => panic!("a signal rewrite retraces the same label geometry"),
    };
    let signal_stats = signal_cache.statistics();
    assert_eq!(
        signal_stats.disk_hits(),
        0,
        "a measurement channel rewrite rejects the cached surface"
    );
    assert_eq!(signal_stats.traced(), 1);
    assert_eq!(
        signal
            .surface_set()
            .geometry()
            .expect("the signal mesh loads")
            .as_ref(),
        rewritten
            .surface_set()
            .geometry()
            .expect("the rewritten mesh loads")
            .as_ref(),
        "the unchanged labels keep the same mesh"
    );
    let shifted = signal
        .surface_set()
        .intensities()
        .object(0, 1)
        .expect("the shifted signal is measured");
    assert_eq!(shifted.mean(), 12.5);
    assert_eq!(shifted.sum(), 400.0);
}

fn remove_entries(root: &std::path::Path, extension: &str) {
    for entry in std::fs::read_dir(root).expect("the cache namespace exists") {
        let path = entry.expect("a cache entry is listed").path();
        if path.is_dir() {
            remove_entries(&path, extension);
        } else if path.extension().and_then(|held| held.to_str()) == Some(extension) {
            std::fs::remove_file(path).expect("a surface entry is removed");
        }
    }
}

fn project(camera: &Camera, point: [f32; 3], size: OutputSize) -> [u32; 2] {
    let aspect = aspect(size);
    let clip =
        camera.view_projection(aspect, 1.0) * glam::Vec4::new(point[0], point[1], point[2], 1.0);
    let x = (clip.x / clip.w * 0.5 + 0.5) * size.width() as f32;
    let y = (0.5 - clip.y / clip.w * 0.5) * size.height() as f32;
    [x.floor().max(0.0) as u32, y.floor().max(0.0) as u32]
}
