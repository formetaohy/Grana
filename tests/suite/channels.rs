use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use grana_animation::Timeline;
use grana_display::{CameraProjection, CameraState};
use grana_object::ObjectId;
use grana_pipeline::Channels;
use grana_project::{Export, Project, Source, ViewState};
use grana_protocol::Protocol;
use grana_scene::{Measure, ObjectKind, Operation, Scene, Term};
use grana_session::{Command, Session, Transfer};
use grana_store::SpillStore;
use grana_volume::{
    Channel, Extent, Fingerprint, Intensity, NoData, Spacing, Volume, VolumeSeries, VoxelData,
    VoxelFormat, VoxelSemantics,
};
use grana_warp::Warps;

const EXTENT: (u32, u32, u32) = (8, 4, 2);

fn pair() -> VolumeSeries {
    let extent = Extent::new(EXTENT.0, EXTENT.1, EXTENT.2);
    let count = extent.voxel_count() as usize;
    let values = |period: usize| {
        (0..count)
            .map(|index| (index % period) as u16)
            .collect::<Vec<u16>>()
    };
    VolumeSeries::new(
        vec![Volume::new(
            extent,
            Spacing::new(1.0, 1.0, 1.0),
            vec![
                Channel::new("a", [0.9, 0.2, 0.2], VoxelData::U16(values(7))),
                Channel::new("b", [0.2, 0.4, 0.9], VoxelData::U16(values(3))),
            ],
        )],
        1.0,
    )
}

fn expected(index: usize, scale: f32, offset: f32) -> f32 {
    scale * (index % 7) as f32 - (index % 3) as f32 + offset
}

fn difference() -> Vec<Term> {
    vec![Term::new(0, 1.0), Term::new(1, -1.0)]
}

fn view_state() -> ViewState {
    ViewState {
        camera: CameraState {
            pivot: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 10.0,
            fov_y: 0.6,
            projection: CameraProjection::Perspective,
            aperture: 0.0,
            focus: 10.0,
            slice: None,
        },
        timeline: Timeline::default(),
        export: Export::NATIVE,
    }
}

fn settle(session: &mut Session) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.running() || !session.progress().is_empty() || session.pending() > 0 {
        assert!(Instant::now() < deadline, "the session never settled");
        session.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn open(session: &mut Session) {
    assert!(
        matches!(session.open_series("arith", pair()), Transfer::Started),
        "the session opens the series"
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.scene().is_none() {
        assert!(Instant::now() < deadline, "the series never opens");
        session.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn voxels(session: &Session, channel: usize) -> Vec<f32> {
    let scene = session.scene().expect("the series opens");
    let image = session.image().expect("the series carries its image");
    let channels = Channels::render(image, scene);
    let ranges = [0..EXTENT.0, 0..EXTENT.1, 0..EXTENT.2];
    let data = channels
        .read_region(0, 0, channel, &ranges, &Warps::default())
        .expect("the derived channel reads");
    let VoxelData::F32(values) = data else {
        panic!("an operator writes f32");
    };
    values
}

fn combination(session: &Session) -> (Vec<Term>, f32) {
    let scene = session.scene().expect("the series opens");
    assert_eq!(scene.derived().len(), 1, "the scene holds one combination");
    let Operation::Linear(linear) = scene.derived()[0].spec().operation() else {
        panic!("the derived channel carries a linear combination");
    };
    (linear.terms().to_vec(), linear.offset())
}

#[test]
fn keeps_a_linear_combination_through_undo_protocol_and_project() {
    let mut session = Session::new();
    open(&mut session);
    session.execute(Command::AddArithmeticChannel {
        terms: difference(),
    });
    settle(&mut session);
    {
        let scene = session.scene().expect("the series opens");
        assert_eq!(
            scene.channels.len(),
            3,
            "the combination joins the channels"
        );
        let info = &scene.dataset.channels()[2];
        assert_eq!(
            info.intensity(),
            Intensity::new(-2.0, 6.0),
            "the sampled range covers the difference"
        );
        assert_eq!(info.format(), VoxelFormat::F32);
        assert_eq!(info.semantics(), VoxelSemantics::Scalar);
        assert!(
            matches!(info.no_data(), Some(NoData::F32(value)) if value.is_nan()),
            "a linear channel marks its missing voxels with a NaN"
        );
        assert_eq!(combination(&session), (difference(), 0.0));
    }
    let values = voxels(&session, 2);
    assert_eq!(values.len(), 64);
    for (index, value) in values.iter().enumerate() {
        assert_eq!(
            *value,
            expected(index, 1.0, 0.0),
            "voxel {index} carries the difference of its two channels"
        );
    }

    session.execute(Command::SetArithmeticChannel {
        channel: 2,
        terms: vec![Term::new(0, 2.0), Term::new(1, -1.0)],
        offset: 1.0,
    });
    settle(&mut session);
    assert_eq!(
        combination(&session),
        (vec![Term::new(0, 2.0), Term::new(1, -1.0)], 1.0)
    );
    assert_eq!(
        session
            .scene()
            .expect("the series opens")
            .dataset
            .channels()[2]
            .intensity(),
        Intensity::new(-1.0, 13.0),
        "the sampled range follows the new coefficients"
    );
    for (index, value) in voxels(&session, 2).iter().enumerate() {
        assert_eq!(
            *value,
            expected(index, 2.0, 1.0),
            "voxel {index} follows the new coefficients"
        );
    }

    session.execute(Command::SetArithmeticChannel {
        channel: 2,
        terms: vec![Term::new(1, 3.0)],
        offset: 0.0,
    });
    settle(&mut session);
    assert_eq!(combination(&session), (vec![Term::new(1, 3.0)], 0.0));
    assert_eq!(
        session
            .scene()
            .expect("the series opens")
            .dataset
            .channels()[2]
            .intensity(),
        Intensity::new(0.0, 6.0),
        "a single term scales the channel it names"
    );
    for (index, value) in voxels(&session, 2).iter().enumerate() {
        assert_eq!(
            *value,
            3.0 * (index % 3) as f32,
            "voxel {index} scales its channel by the coefficient"
        );
    }

    session.execute(Command::Undo);
    assert_eq!(
        combination(&session),
        (vec![Term::new(0, 2.0), Term::new(1, -1.0)], 1.0),
        "undo returns the two term combination its coefficients"
    );
    session.execute(Command::Undo);
    assert_eq!(
        combination(&session),
        (difference(), 0.0),
        "undo returns the combination its first coefficients"
    );

    session.execute(Command::SelectChannel(0));
    session.execute(Command::AddObject(ObjectKind::Spots));
    settle(&mut session);
    let curve = |session: &Session| {
        session.scene().expect("the series opens").channels[0]
            .transfer()
            .stops()
            .expect("a plain channel holds a ramp")
            .iter()
            .map(|stop| (stop.position(), stop.opacity()))
            .collect::<Vec<_>>()
    };
    let before = curve(&session);
    let tinted = [0.2, 0.4, 0.9];
    session.execute(Command::SetChannelTint {
        channel: 0,
        tint: tinted,
    });
    let top = {
        let scene = session.scene().expect("the series opens");
        assert_eq!(
            scene.dataset.channels()[0].tint(),
            tinted,
            "the base colour reaches the channel its consumers read"
        );
        assert_eq!(
            curve(&session),
            before,
            "the curve keeps the shape it already held"
        );
        scene.channels[0]
            .transfer()
            .stops()
            .expect("a plain channel holds a ramp")
            .last()
            .expect("a ramp holds a stop")
            .color()
    };
    assert!(
        top[2] > top[0],
        "the recoloured curve leans to the new hue: {top:?}"
    );
    session.execute(Command::Undo);
    assert_eq!(
        session
            .scene()
            .expect("the series opens")
            .dataset
            .channels()[0]
            .tint(),
        [0.9, 0.2, 0.2],
        "undo restores the base colour"
    );
    session.execute(Command::Redo);
    let scene = session.scene().expect("the series opens");
    let protocol = Protocol::capture(scene, &Measure::new(), None, Vec::new(), None)
        .expect("the scene captures its combination");
    let text = protocol.to_toml().expect("the protocol serializes");
    let restored = Protocol::from_toml(&text).expect("the protocol parses");
    assert_eq!(
        restored, protocol,
        "the protocol keeps the operands and coefficients"
    );
    let base = scene.base_channels();
    let infos = restored
        .derived_infos(&scene.dataset.channels()[..base])
        .expect("the captured combination derives");
    let mut draft = Scene::new(scene.stored_dataset());
    draft
        .set_derived_layout(infos)
        .expect("the draft holds the captured layout");
    let staged = restored.stage(&mut draft).expect("the protocol stages");
    let specs = restored
        .derived_specs(&draft, &staged)
        .expect("the protocol replays its combination");
    let Operation::Linear(linear) = specs[0].operation() else {
        panic!("the protocol replays a linear combination");
    };
    assert_eq!(linear.terms(), difference().as_slice());
    assert_eq!(linear.offset(), 0.0);

    let project = Project::capture(
        scene,
        session.measure(),
        Source::Synthetic {
            name: "arith".to_string(),
        },
        view_state(),
        Vec::new(),
        Fingerprint::new([7; 32]),
    );
    let temp = crate::support::Temp::new("suite-arithmetic-project");
    let path = temp.path().join("arithmetic.grana");
    let cancel = AtomicBool::new(false);
    project
        .write(&path, &cancel, &mut |_, _| {})
        .expect("the project writes");
    let loaded = Project::read(&path, SpillStore::memory(), &cancel, &mut |_, _| {})
        .expect("the project reads");
    assert_eq!(
        loaded, project,
        "a project keeps the operands and coefficients of a combination"
    );
}

const BOOLEAN_PROTOCOL: &str = r#"
[[channels]]
name = "a"
enabled = true
opacity = 1.0

[channels.window]
low = 0.0
high = 1.0

[[channels]]
name = "b"
enabled = true
opacity = 1.0

[channels.window]
low = 0.0
high = 1.0

[[channels]]
name = "both"
enabled = true
opacity = 1.0

[channels.window]
low = 0.0
high = 1.0

[[derived]]
kind = "boolean"
operator = "and"
channels = ["a", "b"]
name = "both"
tint = [
    1.0,
    1.0,
    1.0,
]

[[sets]]
key = "spots"
name = "Spots"
color = [
    1.0,
    1.0,
    1.0,
]

[sets.source]
kind = "spots"
channel = "a"
diameter = 1.0
contrast = 0.2
"#;

#[test]
fn a_label_volume_without_a_palette_earns_its_object_identity() {
    let extent = Extent::new(24, 24, 24);
    let mut labels = vec![0u16; extent.voxel_count() as usize];
    for z in 2..10u32 {
        for y in 2..10u32 {
            for x in 2..10u32 {
                labels[extent.index(x, y, z) as usize] = 1;
            }
        }
    }
    for z in 12..20u32 {
        for y in 12..20u32 {
            for x in 12..20u32 {
                labels[extent.index(x, y, z) as usize] = 2;
            }
        }
    }
    let mut session = Session::new();
    assert!(
        matches!(
            session.open_series(
                "masks",
                VolumeSeries::new(
                    vec![Volume::new(
                        extent,
                        Spacing::new(1.0, 1.0, 1.0),
                        vec![Channel::new(
                            "masks",
                            [0.3, 0.8, 0.4],
                            VoxelData::U16(labels)
                        )],
                    )],
                    1.0,
                )
            ),
            Transfer::Started
        ),
        "the session opens the label volume"
    );
    let deadline = Instant::now() + Duration::from_secs(120);
    while session.scene().is_none() {
        assert!(Instant::now() < deadline, "the label volume never opens");
        session.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
    let traced_frame = |session: &Session| {
        session.scene().and_then(|scene| {
            let set = scene.traced_object(0)?;
            scene.objects.get(set).and_then(|set| {
                set.frame_shared(0)
                    .map(|frame| (set.id(), frame.object_count()))
            })
        })
    };
    while traced_frame(&session).is_none() {
        assert!(
            Instant::now() < deadline,
            "the label surface never traces its objects"
        );
        session.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
    let scene = session.scene().expect("the label volume opens");
    let info = &scene.dataset.channels()[0];
    assert_eq!(
        info.semantics(),
        VoxelSemantics::Label,
        "a dense integer volume of labels is a label domain without a colour table"
    );
    assert_eq!(info.labels(), Some(2));
    assert_eq!(
        info.intensity(),
        Intensity::new(-0.5, 2.5),
        "a label domain spans the centres of its labels"
    );
    let traced = scene
        .traced_object(0)
        .expect("a label domain carries a traced object set");
    assert_eq!(
        scene.objects.get(traced).map(|set| set.kind()),
        Some(ObjectKind::Surfaces)
    );
    let frame = scene
        .objects
        .get(traced)
        .and_then(|set| set.frame_shared(0))
        .expect("the label surface traces its objects");
    assert_eq!(frame.object_count(), 2, "each label becomes one object");
    assert_eq!(
        (frame.id_of(0), frame.id_of(1)),
        (Some(ObjectId::new(1)), Some(ObjectId::new(2))),
        "the label value is the object identity"
    );
    assert_eq!(
        scene.channels[0].transfer().colors().len(),
        3,
        "the palette holds the background and one colour per label"
    );
    assert_eq!(
        scene.channels[0].transfer().colors()[0],
        [0.0, 0.0, 0.0],
        "the background label carries no colour"
    );

    let mut state = 7u64;
    let noise = (0..extent.voxel_count() as usize)
        .map(|_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 40) % 200) as u16
        })
        .collect::<Vec<u16>>();
    let noisy = Scene::new(grana_scene::Dataset::synthetic(
        "noise",
        Volume::new(
            extent,
            Spacing::new(1.0, 1.0, 1.0),
            vec![Channel::new(
                "noise",
                [0.8, 0.8, 0.8],
                VoxelData::U16(noise),
            )],
        )
        .pyramid(),
    ));
    assert_eq!(
        noisy.dataset.channels()[0].semantics(),
        VoxelSemantics::Scalar,
        "an integer intensity volume is no label domain"
    );
    assert_eq!(
        noisy.traced_object(0),
        None,
        "an intensity volume carries no traced object set"
    );
}

#[test]
fn a_label_domain_past_a_byte_keeps_its_object_identity() {
    let extent = Extent::new(180, 60, 8);
    let mut labels = vec![0u16; extent.voxel_count() as usize];
    for z in 1..extent.z() {
        for y in 0..extent.y() {
            for x in 0..extent.x() {
                let value = 1 + (x / 6) + 30 * (y / 6);
                labels[extent.index(x, y, z) as usize] = value as u16;
            }
        }
    }
    let volume = Volume::new(
        extent,
        Spacing::new(1.0, 1.0, 1.0),
        vec![Channel::new(
            "masks",
            [0.3, 0.8, 0.4],
            VoxelData::U16(labels),
        )],
    );
    let scene = Scene::new(grana_scene::Dataset::synthetic("wide", volume.pyramid()));
    let declared = scene.dataset.channels()[0].labels();
    assert_eq!(
        declared,
        Some(300),
        "the volume declares the labels it holds"
    );
    let mut scene = scene;
    let set = scene
        .traced_object(0)
        .expect("a label domain carries a traced object set");
    scene.install(set, 0, labelled_frame(300));
    let targets = grana_engine::plan(&scene, None);
    let mut cache = grana_engine::Cache::new();
    let rendered = grana_engine::frame(&scene, &targets, &mut cache, u64::MAX)
        .expect("the label scene prepares its frame");
    let rows = rendered.label_rows();
    assert_eq!(rows.len(), 1, "the label channel carries one row block");
    assert!(
        rows[0]
            .resolve(300)
            .is_some_and(|selection| match selection.item {
                grana_scene::Item::Object(id) => id.raw() == 300,
                _ => false,
            }),
        "the last label of the domain names its object"
    );
}

fn labelled_frame(label: u32) -> grana_scene::ObjectFrame {
    let object = grana_object::ObjectId::new(label);
    let vertices = (0..8)
        .map(|bits: usize| {
            let sign = |bit: usize| if bits & (1 << bit) == 0 { -1.0 } else { 1.0 };
            grana_geometry::MeshVertex::new(
                [sign(0) * 0.1, sign(1) * 0.1, sign(2) * 0.1],
                [0.0, 0.0, 1.0],
                0,
            )
        })
        .collect();
    let indices = vec![
        0u32, 1, 3, 0, 3, 2, 4, 6, 7, 4, 7, 5, 0, 4, 5, 0, 5, 1, 2, 3, 7, 2, 7, 6, 0, 2, 6, 0, 6,
        4, 1, 5, 7, 1, 7, 3,
    ];
    grana_scene::ObjectFrame::Surfaces(grana_object::SurfaceSet::new(
        0,
        grana_object::ObjectIds::new(vec![object]),
        grana_geometry::Mesh::new(vertices, indices),
        vec![grana_object::SurfaceStatistics::new(
            grana_object::Occupancy::new(1, 8.0),
            grana_object::SurfaceMeasure::new(24.0, 8.0),
            [0.0; 3],
            grana_geometry::Bounds::new([-0.1; 3], [0.1; 3]),
            None,
            grana_object::Truncation::Complete,
        )],
        grana_object::IntensityTable::new(1, vec![None]),
    ))
}

#[test]
fn a_label_domain_past_the_palette_width_keeps_its_colours() {
    let extent = Extent::new(246, 180, 8);
    let mut labels = vec![0u16; extent.voxel_count() as usize];
    for z in 1..extent.z() {
        for y in 0..extent.y() {
            for x in 0..extent.x() {
                let value = 1 + (x / 6) + 41 * (y / 6);
                labels[extent.index(x, y, z) as usize] = value as u16;
            }
        }
    }
    let volume = Volume::new(
        extent,
        Spacing::new(1.0, 1.0, 1.0),
        vec![Channel::new(
            "masks",
            [0.3, 0.8, 0.4],
            VoxelData::U16(labels),
        )],
    );
    let pyramid = volume.pyramid();
    let labels = pyramid.channels()[0].labels();
    assert_eq!(
        labels,
        Some(1230),
        "the volume declares the labels it holds"
    );
    let coverage = grana_render::PaletteCoverage::of(&pyramid);
    assert!(
        coverage.width(0) >= 1231,
        "the palette table spans the labels the channel holds"
    );
    let scene = Scene::new(grana_scene::Dataset::synthetic("wide", pyramid.clone()));
    let transfer = scene.channels[0].transfer();
    assert_eq!(
        transfer.table_len(),
        Some(1231),
        "the palette of a label channel carries an entry per label"
    );
    let width = coverage.width(0);
    let display = pyramid.channels()[0].display();
    let entries = transfer.lut(width);
    let palette = |label: usize| {
        let position = (label as f32 - display.min()) / display.span();
        let x = position * width as f32 - 0.5;
        let lower = (x.floor().max(0.0) as usize).min(entries.len() - 1);
        let upper = (lower + 1).min(entries.len() - 1);
        let fraction = (x - lower as f32).clamp(0.0, 1.0);
        std::array::from_fn(|component| {
            entries[lower][component]
                + (entries[upper][component] - entries[lower][component]) * fraction
        })
    };
    let last = 1230usize;
    let expected = grana_display::srgb_to_linear(grana_display::identity(last as u32));
    let held: [f32; 4] = palette(last);
    for channel in 0..3 {
        assert!(
            (held[channel] - expected[channel]).abs() < 1.0e-3,
            "the last label {last} channel {channel} reads {} against {}",
            held[channel],
            expected[channel]
        );
    }
    assert!(
        palette(0)[3] <= 1.0e-4,
        "the background of a label channel stays transparent"
    );
}

#[test]
fn parses_a_boolean_channel_out_of_a_protocol() {
    let protocol = Protocol::from_toml(BOOLEAN_PROTOCOL).expect("the boolean protocol parses");
    let base = [
        grana_scene::presence_info("a", [1.0, 1.0, 1.0]),
        grana_scene::presence_info("b", [1.0, 1.0, 1.0]),
    ];
    let infos = protocol
        .derived_infos(&base)
        .expect("the boolean channel derives from its presence channels");
    assert_eq!(infos.len(), 1);
    assert_eq!(
        infos[0].semantics(),
        VoxelSemantics::Presence,
        "a boolean channel presents presence"
    );
    assert_eq!(
        infos[0].intensity(),
        Intensity::new(0.0, 1.0),
        "a boolean channel spans presence"
    );
    let text = protocol.to_toml().expect("the boolean protocol serializes");
    assert_eq!(
        Protocol::from_toml(&text).expect("the serialized boolean protocol parses"),
        protocol,
        "the protocol keeps the operator and the channels it combines"
    );
}
