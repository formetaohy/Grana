use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use grana_format::zarr::Image;
use serde_json::{Map, Value, json};
use zarrs::array::data_type::{float32, uint8};
use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;
use zarrs::storage::ReadableWritableStorageTraits;

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn directory(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("grana-zarr-field-{name}-{}", std::process::id()));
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

fn write_fixture(root: &Path, kind: &str, interpolation: &str, coordinates: bool) {
    let store: Arc<dyn ReadableWritableStorageTraits> =
        Arc::new(FilesystemStore::new(root).expect("the fixture store opens"));
    let mut root_attributes = Map::new();
    root_attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.6",
            "multiscales": [{
                "name": "fixture",
                "coordinateSystems": [
                    { "name": "physical", "axes": axes() },
                    { "name": "output", "axes": axes() },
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
                    "type": kind,
                    "path": "coordinateTransformations/dfield",
                    "interpolation": interpolation,
                    "input": { "name": "physical" },
                    "output": { "name": "output" },
                }],
            }],
        }),
    );
    let mut builder = GroupBuilder::new();
    builder.attributes(root_attributes);
    builder
        .build(store.clone(), "/")
        .expect("the fixture group builds")
        .store_metadata()
        .expect("the fixture group metadata writes");
    let mut field_attributes = Map::new();
    field_attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.5",
            "multiscales": [{
                "name": "field",
                "axes": [
                    { "name": "c", "type": "channel" },
                    { "name": "z", "type": "space", "unit": "micrometer" },
                    { "name": "y", "type": "space", "unit": "micrometer" },
                    { "name": "x", "type": "space", "unit": "micrometer" },
                    { "name": "d", "type": if coordinates { "coordinate" } else { "displacement" }, "discrete": true },
                ],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [
                        { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0, 1.0] },
                        { "type": "translation", "translation": [0.0, 0.0, 0.0, 0.0, 0.0] },
                    ],
                }],
            }],
        }),
    );
    let mut field_builder = GroupBuilder::new();
    field_builder.attributes(field_attributes);
    field_builder
        .build(store.clone(), "/coordinateTransformations/dfield")
        .expect("the field group builds")
        .store_metadata()
        .expect("the field group metadata writes");
    let image = ArrayBuilder::new(
        vec![1, 4, 8, 8],
        vec![1, 4, 8, 8],
        uint8(),
        FillValue::from(0u8),
    )
    .build(store.clone(), "/0")
    .expect("the image array builds");
    image
        .store_metadata()
        .expect("the image array metadata writes");
    let mut voxels = vec![10u8; 4 * 8 * 8];
    voxels[(8 + 2) * 8 + 3] = 200;
    image
        .store_array_subset(
            &ArraySubset::new_with_ranges(&[0..1, 0..4, 0..8, 0..8]),
            &voxels,
        )
        .expect("the image voxels write");
    let field = ArrayBuilder::new(
        vec![1, 4, 8, 8, 4],
        vec![1, 4, 8, 8, 4],
        float32(),
        FillValue::from(0.0f32),
    )
    .build(store.clone(), "/coordinateTransformations/dfield/0")
    .expect("the field array builds");
    field
        .store_metadata()
        .expect("the field array metadata writes");
    let mut vectors = vec![0.0f32; 4 * 8 * 8 * 4];
    for z in 0..4 {
        for y in 0..8 {
            for x in 0..8 {
                let node = ((z * 8 + y) * 8 + x) * 4;
                if coordinates {
                    vectors[node + 1] = z as f32;
                    vectors[node + 2] = y as f32;
                    vectors[node + 3] = x as f32 + 1.0;
                } else {
                    vectors[node + 3] = 1.0;
                }
            }
        }
    }
    field
        .store_array_subset(
            &ArraySubset::new_with_ranges(&[0..1, 0..4, 0..8, 0..8, 0..4]),
            &vectors,
        )
        .expect("the field vectors write");
}

#[test]
fn a_displacement_field_warps_the_image_by_one_voxel() {
    ledger();
    let root = directory("displacements");
    write_fixture(&root, "displacements", "linear", false);
    let image = Image::open(&root).expect("the displacement fixture opens");
    assert_eq!(
        image.warp().sample([3.0, 2.0, 1.0]),
        [-1.0, 0.0, 0.0],
        "a constant +x displacement resamples one voxel back"
    );
    assert_eq!(
        image.pyramid().level(0).basis().column(0),
        [1.0, 0.0, 0.0],
        "the affine placement stays the dataset placement"
    );
}

#[test]
fn a_coordinate_field_warps_the_image_by_one_voxel() {
    ledger();
    let root = directory("coordinates");
    write_fixture(&root, "coordinates", "linear", true);
    let image = Image::open(&root).expect("the coordinate fixture opens");
    assert_eq!(
        image.warp().sample([3.0, 2.0, 1.0]),
        [-1.0, 0.0, 0.0],
        "absolute coordinates shifted by +x resample one voxel back"
    );
}

fn write_member_fixture(root: &Path) {
    let store: Arc<dyn ReadableWritableStorageTraits> =
        Arc::new(FilesystemStore::new(root).expect("the fixture store opens"));
    let mut root_attributes = Map::new();
    root_attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.6",
            "scene": {
                "coordinateTransformations": [{
                    "input": { "path": "member", "name": "physical" },
                    "output": { "name": "scene" },
                    "transformations": [{ "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0] }],
                }],
            },
        }),
    );
    let mut builder = GroupBuilder::new();
    builder.attributes(root_attributes);
    builder
        .build(store.clone(), "/")
        .expect("the fixture group builds")
        .store_metadata()
        .expect("the fixture group metadata writes");
    let mut member_attributes = Map::new();
    member_attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.6",
            "multiscales": [{
                "name": "member",
                "coordinateSystems": [
                    { "name": "physical", "axes": axes() },
                    { "name": "output", "axes": axes() },
                ],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [{
                        "type": "sequence",
                        "input": { "path": "0" },
                        "output": { "name": "physical" },
                        "transformations": [{ "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0] }],
                    }],
                }],
                "coordinateTransformations": [{
                    "type": "displacements",
                    "path": "coordinateTransformations/dfield",
                    "interpolation": "linear",
                    "input": { "name": "physical" },
                    "output": { "name": "output" },
                }],
            }],
        }),
    );
    let mut member_builder = GroupBuilder::new();
    member_builder.attributes(member_attributes);
    member_builder
        .build(store.clone(), "/member")
        .expect("the member group builds")
        .store_metadata()
        .expect("the member group metadata writes");
    let image = ArrayBuilder::new(
        vec![1, 4, 8, 8],
        vec![1, 4, 8, 8],
        uint8(),
        FillValue::from(0u8),
    )
    .build(store.clone(), "/member/0")
    .expect("the member array builds");
    image
        .store_metadata()
        .expect("the member array metadata writes");
}

#[test]
fn a_scene_member_field_is_refused_at_open() {
    ledger();
    let root = directory("member");
    write_member_fixture(&root);
    let error = match Image::open(&root) {
        Ok(_) => panic!("a warped scene member fails the open"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("scene member"),
        "the refusal names the scene member field: {error}"
    );
}

#[test]
fn a_cubic_field_is_refused_at_open() {
    ledger();
    let root = directory("cubic");
    write_fixture(&root, "displacements", "cubic", false);
    assert!(
        Image::open(&root).is_err(),
        "a field interpolation grana does not honour fails the open"
    );
}
