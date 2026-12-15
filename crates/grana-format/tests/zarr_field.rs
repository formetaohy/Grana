use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use grana_format::zarr::Image;
use grana_volume::VoxelData;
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

fn write_fixture(root: &Path, kind: &str, interpolation: &str, coordinates: bool, ramp: bool) {
    write_fixture_transform(
        root,
        json!({
            "type": kind,
            "path": "coordinateTransformations/dfield",
            "interpolation": interpolation,
            "input": { "name": "physical" },
            "output": { "name": "output" },
        }),
        coordinates,
        ramp,
    )
}

fn write_fixture_transform(root: &Path, transform: Value, coordinates: bool, ramp: bool) {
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
                "coordinateTransformations": [transform],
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
            "version": "0.6",
            "multiscales": [{
                "name": "field",
                "coordinateSystems": [{
                    "name": "physical",
                    "axes": [
                        { "name": "d", "type": if coordinates { "coordinate" } else { "displacement" }, "discrete": true },
                        { "name": "c", "type": "channel", "discrete": true },
                        { "name": "z", "type": "space", "unit": "micrometer", "discrete": false },
                        { "name": "y", "type": "space", "unit": "micrometer", "discrete": false },
                        { "name": "x", "type": "space", "unit": "micrometer", "discrete": false },
                    ],
                }],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [{
                        "type": "scale",
                        "scale": [1.0, 1.0, 1.0, 1.0, 1.0],
                        "input": { "path": "0" },
                        "output": { "name": "physical" },
                    }],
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
        vec![4, 1, 4, 8, 8],
        vec![4, 1, 4, 8, 8],
        float32(),
        FillValue::from(0.0f32),
    )
    .build(store.clone(), "/coordinateTransformations/dfield/0")
    .expect("the field array builds");
    field
        .store_metadata()
        .expect("the field array metadata writes");
    let mut vectors = vec![0.0f32; 4 * 4 * 8 * 8];
    for z in 0..4 {
        for y in 0..8 {
            for x in 0..8 {
                let node = (z * 8 + y) * 8 + x;
                if coordinates {
                    vectors[node + 256] = z as f32;
                    vectors[node + 512] = y as f32;
                    vectors[node + 768] = x as f32 + 1.0;
                } else {
                    vectors[node + 768] = if ramp { x as f32 } else { 1.0 };
                }
            }
        }
    }
    field
        .store_array_subset(
            &ArraySubset::new_with_ranges(&[0..4, 0..1, 0..4, 0..8, 0..8]),
            &vectors,
        )
        .expect("the field vectors write");
}

#[test]
fn a_displacement_field_warps_the_image_by_one_voxel() {
    ledger();
    let root = directory("displacements");
    write_fixture(&root, "displacements", "linear", false, false);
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
    write_fixture(&root, "coordinates", "linear", true, false);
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
                "coordinateSystems": [{ "name": "scene", "axes": axes() }],
                "coordinateTransformations": [{
                    "type": "sequence",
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
    let mut voxels = vec![10u8; 4 * 8 * 8];
    voxels[(8 + 2) * 8 + 3] = 200;
    image
        .store_array_subset(
            &ArraySubset::new_with_ranges(&[0..1, 0..4, 0..8, 0..8]),
            &voxels,
        )
        .expect("the member voxels write");
    let mut field_attributes = Map::new();
    field_attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.6",
            "multiscales": [{
                "name": "field",
                "coordinateSystems": [{
                    "name": "physical",
                    "axes": [
                        { "name": "d", "type": "displacement", "discrete": true },
                        { "name": "c", "type": "channel", "discrete": true },
                        { "name": "z", "type": "space", "unit": "micrometer", "discrete": false },
                        { "name": "y", "type": "space", "unit": "micrometer", "discrete": false },
                        { "name": "x", "type": "space", "unit": "micrometer", "discrete": false },
                    ],
                }],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [{
                        "type": "scale",
                        "scale": [1.0, 1.0, 1.0, 1.0, 1.0],
                        "input": { "path": "0" },
                        "output": { "name": "physical" },
                    }],
                }],
            }],
        }),
    );
    let mut field_builder = GroupBuilder::new();
    field_builder.attributes(field_attributes);
    field_builder
        .build(store.clone(), "/member/coordinateTransformations/dfield")
        .expect("the member field group builds")
        .store_metadata()
        .expect("the member field group metadata writes");
    let field = ArrayBuilder::new(
        vec![4, 1, 4, 8, 8],
        vec![4, 1, 4, 8, 8],
        float32(),
        FillValue::from(0.0f32),
    )
    .build(store.clone(), "/member/coordinateTransformations/dfield/0")
    .expect("the member field array builds");
    field
        .store_metadata()
        .expect("the member field array metadata writes");
    let mut vectors = vec![0.0f32; 4 * 4 * 8 * 8];
    for node in 0..4 * 8 * 8 {
        vectors[node + 768] = 1.0;
    }
    field
        .store_array_subset(
            &ArraySubset::new_with_ranges(&[0..4, 0..1, 0..4, 0..8, 0..8]),
            &vectors,
        )
        .expect("the member field vectors write");
}

fn write_direct_member_fixture(root: &Path) {
    let store: Arc<dyn ReadableWritableStorageTraits> =
        Arc::new(FilesystemStore::new(root).expect("the fixture store opens"));
    let mut root_attributes = Map::new();
    root_attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.6",
            "scene": {
                "coordinateSystems": [{ "name": "scene", "axes": axes() }],
                "coordinateTransformations": [{
                    "type": "sequence",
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
            "version": "0.5",
            "multiscales": [{
                "name": "member",
                "axes": axes(),
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [
                        { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0] },
                        { "type": "translation", "translation": [0.0, 0.0, 0.0, 0.0] },
                    ],
                }],
                "coordinateTransformations": [{
                    "type": "displacements",
                    "path": "coordinateTransformations/dfield",
                    "interpolation": "linear",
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
fn a_field_group_with_its_component_axis_first_warps_the_image() {
    ledger();
    let root = directory("field06");
    let store: Arc<dyn ReadableWritableStorageTraits> =
        Arc::new(FilesystemStore::new(&root).expect("the fixture store opens"));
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
                    "type": "displacements",
                    "path": "coordinateTransformations/dfield",
                    "interpolation": "cubic",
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
            "version": "0.6",
            "multiscales": [{
                "name": "field",
                "coordinateSystems": [{
                    "name": "physical",
                    "axes": [
                        { "name": "c", "type": "displacement", "discrete": true },
                        { "name": "z", "type": "space", "unit": "micrometer" },
                        { "name": "y", "type": "space", "unit": "micrometer" },
                        { "name": "x", "type": "space", "unit": "micrometer" },
                    ],
                }],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [{
                        "type": "sequence",
                        "input": { "path": "0" },
                        "output": { "name": "physical" },
                        "transformations": [
                            { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0] },
                            { "type": "translation", "translation": [0.0, 0.0, 0.0, 0.0] },
                        ],
                    }],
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
    let field = ArrayBuilder::new(
        vec![4, 4, 8, 8],
        vec![4, 4, 8, 8],
        float32(),
        FillValue::from(0.0f32),
    )
    .build(store.clone(), "/coordinateTransformations/dfield/0")
    .expect("the field array builds");
    field
        .store_metadata()
        .expect("the field array metadata writes");
    let mut vectors = vec![0.0f32; 4 * 4 * 8 * 8];
    for node in 0..4 * 8 * 8 {
        vectors[3 * 4 * 8 * 8 + node] = 1.0;
    }
    field
        .store_array_subset(
            &ArraySubset::new_with_ranges(&[0..4, 0..4, 0..8, 0..8]),
            &vectors,
        )
        .expect("the field vectors write");
    let image = Image::open(&root).expect("the 0.6 field fixture opens");
    let sample = image.warp().sample([3.0, 2.0, 1.0]);
    assert!(
        (sample[0] + 1.0).abs() < 1.0e-3 && sample[1] == 0.0 && sample[2] == 0.0,
        "a component-first field still displaces +x by one voxel: {sample:?}"
    );
}

#[test]
fn a_scene_member_field_stays_off_its_intrinsic_placement() {
    ledger();
    let root = directory("member");
    write_member_fixture(&root);
    let member = Image::open_group(&root, "/member").expect("the standalone member opens");
    assert_eq!(
        member.warp().sample([3.0, 2.0, 1.0]),
        [-1.0, 0.0, 0.0],
        "the member field warps its own display by one voxel"
    );
    let scene = Image::open(&root).expect("the scene fixture opens");
    let data = scene
        .read_region(0, 0, 0, 0..8, 0..8, 0..4)
        .expect("the scene region reads");
    let VoxelData::U8(values) = data else {
        panic!("the scene region holds bytes");
    };
    assert_eq!(
        values[(8 + 2) * 8 + 3],
        200,
        "the feature keeps its intrinsic position in the scene"
    );
    assert_eq!(
        values[(8 + 2) * 8 + 4],
        10,
        "the member field does not shift the feature in the scene"
    );
}

#[test]
fn a_direct_scene_member_field_is_refused_at_open() {
    ledger();
    let root = directory("direct-member");
    write_direct_member_fixture(&root);
    let error = match Image::open(&root) {
        Ok(_) => panic!("a warped direct scene member fails the open"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("scene member"),
        "the refusal names the scene member field: {error}"
    );
}

#[test]
fn a_nearest_field_reads_the_closest_node() {
    ledger();
    let root = directory("nearest");
    write_fixture(&root, "displacements", "nearest", false, true);
    let image = Image::open(&root).expect("the nearest fixture opens");
    assert_eq!(
        image.warp().sample([2.4, 2.0, 1.0]),
        [-2.0, 0.0, 0.0],
        "a point below the midpoint takes the nearer node"
    );
    assert_eq!(
        image.warp().sample([2.5, 2.0, 1.0]),
        [-3.0, 0.0, 0.0],
        "a midpoint takes the upper node instead of blending"
    );
    let root = directory("ramp-linear");
    write_fixture(&root, "displacements", "linear", false, true);
    let image = Image::open(&root).expect("the linear ramp fixture opens");
    assert_eq!(
        image.warp().sample([2.5, 2.0, 1.0]),
        [-2.5, 0.0, 0.0],
        "the same ramp blends under linear interpolation"
    );
}

#[test]
fn a_cubic_bspline_field_passes_through_its_nodes() {
    ledger();
    let root = directory("cubic-bspline");
    write_fixture(&root, "displacements", "bspline-cubic", false, true);
    let image = Image::open(&root).expect("the cubic bspline fixture opens");
    let node = image.warp().sample([2.0, 2.0, 1.0]);
    assert!(
        (node[0] + 2.0).abs() < 1.0e-3,
        "a cubic field reads its node value: {node:?}"
    );
    let midpoint = image.warp().sample([2.5, 2.0, 1.0]);
    assert!(
        (midpoint[0] + 2.5).abs() < 0.1,
        "a cubic field reproduces the ramp between its nodes: {midpoint:?}"
    );
}

#[test]
fn a_windowed_sinc_field_passes_through_its_nodes() {
    ledger();
    let root = directory("windowed-sinc");
    write_fixture(&root, "displacements", "windowed-sinc", false, true);
    let image = Image::open(&root).expect("the windowed sinc fixture opens");
    let node = image.warp().sample([2.0, 2.0, 1.0]);
    assert!(
        (node[0] + 2.0).abs() < 1.0e-3,
        "a windowed sinc field reads its node value: {node:?}"
    );
    let midpoint = image.warp().sample([2.5, 2.0, 1.0]);
    assert!(
        (midpoint[0] + 2.5).abs() < 0.1,
        "a windowed sinc field reproduces the ramp between its nodes: {midpoint:?}"
    );
}

#[test]
fn an_unknown_field_interpolation_is_refused_at_open() {
    ledger();
    let root = directory("quintic");
    write_fixture(&root, "displacements", "quintic", false, false);
    assert!(
        Image::open(&root).is_err(),
        "a field interpolation grana does not honour fails the open"
    );
}

#[test]
fn a_bijection_with_its_field_in_the_forward_direction_warps_the_image() {
    ledger();
    let root = directory("bijection-forward");
    write_fixture_transform(
        &root,
        json!({
            "type": "bijection",
            "input": { "name": "physical" },
            "output": { "name": "output" },
            "forward": {
                "type": "displacements",
                "path": "coordinateTransformations/dfield",
                "interpolation": "linear",
            },
            "inverse": {
                "type": "affine",
                "affine": [
                    [1.0, 0.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0, 0.0],
                ],
            },
        }),
        false,
        false,
    );
    let image = Image::open(&root).expect("the bijection fixture opens");
    assert_eq!(
        image.warp().sample([3.0, 2.0, 1.0]),
        [-1.0, 0.0, 0.0],
        "the forward field of a bijection resamples like a plain field"
    );
}

#[test]
fn a_bijection_with_its_field_in_the_inverse_direction_pulls_back() {
    ledger();
    let root = directory("bijection-inverse");
    write_fixture_transform(
        &root,
        json!({
            "type": "bijection",
            "input": { "name": "physical" },
            "output": { "name": "output" },
            "forward": {
                "type": "affine",
                "affine": [
                    [1.0, 0.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0, 0.0],
                ],
            },
            "inverse": {
                "type": "displacements",
                "path": "coordinateTransformations/dfield",
                "interpolation": "linear",
            },
        }),
        false,
        false,
    );
    let image = Image::open(&root).expect("the inverse bijection fixture opens");
    assert_eq!(
        image.warp().sample([3.0, 2.0, 1.0]),
        [1.0, 0.0, 0.0],
        "the inverse field of a bijection is the pullback itself"
    );
    assert_eq!(
        image.pyramid().level(0).basis().column(0),
        [1.0, 0.0, 0.0],
        "the affine placement stays the dataset placement"
    );
}

#[test]
fn a_bijection_mapped_into_the_intrinsic_system_pulls_back_by_its_forward_field() {
    ledger();
    let root = directory("bijection-pullback");
    write_fixture_transform(
        &root,
        json!({
            "type": "bijection",
            "input": { "name": "output" },
            "output": { "name": "physical" },
            "forward": {
                "type": "displacements",
                "path": "coordinateTransformations/dfield",
                "interpolation": "linear",
            },
            "inverse": {
                "type": "affine",
                "affine": [
                    [1.0, 0.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0, 0.0],
                ],
            },
        }),
        false,
        false,
    );
    let image = Image::open(&root).expect("the pullback bijection fixture opens");
    assert_eq!(
        image.warp().sample([3.0, 2.0, 1.0]),
        [1.0, 0.0, 0.0],
        "a forward field aimed at the intrinsic system pulls back directly"
    );
}
