use std::sync::Arc;

use grana_image::{Image, Source};
use grana_pipeline::run::DriftRequest;
use grana_pipeline::{Channels, Event};
use grana_scene::{Dataset, Drift, Scene};
use serde_json::{Map, json};
use zarrs::array::data_type::uint8;
use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;
use zarrs::storage::ReadableWritableStorageTraits;

const SIDE: usize = 48;
const DEPTH: usize = 16;
const TURN: f32 = 12.0;
const SHIFT: [f32; 3] = [2.0, -1.0, 0.0];
const CENTRES: [[f32; 3]; 6] = [
    [-11.0, -6.0, -3.0],
    [-4.0, 7.0, 2.0],
    [3.0, -8.0, 4.0],
    [9.0, 5.0, -4.0],
    [14.0, -2.0, 5.0],
    [-16.0, 2.0, -5.0],
];

fn directory(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("grana-drift-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path.join("image.ome.zarr")
}

fn field(point: [f32; 3]) -> u8 {
    let mut value = 0.02f32;
    for centre in CENTRES {
        let offset = [0, 1, 2].map(|axis| point[axis] - centre[axis]);
        let distance = offset.iter().map(|value| value * value).sum::<f32>();
        value += (-distance / 4.0).exp();
    }
    (value.clamp(0.0, 1.0) * 250.0).round() as u8
}

fn plane(turn: f32, shift: [f32; 3]) -> Vec<u8> {
    let (sin, cos) = turn.to_radians().sin_cos();
    let centre = SIDE as f32 / 2.0;
    let mut values = Vec::with_capacity(SIDE * SIDE * DEPTH);
    for z in 0..DEPTH {
        for y in 0..SIDE {
            for x in 0..SIDE {
                let dx = x as f32 - centre - shift[0];
                let dy = y as f32 - centre - shift[1];
                let point = [
                    cos * dx + sin * dy,
                    -sin * dx + cos * dy,
                    z as f32 - DEPTH as f32 / 2.0 - shift[2],
                ];
                values.push(field(point));
            }
        }
    }
    values
}

fn write_fixture(root: &std::path::Path, turn: f32) {
    let store: Arc<dyn ReadableWritableStorageTraits> =
        Arc::new(FilesystemStore::new(root).expect("the fixture store opens"));
    let mut attributes = Map::new();
    attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.5",
            "multiscales": [{
                "name": "fixture",
                "axes": [
                    { "name": "t", "type": "time" },
                    { "name": "c", "type": "channel" },
                    { "name": "z", "type": "space", "unit": "micrometer" },
                    { "name": "y", "type": "space", "unit": "micrometer" },
                    { "name": "x", "type": "space", "unit": "micrometer" },
                ],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [
                        { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0, 1.0] }
                    ],
                }],
            }],
        }),
    );
    let mut builder = GroupBuilder::new();
    builder.attributes(attributes);
    builder
        .build(store.clone(), "/")
        .expect("the fixture group builds")
        .store_metadata()
        .expect("the fixture group metadata writes");
    let image = ArrayBuilder::new(
        vec![2u64, 1u64, DEPTH as u64, SIDE as u64, SIDE as u64],
        vec![1u64, 1u64, DEPTH as u64, SIDE as u64, SIDE as u64],
        uint8(),
        FillValue::from(0u8),
    )
    .build(store.clone(), "/0")
    .expect("the image array builds");
    image
        .store_metadata()
        .expect("the image array metadata writes");
    for (frame, values) in [(0u64, plane(0.0, [0.0; 3])), (1u64, plane(turn, SHIFT))] {
        image
            .store_array_subset(
                &ArraySubset::new_with_ranges(&[
                    frame..frame + 1,
                    0..1,
                    0..DEPTH as u64,
                    0..SIDE as u64,
                    0..SIDE as u64,
                ]),
                &values,
            )
            .expect("the frame voxels write");
    }
}

fn drifted(name: &str, turn: f32) -> (Arc<Image>, grana_volume::Level, Drift) {
    let root = directory(name);
    write_fixture(&root, turn);
    let image = Arc::new(Image::open(&Source::file(root)).expect("the fixture opens"));
    let scene = Scene::new(Dataset::zarr("fixture", image.pyramid().clone()));
    assert_eq!(scene.frame_count(), 2, "the fixture holds two frames");
    let channels = Channels::render(Arc::clone(&image), &scene);
    let cancel = grana_exec::Cancel::new();
    let mut found = None;
    grana_pipeline::run::drift(&channels, DriftRequest::new(0, 0), &cancel, &mut |event| {
        if let Event::Drift(held) = event {
            found = Some(held);
        }
    })
    .expect("the drift corrects");
    (
        image.clone(),
        image.pyramid().level(0),
        found.expect("the drift reports its warps"),
    )
}

fn centre(level: grana_volume::Level) -> [f32; 3] {
    let middle = SIDE as f32 / 2.0;
    level.corner([middle - 0.5, middle - 0.5, DEPTH as f32 / 2.0 - 0.5])
}

#[test]
fn a_turned_frame_drifts_as_a_rigid_warp() {
    let (_, level, drift) = drifted("turned", TURN);
    assert_eq!(drift.reference(), 0);
    assert_eq!(drift.frames(), 2);
    assert!(drift.warp(0).identity());
    let warp = drift.warp(1);
    let (matrix, _) = warp
        .affine_parts()
        .unwrap_or_else(|| panic!("the turned frame drifts as a rigid warp: {warp:?}"));
    let turned = ((matrix[0][0] + matrix[1][1] + matrix[2][2] - 1.0) / 2.0)
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees();
    assert!(
        (turned - TURN).abs() < 2.0,
        "the recovered turn is {turned} degrees"
    );
    let placed = warp.placed(centre(level));
    let wanted = [0, 1, 2].map(|axis| centre(level)[axis] + SHIFT[axis]);
    let distance = (0..3)
        .map(|axis| (placed[axis] - wanted[axis]).powi(2))
        .sum::<f32>()
        .sqrt();
    assert!(
        distance < 2.0,
        "the placed centre {placed:?} lands within {distance} of the moved structure {wanted:?}"
    );
}

#[test]
fn referencing_the_turned_frame_rebases_the_other_frames() {
    let (_, level, drift) = drifted("reference", TURN);
    let moved = drift.referenced_at(1);
    assert_eq!(moved.reference(), 1);
    assert!(moved.warp(1).identity());
    let source = centre(level);
    let reference = drift.warp(1).placed(source);
    let placed = moved.warp(0).placed(reference);
    let distance = (0..3)
        .map(|axis| (placed[axis] - source[axis]).powi(2))
        .sum::<f32>()
        .sqrt();
    assert!(
        distance < 1.0e-3,
        "the old reference frame rebases onto the turned frame: {placed:?} against {source:?}"
    );
}

#[test]
fn a_rotating_drift_round_trips_through_the_protocol() {
    let (image, _, drift) = drifted("protocol", TURN);
    let mut scene = Scene::new(Dataset::zarr("fixture", image.pyramid().clone()));
    scene.add_object(grana_scene::ObjectKind::Spots, 0);
    scene.set_drift(drift.clone()).expect("the drift installs");
    let measure = grana_scene::Measure::new();
    let animations = grana_animation::Animations::default();
    let protocol = grana_protocol::Protocol::capture(
        &scene,
        &measure,
        None,
        &animations,
        Vec::new(),
        None,
        None,
    )
    .expect("the scene captures its protocol");
    let text = protocol.to_toml().expect("the protocol serializes");
    let parsed = grana_protocol::Protocol::from_toml(&text).expect("the protocol parses");
    assert_eq!(parsed.drifts(), protocol.drifts());
    let built = parsed.drifts()[0]
        .built()
        .expect("the captured drift warps build");
    assert_eq!(built, drift.warps());
}
