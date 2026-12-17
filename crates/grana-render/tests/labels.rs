use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use grana_display::Camera;
use grana_engine::{Cache, Lens};
use grana_gpu::{Consumer, Headless};
use grana_render::{BrickMask, Delivery, Frame, FrameBudget, FrameParts, PickId, Renderer, SlotId};
use grana_scene::{Dataset, Scene};
use grana_volume::{
    BrickData, BrickRequest, Calibration, ChannelInfo, ChannelSet, Extent, Level, PackedBrick,
    Pyramid, RequestSet, Spacing, Statistics, VoxelData, VoxelFormat, pad_brick,
};
use wgpu::{
    Device, Extent3d, Texture, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
};

const SIZE: [u32; 2] = [64, 64];
const TIMEOUT: Duration = Duration::from_secs(60);

fn target(device: &Device) -> (Texture, wgpu::TextureView) {
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("grana.labels.test.target"),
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

#[test]
fn u32_labels_past_65536_stay_distinct_and_pick_exact() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    static LEDGER: std::sync::Once = std::sync::Once::new();
    LEDGER.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
    let extent = Extent::new(32, 32, 32);
    let side = 32usize;
    let mut values = vec![0u32; side * side * side];
    for z in 0..32 {
        for y in 0..8 {
            for x in 0..12 {
                values[x + side * (y + side * z)] = ((x + 12 * (y + 8 * z)) % 1024) as u32 + 1;
            }
        }
    }
    for z in 8..24 {
        for y in 8..24 {
            for x in 8..24 {
                values[x + side * (y + side * z)] = 4_000_000_000;
            }
        }
    }
    let info = ChannelInfo::new(
        "labels",
        [1.0, 1.0, 1.0],
        Statistics::labelled(4_000_000_000),
        VoxelFormat::U32,
    );
    let pyramid = Pyramid::new(
        vec![Level::new(extent, Spacing::new(1.0, 1.0, 1.0))],
        1,
        vec![info],
        1,
        1.0,
        Calibration::Recorded,
    );
    let padded = pad_brick(
        &VoxelData::U32(values),
        [0, 0, 0],
        extent,
        [0, 0, 0],
        extent,
    );
    let data = BrickData::new(vec![padded]);
    let packed = PackedBrick::of(&data, &pyramid, ChannelSet::ALL);
    assert!(
        packed.bytes() < 34u64.pow(3) * 4,
        "label brick compresses below the raw u32 size"
    );
    let scene = Scene::new(Dataset::zarr("labels", pyramid.clone()));
    let device = &headless.device;
    let queue = &headless.queue;
    let mut camera = Camera::new(35.0);
    camera.fit(scene.dataset.world_size(), 1.0);
    let (_texture, view) = target(device);
    let budget = headless.ledger().total();
    let mut renderer = Renderer::new(
        device,
        queue,
        headless.format(),
        headless.ledger(),
        headless.pipelines(),
        Consumer::Render,
    )
    .expect("the renderer claims its budget");
    renderer
        .set_dataset(
            device,
            &pyramid,
            budget,
            FrameBudget::new(SIZE, grana_render::Demand::full()),
            BrickMask::default(),
        )
        .expect("the label dataset installs");
    let mut cache = Cache::new();
    let deadline = Instant::now() + TIMEOUT;
    let request = BrickRequest::new(0, 0, grana_volume::BrickCoord::new(0, 0, 0));
    let mut uploads = 0usize;
    let info = loop {
        let targets = grana_engine::plan_with(
            &scene,
            Some(Lens {
                camera: &camera,
                height: SIZE[1],
            }),
            &mut cache,
        )
        .expect("the label scene plans");
        let splat = renderer.splat_budget();
        let rendered = grana_engine::frame(&scene, &targets, &mut cache, splat)
            .expect("the label scene frames");
        let overlays = grana_engine::overlays(&scene);
        let frame = rendered.frame(&overlays);
        let info = renderer
            .draw(
                device,
                queue,
                Frame::new(FrameParts {
                    slot: SlotId::PRIMARY,
                    target: &view,
                    size: SIZE,
                    camera: &camera,
                    viewport: [0, 0, SIZE[0], SIZE[1]],
                    time: 0,
                    region: scene.region,
                    clip: scene.clip,
                    exposure: scene.exposure,
                    scene: &frame,
                    delivery: Delivery::assured(NonZeroU32::new(1).unwrap()),
                }),
            )
            .expect("the label frame draws");
        if info.drawn {
            break info;
        }
        if let Some(requests) = renderer.poll_requests(&RequestSet::new(), &RequestSet::new()) {
            for item in requests.volume.iter().chain(&requests.prefetch) {
                assert_eq!(*item, request, "the fixture holds a single label brick");
            }
            if !requests.volume.is_empty() || !requests.prefetch.is_empty() {
                renderer.upload(&[(request, &packed)]);
                uploads += 1;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the label frame never draws after {uploads} uploads"
        );
    };
    assert!(info.drawn);
    let picture = renderer
        .picture(
            device,
            queue,
            SlotId::PRIMARY,
            scene.exposure,
            false,
            |pixels| {
                let mut bytes = Vec::new();
                for line in 0..pixels.size()[1] {
                    bytes.extend_from_slice(pixels.row(line));
                }
                bytes
            },
        )
        .expect("the label frame presents");
    assert!(
        picture.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0),
        "the label volume draws visible pixels"
    );
    assert!(
        renderer.request_pick(device, queue, SlotId::PRIMARY, [SIZE[0] / 2, SIZE[1] / 2]),
        "the label frame accepts a pick"
    );
    let deadline = Instant::now() + TIMEOUT;
    let picked = loop {
        if let Some(picked) = renderer
            .poll_pick(device, SlotId::PRIMARY)
            .expect("the label pick polls")
        {
            break picked;
        }
        assert!(Instant::now() < deadline, "the label pick never resolves");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(
        picked,
        PickId::Label {
            channel: 0,
            label: 4_000_000_000,
        },
        "the centre voxel keeps its u32 label id exactly"
    );
}
