use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use grana_format::zarr::Image;
use grana_volume::VoxelData;
use serde_json::{Map, Value, json};
use zarrs::array::data_type::{bool, float32, float64, int32, uint8};
use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;
use zarrs::storage::ReadableWritableStorageTraits;

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn directory(name: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("grana-zarr-matrix-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path.join("image.ome.zarr")
}

fn axes() -> Value {
    json!([
        { "name": "c", "type": "channel" },
        { "name": "z", "type": "space", "unit": "micrometer" },
        { "name": "y", "type": "space", "unit": "micrometer" },
        { "name": "x", "type": "space", "unit": "micrometer" },
    ])
}

fn store(root: &Path) -> Arc<dyn ReadableWritableStorageTraits> {
    Arc::new(FilesystemStore::new(root).expect("the fixture store opens"))
}

fn group(
    store: &Arc<dyn ReadableWritableStorageTraits>,
    path: &str,
    attributes: Map<String, Value>,
) {
    let mut builder = GroupBuilder::new();
    builder.attributes(attributes);
    builder
        .build(store.clone(), path)
        .expect("the fixture group builds")
        .store_metadata()
        .expect("the fixture group metadata writes");
}

fn voxels(store: &Arc<dyn ReadableWritableStorageTraits>, path: &str) {
    feature_voxels(store, path, 3);
}

fn feature_voxels(store: &Arc<dyn ReadableWritableStorageTraits>, path: &str, feature_x: usize) {
    let image = ArrayBuilder::new(
        vec![1, 4, 8, 8],
        vec![1, 4, 8, 8],
        uint8(),
        FillValue::from(10u8),
    )
    .build(store.clone(), path)
    .expect("the image array builds");
    image
        .store_metadata()
        .expect("the image array metadata writes");
    let mut values = vec![10u8; 4 * 8 * 8];
    values[(8 + 2) * 8 + feature_x] = 200;
    image
        .store_array_subset(
            &ArraySubset::new_with_ranges(&[0..1, 0..4, 0..8, 0..8]),
            &values,
        )
        .expect("the image voxels write");
}

fn close(left: [f32; 3], right: [f32; 3]) -> bool {
    left.iter()
        .zip(&right)
        .all(|(held, wanted)| (held - wanted).abs() < 1.0e-4)
}

#[test]
fn a_dataset_affine_at_a_path_places_the_level() {
    ledger();
    let root = directory("dataset");
    let store = store(&root);
    let mut attributes = Map::new();
    attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.5",
            "multiscales": [{
                "name": "fixture",
                "axes": axes(),
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [{
                        "type": "sequence",
                        "transformations": [
                            {"type": "affine", "path": "coordinateTransformations/placement"},
                            {"type": "translation", "translation": [0.0, 0.0, 0.0, 1.0]},
                        ],
                    }],
                }],
            }],
        }),
    );
    group(&store, "/", attributes);
    voxels(&store, "/0");
    let matrix = ArrayBuilder::new(vec![4, 5], vec![4, 5], int32(), FillValue::from(0i32))
        .build(store.clone(), "/coordinateTransformations/placement")
        .expect("the matrix array builds");
    matrix.store_metadata().expect("the matrix metadata writes");
    matrix
        .store_array_subset(
            &ArraySubset::new_with_ranges(&[0..4, 0..5]),
            &[
                1i32, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 2, 0,
            ],
        )
        .expect("the matrix values write");
    let image = Image::open(&root).expect("the path matrix fixture opens");
    let level = image.pyramid().level(0);
    assert!(
        close(level.basis().column(0), [2.0, 0.0, 0.0]),
        "the x step doubles through the path affine: {:?}",
        level.basis().column(0)
    );
    assert!(
        close(level.origin(), [-8.0, -4.0, -2.0]),
        "the centered corner carries both the path affine and the translation: {:?}",
        level.origin()
    );
}

fn write_display_fixture(root: &Path, inline: bool) {
    let store = store(root);
    let rotation = if inline {
        json!({"type": "rotation", "rotation": [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]})
    } else {
        json!({"type": "rotation", "path": "coordinateTransformations/turn"})
    };
    let mut attributes = Map::new();
    attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.6",
            "multiscales": [{
                "name": "fixture",
                "coordinateSystems": [
                    { "name": "physical", "axes": axes() },
                    { "name": "output", "axes": [
                        { "name": "z", "type": "space", "unit": "micrometer" },
                        { "name": "y", "type": "space", "unit": "micrometer" },
                        { "name": "x", "type": "space", "unit": "micrometer" },
                    ]},
                ],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [{
                        "type": "sequence",
                        "input": { "path": "0" },
                        "output": { "name": "physical" },
                        "transformations": [
                            { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0] }
                        ],
                    }],
                }],
                "coordinateTransformations": [{
                    "type": "sequence",
                    "input": { "name": "physical" },
                    "output": { "name": "output" },
                    "transformations": [
                        { "type": "projectAxis", "droppedInputs": [0], "createdOutputs": [] },
                        rotation,
                    ],
                }],
            }],
        }),
    );
    group(&store, "/", attributes);
    voxels(&store, "/0");
    if !inline {
        let matrix = ArrayBuilder::new(vec![3, 3], vec![3, 3], float64(), FillValue::from(0.0f64))
            .build(store.clone(), "/coordinateTransformations/turn")
            .expect("the rotation array builds");
        matrix
            .store_metadata()
            .expect("the rotation metadata writes");
        matrix
            .store_array_subset(
                &ArraySubset::new_with_ranges(&[0..3, 0..3]),
                &[0.0f64, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            )
            .expect("the rotation values write");
    }
}

#[test]
fn a_display_rotation_at_a_path_matches_the_inline_rotation() {
    ledger();
    let inline_root = directory("rotation-inline");
    write_display_fixture(&inline_root, true);
    let path_root = directory("rotation-path");
    write_display_fixture(&path_root, false);
    let inline = Image::open(&inline_root).expect("the inline rotation fixture opens");
    let placed = Image::open(&path_root).expect("the path rotation fixture opens");
    let mut turned = 0.0f32;
    for axis in 0..3 {
        let wanted = inline.pyramid().level(0).basis().column(axis);
        let held = placed.pyramid().level(0).basis().column(axis);
        assert!(
            close(held, wanted),
            "axis {axis} agrees between path and inline rotation: {held:?} != {wanted:?}"
        );
        let identity = [0, 1, 2].map(|slot| if slot == axis { 1.0 } else { 0.0 });
        turned = turned.max(
            held.iter()
                .zip(&identity)
                .map(|(value, plain)| (value - plain).abs())
                .fold(0.0, f32::max),
        );
    }
    assert!(turned > 0.5, "the rotation visibly turns the placement");
}

fn write_scene_member(
    store: &Arc<dyn ReadableWritableStorageTraits>,
    path: &str,
    feature_x: usize,
) {
    let mut member_attributes = Map::new();
    member_attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.6",
            "multiscales": [{
                "name": "member",
                "coordinateSystems": [{ "name": "physical", "axes": axes() }],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [{
                        "type": "sequence",
                        "input": { "path": "0" },
                        "output": { "name": "physical" },
                        "transformations": [
                            { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0] }
                        ],
                    }],
                }],
            }],
        }),
    );
    group(store, path, member_attributes);
    feature_voxels(store, &format!("{path}/0"), feature_x);
}

#[test]
fn a_scene_affine_at_a_path_places_the_member() {
    ledger();
    let root = directory("scene");
    let store = store(&root);
    let mut attributes = Map::new();
    attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.6",
            "scene": {
                "coordinateSystems": [{ "name": "scene", "axes": axes() }],
                "coordinateTransformations": [
                    {
                        "type": "affine",
                        "affine": [
                            [1.0, 0.0, 0.0, 0.0, 0.0],
                            [0.0, 1.0, 0.0, 0.0, 0.0],
                            [0.0, 0.0, 1.0, 0.0, 0.0],
                            [0.0, 0.0, 0.0, 1.0, 0.0],
                        ],
                        "input": { "path": "anchor", "name": "physical" },
                        "output": { "name": "scene" },
                    },
                    {
                        "type": "affine",
                        "path": "coordinateTransformations/placement",
                        "input": { "path": "placed", "name": "physical" },
                        "output": { "name": "scene" },
                    },
                ],
            },
        }),
    );
    group(&store, "/", attributes);
    write_scene_member(&store, "/anchor", 0);
    write_scene_member(&store, "/placed", 3);
    let matrix = ArrayBuilder::new(vec![4, 5], vec![4, 5], float32(), FillValue::from(0.0f32))
        .build(store.clone(), "/coordinateTransformations/placement")
        .expect("the scene matrix array builds");
    matrix
        .store_metadata()
        .expect("the scene matrix metadata writes");
    matrix
        .store_array_subset(
            &ArraySubset::new_with_ranges(&[0..4, 0..5]),
            &[
                1.0f32, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
                0.0, 0.0, 1.0, 2.0,
            ],
        )
        .expect("the scene matrix values write");
    let scene = Image::open(&root).expect("the scene path matrix fixture opens");
    let data = scene
        .read_region(0, 0, 0, 0..10, 0..8, 0..4)
        .expect("the scene region reads");
    let VoxelData::U8(values) = data else {
        panic!("the scene region holds bytes");
    };
    let row = (0..10)
        .map(|x| values[(8 + 2) * 10 + x])
        .collect::<Vec<_>>();
    assert_eq!(
        row[0], 200,
        "the anchor feature stays at the scene origin: {row:?}"
    );
    assert_eq!(
        row[5], 200,
        "the placed feature lands two voxels along +x from its source position: {row:?}"
    );
    assert_eq!(
        row[3], 10,
        "the placed source position holds no feature: {row:?}"
    );
}

#[derive(Clone, Copy)]
enum Broken {
    Missing,
    Flat,
    Bool,
    Nan,
}

fn write_broken_fixture(root: &Path, broken: Broken) {
    let store = store(root);
    let mut attributes = Map::new();
    attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.5",
            "multiscales": [{
                "name": "fixture",
                "axes": axes(),
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [
                        {"type": "affine", "path": "coordinateTransformations/placement"},
                    ],
                }],
            }],
        }),
    );
    group(&store, "/", attributes);
    voxels(&store, "/0");
    match broken {
        Broken::Missing => {}
        Broken::Flat => {
            let matrix = ArrayBuilder::new(vec![20], vec![20], float32(), FillValue::from(0.0f32))
                .build(store.clone(), "/coordinateTransformations/placement")
                .expect("the flat matrix array builds");
            matrix
                .store_metadata()
                .expect("the flat matrix metadata writes");
        }
        Broken::Bool => {
            let matrix = ArrayBuilder::new(vec![4, 5], vec![4, 5], bool(), FillValue::from(false))
                .build(store.clone(), "/coordinateTransformations/placement")
                .expect("the bool matrix array builds");
            matrix
                .store_metadata()
                .expect("the bool matrix metadata writes");
        }
        Broken::Nan => {
            let matrix =
                ArrayBuilder::new(vec![4, 5], vec![4, 5], float32(), FillValue::from(0.0f32))
                    .build(store.clone(), "/coordinateTransformations/placement")
                    .expect("the nan matrix array builds");
            matrix
                .store_metadata()
                .expect("the nan matrix metadata writes");
            let mut values = vec![0.0f32; 20];
            values[0] = f32::NAN;
            matrix
                .store_array_subset(&ArraySubset::new_with_ranges(&[0..4, 0..5]), &values)
                .expect("the nan matrix values write");
        }
    }
}

#[test]
fn a_broken_path_matrix_is_refused_at_open() {
    ledger();
    for (name, broken, named) in [
        ("missing", Broken::Missing, false),
        ("flat", Broken::Flat, true),
        ("bool", Broken::Bool, true),
        ("nan", Broken::Nan, true),
    ] {
        let root = directory(name);
        write_broken_fixture(&root, broken);
        let error = match Image::open(&root) {
            Ok(_) => panic!("a {name} path matrix fails the open"),
            Err(error) => error,
        };
        if named {
            assert!(
                error.to_string().contains("matrix"),
                "the {name} refusal names the matrix: {error}"
            );
        }
    }
}
