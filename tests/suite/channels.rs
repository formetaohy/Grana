use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use grana_animation::Timeline;
use grana_display::{CameraProjection, CameraState};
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
