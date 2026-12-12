use std::path::PathBuf;
use std::time::{Duration, Instant};

use glam::Vec2;
use grana_display::Camera;
use grana_engine::{Cache, Lens};
use grana_gpu::Headless;
use grana_image::{Image, Source};
use grana_render::{Delivery, Frame, FrameInfo, FrameParts, Renderer, SlotId, texture_budget};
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
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("assets/data/nikon_brightfield.nd2");
    let image = Image::open(&Source::file(path)).ok()?;
    let pyramid = image.pyramid().clone();
    let scene = Scene::new(Dataset::nd2(image.name().to_string(), pyramid));
    Some(Stage { image, scene })
}

fn renderer(headless: &Headless) -> Renderer {
    let budget = texture_budget(headless.memory());
    Renderer::new(
        &headless.device,
        &headless.queue,
        headless.format(),
        headless.ledger(),
        budget,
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
        if requests.time != self.stage.scene.time() {
            return;
        }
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

    fn draw_once(&mut self, slot: SlotId, camera: &Camera) -> FrameInfo {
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
                    time: self.stage.scene.time(),
                    region: self.stage.scene.region,
                    clip: self.stage.scene.clip,
                    exposure: self.stage.scene.exposure,
                    scene: &frame,
                    delivery: Delivery::assured(
                        std::num::NonZeroU32::new(1).expect("one sample is positive"),
                    ),
                }),
            )
            .expect("the fixture frame draws")
    }

    fn settle(&mut self, slot: SlotId, camera: &Camera) -> FrameInfo {
        let mut packed = Vec::new();
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let info = self.draw_once(slot, camera);
            if info.drawn {
                return info;
            }
            self.pump(&mut packed);
            assert!(Instant::now() < deadline, "the slot frame never draws");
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
    let budget = texture_budget(headless.memory());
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
            bench.settle(SlotId::PRIMARY, &camera_a);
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
        bench.settle(SlotId::PRIMARY, &camera_a);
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
        bench.settle(second, &camera_b);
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
        bench.settle(SlotId::PRIMARY, &camera_a);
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
        bench.settle(second, &camera_b);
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
    let budget = texture_budget(headless.memory());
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
    let budget = texture_budget(headless.memory());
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
            bench.settle(SlotId::PRIMARY, &camera);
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
        bench.settle(SlotId::PRIMARY, &camera);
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
    let budget = texture_budget(headless.memory());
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
        bench.settle(SlotId::PRIMARY, &zoomed);
    }
    let solo = renderer
        .poll_requests(&RequestSet::new(), &RequestSet::new())
        .expect("the settled primary slot reports its wanted bricks")
        .wanted
        .len();
    {
        let mut bench = Bench {
            renderer: &mut renderer,
            device,
            queue,
            stage: &stage,
            cache: &mut cache,
            target: &view,
        };
        bench.settle(second, &wide);
    }
    let union = renderer
        .poll_requests(&RequestSet::new(), &RequestSet::new())
        .expect("the settled slots report their wanted bricks")
        .wanted
        .len();
    assert!(
        union > solo,
        "the union of both slot plans wants more bricks ({union}) than the zoomed slot alone ({solo})"
    );
}
