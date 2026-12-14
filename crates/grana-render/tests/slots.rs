use std::path::PathBuf;
use std::time::{Duration, Instant};

use glam::Vec2;
use grana_display::Camera;
use grana_engine::{Cache, Lens};
use grana_gpu::Headless;
use grana_image::{Image, Source};
use grana_render::{Delivery, Frame, FrameInfo, FrameParts, Renderer, SlotId};
use grana_scene::{Dataset, Scene};
use grana_volume::{PackedBrick, RequestSet};
use grana_warp::Warps;
use wgpu::{
    Device, Extent3d, Queue, Texture, TextureDescriptor, TextureDimension, TextureFormat,
    TextureUsages,
};

const SIZE: [u32; 2] = [256, 256];
const TIMEOUT: Duration = Duration::from_secs(120);

struct Stage {
    image: Image,
    scene: Scene,
}

fn arena() -> Option<Stage> {
    static LEDGER: std::sync::Once = std::sync::Once::new();
    LEDGER.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("assets/data/nikon_brightfield.nd2");
    let image = Image::open(&Source::file(path)).ok()?;
    let pyramid = image.pyramid().clone();
    let scene = Scene::new(Dataset::nd2(image.name().to_string(), pyramid));
    Some(Stage { image, scene })
}

fn renderer(headless: &Headless) -> Renderer {
    Renderer::new(
        &headless.device,
        &headless.queue,
        headless.format(),
        headless.ledger(),
        headless.pipelines(),
    )
    .expect("the shared headless allowance grants the renderer a budget")
}

fn draw_texture(device: &Device) -> (Texture, wgpu::TextureView) {
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("grana.slots.test.target"),
        size: Extent3d {
            width: SIZE[0],
            height: SIZE[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

struct Bench<'a> {
    renderer: &'a mut Renderer,
    device: &'a Device,
    queue: &'a Queue,
    stage: &'a Stage,
    cache: &'a mut Cache,
    target: &'a wgpu::TextureView,
}

impl Bench<'_> {
    fn pump(&mut self, packed: &mut Vec<(grana_volume::BrickRequest, PackedBrick)>) {
        let Some(requests) = self
            .renderer
            .poll_requests(&RequestSet::new(), &RequestSet::new())
        else {
            return;
        };
        packed.clear();
        for request in requests.volume.iter().chain(&requests.prefetch) {
            let data = self
                .stage
                .image
                .read_brick(
                    request.time,
                    request.level,
                    request.coord,
                    &Warps::default(),
                )
                .expect("a demanded brick reads from the fixture dataset");
            let brick = PackedBrick::of(&data, self.stage.image.pyramid(), request.channels);
            packed.push((*request, brick));
        }
        let held = packed
            .iter()
            .map(|(request, brick)| (*request, brick))
            .collect::<Vec<_>>();
        self.renderer.upload(&held);
    }

    fn draw_once(&mut self, slot: SlotId, camera: &Camera, time: u32) -> FrameInfo {
        self.draw_with(
            slot,
            camera,
            time,
            Delivery::assured(std::num::NonZeroU32::new(1).expect("one sample is positive")),
        )
    }

    fn draw_with(
        &mut self,
        slot: SlotId,
        camera: &Camera,
        time: u32,
        delivery: Delivery,
    ) -> FrameInfo {
        let targets = grana_engine::plan_with(
            &self.stage.scene,
            Some(Lens {
                camera,
                height: SIZE[1],
            }),
            self.cache,
        )
        .expect("the fixture scene plans");
        let budget = self.renderer.splat_budget();
        let rendered = grana_engine::frame(&self.stage.scene, &targets, self.cache, budget)
            .expect("the fixture scene frames");
        let overlays = grana_engine::overlays(&self.stage.scene);
        let frame = rendered.frame(&overlays);
        self.renderer
            .draw(
                self.device,
                self.queue,
                Frame::new(FrameParts {
                    slot,
                    target: self.target,
                    size: SIZE,
                    camera,
                    viewport: [0, 0, SIZE[0], SIZE[1]],
                    time,
                    region: self.stage.scene.region,
                    clip: self.stage.scene.clip,
                    exposure: self.stage.scene.exposure,
                    scene: &frame,
                    delivery,
                }),
            )
            .expect("the fixture frame draws")
    }

    fn settle(&mut self, slot: SlotId, camera: &Camera, time: u32) -> FrameInfo {
        let mut packed = Vec::new();
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let info = self.draw_once(slot, camera, time);
            if info.drawn {
                return info;
            }
            self.pump(&mut packed);
            assert!(Instant::now() < deadline, "the slot frame never draws");
        }
    }

    fn converge(&mut self, slot: SlotId, camera: &Camera, time: u32) -> FrameInfo {
        self.converge_with(slot, camera, time, Delivery::IMMEDIATE)
    }

    fn converge_with(
        &mut self,
        slot: SlotId,
        camera: &Camera,
        time: u32,
        delivery: Delivery,
    ) -> FrameInfo {
        let mut packed = Vec::new();
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let info = self.draw_with(slot, camera, time, delivery);
            if info.terminal() {
                return info;
            }
            self.pump(&mut packed);
            assert!(
                Instant::now() < deadline,
                "the judged frame never converges: {info:?}"
            );
        }
    }
}

fn picture(
    renderer: &mut Renderer,
    device: &Device,
    queue: &Queue,
    slot: SlotId,
    scene: &Scene,
) -> Vec<u8> {
    renderer
        .picture(device, queue, slot, scene.exposure, false, |pixels| {
            let mut bytes = Vec::new();
            for line in 0..pixels.size()[1] {
                bytes.extend_from_slice(pixels.row(line));
            }
            bytes
        })
        .expect("a drawn slot presents its picture")
}

#[test]
fn two_slots_coexist_and_present_independently() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    let Some(stage) = arena() else {
        return;
    };
    let device = &headless.device;
    let queue = &headless.queue;
    let pyramid = stage.image.pyramid().clone();
    let budget = headless.ledger().total();
    let world = stage.scene.dataset.world_size();
    let mut camera_a = Camera::new(35.0);
    camera_a.fit(world, 1.0);
    let mut camera_b = camera_a.clone();
    camera_b.orbit(Vec2::new(0.9, 0.35));
    let (_texture, view) = draw_texture(device);

    let solo = {
        let mut renderer = renderer(&headless);
        renderer
            .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
            .expect("the solo renderer holds the fixture dataset");
        let mut cache = Cache::new();
        {
            let mut bench = Bench {
                renderer: &mut renderer,
                device,
                queue,
                stage: &stage,
                cache: &mut cache,
                target: &view,
            };
            bench.settle(SlotId::PRIMARY, &camera_a, stage.scene.time());
        }
        picture(&mut renderer, device, queue, SlotId::PRIMARY, &stage.scene)
    };

    let second = SlotId::new(1);
    let mut renderer = renderer(&headless);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the two-slot renderer holds the fixture dataset");
    let mut cache = Cache::new();
    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(SlotId::PRIMARY, &camera_a, stage.scene.time());
    }
    let primary = picture(&mut renderer, device, queue, SlotId::PRIMARY, &stage.scene);
    assert_eq!(primary, solo, "the primary slot matches its solo render");

    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(second, &camera_b, stage.scene.time());
    }
    let other = picture(&mut renderer, device, queue, second, &stage.scene);
    assert_ne!(other, primary, "the second slot renders its own camera");

    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(SlotId::PRIMARY, &camera_a, stage.scene.time());
    }
    assert_eq!(
        picture(&mut renderer, device, queue, SlotId::PRIMARY, &stage.scene),
        primary,
        "drawing the second slot leaves the primary target intact"
    );
    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(second, &camera_b, stage.scene.time());
    }
    assert_eq!(
        picture(&mut renderer, device, queue, second, &stage.scene),
        other,
        "redrawing the second slot reproduces its picture"
    );

    assert!(
        renderer.request_pick(device, queue, second, [SIZE[0] / 2, SIZE[1] / 2]),
        "the second slot accepts a pick at its centre"
    );
    assert!(
        renderer.pick_pending(second),
        "the second slot pick is pending"
    );
    assert!(
        !renderer.pick_pending(SlotId::PRIMARY),
        "the primary slot holds no pick"
    );
    assert_eq!(
        renderer
            .poll_pick(device, SlotId::PRIMARY)
            .expect("the primary poll"),
        None,
        "the primary slot polls no pick"
    );
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if renderer
            .poll_pick(device, second)
            .expect("the second slot poll")
            .is_some()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the second slot pick never resolves"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !renderer.pick_pending(second),
        "the resolved pick clears the slot pending flag"
    );
}

#[test]
fn dropped_slot_releases_and_primary_survives() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    let Some(stage) = arena() else {
        return;
    };
    let device = &headless.device;
    let queue = &headless.queue;
    let pyramid = stage.image.pyramid().clone();
    let budget = headless.ledger().total();
    let world = stage.scene.dataset.world_size();
    let mut camera_a = Camera::new(35.0);
    camera_a.fit(world, 1.0);
    let mut camera_b = camera_a.clone();
    camera_b.orbit(Vec2::new(0.9, 0.35));
    let (_texture, view) = draw_texture(device);
    let second = SlotId::new(1);

    let mut renderer = renderer(&headless);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the renderer holds the fixture dataset");
    let mut cache = Cache::new();
    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(SlotId::PRIMARY, &camera_a, stage.scene.time());
        bench.settle(second, &camera_b, stage.scene.time());
    }
    let primary = picture(&mut renderer, device, queue, SlotId::PRIMARY, &stage.scene);
    assert!(
        renderer.stamp(second) != 0,
        "the drawn second slot carries a stream stamp"
    );
    assert!(
        renderer.request_pick(device, queue, second, [SIZE[0] / 2, SIZE[1] / 2]),
        "the second slot accepts a pick before it drops"
    );

    renderer.drop_slot(second);
    assert!(
        !renderer.pick_pending(second),
        "dropping the slot abandons its pending pick"
    );
    assert_eq!(
        renderer.stamp(second),
        0,
        "dropping the slot clears its stamp"
    );

    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(SlotId::PRIMARY, &camera_a, stage.scene.time());
    }
    assert_eq!(
        picture(&mut renderer, device, queue, SlotId::PRIMARY, &stage.scene),
        primary,
        "dropping the second slot leaves the primary picture untouched"
    );

    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        let info = bench.settle(second, &camera_b, stage.scene.time());
        assert!(
            info.drawn,
            "a dropped slot redraws when it is declared again"
        );
    }
}

#[test]
fn unknown_slot_has_no_present_or_pick_state() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    let Some(stage) = arena() else {
        return;
    };
    let device = &headless.device;
    let queue = &headless.queue;
    let pyramid = stage.image.pyramid().clone();
    let budget = headless.ledger().total();
    let mut renderer = renderer(&headless);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the renderer holds the fixture dataset");
    let unknown = SlotId::new(7);
    assert!(!renderer.pick_pending(unknown));
    assert_eq!(
        renderer
            .poll_pick(device, unknown)
            .expect("an unknown slot polls"),
        None
    );
    assert!(
        !renderer.request_pick(device, queue, unknown, [0, 0]),
        "an undrawn slot refuses the pick"
    );
    let (_texture, view) = draw_texture(device);
    assert!(
        !renderer
            .present_only(device, queue, unknown, &view, 1.0, false)
            .expect("an undrawn slot present resolves"),
        "an undrawn slot presents nothing"
    );
}

#[test]
fn declared_slots_are_charged_in_fit() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    let Some(stage) = arena() else {
        return;
    };
    let device = &headless.device;
    let queue = &headless.queue;
    let pyramid = stage.image.pyramid().clone();
    let budget = headless.ledger().total();
    let world = stage.scene.dataset.world_size();
    let mut camera = Camera::new(35.0);
    camera.fit(world, 1.0);
    let (_texture, view) = draw_texture(device);

    let undeclared = {
        let mut renderer = renderer(&headless);
        renderer
            .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
            .expect("the renderer holds the fixture dataset");
        let mut cache = Cache::new();
        {
            let mut bench = Bench {
                renderer: &mut renderer,
                device,
                queue,
                stage: &stage,
                cache: &mut cache,
                target: &view,
            };
            bench.settle(SlotId::PRIMARY, &camera, stage.scene.time());
        }
        renderer.frames()
    };

    let second = SlotId::new(1);
    let mut renderer = renderer(&headless);
    renderer.declare_slot(second);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the renderer holds the fixture dataset");
    let mut cache = Cache::new();
    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(SlotId::PRIMARY, &camera, stage.scene.time());
    }
    assert!(
        renderer.frames() > undeclared,
        "a declared second slot charges a second frame target in fit: {} <= {}",
        renderer.frames(),
        undeclared
    );
}

#[test]
fn residency_unions_slot_plans() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    let Some(stage) = arena() else {
        return;
    };
    let device = &headless.device;
    let queue = &headless.queue;
    let pyramid = stage.image.pyramid().clone();
    let budget = headless.ledger().total();
    let world = stage.scene.dataset.world_size();
    let mut zoomed = Camera::new(35.0);
    zoomed.fit(world, 1.0);
    zoomed.zoom(2.0);
    let mut wide = Camera::new(35.0);
    wide.fit(world, 1.0);
    wide.orbit(Vec2::new(0.9, 0.35));
    let (_texture, view) = draw_texture(device);
    let second = SlotId::new(1);

    let mut renderer = renderer(&headless);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the renderer holds the fixture dataset");
    let mut cache = Cache::new();
    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(SlotId::PRIMARY, &zoomed, stage.scene.time());
    }
    let solo = renderer
        .poll_requests(&RequestSet::new(), &RequestSet::new())
        .expect("the settled primary slot reports its wanted bricks")
        .wanted
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(second, &wide, stage.scene.time());
    }
    let union = renderer
        .poll_requests(&RequestSet::new(), &RequestSet::new())
        .expect("the settled slots report their wanted bricks")
        .wanted
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    assert!(
        union.iter().any(|request| solo.contains(request)),
        "the union retains the zoomed slot's bricks"
    );
    assert!(
        union.iter().any(|request| !solo.contains(request)),
        "the union adds the wide slot's own bricks beyond the zoomed set"
    );
}

#[test]
fn slots_stream_independent_times() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    static LEDGER: std::sync::Once = std::sync::Once::new();
    LEDGER.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("assets/data/zebrafish_neuromast.ome.tif");
    let Ok(image) = Image::open(&Source::file(path)) else {
        return;
    };
    let pyramid = image.pyramid().clone();
    if pyramid.frame_count() < 2 {
        return;
    }
    let scene = Scene::new(Dataset::tiff(image.name().to_string(), pyramid.clone()));
    let stage = Stage { image, scene };
    let device = &headless.device;
    let queue = &headless.queue;
    let budget = headless.ledger().total();
    let world = stage.scene.dataset.world_size();
    let mut camera = Camera::new(35.0);
    camera.fit(world, 1.0);
    let (_texture, view) = draw_texture(device);
    let second = SlotId::new(1);

    let mut renderer = renderer(&headless);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the renderer holds the fixture dataset");
    let mut cache = Cache::new();
    let first_info = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(SlotId::PRIMARY, &camera, 0)
    };
    assert!(first_info.drawn, "the first time draws");
    let latest = pyramid.frame_count() - 1;
    let second_info = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(second, &camera, latest)
    };
    assert!(second_info.drawn, "the second time draws");
    let union = renderer
        .poll_requests(&RequestSet::new(), &RequestSet::new())
        .map(|requests| {
            requests
                .wanted
                .iter()
                .map(|request| request.time)
                .collect::<std::collections::BTreeSet<_>>()
        })
        .unwrap_or_default();
    assert!(
        union.contains(&0) && union.contains(&latest),
        "both slots keep their own times wanted: {union:?}"
    );
    let mut frame_times = std::collections::BTreeSet::new();
    let mut packed = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.pump(&mut packed);
        for (request, _) in &packed {
            frame_times.insert(request.time);
        }
        if (frame_times.contains(&0) && frame_times.contains(&latest)) || Instant::now() >= deadline
        {
            break;
        }
    }
    assert!(
        frame_times.contains(&0) && frame_times.contains(&latest),
        "the union streams bricks of both slot times: {frame_times:?}"
    );
    let primary_again = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(SlotId::PRIMARY, &camera, 0)
    };
    assert!(
        primary_again.drawn,
        "the primary slot still draws its own time after the second time streamed"
    );
}

#[test]
fn duplicate_scoped_keys_share_one_slot() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    static LEDGER: std::sync::Once = std::sync::Once::new();
    LEDGER.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("assets/data/zebrafish_neuromast.ome.tif");
    let Ok(image) = Image::open(&Source::file(path)) else {
        return;
    };
    let pyramid = image.pyramid().clone();
    let scene = Scene::new(Dataset::tiff(image.name().to_string(), pyramid.clone()));
    let stage = Stage { image, scene };
    let device = &headless.device;
    let queue = &headless.queue;
    let budget = headless.ledger().total();
    let world = stage.scene.dataset.world_size();
    let mut camera = Camera::new(35.0);
    camera.fit(world, 1.0);
    let (_texture, view) = draw_texture(device);

    let mut renderer = renderer(&headless);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the renderer holds the fixture dataset");
    let mut cache = Cache::new();
    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.draw_once(SlotId::PRIMARY, &camera, 0);
    }
    let channels = pyramid.channel_count();
    if channels < 2 {
        return;
    }
    let coarse = renderer
        .poll_requests(&RequestSet::new(), &RequestSet::new())
        .and_then(|requests| {
            requests
                .volume
                .iter()
                .copied()
                .find(|request| request.time == 0)
        });
    let Some(demand) = coarse else {
        return;
    };
    let before = renderer.statistics().resident();
    let data = stage
        .image
        .read_brick(demand.time, demand.level, demand.coord, &Warps::default())
        .expect("a demanded brick reads from the fixture dataset");
    let packed = PackedBrick::of(&data, stage.image.pyramid(), demand.channels);
    let mut scoped = demand;
    scoped.channels = (0..channels).fold(grana_volume::ChannelSet::NONE, |set, channel| {
        set.with(channel)
    });
    assert_ne!(
        scoped.channels,
        grana_volume::ChannelSet::ALL,
        "the scoped key differs from the wildcard key"
    );
    assert!(
        scoped.channels.covers(channels),
        "the scoped key covers every channel of the fixture"
    );
    let held = [(demand, &packed), (scoped, &packed)];
    renderer.upload(&held);
    let after = renderer.statistics().resident();
    assert_eq!(
        after,
        before + 1,
        "two distinct keys of one brick identity share a single atlas slot: {before} -> {after}"
    );
    renderer.upload(&held);
    assert_eq!(
        renderer.statistics().resident(),
        after,
        "a repeated batch of the same keys leaves residency untouched"
    );
}

#[test]
fn time_scrubbing_never_wedges_under_pressure() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    static LEDGER: std::sync::Once = std::sync::Once::new();
    LEDGER.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("assets/data/zebrafish_neuromast.ome.tif");
    let Ok(image) = Image::open(&Source::file(path)) else {
        return;
    };
    let pyramid = image.pyramid().clone();
    if pyramid.frame_count() < 3 {
        return;
    }
    let scene = Scene::new(Dataset::tiff(image.name().to_string(), pyramid.clone()));
    let stage = Stage { image, scene };
    let device = &headless.device;
    let queue = &headless.queue;
    let world = stage.scene.dataset.world_size();
    let mut camera = Camera::new(35.0);
    camera.fit(world, 1.0);
    let (_texture, view) = draw_texture(device);

    let budget = pyramid.brick_bytes() * 96 + (64 << 20);
    let mut renderer = renderer(&headless);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the renderer holds the fixture dataset under a tight budget");
    let mut cache = Cache::new();
    let frames = pyramid.frame_count().min(4);
    let deadline = Instant::now() + TIMEOUT * 4;
    for turn in 0..frames * 5 {
        let time = turn % frames;
        let info = {
            let mut bench = Bench {
                renderer: &mut renderer,
                device,
                queue,
                stage: &stage,
                cache: &mut cache,
                target: &view,
            };
            bench.settle(SlotId::PRIMARY, &camera, time)
        };
        assert!(
            info.drawn,
            "time {time} of scrub turn {turn} still draws under a tight atlas"
        );
        assert!(
            Instant::now() < deadline,
            "time scrubbing never starves the stream at turn {turn}"
        );
    }
    assert!(
        renderer.statistics().times() as u32 <= frames,
        "dead times drain out of the atlas as scrubbing advances"
    );
}

#[test]
fn composite_restyle_preserves_accumulation() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    let Some(mut stage) = arena() else {
        return;
    };
    let device = &headless.device;
    let queue = &headless.queue;
    let pyramid = stage.image.pyramid().clone();
    let budget = headless.ledger().total();
    let world = stage.scene.dataset.world_size();
    let mut camera = Camera::new(35.0);
    camera.fit(world, 1.0);
    let (_texture, view) = draw_texture(device);
    let object = stage.scene.add_object(grana_scene::ObjectKind::Spots, 0);
    let mut renderer = renderer(&headless);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the renderer holds the fixture dataset");
    let mut cache = Cache::new();
    let converged = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.converge(SlotId::PRIMARY, &camera, stage.scene.time())
    };
    assert!(
        converged.terminal(),
        "the judged frame converges before restyling: {converged:?}"
    );
    assert!(
        converged.accumulated >= 8,
        "the converged frame holds deep accumulation: {converged:?}"
    );
    let appearance_before = {
        let targets = grana_engine::plan_with(
            &stage.scene,
            Some(Lens {
                camera: &camera,
                height: SIZE[1],
            }),
            &mut cache,
        )
        .expect("the scene plans before restyling");
        grana_engine::frame(&stage.scene, &targets, &mut cache, 1 << 20)
            .expect("the scene frames before restyling")
            .versions
            .appearance()
    };
    stage.scene.select(Some(grana_scene::Selection {
        set: object,
        item: grana_scene::Item::Object(grana_object::ObjectId::FIRST),
    }));
    let appearance_after = {
        let targets = grana_engine::plan_with(
            &stage.scene,
            Some(Lens {
                camera: &camera,
                height: SIZE[1],
            }),
            &mut cache,
        )
        .expect("the scene plans after restyling");
        grana_engine::frame(&stage.scene, &targets, &mut cache, 1 << 20)
            .expect("the scene frames after restyling")
            .versions
            .appearance()
    };
    assert_ne!(
        appearance_before, appearance_after,
        "the selection change reaches the composite appearance digest"
    );
    let restyled = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.draw_with(
            SlotId::PRIMARY,
            &camera,
            stage.scene.time(),
            Delivery::IMMEDIATE,
        )
    };
    assert!(
        restyled.accumulated >= converged.accumulated,
        "a pure selection change continues temporal accumulation: {} -> {}",
        converged.accumulated,
        restyled.accumulated
    );
    let resumed = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.converge(SlotId::PRIMARY, &camera, stage.scene.time())
    };
    assert!(
        resumed.terminal(),
        "the restyled frame re-converges without restarting: {resumed:?}"
    );
    stage.scene.channels[0].enabled = false;
    let hidden = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.draw_with(
            SlotId::PRIMARY,
            &camera,
            stage.scene.time(),
            Delivery::IMMEDIATE,
        )
    };
    assert_eq!(
        hidden.accumulated, 1,
        "hiding a volume channel restarts accumulation: {hidden:?}"
    );
}

#[test]
fn settled_frame_freezes_and_recovers() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    let Some(stage) = arena() else {
        return;
    };
    let device = &headless.device;
    let queue = &headless.queue;
    let pyramid = stage.image.pyramid().clone();
    let budget = headless.ledger().total();
    let world = stage.scene.dataset.world_size();
    let mut camera = Camera::new(35.0);
    camera.fit(world, 1.0);
    let (_texture, view) = draw_texture(device);
    let mut renderer = renderer(&headless);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the renderer holds the fixture dataset");
    let mut cache = Cache::new();
    let settled = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.converge_with(
            SlotId::PRIMARY,
            &camera,
            stage.scene.time(),
            Delivery::refining(
                std::num::NonZeroU32::new(16_384).expect("a sample budget is positive"),
            ),
        )
    };
    assert!(
        settled.terminal(),
        "the judged frame reaches a terminal refinement: {settled:?}"
    );
    assert!(
        settled.frozen > 0,
        "the settled frame froze at least one pixel through the wavefront scan: {settled:?}"
    );
    let image = picture(&mut renderer, device, queue, SlotId::PRIMARY, &stage.scene);
    assert!(
        image.iter().any(|code| *code != 0),
        "the settled picture holds content"
    );
    let again = picture(&mut renderer, device, queue, SlotId::PRIMARY, &stage.scene);
    assert_eq!(again, image, "the terminal picture reproduces byte-exactly");
    let mut shifted = camera.clone();
    shifted.orbit(Vec2::new(0.2, 0.0));
    let recovered = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.converge(SlotId::PRIMARY, &shifted, stage.scene.time())
    };
    assert!(
        recovered.terminal(),
        "the frame re-converges after the camera moves: {recovered:?}"
    );
    let moved = picture(&mut renderer, device, queue, SlotId::PRIMARY, &stage.scene);
    assert_ne!(
        moved, image,
        "the moved camera presents its own converged picture"
    );
    assert!(
        moved.iter().any(|code| *code != 0),
        "the recovered picture holds content"
    );
}

#[test]
fn motion_restarts_stream_statistics() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    let Some(stage) = arena() else {
        return;
    };
    let device = &headless.device;
    let queue = &headless.queue;
    let pyramid = stage.image.pyramid().clone();
    let budget = headless.ledger().total();
    let world = stage.scene.dataset.world_size();
    let mut camera = Camera::new(35.0);
    camera.fit(world, 1.0);
    let (_texture, view) = draw_texture(device);
    let mut renderer = renderer(&headless);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the renderer holds the fixture dataset");
    let mut cache = Cache::new();
    let settled = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.converge(SlotId::PRIMARY, &camera, stage.scene.time())
    };
    assert!(
        settled.terminal(),
        "the judged frame converges before the camera moves: {settled:?}"
    );
    let mut shifted = camera.clone();
    shifted.orbit(Vec2::new(0.2, 0.0));
    let mut last = FrameInfo::default();
    for _ in 0..6 {
        let mut packed = Vec::new();
        let info = {
            let mut bench = Bench {
                renderer: &mut renderer,
                device,
                queue,
                stage: &stage,
                cache: &mut cache,
                target: &view,
            };
            let info = bench.draw_with(
                SlotId::PRIMARY,
                &shifted,
                stage.scene.time(),
                Delivery::IMMEDIATE,
            );
            bench.pump(&mut packed);
            info
        };
        last = info;
    }
    let streams = renderer
        .read_streams(device, queue, SlotId::PRIMARY)
        .expect("the accumulated frame reads its stream statistics");
    assert_eq!(streams.size(), SIZE, "the stream grid covers the view");
    let pixels = streams.pixels();
    assert_eq!(
        streams.counts().len(),
        pixels,
        "every view pixel holds a stream count pair"
    );
    let mut accumulated = 0usize;
    let mut violations = Vec::new();
    for (pixel, counts) in streams.counts().iter().enumerate() {
        let total = (counts & 0xffff) + (counts >> 16);
        if total == 0 {
            continue;
        }
        accumulated += 1;
        if total > last.accumulated * grana_render::RAY_SLOTS as u32 {
            violations.push((pixel, total));
        }
    }
    assert!(
        accumulated > 0,
        "some pixels accumulated fresh samples after the camera moved"
    );
    assert!(
        violations.is_empty(),
        "stream statistics restart with the camera pose: {} pixels carry {} stale samples beyond the {} ray retirements the {} frames since the move can hold",
        violations.len(),
        violations
            .iter()
            .map(|(_, total)| *total)
            .max()
            .unwrap_or(0),
        last.accumulated * grana_render::RAY_SLOTS as u32,
        last.accumulated
    );
}

#[test]
fn converged_frame_evacuates_and_recovers() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    let Some(stage) = arena() else {
        return;
    };
    let device = &headless.device;
    let queue = &headless.queue;
    let pyramid = stage.image.pyramid().clone();
    let budget = headless.ledger().total();
    let world = stage.scene.dataset.world_size();
    let mut camera = Camera::new(35.0);
    camera.fit(world, 1.0);
    let (_texture, view) = draw_texture(device);
    let mut renderer = renderer(&headless);
    renderer
        .set_dataset(device, &pyramid, budget, SIZE, grana_render::Demand::full())
        .expect("the renderer holds the fixture dataset");
    let mut cache = Cache::new();
    let settled = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.converge(SlotId::PRIMARY, &camera, stage.scene.time())
    };
    assert!(
        settled.terminal(),
        "the judged frame converges before evacuation: {settled:?}"
    );
    let image = picture(&mut renderer, device, queue, SlotId::PRIMARY, &stage.scene);
    assert!(
        image.iter().any(|code| *code != 0),
        "the terminal picture holds content"
    );
    assert!(
        renderer
            .read_streams(device, queue, SlotId::PRIMARY)
            .is_err(),
        "the converged frame released its stream statistics"
    );
    let mut shifted = camera.clone();
    shifted.orbit(Vec2::new(0.2, 0.0));
    let recovered = {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.converge(SlotId::PRIMARY, &shifted, stage.scene.time())
    };
    assert!(
        recovered.terminal(),
        "the evacuated frame re-materializes and re-converges: {recovered:?}"
    );
    let moved = picture(&mut renderer, device, queue, SlotId::PRIMARY, &stage.scene);
    assert!(
        moved.iter().any(|code| *code != 0),
        "the recovered picture holds content"
    );
    assert_ne!(
        moved, image,
        "the recovered camera presents its own converged picture"
    );
}
