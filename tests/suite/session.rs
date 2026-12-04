use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use glam::Vec3;
use grana_animation::Timeline;
use grana_display::{Camera, CameraState};
use grana_engine::Engine;
use grana_geometry::{Bounds, Mesh, MeshVertex};
use grana_measure::{Filter, Group};
use grana_object::{
    IntensityTable, MaskMode, MaskTool, ObjectAnchor, ObjectId, ObjectIds, SampleStatistics, Spot,
    SpotParams, SurfaceFilter, SurfaceParams, SurfaceSet, SurfaceStatistics, TrackId, TrackIds,
    Truncation,
};
use grana_project::{Export, NamedView, Project, Source, ViewState};
use grana_protocol::{NamedViewSpec, Protocol, ViewSpec};
use grana_render::Delivery;
use grana_scene::{
    Dataset, Item, Measure, ObjectFrame, ObjectKind, ObjectParams, Retention, Scene, Selection,
};
use grana_session::{Command, Session};
use grana_store::SpillStore;
use grana_volume::{
    BrickCoord, BrickRequest, Calibration, Channel, Extent, Fingerprint, Reach, Region, Spacing,
    Volume, VolumeSeries, VoxelData,
};

use crate::support::{self, Temp, open_path, spot_set, wait_for_scene};

const HIGH: u16 = 65_535;

#[test]
fn detects_surfaces_masks_a_channel_and_captures() {
    let mut session = Session::new();
    open_series(&mut session, "nuclei", series());
    session.execute(Command::SelectChannel(0));
    session.execute(Command::AddObject(ObjectKind::Surfaces));
    let set = last_surfaces(&session);
    session.execute(Command::SetObjectParams {
        set,
        params: ObjectParams::Surfaces(SurfaceParams::new(
            0.5,
            Reach::uniform(0.0),
            0.0,
            0.0,
            SurfaceFilter::new(0.0, 0.0, 0.0, 0.0),
        )),
    });
    session.execute(Command::Detect(set));
    settle(&mut session);
    assert_eq!(objects(&session, set), 2, "the two nuclei are detected");

    session.execute(Command::AddMaskChannel { set });
    {
        let scene = session.scene().expect("the series opens");
        assert_eq!(scene.dataset.channels().len(), 2);
        assert_eq!(scene.derived().len(), 1);
        assert_eq!(scene.derived()[0].spec().source(), 0);
    }

    let brick = BrickRequest::new(0, 0, BrickCoord::new(1, 0, 0));
    session.request(grana_session::Stream {
        time: 0,
        wanted: &[brick],
        volume: &[brick],
        prefetch: &[],
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    let bricks = loop {
        session.poll();
        let bricks = session.take_bricks();
        if !bricks.is_empty() {
            break bricks;
        }
        assert!(Instant::now() < deadline, "the masked brick never arrives");
        std::thread::sleep(Duration::from_millis(1));
    };
    let packed = &bricks[0].1;
    assert_eq!(packed.channels(), 2);
    let mask = packed
        .pack(0)
        .expect("the mask channel shares the first pack");
    assert!(
        mask.rows()
            .iter()
            .skip(1)
            .step_by(2)
            .any(|unit| *unit == HIGH),
        "the mask channel keeps its stored values"
    );

    session.execute(Command::CaptureProtocol);
    let protocol = session.protocol().expect("the protocol captures");
    assert_eq!(protocol.derived().len(), 1);
}

fn series() -> VolumeSeries {
    VolumeSeries::new(vec![nuclei_volume()], 1.0)
}

fn tracked_series() -> VolumeSeries {
    let volume = nuclei_volume();
    VolumeSeries::new(vec![volume.clone(), volume], 1.0)
}

fn nuclei_volume() -> Volume {
    support::spheres(
        Extent::new(64, 32, 32),
        Spacing::new(0.1, 0.1, 0.1),
        &[([26.0, 16.0, 16.0], 3.0), ([38.0, 16.0, 16.0], 5.0)],
        HIGH,
    )
}

fn nuclei_params() -> ObjectParams {
    ObjectParams::Surfaces(SurfaceParams::new(
        0.5,
        Reach::uniform(0.0),
        0.0,
        0.0,
        SurfaceFilter::new(0.0, 0.0, 0.0, 0.0),
    ))
}

fn nuclei(session: &mut Session) -> grana_scene::ObjectSetId {
    open_series(session, "nuclei", series());
    session.execute(Command::SelectChannel(0));
    session.execute(Command::AddObject(ObjectKind::Surfaces));
    let set = last_surfaces(session);
    session.execute(Command::SetObjectParams {
        set,
        params: nuclei_params(),
    });
    session.execute(Command::Detect(set));
    settle(session);
    assert_eq!(objects(session, set), 2, "the two nuclei are detected");
    set
}

fn identities(session: &Session, set: grana_scene::ObjectSetId) -> Vec<ObjectId> {
    session
        .scene()
        .expect("the series opens")
        .objects
        .get(set)
        .map(|held| held.ids(0).to_vec())
        .unwrap_or_default()
}

fn hidden_identities(session: &Session, set: grana_scene::ObjectSetId) -> Vec<ObjectId> {
    let scene = session.scene().expect("the series opens");
    let held = scene.objects.get(set).expect("the object set is staged");
    held.ids(0)
        .as_slice()
        .iter()
        .copied()
        .filter(|id| {
            let index = held.frame_shared(0).and_then(|frame| frame.index_of(*id));
            index.is_some_and(|index| held.hidden_object(0, index))
        })
        .collect()
}

#[test]
fn keeps_object_references_through_redetection_and_deletion() {
    let mut session = Session::new();
    let set = nuclei(&mut session);
    let before = identities(&session, set);
    let first = before[0];
    session.execute(Command::Select(Some(Selection {
        set,
        item: Item::Object(first),
    })));
    session.execute(Command::SetObjectHidden {
        set,
        time: 0,
        objects: vec![first],
        hidden: true,
    });
    assert_eq!(hidden_identities(&session, set), vec![first]);
    session.execute(Command::Detect(set));
    settle(&mut session);
    assert_eq!(
        identities(&session, set),
        before,
        "detecting again keeps every identity"
    );
    assert_eq!(
        hidden_identities(&session, set),
        vec![first],
        "the hidden object stays the one that was hidden"
    );
    let selection = session.scene().expect("the series opens").selection();
    assert_eq!(
        selection.map(|held| held.item),
        Some(Item::Object(first)),
        "the selection still names its own object"
    );

    session.execute(Command::DeleteObject {
        set,
        time: 0,
        object: first,
    });
    let after = identities(&session, set);
    assert_eq!(after.len(), before.len() - 1, "one nucleus is dropped");
    assert!(!after.contains(&first), "the deleted identity is gone");
    assert!(
        hidden_identities(&session, set).is_empty(),
        "a deleted object leaves no hidden reference behind"
    );
    assert!(
        session
            .scene()
            .expect("the series opens")
            .selection()
            .is_none(),
        "a deleted object leaves no selection behind"
    );
}

fn filter_to_track(session: &mut Session, set: grana_scene::ObjectSetId, track: TrackId) {
    session.execute(Command::SetMeasureSet(Some(set)));
    session.execute(Command::SetMeasureGroup(Group::Track));
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.measure().table().is_none() {
        assert!(Instant::now() < deadline, "the track table never builds");
        session.sync_measure();
        session.poll();
        session.settle_measure();
        std::thread::sleep(Duration::from_millis(1));
    }
    session.execute(Command::AddFilter);
    session.execute(Command::SetFilter {
        index: 0,
        filter: Filter::new(0, track.raw() as f32, track.raw() as f32),
    });
    session.execute(Command::SetMeasureVisibility(true));
    while !matches!(
        visible_tracks(session, set),
        grana_scene::Visibility::Tracks(_)
    ) {
        assert!(Instant::now() < deadline, "the track filter never applies");
        session.sync_measure();
        session.apply_measure();
        session.poll();
        session.settle_measure();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn visible_tracks(session: &Session, set: grana_scene::ObjectSetId) -> grana_scene::Visibility {
    session
        .scene()
        .expect("the series opens")
        .objects
        .get(set)
        .expect("the object set stays")
        .visibility()
        .clone()
}

#[test]
fn keeps_a_track_identity_through_a_deletion_and_restore() {
    let mut session = Session::new();
    open_series(&mut session, "tracks", tracked_series());
    session.execute(Command::SelectChannel(0));
    session.execute(Command::AddObject(ObjectKind::Surfaces));
    let set = last_surfaces(&session);
    session.execute(Command::SetObjectParams {
        set,
        params: nuclei_params(),
    });
    session.execute(Command::Detect(set));
    settle(&mut session);
    session.execute(Command::Track(set));
    settle(&mut session);

    let (selected, other, nodes) = {
        let scene = session.scene().expect("the series opens");
        let object = scene.objects.get(set).expect("the tracked set stays");
        let tracks = object.tracks().expect("the tracks install").set();
        assert_eq!(tracks.len(), 2, "the two nuclei track as two tracks");
        let ids = object.ids(0);
        let other = tracks
            .track_at(0, ids.get(0).expect("the first frame holds a nucleus"))
            .expect("the first nucleus is tracked");
        let selected = tracks
            .track_at(0, ids.get(1).expect("the first frame holds two nuclei"))
            .expect("the second nucleus is tracked");
        assert_ne!(other, selected, "the two nuclei track apart");
        let nodes = tracks
            .track(selected)
            .expect("the selected track exists")
            .nodes()
            .iter()
            .map(|node| (node.time(), node.id()))
            .collect::<Vec<_>>();
        assert_eq!(nodes.len(), 2, "the selected track spans both frames");
        (selected, other, nodes)
    };

    session.execute(Command::SelectTrack {
        set,
        track: Some(selected),
    });
    filter_to_track(&mut session, set, selected);
    assert_eq!(
        visible_tracks(&session, set),
        grana_scene::Visibility::Tracks(TrackIds::new(vec![selected])),
        "the track filter hides the other track"
    );

    let removed = {
        let scene = session.scene().expect("the series opens");
        let object = scene.objects.get(set).expect("the tracked set stays");
        let node = object
            .tracks()
            .expect("the tracks stay")
            .set()
            .track(other)
            .expect("the other track exists")
            .nodes()
            .first()
            .copied()
            .expect("the other track holds a node");
        (node.time(), node.id())
    };
    session.execute(Command::DeleteObject {
        set,
        time: removed.0,
        object: removed.1,
    });
    settle(&mut session);

    {
        let scene = session.scene().expect("the series opens");
        let object = scene.objects.get(set).expect("the tracked set stays");
        let tracks = object.tracks().expect("the tracks stay").set();
        assert_eq!(
            scene.selection(),
            Some(Selection {
                set,
                item: Item::Track(selected),
            }),
            "the selection keeps its own track"
        );
        assert_eq!(
            object.visibility(),
            &grana_scene::Visibility::Tracks(TrackIds::new(vec![selected])),
            "the visibility keeps its own track"
        );
        assert!(object.visible_track(selected));
        assert!(!object.visible_track(other));
        assert!(
            !tracks.contains(other),
            "the track that lost its object is gone"
        );
        assert_eq!(
            tracks
                .track(selected)
                .expect("the selected track stays")
                .nodes()
                .iter()
                .map(|node| (node.time(), node.id()))
                .collect::<Vec<_>>(),
            nodes,
            "the selected track keeps its nodes"
        );
        assert_eq!(tracks.track_at(removed.0, removed.1), None);
    }

    session.execute(Command::Undo);
    {
        let scene = session.scene().expect("undo keeps the series open");
        let object = scene.objects.get(set).expect("undo keeps the tracked set");
        assert_eq!(
            scene.selection(),
            Some(Selection {
                set,
                item: Item::Track(selected),
            }),
            "a restored scene keeps the selected track"
        );
        assert_eq!(
            object.visibility(),
            &grana_scene::Visibility::Tracks(TrackIds::new(vec![selected])),
            "a restored scene keeps the track filter"
        );
        assert_eq!(
            object
                .tracks()
                .expect("undo restores the tracks")
                .set()
                .track_at(removed.0, removed.1),
            Some(other),
            "a restored scene keeps every track identity"
        );
    }
    session.execute(Command::Redo);
    assert_eq!(
        session
            .scene()
            .expect("redo keeps the series open")
            .selection(),
        Some(Selection {
            set,
            item: Item::Track(selected),
        }),
        "a redone deletion keeps the selected track"
    );
    assert_eq!(
        visible_tracks(&session, set),
        grana_scene::Visibility::Tracks(TrackIds::new(vec![selected])),
        "a redone deletion keeps the track filter"
    );

    session.execute(Command::Track(set));
    settle(&mut session);
    {
        let scene = session.scene().expect("the retrack keeps the series open");
        let object = scene
            .objects
            .get(set)
            .expect("the retrack keeps the tracked set");
        let tracks = object.tracks().expect("the retrack installs tracks").set();
        assert!(
            tracks.contains(selected),
            "a retrack inherits the id of the track it overlaps"
        );
        assert_eq!(
            scene.selection(),
            Some(Selection {
                set,
                item: Item::Track(selected),
            }),
            "a retrack keeps the selected track"
        );
        assert_eq!(
            object.visibility(),
            &grana_scene::Visibility::Tracks(TrackIds::new(vec![selected])),
            "a retrack keeps the track filter"
        );
        assert_eq!(
            tracks
                .track(selected)
                .expect("the inherited track exists")
                .nodes()
                .iter()
                .map(|node| (node.time(), node.id()))
                .collect::<Vec<_>>(),
            nodes,
            "the inherited track keeps its nodes"
        );
    }

    let project = Project::capture(
        session.scene().expect("the series opens"),
        session.measure(),
        Source::Synthetic {
            name: "tracks".to_string(),
        },
        view_state(),
        Vec::new(),
        Fingerprint::new([11; 32]),
    );
    let temp = Temp::new("suite-track-project");
    let path = temp.path().join("tracks.grana");
    project
        .write(&path, &AtomicBool::new(false), &mut |_, _| {})
        .expect("the track project writes");
    let loaded = Project::read(
        &path,
        SpillStore::memory(),
        &AtomicBool::new(false),
        &mut |_, _| {},
    )
    .expect("the track project reads");
    assert_eq!(
        loaded, project,
        "a project keeps track identities, selection and visibility"
    );
}

#[test]
fn undoes_a_computed_drift_correction() {
    let volume = support::spheres(
        Extent::new(64, 32, 32),
        Spacing::new(0.1, 0.1, 0.1),
        &[([26.0, 16.0, 16.0], 3.0), ([38.0, 16.0, 16.0], 5.0)],
        HIGH,
    );
    let mut session = Session::new();
    open_series(
        &mut session,
        "drift",
        VolumeSeries::new(vec![volume.clone(), volume], 1.0),
    );
    session.execute(Command::ComputeDrift);
    settle(&mut session);
    let drift = session
        .scene()
        .expect("the series opens")
        .drift(0)
        .cloned()
        .expect("the drift correction installs");
    assert_eq!(drift.frames(), 2, "the correction aligns both frames");
    session.execute(Command::Undo);
    assert!(
        session
            .scene()
            .expect("the series opens")
            .drift(0)
            .is_none(),
        "undo removes the computed drift correction"
    );
}

#[test]
fn choosing_the_set_a_panel_opens_on_is_not_an_edit() {
    let mut session = Session::new();
    open_series(&mut session, "selection", series());
    session.execute(Command::AddObject(ObjectKind::Spots));
    settle(&mut session);
    let set = session
        .scene()
        .expect("the series opens")
        .objects
        .iter()
        .next()
        .map(|set| set.id())
        .expect("the added set stays");
    let saved = session.document_hash();
    session.execute(Command::SetMeasureSet(Some(set)));
    assert_eq!(
        session.document_hash(),
        saved,
        "choosing the set a panel opens on leaves the document it was saved as alone"
    );
    let project = Project::capture(
        session.scene().expect("the series opens"),
        session.measure(),
        Source::Synthetic {
            name: "selection".to_string(),
        },
        view_state(),
        Vec::new(),
        Fingerprint::new([13; 32]),
    );
    assert_eq!(
        project.measure.set,
        Some(set.raw()),
        "the chosen set still travels with the project"
    );
}

fn last_surfaces(session: &Session) -> grana_scene::ObjectSetId {
    session
        .scene()
        .expect("the series opens")
        .objects
        .iter()
        .filter(|set| set.kind() == ObjectKind::Surfaces)
        .map(|set| set.id())
        .last()
        .expect("the object set is staged")
}

fn objects(session: &Session, set: grana_scene::ObjectSetId) -> usize {
    session
        .scene()
        .expect("the series opens")
        .objects
        .get(set)
        .and_then(|set| set.frame_shared(0))
        .map_or(0, |frame| frame.object_count())
}

fn settle(session: &mut Session) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.running() || !session.progress().is_empty() || session.pending() > 0 {
        assert!(Instant::now() < deadline, "the analysis never settled");
        session.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn round_trips_detected_surfaces_through_geff() {
    let temp = Temp::new("session-geff-surfaces");
    let path = temp.path().join("objects.geff");
    let mut session = Session::new();
    open_series(&mut session, "nuclei", series());
    session.execute(Command::SelectChannel(0));
    session.execute(Command::AddObject(ObjectKind::Surfaces));
    let set = last_surfaces(&session);
    session.execute(Command::SetObjectParams {
        set,
        params: ObjectParams::Surfaces(SurfaceParams::new(
            0.5,
            Reach::uniform(0.0),
            0.0,
            0.0,
            SurfaceFilter::new(0.0, 0.0, 0.0, 0.0),
        )),
    });
    session.execute(Command::Detect(set));
    settle(&mut session);
    assert_eq!(objects(&session, set), 2, "the two nuclei are detected");
    session
        .export_geff(set, &path)
        .expect("the surfaces export");
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.writing() {
        assert!(Instant::now() < deadline, "the graph export never finishes");
        session.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        grana_interop::geff::kind(&path).expect("the graph kind reads"),
        grana_interop::Kind::Surfaces
    );
    assert!(session.import_tracks(&path), "the shaped graph imports");
    settle(&mut session);
    let imported = session
        .scene()
        .expect("the series stays open")
        .objects
        .iter()
        .find(|object| object.kind() == ObjectKind::Surfaces && object.id() != set)
        .expect("the imported surface set lands");
    assert_eq!(
        imported
            .frame_shared(0)
            .map_or(0, |frame| frame.object_count()),
        2,
        "the imported graph restores both surfaces"
    );
    assert!(
        imported
            .frame_shared(0)
            .is_some_and(|frame| frame.geometry().is_ok()),
        "the restored surfaces carry their meshes"
    );
}

#[test]
fn imports_anisotropic_localizations_and_round_trips_them() {
    let temp = Temp::new("session-localizations");
    let path = temp.path().join("localizations.csv");
    std::fs::write(
        &path,
        "frame,\"x [nm]\",\"y [nm]\",\"z [nm]\",\"uncertainty_xy [nm]\",\"uncertainty_z [nm]\",\"intensity [photon]\"\n\
         0,1000,500,1600,20,40,3000\n\
         0,2000,1000,800,25,45,2000\n\
         1,1000,500,1600,20,40,2500\n",
    )
    .expect("the localization table writes");
    let volume = support::spheres(
        Extent::new(64, 32, 32),
        Spacing::new(0.1, 0.1, 0.1),
        &[([10.0, 5.0, 16.0], 4.0)],
        HIGH,
    );
    let mut session = Session::new();
    open_series(
        &mut session,
        "localizations",
        VolumeSeries::new(vec![volume.clone(), volume], 1.0),
    );
    assert!(session.import_localizations(&path), "the table imports");
    settle(&mut session);
    let scene = session.scene().expect("the series stays open");
    let set = scene
        .objects
        .iter()
        .find(|set| set.kind() == ObjectKind::Spots)
        .expect("the localization set lands")
        .id();
    let object = scene.objects.get(set).expect("the localization set stays");
    let frame = object.frame_shared(0).expect("the first frame lands");
    let spots = frame.spots().expect("the frame carries spots");
    assert_eq!(spots.len(), 2, "the first frame carries its two spots");
    assert_eq!(
        object.frames().count(),
        2,
        "the table spans both frames of the series"
    );
    let spot = spots.spots()[0];
    for (axis, expected) in spot.center().iter().zip([-2.2, -1.1, 0.0]) {
        assert!(
            (axis - expected).abs() < 1.0e-4,
            "the localization lands at {axis} instead of {expected}"
        );
    }
    for (axis, expected) in spot.sigma().iter().zip([0.02, 0.02, 0.04]) {
        assert!(
            (axis - expected).abs() < 1.0e-5,
            "the localization carries the precision {axis} instead of {expected}"
        );
    }
    assert!((spot.quality() - 3000.0).abs() < 1.0e-3);
    assert!(
        (spots
            .intensities()
            .object(0, 0)
            .expect("the localization is measured")
            .mean()
            - f32::from(HIGH))
        .abs()
            < 1.0,
        "the localization samples the voxel it lands on"
    );
    assert!(
        object
            .tracks()
            .is_some_and(|tracks| !tracks.set().is_empty()),
        "the imported localizations track across their frames"
    );
    let protocol = Protocol::capture(scene, &Measure::new(), None, Vec::new(), None)
        .expect("the localization scene captures");
    let text = protocol.to_toml().expect("the protocol serializes");
    assert!(
        text.contains("localizations.csv"),
        "the protocol records the localization table"
    );
    assert!(
        text.contains("kind = \"localizations\""),
        "the protocol names the localization source"
    );
    assert_eq!(
        Protocol::from_toml(&text).expect("the protocol parses"),
        protocol
    );
    let molecules = protocol.sets()[0]
        .source
        .molecules()
        .expect("the protocol carries the molecule parameters");
    assert_eq!(molecules.frames, [0, 1]);
    assert_eq!((molecules.pixel, molecules.blur), (10.0, 20.0));
    assert!(!molecules.projected && !molecules.clustered);
    let project = Project::capture(
        scene,
        &Measure::new(),
        Source::Synthetic {
            name: "localizations".to_string(),
        },
        view_state(),
        Vec::new(),
        Fingerprint::new([5; 32]),
    );
    let document = temp.path().join("localizations.grana");
    project
        .write(&document, &AtomicBool::new(false), &mut |_, _| {})
        .expect("the project writes");
    let loaded = Project::read(
        &document,
        SpillStore::memory(),
        &AtomicBool::new(false),
        &mut |_, _| {},
    )
    .expect("the project reads");
    assert_eq!(loaded, project);
}

#[test]
fn imports_imaris_filaments() {
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/imaris-filaments.ims");
    let mut session = Session::new();
    load(&mut session, fixture);
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.scene().is_none() {
        assert!(Instant::now() < deadline, "the Imaris fixture never opens");
        session.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    let scene = session.scene().expect("the fixture opens");
    let sets = scene.objects.iter().collect::<Vec<_>>();
    assert_eq!(sets.len(), 1);
    let set = sets[0];
    assert_eq!(set.kind(), grana_scene::ObjectKind::Filaments);
    let frame = set
        .frame_shared(0)
        .expect("the filament holds its first frame");
    let grana_scene::ObjectFrame::Filaments(filaments) = frame.as_ref() else {
        panic!("the frame holds filaments");
    };
    assert_eq!(filaments.object_count(), 1);
    let statistics = filaments.object(0).expect("the filament is measured");
    assert!((statistics.length() - 4.0).abs() <= 1.0e-5);
    assert_eq!(statistics.nodes(), 3);
    assert_eq!(statistics.terminals(), 2);
    assert_eq!(statistics.junctions(), 0);
    assert_eq!(
        filaments
            .intensities()
            .object(0, 0)
            .expect("the filament is measured")
            .mean(),
        5000.0
    );
    assert!(session.import().is_empty());
}

#[test]
fn measures_imported_objects_where_their_voxels_are() {
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/imaris-no-statistics.ims");
    let mut session = Session::new();
    load(&mut session, fixture);
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.scene().is_none() {
        assert!(Instant::now() < deadline, "the Imaris fixture never opens");
        session.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    let message = session
        .message()
        .map(|message| message.text().to_string())
        .unwrap_or_default();
    assert!(
        message.contains("at level 0"),
        "the import names the level it measured: {message}"
    );
    let scene = session.scene().expect("the fixture opens");
    let mut measured = Vec::new();
    for set in scene.objects.iter() {
        let frame = set
            .frame_shared(0)
            .expect("the imported set holds its first frame");
        assert_eq!(
            frame.level(),
            0,
            "a small object is measured at the level it fits"
        );
        let table = match frame.as_ref() {
            grana_scene::ObjectFrame::Spots(set) => set.intensities(),
            grana_scene::ObjectFrame::Surfaces(set) => set.intensities(),
            _ => panic!("the fixture imports spots and surfaces"),
        };
        for object in 0..table.objects() {
            let statistics = table
                .object(object, 0)
                .expect("the fixture measures every object");
            measured.push(statistics.sum() / f64::from(statistics.mean()));
        }
    }
    measured.sort_by(f64::total_cmp);
    assert_eq!(
        measured,
        [8.0, 24.0],
        "every object is measured from every voxel inside it"
    );
}

fn view_state() -> ViewState {
    ViewState {
        camera: CameraState {
            pivot: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            distance: 10.0,
            fov_y: 0.6,
            projection: grana_display::CameraProjection::Perspective,
            aperture: 0.0,
            focus: 10.0,
            slice: None,
        },
        timeline: Timeline::default(),
        export: Export::NATIVE,
    }
}

#[test]
fn undoes_and_replays_object_edits() {
    let mut session = Session::new();
    open_series(&mut session, "edits", series());
    let before = session.scene().expect("the series opens").objects.len();
    session.execute(Command::AddObject(ObjectKind::Spots));
    let set = session
        .scene()
        .expect("the series opens")
        .objects
        .iter()
        .last()
        .expect("the added set exists")
        .id();
    let original = session
        .scene()
        .expect("the series opens")
        .objects
        .get(set)
        .expect("the added set exists")
        .color();
    let edited = [0.2, 0.4, 0.8];
    session.execute(Command::SetObjectColor { set, color: edited });
    assert_eq!(
        session
            .scene()
            .expect("the series opens")
            .objects
            .get(set)
            .expect("the added set exists")
            .color(),
        edited
    );
    session.execute(Command::Undo);
    assert_eq!(
        session
            .scene()
            .expect("the series opens")
            .objects
            .get(set)
            .expect("the added set exists")
            .color(),
        original
    );
    session.execute(Command::Redo);
    assert_eq!(
        session
            .scene()
            .expect("the series opens")
            .objects
            .get(set)
            .expect("the added set exists")
            .color(),
        edited
    );
    session.execute(Command::Undo);
    session.execute(Command::Undo);
    assert_eq!(
        session.scene().expect("the series opens").objects.len(),
        before
    );
    assert!(session.history().undo.is_none());
    let annotations = session.scene().expect("the series opens").annotations.len();
    session.execute(Command::AddPoint {
        at: [1.0, 2.0, 3.0],
    });
    session.execute(Command::AddDistance {
        from: [0.0, 0.0, 0.0],
        to: [2.0, 0.0, 0.0],
    });
    session.execute(Command::RemoveAnnotation(annotations));
    session.execute(Command::Undo);
    assert_eq!(
        session.scene().expect("the series opens").annotations.len(),
        annotations + 2,
        "undoing a removal keeps the annotation it restored and the one added beside it"
    );
}

#[test]
fn samples_a_measurement_point_when_it_is_added() {
    let mut session = Session::new();
    open_series(&mut session, "points", series());
    let at = session
        .scene()
        .expect("the series opens")
        .dataset
        .pyramid()
        .level(0)
        .voxel_center([26.0, 16.0, 16.0]);
    session.execute(Command::AddPoint { at });
    let scene = session.scene().expect("the series opens");
    let index = scene
        .annotations
        .selected()
        .expect("the added point is selected");
    let sample = scene
        .annotations
        .get(index)
        .and_then(|annotation| annotation.sample(scene.time()))
        .expect("the added point samples its frame");
    assert_eq!(sample.context(), scene.sampling_context(scene.time()));
    let mean = sample
        .channels()
        .first()
        .copied()
        .flatten()
        .map(|statistics| statistics.mean())
        .expect("the sphere holds data");
    assert!(
        (mean - f32::from(HIGH)).abs() < 1.0e-3,
        "the point reads the intensity of the sphere it sits in: {mean}"
    );
    session.execute(Command::SamplePoint { index });
    let scene = session.scene().expect("the series opens");
    assert!(
        scene
            .annotations
            .get(index)
            .is_some_and(|annotation| annotation.sample(scene.time()).is_some()),
        "sampling again keeps the cached statistics"
    );
}

#[test]
fn samples_a_profile_under_the_context_of_its_frame() {
    let mut session = Session::new();
    open_series(&mut session, "profiles", tracked_series());
    session.execute(Command::SetTime(1));
    let level = session
        .scene()
        .expect("the series opens")
        .dataset
        .pyramid()
        .level(0);
    session.execute(Command::AddDistance {
        from: level.voxel_center([22.0, 16.0, 16.0]),
        to: level.voxel_center([30.0, 16.0, 16.0]),
    });
    let index = session
        .scene()
        .expect("the series opens")
        .annotations
        .selected()
        .expect("the added distance is selected");
    session.execute(Command::SetTime(0));
    session.execute(Command::SampleProfile { index });
    let scene = session.scene().expect("the series opens");
    let context = scene
        .annotations
        .get(index)
        .and_then(|annotation| annotation.profile())
        .map(|profile| profile.context())
        .expect("the distance annotation samples a profile");
    assert_eq!(
        context.frame(),
        1,
        "a profile samples the frame its annotation stands on"
    );
    assert_eq!(
        context,
        scene.sampling_context(1),
        "a profile binds the context of the frame it sampled"
    );
    session.execute(Command::ComputeDrift);
    settle(&mut session);
    session.execute(Command::SetDriftOffset {
        time: 1,
        offset: [0.3, 0.0, 0.0],
    });
    let scene = session.scene().expect("the series opens");
    assert_ne!(
        context,
        scene.sampling_context(1),
        "a drift correction that moves a frame makes its profile stale"
    );
    session.execute(Command::SetDriftOffset {
        time: 1,
        offset: [0.0; 3],
    });
    let scene = session.scene().expect("the series opens");
    assert_eq!(
        context,
        scene.sampling_context(1),
        "a drift correction that moves nothing keeps the profile fresh"
    );
}

#[test]
fn undoes_a_named_view_with_its_timeline() {
    let mut session = Session::new();
    open_series(&mut session, "views", series());
    let saved = view_state();
    session.observe_view(saved.clone());
    session.execute(Command::SaveView);
    assert_eq!(session.views().len(), 1, "the view joins the document");
    session.execute(Command::SetTimelineFps(12));
    assert_eq!(session.timeline().fps(), 12);
    let later = ViewState {
        timeline: Timeline::new(12, 10.0),
        camera: CameraState {
            yaw: 0.9,
            ..saved.camera
        },
        ..view_state()
    };
    session.observe_view(later.clone());
    session.execute(Command::ApplyView(0));
    assert_eq!(
        session.history().undo,
        Some(grana_session::Action::NamedView),
        "applying a view is an undoable edit"
    );
    assert_eq!(session.timeline().fps(), saved.timeline.fps());
    let applied = session
        .take_view()
        .expect("the applied view reaches the renderer");
    assert_eq!(applied.camera.yaw, saved.camera.yaw);
    session.observe_view(applied);
    session.execute(Command::Undo);
    assert_eq!(
        session.timeline().fps(),
        12,
        "undo restores the timeline the view replaced"
    );
    let restored = session
        .take_view()
        .expect("undo returns the camera the view replaced");
    assert_eq!(restored.camera.yaw, later.camera.yaw);
    session.observe_view(restored);
    session.execute(Command::Redo);
    assert_eq!(session.timeline().fps(), saved.timeline.fps());
    let reapplied = session.take_view().expect("redo applies the view again");
    assert_eq!(reapplied.camera.yaw, saved.camera.yaw);
    session.execute(Command::Undo);
    session.execute(Command::Undo);
    assert_eq!(session.timeline().fps(), 30, "the frame rate reverts too");
    session.execute(Command::Undo);
    assert!(session.views().is_empty(), "undo drops the saved view");
    session.execute(Command::Redo);
    assert_eq!(session.views().len(), 1, "redo saves the view again");
    let posed = ViewState {
        camera: CameraState {
            yaw: 1.4,
            ..saved.camera
        },
        ..saved
    };
    session.observe_view(posed.clone());
    session.execute(Command::SaveView);
    assert_eq!(session.views().len(), 2);
    let elsewhere = ViewState {
        camera: CameraState {
            yaw: -0.6,
            ..posed.camera
        },
        ..posed
    };
    session.observe_view(elsewhere.clone());
    session.execute(Command::ApplyView(1));
    assert_eq!(
        session.history().undo,
        Some(grana_session::Action::NamedView),
        "a view that only moves the camera edits the document too"
    );
    let moved = session
        .take_view()
        .expect("the applied camera reaches the renderer");
    assert_eq!(moved.camera.yaw, posed.camera.yaw);
    session.observe_view(moved);
    session.execute(Command::Undo);
    let back = session
        .take_view()
        .expect("undo returns the camera the view replaced");
    assert_eq!(back.camera.yaw, elsewhere.camera.yaw);
}

fn oriented_region() -> Region {
    Region::new(
        Vec3::new(0.5, -0.25, 0.75),
        [
            Vec3::new(1.0, 0.0, 1.0).normalize(),
            Vec3::Y,
            Vec3::new(-1.0, 0.0, 1.0).normalize(),
        ],
        Vec3::new(3.0, 2.5, 4.0),
    )
}
#[test]
fn round_trips_a_project() {
    let volume = support::spheres(
        Extent::new(16, 16, 8),
        Spacing::new(1.0, 1.0, 1.0),
        &[([8.0, 8.0, 4.0], 3.0)],
        HIGH,
    );
    let mut scene = Scene::new(Dataset::synthetic("fixture", volume.pyramid()));
    let spots = scene.add_object(ObjectKind::Spots, 0);
    scene.install(
        spots,
        0,
        ObjectFrame::from_spots(spot_set(
            0,
            vec![
                Spot::new([0.0, 0.0, 0.0], 1.0, 0.5),
                Spot::new([1.0, 0.0, 0.0], 1.0, 0.5),
            ],
            IntensityTable::new(
                1,
                vec![Some(SampleStatistics::new(500.0, 500.0, 500.0, 0.0, 500.0)); 2],
            ),
        )),
    );
    let visibility = grana_scene::Visibility::Objects(grana_object::ObjectIds::block(
        grana_object::ObjectId::FIRST,
        1,
    ));
    assert!(
        scene.objects.set_visibility(spots, visibility.clone()),
        "a statistics filter excludes the second spot"
    );
    let grouping = grana_measure::Grouping::Quantile(
        grana_measure::Quantile::new(grana_measure::Measurement::Diameter, 3)
            .expect("three classes bin the diameters"),
    );
    scene.set_grouping(spots, grouping.clone());
    scene
        .restore(scene.state())
        .expect("a scene restores its own state");
    assert_eq!(
        scene
            .objects
            .get(spots)
            .map(grana_scene::ObjectSet::visibility),
        Some(&visibility),
        "a restored scene keeps the objects its filters excluded"
    );
    scene.annotations.add_point([0.1, 0.2, 0.3], Some(0));
    let line = grana_profile::Line::new([0.0, 0.0, 0.0], [2.0, 0.0, 0.0]);
    let distance = scene
        .annotations
        .add_distance(line.from(), line.to(), Some(0));
    assert!(
        scene.annotations.set_profile(
            distance,
            Some(grana_profile::Profile::new(
                line,
                0.5,
                vec!["fixture".to_string()],
                vec![
                    grana_profile::Sample::new(0.0, vec![1.0]),
                    grana_profile::Sample::new(0.5, vec![2.0]),
                ],
                grana_scene::SampleContext::new(1, 0x1234_5678_9abc_def0),
            )),
        ),
        "the distance annotation holds the sampled profile"
    );
    scene.set_volume_mode(0, grana_volume::VolumeMode::Isosurface);
    scene.set_isovalue(0, 0.35);
    let other = scene.add_object(ObjectKind::Spots, 0);
    scene.install(
        other,
        0,
        ObjectFrame::from_spots(spot_set(
            0,
            vec![Spot::new([2.0, 0.0, 0.0], 1.0, 0.5)],
            IntensityTable::new(1, vec![None]),
        )),
    );
    let mut measure = Measure::new();
    measure.select(spots, &scene);
    measure.set_target(Some(other), &scene);
    measure.set_view(grana_measure::MeasureView::Ripley);
    let shells = scene.add_object(ObjectKind::Surfaces, 0);
    scene
        .objects
        .get_mut(shells)
        .expect("the set exists")
        .set_params(ObjectParams::Surfaces(SurfaceParams::new(
            0.4,
            Reach::new(0.3, 0.9),
            0.5,
            1.5,
            SurfaceFilter::new(0.2, 0.3, 0.4, 0.1),
        )));
    let mut view = view_state();
    view.camera.yaw = 0.55;
    view.camera.distance = 12.0;
    let project = Project::capture(
        &scene,
        &measure,
        Source::Synthetic {
            name: "fixture".to_string(),
        },
        view.clone(),
        vec![NamedView::new("Overview", view.clone())],
        Fingerprint::new([7; 32]),
    );
    let temp = Temp::new("suite-project");
    let path = temp.path().join("scene.grana");
    let mut steps = 0;
    project
        .write(&path, &AtomicBool::new(false), &mut |_, _| steps += 1)
        .expect("the project writes");
    assert!(steps > 0, "the save reports its steps");
    let loaded = Project::read(
        &path,
        SpillStore::memory(),
        &AtomicBool::new(false),
        &mut |_, _| {},
    )
    .expect("the project reads");
    assert_eq!(loaded, project);
    assert_eq!(loaded.measure.set, Some(spots.raw()));
    assert_eq!(loaded.measure.target, Some(other.raw()));
    assert_eq!(loaded.measure.view, grana_measure::MeasureView::Ripley);
    assert_eq!(
        loaded.scene.sets[0].grouping, grouping,
        "a project keeps the rule that maps rows to class codes"
    );
    assert_ne!(
        loaded.scene.sets[0].visibility,
        grana_scene::Visibility::All,
        "a project keeps the objects its statistics filters exclude"
    );
    assert_eq!(
        loaded
            .scene
            .annotations
            .entries
            .iter()
            .find_map(|annotation| annotation.profile().map(|profile| profile.context())),
        Some(grana_scene::SampleContext::new(1, 0x1234_5678_9abc_def0)),
        "a project keeps the frame and the context a profile sampled"
    );
}

#[test]
fn replays_a_captured_protocol() {
    let volume = support::spheres(
        Extent::new(16, 16, 8),
        Spacing::new(1.0, 1.0, 1.0),
        &[([8.0, 8.0, 4.0], 3.0)],
        HIGH,
    );
    let mut scene = Scene::new(Dataset::synthetic("fixture", volume.pyramid()));
    let region = oriented_region();
    scene.set_region(region);
    let spots = scene.add_object(ObjectKind::Spots, 0);
    let set = scene.objects.get_mut(spots).expect("the set exists");
    let params = ObjectParams::Spots(SpotParams::new(Reach::new(0.6, 1.8), 0.1));
    set.set_params(params);
    set.set_color([0.2, 0.4, 0.8]);
    scene.set_label_export(
        spots,
        Some(grana_scene::LabelExport::new("/fixture.ome.zarr", 1, 5)),
    );
    scene.set_volume_mode(0, grana_volume::VolumeMode::Maximum);
    let view = ViewSpec::of(&view_state(), 0);
    let named = NamedViewSpec::of("Overview", view.clone());
    let protocol = Protocol::capture(
        &scene,
        &Measure::new(),
        Some(view),
        vec![named.clone()],
        None,
    )
    .expect("the scene captures");
    let text = protocol.to_toml().expect("the protocol serializes");
    let restored = Protocol::from_toml(&text).expect("the protocol parses");
    assert_eq!(restored, protocol);
    assert_eq!(restored.label_images().len(), 1);
    assert_eq!(restored.views(), [named]);
    assert_eq!(
        restored.snapshot().expect("the protocol snapshots").views(),
        ["Overview"]
    );
    let mut broken: toml::Value = toml::from_str(&text).expect("the protocol is toml");
    broken["snapshot"]["views"][0] = toml::Value::String("Missing".to_string());
    assert!(
        Protocol::from_toml(&toml::to_string(&broken).expect("the protocol serializes")).is_err(),
        "a snapshot rejects a view the protocol does not carry"
    );
    let mut filmed: toml::Value = toml::from_str(&text).expect("the protocol is toml");
    let snapshot = filmed["snapshot"]
        .as_table_mut()
        .expect("the protocol snapshots");
    snapshot.insert("movies".to_string(), toml::Value::Boolean(true));
    snapshot.insert("sequences".to_string(), toml::Value::Boolean(true));
    let filmed = Protocol::from_toml(&toml::to_string(&filmed).expect("the protocol serializes"))
        .expect("a snapshot films its views");
    let snapshot = filmed.snapshot().expect("the protocol snapshots");
    assert!(
        snapshot.movies() && snapshot.sequences(),
        "a snapshot records that it films and frames its views"
    );
    let mut staged_scene = Scene::new(Dataset::synthetic("fixture", volume.pyramid()));
    let staged = restored
        .stage(&mut staged_scene)
        .expect("the protocol stages");
    assert!(
        staged
            .steps()
            .iter()
            .any(|step| matches!(step, grana_protocol::Step::Labels { .. })),
        "the protocol stages the label image export"
    );
    assert_eq!(staged_scene.region, region);
    assert_eq!(
        staged_scene.channels[0].volume().mode(),
        grana_volume::VolumeMode::Maximum,
        "the protocol stages the volume mode"
    );
    let staged = staged_scene
        .objects
        .get(staged.sets()[0])
        .expect("the staged set exists");
    assert_eq!(staged.kind(), ObjectKind::Spots);
    assert_eq!(staged.color(), [0.2, 0.4, 0.8]);
    assert_eq!(
        staged.params(),
        params,
        "the protocol keeps the depth reach of the spots"
    );
}

#[test]
fn replays_an_analysis_box_that_still_covers_the_dataset() {
    let volume = support::spheres(
        Extent::new(16, 16, 8),
        Spacing::new(1.0, 1.0, 1.0),
        &[([4.0, 4.0, 2.0], 2.0), ([12.0, 12.0, 6.0], 2.0)],
        HIGH,
    );
    let mut scene = Scene::new(Dataset::synthetic("fixture", volume.pyramid()));
    let half = 0.5 * scene.dataset.world_size();
    let spots = scene.add_object(ObjectKind::Spots, 0);
    scene
        .objects
        .get_mut(spots)
        .expect("the set exists")
        .set_params(ObjectParams::Spots(SpotParams::new(
            Reach::uniform(0.5),
            0.1,
        )));
    let protocol = Protocol::capture(&scene, &Measure::new(), None, Vec::new(), None)
        .expect("a scene without an analysis box captures");
    let restored = Protocol::from_toml(
        &protocol
            .to_toml()
            .expect("the protocol serializes the missing analysis box"),
    )
    .expect("the protocol parses");
    assert!(
        restored.region().is_none(),
        "a disabled analysis box stays out of the protocol"
    );
    let mut staged = Scene::new(Dataset::synthetic("fixture", volume.pyramid()));
    restored.stage(&mut staged).expect("the protocol stages");
    assert_eq!(staged.region, Region::full(-half, half));
    assert_eq!(staged.measure_bounds(), (-half, half));
}

#[test]
fn navigates_a_plate_field_by_field() {
    let temp = Temp::new("suite-plate-session");
    let root = temp.path().join("assay.ome.zarr");
    support::plate(&root);
    let mut session = Session::new();
    load(&mut session, root.clone());
    open_field(&mut session, Extent::new(8, 6, 4));
    {
        let plate = session.plate().expect("the plate is browsable");
        assert_eq!((plate.plate.rows(), plate.plate.columns()), (1, 2));
        assert_eq!(plate.plate.len(), 2);
        assert_eq!(
            plate
                .selected_well()
                .expect("the field lies in a well")
                .label(),
            "A1"
        );
    }
    session.execute(Command::SelectField(1));
    open_field(&mut session, Extent::new(12, 10, 6));
    session.execute(Command::AddObject(ObjectKind::Spots));
    assert!(session.dirty(), "an edit leaves the field unsaved");
    session.execute(Command::SelectField(0));
    open_field(&mut session, Extent::new(8, 6, 4));
    assert!(!session.dirty(), "the untouched field stays saved");
    session.execute(Command::SelectField(1));
    open_field(&mut session, Extent::new(12, 10, 6));
    assert!(
        session.dirty(),
        "a field keeps its unsaved work after switching away and back"
    );
    {
        let plate = session.plate().expect("the plate keeps its layout");
        assert_eq!(plate.selected, 1);
        assert_eq!(
            plate
                .selected_well()
                .expect("the field lies in a well")
                .label(),
            "A2"
        );
    }
    let first = preview(&mut session, 0);
    assert_eq!(
        first.size(),
        [8, 6],
        "a preview never stretches past its level"
    );
    assert!(
        first.pixels().chunks(4).any(|pixel| pixel[2] > pixel[0]),
        "the preview carries the blue channel tint"
    );
    session.execute(Command::SelectField(0));
    open_field(&mut session, Extent::new(8, 6, 4));
    assert_eq!(
        preview(&mut session, 1).size(),
        [12, 10],
        "switching fields keeps the plate previews"
    );
    let montage = temp.path().join("plate.png");
    assert!(session.export_plate_montage(montage.clone()));
    let deadline = Instant::now() + Duration::from_secs(30);
    while session.writing() {
        assert!(Instant::now() < deadline, "the montage never finished");
        session.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    let sheet = grana_raster::read(&montage).expect("the montage reads back");
    assert!(
        sheet.width() > 2 * 192 && sheet.height() > 144,
        "the montage lays the two wells side by side"
    );
    match session.begin_load(root.clone()) {
        grana_session::Transfer::Held(held) => {
            assert_eq!(held.len(), 1, "one cached field carries unsaved work");
            assert_eq!(held[0].series, 1, "the held work belongs to well A2");
            assert!(held[0].savable, "a plate field records into a project");
        }
        _ => panic!("the unsaved analysis of the well cache blocks the replacement"),
    }
    assert_eq!(
        session.scene().map(|scene| scene.dataset.extent()),
        Some(Extent::new(8, 6, 4)),
        "a blocked replacement keeps the open field"
    );
    let project = temp.path().join("A2.grana");
    assert!(session.save_field(1, project.clone()));
    while session.transferring() {
        assert!(
            Instant::now() < deadline,
            "the field project never finished"
        );
        session.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(session.held().is_empty(), "saving the field clears it");
    let saved = Project::read(
        &project,
        SpillStore::memory(),
        &AtomicBool::new(false),
        &mut |_, _| {},
    )
    .expect("the saved field reads back");
    assert_eq!(
        saved.scene.sets.len(),
        1,
        "the project holds the well A2 set"
    );
    assert_eq!(
        saved.source,
        Source::File {
            name: "field".to_string(),
            path: root.clone(),
            series: 1,
        },
        "the project records the well the field belongs to"
    );
    session.execute(Command::SelectField(1));
    open_field(&mut session, Extent::new(12, 10, 6));
    session.execute(Command::AddObject(ObjectKind::Spots));
    assert!(session.dirty(), "the reopened well holds unsaved work");
    session.execute(Command::SelectField(0));
    open_field(&mut session, Extent::new(8, 6, 4));
    rewrite_field(&root.join("A/2/1"), Extent::new(12, 10, 6));
    session.execute(Command::SelectField(1));
    open_field(&mut session, Extent::new(12, 10, 6));
    let stale = session.held();
    assert_eq!(
        stale.len(),
        1,
        "the changed well sets its unsaved analysis aside"
    );
    assert_eq!(stale[0].series, 1, "the kept work belongs to well A2");
    assert!(stale[0].savable, "a plate field records into a project");
    let kept = temp.path().join("A2-stale.grana");
    assert!(session.save_field(1, kept.clone()));
    while session.transferring() {
        assert!(
            Instant::now() < deadline,
            "the set aside analysis never finished"
        );
        session.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        session.held().is_empty(),
        "saving the set aside analysis clears it"
    );
    let stale = Project::read(
        &kept,
        SpillStore::memory(),
        &AtomicBool::new(false),
        &mut |_, _| {},
    )
    .expect("the set aside analysis reads back");
    assert_eq!(
        stale.scene.sets.len(),
        2,
        "the set aside project holds every set of well A2"
    );
    assert!(
        matches!(session.begin_load(root), grana_session::Transfer::Started),
        "the replacement starts once the cache records every field"
    );
}

#[test]
fn paints_erases_and_undoes_a_voxel_mask() {
    let mut session = Session::new();
    open_series(&mut session, "masking", series());
    session.execute(Command::SelectChannel(0));
    session.execute(Command::AddObject(ObjectKind::Surfaces));
    let set = last_surfaces(&session);
    session.execute(Command::SetObjectParams {
        set,
        params: ObjectParams::Surfaces(SurfaceParams::new(
            0.5,
            Reach::uniform(0.0),
            0.0,
            0.0,
            SurfaceFilter::new(0.0, 0.0, 0.0, 0.0),
        )),
    });
    session.execute(Command::Detect(set));
    settle(&mut session);
    assert_eq!(objects(&session, set), 2, "the two nuclei are detected");
    let anchors = frame_anchors(&session, set);
    let volume = frame_volume(&session, set);

    session.execute(Command::PaintMask {
        set,
        frame: 0,
        anchor: anchors[0],
        tool: MaskTool::Brush,
        mode: MaskMode::Remove,
        radius: 0.25,
        tolerance: 0.0,
        points: vec![anchors[0].position()],
    });
    settle(&mut session);
    let masked = masked_set(&session, set);
    assert!(
        frame_volume(&session, masked) < volume,
        "the eraser removes voxels from the painted surface"
    );

    session.execute(Command::PaintMask {
        set: masked,
        frame: 0,
        anchor: anchors[1],
        tool: MaskTool::Wand,
        mode: MaskMode::Remove,
        radius: 0.0,
        tolerance: 0.05,
        points: vec![anchors[1].position()],
    });
    settle(&mut session);
    assert_eq!(
        objects(&session, masked),
        1,
        "the wand erases the connected surface it starts in"
    );

    session.execute(Command::Undo);
    assert_eq!(
        objects(&session, masked_set(&session, set)),
        2,
        "undo restores the erased surface"
    );

    session.execute(Command::CaptureProtocol);
    let protocol = session.protocol().expect("the protocol captures");
    assert!(
        protocol.summary().contains("mask strokes"),
        "the protocol records the painted strokes"
    );

    let scene = session.scene().expect("the series opens");
    let project = Project::capture(
        scene,
        session.measure(),
        Source::Synthetic {
            name: "masking".to_string(),
        },
        view_state(),
        Vec::new(),
        Fingerprint::new([9; 32]),
    );
    let temp = Temp::new("suite-mask-project");
    let path = temp.path().join("mask.grana");
    project
        .write(&path, &AtomicBool::new(false), &mut |_, _| {})
        .expect("the mask project writes");
    let loaded = Project::read(
        &path,
        SpillStore::memory(),
        &AtomicBool::new(false),
        &mut |_, _| {},
    )
    .expect("the mask project reads");
    assert_eq!(loaded, project, "the painted strokes survive a project");
}

fn frame_anchors(session: &Session, set: grana_scene::ObjectSetId) -> Vec<ObjectAnchor> {
    let surfaces = surfaces_of(session, set);
    surfaces
        .objects()
        .iter()
        .map(|statistics| ObjectAnchor::new(statistics.centroid(), statistics.bounds()))
        .collect()
}

fn frame_volume(session: &Session, set: grana_scene::ObjectSetId) -> u64 {
    surfaces_of(session, set)
        .objects()
        .iter()
        .map(|statistics| statistics.voxel_count())
        .sum()
}

fn surfaces_of(session: &Session, set: grana_scene::ObjectSetId) -> grana_object::SurfaceSet {
    let scene = session.scene().expect("the series opens");
    let frame = scene
        .objects
        .get(set)
        .and_then(|object| object.frame_shared(0))
        .expect("the object set holds a frame");
    match frame.as_ref() {
        ObjectFrame::Surfaces(surfaces) => surfaces.clone(),
        _ => panic!("the object set holds surfaces"),
    }
}

fn masked_set(session: &Session, source: grana_scene::ObjectSetId) -> grana_scene::ObjectSetId {
    session
        .scene()
        .expect("the series opens")
        .objects
        .iter()
        .find(|set| {
            set.provenance()
                .masking()
                .is_some_and(|(masked, _)| masked == source)
        })
        .map(|set| set.id())
        .expect("the mask edits derive an object set")
}

fn open_field(session: &mut Session, extent: Extent) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        session.poll();
        if session
            .scene()
            .is_some_and(|scene| scene.dataset.extent() == extent)
        {
            return;
        }
        assert!(Instant::now() < deadline, "the field never opened");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn preview(session: &mut Session, series: usize) -> grana_raster::Bitmap {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        session.poll();
        if let Some(bitmap) = session
            .plate()
            .and_then(|plate| plate.thumbnail(series))
            .cloned()
        {
            return bitmap;
        }
        assert!(Instant::now() < deadline, "the plate preview never arrived");
        std::thread::sleep(Duration::from_millis(2));
    }
}
#[test]
fn marks_edits_unsaved_and_recovers_an_autosaved_analysis() {
    let temp = Temp::new("grana-recovery");
    let root = temp.path().join("recovery");
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/imaris-filaments.ims");
    let mut session = Session::new();
    session.attach_recovery_at(root.clone());
    load(&mut session, fixture);
    wait_for_scene(&mut session, 1);
    assert!(
        !session.dirty(),
        "a freshly opened dataset carries no unsaved work"
    );
    settle(&mut session);
    let original = session
        .scene()
        .expect("the fixture opens")
        .dataset
        .spacing();
    let calibration = session
        .scene()
        .expect("the fixture opens")
        .dataset
        .pyramid()
        .calibration();
    while let Some(set) = session
        .scene()
        .and_then(|scene| scene.objects.iter().next())
        .map(|set| set.id())
    {
        session.execute(Command::RemoveObject(set));
    }
    session.execute(Command::SetVoxelSize {
        spacing: Spacing::new(0.42, 0.42, 1.2),
        retention: Retention::Results,
    });
    assert_eq!(
        session
            .scene()
            .expect("the fixture opens")
            .dataset
            .spacing(),
        Spacing::new(0.42, 0.42, 1.2),
        "the calibration reaches the dataset"
    );
    let recorded = calibration.measured();
    assert_eq!(
        session
            .scene()
            .expect("the fixture opens")
            .dataset
            .pyramid()
            .calibration(),
        if recorded {
            calibration
        } else {
            Calibration::Declared
        },
        "editing the voxel size keeps a measured provenance and declares an unmeasured one"
    );
    session.execute(Command::Undo);
    assert_eq!(
        session
            .scene()
            .expect("the fixture opens")
            .dataset
            .spacing(),
        original,
        "undo restores the previous voxel size"
    );
    session.execute(Command::Redo);
    assert_eq!(
        session
            .scene()
            .expect("the fixture opens")
            .dataset
            .spacing(),
        Spacing::new(0.42, 0.42, 1.2),
        "redo reapplies the calibration"
    );
    assert_eq!(
        session
            .scene()
            .expect("the fixture opens")
            .dataset
            .pyramid()
            .calibration(),
        if recorded {
            calibration
        } else {
            Calibration::Declared
        },
        "redoing the voxel size keeps the provenance of the calibration"
    );
    session.execute(Command::SetChannelOpacity {
        channel: 0,
        opacity: 0.4,
    });
    assert!(session.dirty(), "an edit leaves the analysis unsaved");
    assert!(session.autosave(view_state()), "the autosave starts");
    let deadline = Instant::now() + Duration::from_secs(120);
    while session.recovery().is_none() {
        assert!(Instant::now() < deadline, "the autosave never finishes");
        session.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(session.dirty(), "an autosave does not pass for a save");

    let tampered_root = temp.path().join("tampered");
    std::fs::create_dir_all(&tampered_root).expect("the tampered store is created");
    for name in ["snapshot.grana", "recovery.toml"] {
        std::fs::copy(root.join(name), tampered_root.join(name)).expect("the recovery copies");
    }
    let record = std::fs::read_to_string(tampered_root.join("recovery.toml"))
        .expect("the recovery record reads");
    let record = record.replace("imaris-filaments", "another-dataset");
    std::fs::write(tampered_root.join("recovery.toml"), record)
        .expect("the recovery record is patched");
    let mut tampered = Session::new();
    tampered.attach_recovery_at(tampered_root);
    assert!(tampered.recovery().is_some(), "the patched record parses");
    tampered.execute(Command::RecoverAnalysis);
    let deadline = Instant::now() + Duration::from_secs(30);
    while tampered.message().is_none() {
        assert!(Instant::now() < deadline, "the mismatch is never reported");
        tampered.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        tampered.scene().is_none(),
        "a record that names another dataset recovers nothing"
    );
    assert!(
        tampered.recovery().is_none(),
        "a mismatched recovery is discarded"
    );

    let unreadable_root = temp.path().join("unreadable");
    std::fs::create_dir_all(&unreadable_root).expect("the unreadable store is created");
    for name in ["snapshot.grana", "recovery.toml"] {
        std::fs::copy(root.join(name), unreadable_root.join(name)).expect("the recovery copies");
    }
    std::fs::write(unreadable_root.join("recovery.toml"), b"[[[")
        .expect("the recovery record is broken");
    let mut unreadable = Session::new();
    unreadable.attach_recovery_at(unreadable_root.clone());
    assert!(
        unreadable.recovery().is_none(),
        "a record that cannot be read recovers nothing"
    );
    assert!(
        unreadable_root.join("snapshot.grana").exists(),
        "a record that cannot be read keeps the snapshot beside it"
    );

    let mut recovered = Session::new();
    recovered.attach_recovery_at(root);
    let offered = recovered.recovery().expect("the recovery is offered");
    assert_eq!(offered.name, "imaris-filaments");
    recovered.execute(Command::RecoverAnalysis);
    wait_for_scene(&mut recovered, 1);
    assert!(
        recovered.dirty(),
        "recovered work is unsaved until it is saved again"
    );
    assert!(
        recovered.project().is_none(),
        "a recovered analysis carries no project path to overwrite"
    );
    assert_eq!(
        recovered.scene().expect("the fixture opens").channels[0].opacity,
        0.4,
        "the recovered analysis keeps its display state"
    );
    assert_eq!(
        recovered
            .scene()
            .expect("the fixture opens")
            .dataset
            .spacing(),
        Spacing::new(0.42, 0.42, 1.2),
        "the recovered analysis restores the calibrated voxel size"
    );
    assert!(
        recovered.recovery().is_none(),
        "the recovery is spent once it is loaded"
    );
}

#[test]
fn refuses_a_project_written_by_another_schema() {
    let temp = Temp::new("grana-project-schema");
    let mut session = Session::new();
    open_series(&mut session, "nuclei", series());
    let scene = session.scene().expect("the series opens");
    let project = Project::capture(
        scene,
        session.measure(),
        Source::Synthetic {
            name: "nuclei".to_string(),
        },
        view_state(),
        Vec::new(),
        Fingerprint::new([3; 32]),
    );
    let path = temp.path().join("schema.grana");
    project
        .write(&path, &AtomicBool::new(false), &mut |_, _| {})
        .expect("the project writes");
    let mut bytes = std::fs::read(&path).expect("the project reads back");
    bytes[9..13].copy_from_slice(&1u32.to_le_bytes());
    std::fs::write(&path, &bytes).expect("the header is patched");
    let error = Project::read(
        &path,
        SpillStore::memory(),
        &AtomicBool::new(false),
        &mut |_, _| {},
    )
    .expect_err("another schema is refused");
    assert!(
        format!("{error}").contains("schema"),
        "the error names the schema: {error}"
    );
}

#[test]
fn a_viewer_keeps_a_recorded_analysis_read_only() {
    let mut session = Session::viewer();
    open_series(&mut session, "neuromast", cells_series());
    session.execute(Command::SelectChannel(1));
    session.execute(Command::AddObject(ObjectKind::Spots));
    assert!(
        session.message().is_some(),
        "the viewer explains why the change was refused"
    );
    session.execute(Command::SetChannelEnabled {
        channel: 0,
        enabled: false,
    });
    let scene = session.scene().expect("the series opens");
    assert_eq!(
        scene.selected, 1,
        "the viewer follows the requested channel"
    );
    assert!(
        scene.objects.iter().next().is_none(),
        "the viewer stages no object set"
    );
    assert!(
        !scene.channels[0].enabled,
        "the viewer keeps the display controls"
    );
}

#[test]
fn exports_a_share_package_that_opens_read_only() {
    let temp = Temp::new("suite-package");
    let fixture =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ome.tif");
    let dataset = temp.path().join("sample.ome.tif");
    std::fs::copy(&fixture, &dataset).expect("the fixture copies");
    let mut session = Session::new();
    load(&mut session, dataset);
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.scene().is_none() {
        assert!(Instant::now() < deadline, "the dataset never opens");
        session.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    session.execute(Command::AddObject(ObjectKind::Spots));
    session.observe_view(view_state());
    session.set_capture_factory(std::sync::Arc::new(|| std::sync::Arc::new(StillCapture)));
    let shared = temp.path().join("shared");
    std::fs::create_dir_all(&shared).expect("the shared folder is created");
    assert!(
        session.package_into(shared.clone()),
        "the package starts: {:?}",
        session.message().map(|message| message.text().to_string())
    );
    let find = || {
        std::fs::read_dir(&shared)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| grana_project::is_package(path))
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut package = None;
    while package.is_none() {
        assert!(Instant::now() < deadline, "the package never appears");
        session.poll();
        package = find();
        std::thread::sleep(Duration::from_millis(2));
    }
    let package = package.expect("the package is written");
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.writing() {
        assert!(Instant::now() < deadline, "the package never finishes");
        session.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    let detail = session
        .message()
        .map(|message| message.text().to_string())
        .unwrap_or_default();
    assert!(
        package.join("analysis.grana").is_file(),
        "the package holds no analysis: {detail}"
    );
    assert!(
        package.join("data/sample.ome.tif").is_file(),
        "the package holds no dataset: {detail}"
    );
    assert!(
        package.join("protocol.toml").is_file(),
        "the package holds no protocol: {detail}"
    );
    assert!(
        package.join("ro-crate-metadata.json").is_file(),
        "the package holds no manifest: {detail}"
    );
    let report =
        std::fs::read_to_string(package.join("report.html")).expect("the package writes a report");
    assert!(
        report.starts_with("<!doctype html>"),
        "the report is not a page: {detail}"
    );
    assert!(
        report.contains("data:image/png;base64,"),
        "the report embeds no thumbnail: {detail}"
    );
    assert!(
        grana_raster::read(&package.join("thumbnail.png")).is_ok(),
        "the package holds no thumbnail: {detail}"
    );
    let manifest = std::fs::read_to_string(package.join("ro-crate-metadata.json"))
        .expect("the manifest reads")
        .replace(char::is_whitespace, "");
    assert!(
        manifest.contains("\"report.html\"") && manifest.contains("\"thumbnail.png\""),
        "the manifest names the report: {detail}"
    );
    let mut viewer = Session::new();
    open_path(&mut viewer, package);
    let deadline = Instant::now() + Duration::from_secs(60);
    while viewer.scene().is_none() {
        assert!(Instant::now() < deadline, "the package never opens");
        viewer.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        viewer.project().is_some(),
        "the package opens its recorded analysis"
    );
    assert!(viewer.access().viewer(), "a share package opens read only");
    viewer.execute(Command::AddObject(ObjectKind::Spots));
    assert!(
        viewer.message().is_some(),
        "the packaged analysis refuses edits"
    );
}

#[test]
fn writes_the_protocol_the_package_holds_now() {
    let temp = Temp::new("suite-captured-protocol");
    let fixture =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ome.tif");
    let dataset = temp.path().join("sample.ome.tif");
    std::fs::copy(&fixture, &dataset).expect("the fixture copies");
    let mut session = Session::new();
    load(&mut session, dataset);
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.scene().is_none() {
        assert!(Instant::now() < deadline, "the dataset never opens");
        session.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    session.execute(Command::AddObject(ObjectKind::Spots));
    session.execute(Command::CaptureProtocol);
    let captured = session.protocol().expect("the protocol captures");
    assert_eq!(
        captured.sets().len(),
        1,
        "the capture names the one object set"
    );
    session.execute(Command::AddObject(ObjectKind::Surfaces));
    session.observe_view(view_state());
    session.set_capture_factory(std::sync::Arc::new(|| std::sync::Arc::new(StillCapture)));
    let shared = temp.path().join("shared");
    std::fs::create_dir_all(&shared).expect("the shared folder is created");
    assert!(
        session.package_into(shared.clone()),
        "the package starts: {:?}",
        session.message().map(|message| message.text().to_string())
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    let package = loop {
        assert!(Instant::now() < deadline, "the package never appears");
        session.poll();
        let found = std::fs::read_dir(&shared)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| grana_project::is_package(path));
        if let Some(package) = found {
            break package;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.writing() {
        assert!(Instant::now() < deadline, "the package never finishes");
        session.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    let written =
        Protocol::read(&package.join("protocol.toml")).expect("the package writes a protocol");
    assert_eq!(
        written.sets().len(),
        2,
        "the package writes the protocol the document holds now, not the snapshot it captured"
    );
}

struct StillCapture;

impl grana_pipeline::Capture for StillCapture {
    fn open(&self) -> Result<(), String> {
        Ok(())
    }

    fn capture(
        &self,
        _channels: &grana_pipeline::Channels,
        _scene: &Scene,
        request: &grana_pipeline::CaptureRequest,
        _cancel: &std::sync::atomic::AtomicBool,
        path: &std::path::Path,
    ) -> Result<(), String> {
        let [width, height] = request.size;
        let pixels = (0..width as usize * height as usize)
            .flat_map(|index| [(index % 251) as u8, 32, 96, 255])
            .collect::<Vec<u8>>();
        let raster = grana_raster::Raster::new(width, height, pixels);
        let png = grana_raster::encode(&raster).map_err(|error| error.to_string())?;
        std::fs::write(path, png).map_err(|error| error.to_string())
    }
}

fn cells_series() -> VolumeSeries {
    let extent = Extent::new(64, 32, 32);
    let mut nuclei = vec![0u16; extent.voxel_count() as usize];
    let mut membranes = vec![0u16; extent.voxel_count() as usize];
    let cells = [
        ([16.0f32, 16.0, 16.0], 3.0f32, 7.0f32),
        ([40.0f32, 16.0, 16.0], 5.0f32, 10.0f32),
    ];
    for z in 0..extent.z() {
        for y in 0..extent.y() {
            for x in 0..extent.x() {
                let point = [x as f32, y as f32, z as f32];
                let index = extent.index(x, y, z) as usize;
                for (centre, nucleus, body) in cells {
                    let offset = [0, 1, 2]
                        .map(|axis| (point[axis] - centre[axis]).powi(2))
                        .into_iter()
                        .sum::<f32>()
                        .sqrt();
                    if offset <= nucleus {
                        nuclei[index] = HIGH;
                    }
                    if (offset - body).abs() <= 1.0 {
                        membranes[index] = HIGH;
                    }
                }
            }
        }
    }
    let volume = Volume::new(
        extent,
        Spacing::new(0.1, 0.1, 0.1),
        vec![
            Channel::new("nuclei", [0.3, 0.6, 1.0], VoxelData::U16(nuclei)),
            Channel::new("membranes", [1.0, 0.6, 0.3], VoxelData::U16(membranes)),
        ],
    );
    VolumeSeries::new(vec![volume], 1.0)
}

#[test]
fn a_mask_radius_restreams_the_engine_without_rebuilding_the_dataset() {
    let Some(gpu) = support::gpu() else {
        return;
    };
    let mut session = Session::new();
    open_series(&mut session, "nuclei", series());
    session.execute(Command::SelectChannel(0));
    session.execute(Command::AddObject(ObjectKind::Surfaces));
    let set = last_surfaces(&session);
    session.execute(Command::SetObjectParams {
        set,
        params: ObjectParams::Surfaces(SurfaceParams::new(
            0.5,
            Reach::uniform(0.0),
            0.0,
            0.0,
            SurfaceFilter::new(0.0, 0.0, 0.0, 0.0),
        )),
    });
    session.execute(Command::Detect(set));
    settle(&mut session);
    session.execute(Command::AddMaskChannel { set });
    session.poll();
    let mut engine = Engine::new(
        gpu.device(),
        gpu.queue(),
        wgpu::TextureFormat::Rgba8Unorm,
        &crate::support::ledger(),
        256 << 20,
        gpu.pipelines(),
    );
    engine
        .set_dataset(
            gpu.device(),
            session.scene().expect("the series opens").dataset.pyramid(),
            support::budget(256 << 20, [160, 160]),
            [160, 160],
            grana_render::Demand::full(),
        )
        .expect("the test budget holds the series");
    let mut camera = Camera::new(35.0);
    camera.fit(
        session
            .scene()
            .expect("the series opens")
            .dataset
            .world_size(),
        1.0,
    );
    let size = [160, 160];
    let mut streamed = 0usize;
    let settle_engine =
        |engine: &mut Engine, session: &mut Session, streamed: &mut usize, until: Option<u64>| {
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                assert!(
                    Instant::now() < deadline,
                    "the engine never resolved the mask"
                );
                session.poll();
                let time = session.scene().expect("the series opens").time();
                if let Some(requests) =
                    engine.poll_requests(session.pending_requests(), session.held_requests())
                {
                    *streamed += requests.volume.len();
                    session.request(grana_session::Stream {
                        time,
                        wanted: &requests.wanted,
                        volume: &requests.volume,
                        prefetch: &requests.prefetch,
                    });
                }
                let bricks = session.take_bricks();
                if !bricks.is_empty() {
                    engine.upload(&bricks);
                }
                engine
                    .draw(
                        gpu.device(),
                        gpu.queue(),
                        grana_engine::View {
                            scene: session.scene().expect("the series opens"),
                            camera: &camera,
                            size,
                            delivery: Delivery::Immediate,
                            overlays: &[],
                        },
                    )
                    .expect("the viewport draws");
                let waiting = match until {
                    Some(revision) => engine.image_revision() <= revision,
                    None => !engine.info().presentable(),
                };
                if !waiting {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        };
    settle_engine(&mut engine, &mut session, &mut streamed, None);
    let pyramid = session
        .scene()
        .expect("the series opens")
        .dataset
        .pyramid()
        .clone();
    let content = session.content();
    session.execute(Command::SetMaskRadius(0.4));
    session.poll();
    let damages = session.take_damage();
    assert!(!damages.is_empty(), "a mask radius damaged no mask");
    assert_eq!(
        session.content(),
        content,
        "a mask radius reloaded the streamed content"
    );
    assert!(
        engine.holds(&pyramid),
        "a mask radius rebuilt the engine dataset"
    );
    let revision = engine.image_revision();
    engine.damage(&damages);
    streamed = 0;
    settle_engine(&mut engine, &mut session, &mut streamed, Some(revision));
    assert!(
        engine.image_revision() > revision,
        "the damaged bricks were never redrawn"
    );
    assert!(
        streamed > 0,
        "the damaged mask channel was never restreamed"
    );
}

#[test]
fn reads_each_streamed_brick_once() {
    let Some(gpu) = support::gpu() else {
        return;
    };
    let mut session = Session::new();
    open_series(&mut session, "nuclei", series());
    let mut engine = Engine::new(
        gpu.device(),
        gpu.queue(),
        wgpu::TextureFormat::Rgba8Unorm,
        &crate::support::ledger(),
        256 << 20,
        gpu.pipelines(),
    );
    let pyramid = session
        .scene()
        .expect("the series opens")
        .dataset
        .pyramid()
        .clone();
    engine
        .set_dataset(
            gpu.device(),
            &pyramid,
            support::budget(256 << 20, [160, 160]),
            [160, 160],
            grana_render::Demand::full(),
        )
        .expect("the test budget holds the series");
    let mut camera = Camera::new(35.0);
    camera.fit(
        session
            .scene()
            .expect("the series opens")
            .dataset
            .world_size(),
        1.0,
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut requested = std::collections::HashSet::new();
    loop {
        session.poll();
        let scene = session.scene().expect("the series opens");
        let time = scene.time();
        let bricks = session.take_bricks();
        if !bricks.is_empty() {
            engine.upload(&bricks);
        }
        if let Some(requests) =
            engine.poll_requests(session.pending_requests(), session.held_requests())
        {
            for request in &requests.volume {
                assert!(
                    requested.insert(*request),
                    "the stream asked again for a brick it had already read"
                );
            }
            session.request(grana_session::Stream {
                time,
                wanted: &requests.wanted,
                volume: &requests.volume,
                prefetch: &requests.prefetch,
            });
        }
        engine
            .draw(
                gpu.device(),
                gpu.queue(),
                grana_engine::View {
                    scene: session.scene().expect("the series opens"),
                    camera: &camera,
                    size: [160, 160],
                    delivery: Delivery::Immediate,
                    overlays: &[],
                },
            )
            .expect("the viewport draws");
        let info = engine.info();
        if info.drawn && info.view.demand > 0 && info.settled {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the stream never filled the view: {:?}",
            info.view
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let reads = session.reads();
    let statistics = engine.statistics();
    assert_eq!(
        reads.delivered, reads.started,
        "every started read was delivered"
    );
    assert_eq!(
        reads.delivered, statistics.uploads,
        "the stream read each resident brick once"
    );
    assert!(
        statistics.evictions == 0,
        "a view that fits the atlas budget evicts nothing"
    );
    assert!(
        statistics.staged <= 4 * statistics.payload,
        "the upload staging stays within four times its payload"
    );
}

#[test]
fn keeps_the_replay_when_an_applied_protocol_does_not_fit() {
    let mut session = Session::new();
    open_series(&mut session, "protocol", series());
    session.execute(Command::AddObject(ObjectKind::Spots));
    let scene = session.scene().expect("the series opens");
    let channels = scene.channels.len();
    let objects = scene.objects.iter().count();
    let protocol = Protocol::capture(scene, &Measure::new(), None, Vec::new(), None)
        .expect("the scene captures");
    session.set_protocol(protocol.clone());
    session.execute(Command::ApplyProtocol);
    assert!(session.replaying(), "the protocol replay starts");
    let mut value: toml::Value =
        toml::from_str(&protocol.to_toml().expect("the protocol serializes"))
            .expect("the protocol is toml");
    let recorded = value["channels"]
        .as_array_mut()
        .expect("the protocol records its channels");
    recorded[0]["name"] = toml::Value::String("Absent".to_string());
    let broken = Protocol::from_toml(&toml::to_string(&value).expect("the protocol serializes"))
        .expect("the protocol parses");
    session.set_protocol(broken);
    session.execute(Command::ApplyProtocol);
    assert_eq!(
        session.message().map(|message| message.kind()),
        Some(grana_session::Kind::Error),
        "a protocol that does not fit the dataset reports the mismatch"
    );
    assert!(
        session.replaying(),
        "a rejected protocol keeps the replay it cannot replace"
    );
    let scene = session.scene().expect("the dataset stays open");
    assert_eq!(
        scene.channels.len(),
        channels,
        "a rejected protocol leaves no derived channel behind"
    );
    assert_eq!(
        scene.objects.iter().count(),
        objects,
        "a rejected protocol keeps the analysis it cannot replay"
    );
}

#[test]
fn drops_volume_reads_that_predate_a_content_change() {
    let mut session = Session::new();
    open_series(&mut session, "stale bricks", series());
    session.execute(Command::SelectChannel(0));
    session.execute(Command::AddObject(ObjectKind::Surfaces));
    let bricks = (0..64)
        .map(|_| BrickRequest::new(0, 0, BrickCoord::new(0, 0, 0)))
        .collect::<Vec<_>>();
    session.request(grana_session::Stream {
        time: 0,
        wanted: &bricks,
        volume: &bricks,
        prefetch: &[],
    });
    assert!(session.pending() > 0, "the brick reads are in flight");
    session.execute(Command::Undo);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        session.poll();
        assert!(
            session.take_bricks().is_empty(),
            "a volume read from before the content change never lands"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    session.request(grana_session::Stream {
        time: 0,
        wanted: &bricks[..1],
        volume: &bricks[..1],
        prefetch: &[],
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        session.poll();
        if !session.take_bricks().is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the volume read after the content change never completes"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn open_series(session: &mut Session, name: &str, series: VolumeSeries) {
    assert!(
        matches!(
            session.open_series(name, series),
            grana_session::Transfer::Started
        ),
        "the session opens the in-memory series"
    );
}

fn load(session: &mut Session, path: std::path::PathBuf) {
    assert!(
        matches!(session.begin_load(path), grana_session::Transfer::Started),
        "the session starts opening the dataset"
    );
}

fn rewrite_field(path: &std::path::Path, extent: Extent) {
    use grana_archive::{Channel, Fill, ImageSpec};
    use grana_volume::Level;

    std::fs::remove_dir_all(path).expect("the field clears");
    let channels = [Channel {
        name: "DAPI",
        tint: [0.0, 0.0, 1.0],
        data: grana_volume::Intensity::new(0.0, 255.0),
        window: grana_volume::Intensity::new(0.0, 255.0),
        background: 0.0,
        color_table: None,
        illumination: None,
        appearance: None,
    }];
    let levels = [Level::new(extent, Spacing::new(1.0, 1.0, 1.0))];
    let fill = |block: grana_archive::Block| -> Result<grana_volume::VoxelData, String> {
        Ok(grana_volume::VoxelData::F32(vec![80.0; block.voxels()]))
    };
    let mut progress = |_, _| {};
    grana_zarr::write_image(
        path,
        &mut ImageSpec {
            name: "field",
            channels: &channels,
            levels: &levels,
            placement: [0.0; 3],
            frames: 1,
            interval: Some(1.0),
            sample: grana_volume::VoxelFormat::F32,
            calibration: grana_volume::Calibration::Recorded,
            fill: Fill::EveryLevel(&fill),
            cancel: &AtomicBool::new(false),
            progress: &mut progress,
        },
    )
    .expect("the field rewrites");
}

fn settle_surfaces(session: &mut Session) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while !session.surfaces_settled() {
        assert!(
            Instant::now() < deadline,
            "the channel surface never settled"
        );
        session.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn keeps_the_channel_surface_of_a_frame_it_has_already_traced() {
    let temp = Temp::new("session-surface-frames");
    let root = temp.path().join("labels");
    support::labelled_frames(&root);
    let mut session = Session::new();
    open_path(&mut session, root.clone());
    wait_for_scene(&mut session, 2);
    settle_surfaces(&mut session);
    let object = session
        .scene()
        .and_then(|scene| scene.traced_object(0))
        .expect("the indexed channel owns a traced object set");
    let frame = |session: &Session, time| {
        session.scene().and_then(|scene| {
            scene
                .objects
                .get(object)
                .and_then(|set| set.frame_shared(time))
        })
    };
    let first = frame(&session, 0).expect("the first traced frame installs");
    assert_eq!(
        first.object_count(),
        1,
        "the traced label becomes an object"
    );
    assert_eq!(
        first.id_of(0),
        Some(ObjectId::new(1)),
        "the label value is its stable object id"
    );
    let (dataset, rendered) = {
        let scene = session.scene().expect("the scene remains open");
        let targets = grana_engine::plan(scene, None);
        let mut cache = grana_engine::Cache::new();
        let rendered = grana_engine::frame(scene, &targets, &mut cache, u64::MAX)
            .expect("the traced object prepares its surface");
        (scene.dataset.clone(), rendered)
    };
    assert!(
        rendered.picks().is_empty(),
        "the traced label draws through its indexed channel, not through a mesh of its own"
    );
    assert!(
        !session.dirty(),
        "installing a derivable traced frame does not dirty the project"
    );
    session.execute(Command::SetObjectHidden {
        set: object,
        time: 0,
        objects: vec![ObjectId::new(1)],
        hidden: true,
    });
    let scene = session.scene().expect("the scene remains open");
    let project = Project::capture(
        scene,
        session.measure(),
        Source::File {
            name: "labels".to_string(),
            path: root.clone(),
            series: 0,
        },
        view_state(),
        Vec::new(),
        Fingerprint::new([17; 32]),
    );
    let traced = project
        .scene
        .sets
        .iter()
        .find(|set| set.provenance.traced_channel() == Some(0))
        .expect("the traced set enters the project");
    assert_eq!(traced.frames.len(), 2, "every time slot survives");
    assert!(
        traced.frames.iter().all(Option::is_none),
        "derivable traced meshes stay out of the project document"
    );
    assert!(
        traced.hidden[0].contains(ObjectId::new(1)),
        "label curation survives without its derivable mesh"
    );
    let document = temp.path().join("labels.grana");
    project
        .write(&document, &AtomicBool::new(false), &mut |_, _| {})
        .expect("the traced project writes");
    let loaded = Project::read(
        &document,
        SpillStore::memory(),
        &AtomicBool::new(false),
        &mut |_, _| {},
    )
    .expect("the traced project reads");
    assert_eq!(loaded, project, "the traced provenance round-trips");
    let mut restored = Scene::new(dataset);
    restored
        .restore(loaded.scene)
        .expect("a round-tripped project restores into its dataset scene");
    assert_eq!(
        restored.traced_object(0),
        Some(object),
        "the restored scene owns the same traced set"
    );
    assert!(
        restored
            .objects
            .get(object)
            .and_then(|set| set.frame_shared(0))
            .is_none(),
        "the restored scene waits for its mesh to be traced again"
    );
    session.execute(Command::SetTime(1));
    session.poll();
    assert!(
        frame(&session, 1).is_none(),
        "a frame change never reuses the surface of another frame"
    );
    settle_surfaces(&mut session);
    let second = frame(&session, 1).expect("the second traced frame installs");
    assert!(
        !std::sync::Arc::ptr_eq(&first, &second),
        "the new frame installs its own object surface"
    );
    session.execute(Command::SetTime(0));
    session.poll();
    assert!(
        session.surfaces_settled(),
        "a revisited frame needs no new trace"
    );
    assert!(
        std::sync::Arc::ptr_eq(
            &first,
            &frame(&session, 0).expect("the first frame remains")
        ),
        "a revisited frame keeps the object surface it traced"
    );
}

#[test]
fn recalibrating_rescales_the_scope_and_refuses_to_discard_results() {
    let mut session = Session::new();
    open_series(&mut session, "scope", series());
    let scope = Region::axis_aligned(Vec3::new(-1.0, -2.0, -3.0), Vec3::new(3.0, 6.0, 9.0));
    session.execute(Command::SetRegion(scope));
    session.execute(Command::SetVoxelSize {
        spacing: Spacing::new(0.2, 0.2, 0.2),
        retention: Retention::Results,
    });
    let scene = session.scene().expect("the series opens");
    assert_eq!(scene.dataset.spacing(), Spacing::new(0.2, 0.2, 0.2));
    assert_eq!(
        scene.region.center(),
        Vec3::new(2.0, 4.0, 6.0),
        "the scope follows the voxels into their new world size"
    );
    assert_eq!(
        scene.region.half(),
        Vec3::new(4.0, 8.0, 12.0),
        "the scope keeps the voxels it covers"
    );
    session.execute(Command::AddObject(ObjectKind::Spots));
    session.execute(Command::SetVoxelSize {
        spacing: Spacing::new(0.3, 0.3, 0.3),
        retention: Retention::Results,
    });
    let scene = session.scene().expect("the series stays open");
    assert_eq!(
        scene.dataset.spacing(),
        Spacing::new(0.2, 0.2, 0.2),
        "a refused voxel size leaves the dataset alone"
    );
    assert_eq!(
        scene.region.center(),
        Vec3::new(2.0, 4.0, 6.0),
        "a refused voxel size leaves the scope alone"
    );
    assert_eq!(
        session.message().map(|message| message.kind()),
        Some(grana_session::Kind::Error),
        "the refusal says what blocks the voxel size"
    );
    session.execute(Command::SetVoxelSize {
        spacing: Spacing::new(0.3, 0.3, 0.3),
        retention: Retention::None,
    });
    let scene = session.scene().expect("the series stays open");
    assert_eq!(
        scene.dataset.spacing(),
        Spacing::new(0.3, 0.3, 0.3),
        "a confirmed recalibration discards the results and takes the new voxel size"
    );
    assert_eq!(
        scene.region.center(),
        Vec3::new(3.0, 6.0, 9.0),
        "the scope follows the voxels it kept"
    );
    assert!(
        scene.objects.iter().all(|set| set.provenance().is_traced()),
        "the discarded recalibration keeps only the object sets its channels derive"
    );
    session.execute(Command::Undo);
    let scene = session.scene().expect("undo keeps the series open");
    assert_eq!(
        scene.dataset.spacing(),
        Spacing::new(0.2, 0.2, 0.2),
        "undo brings the voxel size back"
    );
    assert_eq!(
        scene.region.center(),
        Vec3::new(2.0, 4.0, 6.0),
        "undo brings the scope back with it"
    );
    assert!(
        scene
            .objects
            .iter()
            .any(|set| !set.provenance().is_traced()),
        "undo brings the object sets the recalibration discarded back"
    );
}

#[test]
fn converting_a_recalibration_keeps_the_voxels_and_scales_the_results() {
    let volume = support::spheres(
        Extent::new(16, 16, 8),
        Spacing::new(0.1, 0.1, 0.1),
        &[([8.0, 8.0, 4.0], 3.0)],
        HIGH,
    );
    let mut scene = Scene::new(Dataset::synthetic("scale", volume.pyramid()));
    let spots = scene.add_object(ObjectKind::Spots, 0);
    scene.install(
        spots,
        0,
        ObjectFrame::from_spots(spot_set(
            0,
            vec![Spot::new([0.4, 0.5, 0.6], 0.08, 0.5)],
            IntensityTable::new(1, vec![None]),
        )),
    );
    let bodies = scene.add_object(ObjectKind::Surfaces, 0);
    scene.install(bodies, 0, cube_frame());
    scene
        .annotations
        .add_distance([0.0, 0.0, 0.0], [0.3, 0.0, 0.0], None);
    let factor = 2.5f32;
    let spacing = Spacing::new(0.25, 0.25, 0.25);
    assert!(
        scene
            .recalibrate(spacing, Retention::Scale)
            .expect("a uniform voxel size lets the results follow it")
    );
    let frame = |id| {
        scene
            .objects
            .get(id)
            .and_then(|set| set.frame_shared(0))
            .expect("the converted set keeps its frame")
    };
    let held = frame(spots);
    let ObjectFrame::Spots(held) = held.as_ref() else {
        panic!("the converted set stays a spot set");
    };
    let spot = held.spots()[0];
    let scaled = spot.center();
    assert!(
        (0..3).all(|axis| (scaled[axis] - [0.4, 0.5, 0.6][axis] * factor).abs() <= 1.0e-5),
        "the spot follows the voxels into their new world size"
    );
    assert!(
        (0..3).all(|axis| (scaled[axis] / spacing.x() - [4.0, 5.0, 6.0][axis]).abs() <= 1.0e-4),
        "the converted spot stands on the same voxels"
    );
    assert!(
        (spot.radii()[0] - 0.08 * factor).abs() <= 1.0e-5,
        "the spot radius follows the voxels too"
    );
    let held = frame(bodies);
    let ObjectFrame::Surfaces(held) = held.as_ref() else {
        panic!("the converted set stays a surface set");
    };
    let statistics = held.objects()[0];
    assert!(
        (statistics.volume() - 8.0 * f64::from(factor).powi(3)).abs() <= 1.0e-4,
        "the surface volume follows the new voxel volume"
    );
    assert!(
        (statistics.area() - 24.0 * f64::from(factor).powi(2)).abs() <= 1.0e-4,
        "the surface area follows the new voxel area"
    );
    let mesh = held
        .geometry()
        .expect("the converted surface keeps its mesh");
    let corner = mesh.triangle(0, 0)[0];
    assert!(
        (0..3).all(|axis| (corner[axis] / spacing.x() + 1.0).abs() <= 1.0e-4),
        "the converted surface keeps the voxels its vertices stand on"
    );
    assert!(
        (scene
            .annotations
            .get(0)
            .and_then(|entry| entry.kind().length())
            .expect("the distance survives")
            - 0.3 * factor)
            .abs()
            <= 1.0e-5,
        "the annotation follows the voxels"
    );
    let aspect = Spacing::new(0.5, 0.5, 0.7);
    let stretch = [
        aspect.x() / spacing.x(),
        aspect.y() / spacing.y(),
        aspect.z() / spacing.z(),
    ];
    let ObjectParams::Spots(before) = scene
        .objects
        .get(spots)
        .expect("the converted set survives")
        .params()
    else {
        panic!("the spot set keeps its parameters");
    };
    assert!(
        scene
            .recalibrate(aspect, Retention::Scale)
            .expect("a voxel size that differs per axis carries the results it re-expresses"),
        "the results follow a voxel size that differs per axis"
    );
    let spot_frame = scene
        .objects
        .get(spots)
        .and_then(|set| set.frame_shared(0))
        .expect("the converted set keeps its frame");
    let ObjectFrame::Spots(held) = spot_frame.as_ref() else {
        panic!("the converted set stays a spot set");
    };
    let center = held.spots()[0].center();
    assert!(
        (0..3).all(
            |axis| (center[axis] / stretch[axis] / spacing.x() - [4.0, 5.0, 6.0][axis]).abs()
                <= 1.0e-4
        ),
        "the converted spot stands on the same voxels on every axis"
    );
    let body_frame = scene
        .objects
        .get(bodies)
        .and_then(|set| set.frame_shared(0))
        .expect("the converted set keeps its frame");
    let ObjectFrame::Surfaces(held) = body_frame.as_ref() else {
        panic!("the converted set stays a surface set");
    };
    let determinant = f64::from(stretch[0] * stretch[1] * stretch[2]);
    assert!(
        (held.objects()[0].volume() - 8.0 * f64::from(factor).powi(3) * determinant).abs()
            <= 1.0e-3,
        "the surface volume follows the determinant of the axes"
    );
    let ObjectParams::Spots(params) = scene
        .objects
        .get(spots)
        .expect("the converted set survives")
        .params()
    else {
        panic!("the spot set keeps its parameters");
    };
    assert!(
        (params.diameter().x() - before.diameter().x() * stretch[0]).abs() <= 1.0e-5
            && (params.diameter().z() - before.diameter().z() * stretch[2]).abs() <= 1.0e-5,
        "the spot diameter follows its own axis, not the mean of all three: {:?}",
        params.diameter()
    );
}

fn cube_frame() -> ObjectFrame {
    let vertices = (0..8)
        .map(|bits: usize| {
            let sign = |bit: usize| if bits & (1 << bit) == 0 { -1.0 } else { 1.0 };
            MeshVertex::new(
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
    ObjectFrame::Surfaces(SurfaceSet::new(
        0,
        ObjectIds::block(ObjectId::FIRST, 1),
        Mesh::new(vertices, indices),
        vec![SurfaceStatistics::new(
            grana_object::Occupancy::new(1, 8.0),
            grana_object::SurfaceMeasure::new(24.0, 8.0),
            [0.0; 3],
            Bounds::new([-0.1; 3], [0.1; 3]),
            None,
            Truncation::Complete,
        )],
        IntensityTable::new(1, vec![None]),
    ))
}

#[test]
fn recalibrating_a_label_dataset_retraces_its_surface() {
    let temp = Temp::new("session-recalibrate-surface");
    let root = temp.path().join("labels");
    support::labelled_frames(&root);
    let mut session = Session::new();
    open_path(&mut session, root);
    wait_for_scene(&mut session, 2);
    settle_surfaces(&mut session);
    let volume = |session: &Session| {
        let scene = session.scene().expect("the scene remains open");
        let set = scene.traced_object(0)?;
        let frame = scene.objects.get(set)?.frame_shared(0)?;
        let ObjectFrame::Surfaces(frame) = frame.as_ref() else {
            return None;
        };
        frame.objects().first().map(|object| object.volume())
    };
    let original = volume(&session).expect("the indexed channel traces its first frame");
    let spacing = Spacing::new(0.42, 0.42, 1.2);
    session.execute(Command::SetVoxelSize {
        spacing,
        retention: Retention::Results,
    });
    assert!(
        session
            .scene()
            .is_some_and(|scene| scene.traced_object(0).is_some()),
        "a recalibrated label dataset keeps the object set its channel derives"
    );
    session.poll();
    settle_surfaces(&mut session);
    let scaled = volume(&session).expect("the recalibrated channel retraces its surface");
    let factor = f64::from(spacing.x() * spacing.y() * spacing.z());
    assert!(
        (scaled / original / factor - 1.0).abs() <= 0.2,
        "the retraced volume follows the recalibration: {scaled} is {} times the {} it scales to",
        scaled / original / factor,
        original * factor
    );
}

#[test]
fn exports_every_surface_set_into_its_own_file_and_refuses_a_second_export() {
    let temp = Temp::new("suite-mesh-sets");
    let folder = temp.path().join("meshes");
    std::fs::create_dir_all(&folder).expect("the mesh folder is created");
    let mut session = Session::new();
    open_series(&mut session, "nuclei", series());
    session.execute(Command::SelectChannel(0));
    for _ in 0..2 {
        session.execute(Command::AddObject(ObjectKind::Surfaces));
        let set = last_surfaces(&session);
        session.execute(Command::SetObjectParams {
            set,
            params: nuclei_params(),
        });
        session.execute(Command::Detect(set));
        settle(&mut session);
    }
    session.execute(Command::ExportMeshes {
        scope: grana_session::MeshScope::Every,
        format: grana_session::MeshFormat::Obj,
    });
    assert!(
        session.inquiry_pending(),
        "every-set export asks for one folder"
    );
    session.answer_inquiry(Some(folder.clone()));
    session.execute(Command::ExportMeshes {
        scope: grana_session::MeshScope::Every,
        format: grana_session::MeshFormat::Obj,
    });
    assert_eq!(
        session.message().map(|message| message.text().to_string()),
        Some("an export is already running".to_string()),
        "a mesh write refuses a second export"
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while session.writing() {
        assert!(Instant::now() < deadline, "the mesh export never finished");
        session.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut written = std::fs::read_dir(&folder)
        .expect("the mesh folder is readable")
        .flatten()
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    written.sort();
    assert_eq!(
        written.len(),
        2,
        "every surface set writes its own mesh: {written:?}"
    );
    for path in &written {
        let body = std::fs::read_to_string(path).expect("the mesh file is readable");
        assert!(
            body.starts_with("# Grana obj") && body.contains("\nv "),
            "{} holds a wavefront mesh",
            path.display()
        );
    }
}
