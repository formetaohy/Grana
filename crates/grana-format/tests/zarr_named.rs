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
    let path = std::env::temp_dir().join(format!("grana-zarr-named-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path.join("image.ome.zarr")
}

fn axes3() -> Value {
    json!([
        { "name": "z", "type": "space", "unit": "micrometer", "discrete": false },
        { "name": "y", "type": "space", "unit": "micrometer", "discrete": false },
        { "name": "x", "type": "space", "unit": "micrometer", "discrete": false },
    ])
}

fn axes4() -> Value {
    json!([
        { "name": "c", "type": "channel", "discrete": true },
        { "name": "z", "type": "space", "unit": "micrometer", "discrete": false },
        { "name": "y", "type": "space", "unit": "micrometer", "discrete": false },
        { "name": "x", "type": "space", "unit": "micrometer", "discrete": false },
    ])
}

fn dataset(path: &str, output: &str) -> Value {
    json!({
        "path": path,
        "coordinateTransformations": [{
            "type": "scale",
            "scale": [1.0, 1.0, 1.0, 1.0],
            "input": { "path": path },
            "output": { "name": output },
        }],
    })
}

fn system(name: &str, axes: Value) -> Value {
    json!({ "name": name, "axes": axes })
}

fn write_root(
    root: &Path,
    version: &str,
    multiscale: Value,
    datasets: &[(&str, Vec<u64>)],
    extra: &[(String, Value)],
) {
    let store: Arc<dyn ReadableWritableStorageTraits> =
        Arc::new(FilesystemStore::new(root).expect("the fixture store opens"));
    let multiscale = match multiscale {
        Value::Array(mut entries) if entries.len() == 1 => entries.pop().expect("one multiscale"),
        other => other,
    };
    let mut attributes = Map::new();
    let mut ome = Map::new();
    ome.insert("version".to_string(), Value::String(version.to_string()));
    ome.insert("multiscales".to_string(), Value::Array(vec![multiscale]));
    attributes.insert("ome".to_string(), Value::Object(ome));
    for (key, value) in extra {
        attributes.insert(key.clone(), value.clone());
    }
    let mut builder = GroupBuilder::new();
    builder.attributes(attributes);
    builder
        .build(store.clone(), "/")
        .expect("the fixture group builds")
        .store_metadata()
        .expect("the fixture group metadata writes");
    for (path, shape) in datasets {
        let array = ArrayBuilder::new(shape.clone(), shape.clone(), uint8(), FillValue::from(0u8))
            .build(store.clone(), &format!("/{path}"))
            .expect("the fixture array builds");
        array.store_metadata().expect("the array metadata writes");
        let count: u64 = shape.iter().product();
        let voxels = vec![7u8; count as usize];
        let ranges: Vec<_> = shape.iter().map(|extent| 0..*extent).collect();
        array
            .store_array_subset(&ArraySubset::new_with_ranges(&ranges), &voxels)
            .expect("the voxels write");
    }
}

fn refusal(root: &Path, message: &str) -> String {
    match Image::open(root) {
        Ok(_) => panic!("{message}"),
        Err(error) => error.to_string(),
    }
}

fn opened(name: &str, multiscale: Value) -> Image {
    ledger();
    let root = directory(name);
    write_root(&root, "0.6", multiscale, &[("0", vec![1, 4, 4, 4])], &[]);
    Image::open(&root).expect("the named fixture opens")
}

fn refused(name: &str, multiscale: Value, fragment: &str) {
    ledger();
    let root = directory(name);
    write_root(&root, "0.6", multiscale, &[("0", vec![1, 4, 4, 4])], &[]);
    let error = refusal(&root, "the malformed fixture is refused");
    assert!(
        error.to_string().contains(fragment),
        "the refusal names `{fragment}`: {error}"
    );
}

#[test]
fn a_duplicate_coordinate_system_name_is_refused() {
    refused(
        "dup-system",
        json!([{
            "name": "fixture",
            "coordinateSystems": [
                system("physical", axes4()),
                system("physical", axes4()),
            ],
            "datasets": [dataset("0", "physical")],
        }]),
        "declared twice",
    );
}

#[test]
fn a_duplicate_axis_name_is_refused() {
    let axes = json!([
        { "name": "z", "type": "space", "unit": "micrometer" },
        { "name": "z", "type": "space", "unit": "micrometer" },
        { "name": "x", "type": "space", "unit": "micrometer" },
    ]);
    refused(
        "dup-axis",
        json!([{
            "name": "fixture",
            "coordinateSystems": [system("physical3", axes)],
            "datasets": [dataset("0", "physical3")],
        }]),
        "names the axis `z` twice",
    );
}

#[test]
fn datasets_disagreeing_on_the_intrinsic_system_are_refused() {
    refused(
        "split-intrinsic",
        json!([{
            "name": "fixture",
            "coordinateSystems": [
                system("physical", axes4()),
                system("other", axes4()),
            ],
            "datasets": [dataset("0", "physical"), dataset("1", "other")],
        }]),
        "not the intrinsic coordinate system",
    );
}

#[test]
fn a_rotation_inside_a_dataset_is_refused() {
    let rotated = json!({
        "path": "0",
        "coordinateTransformations": [{
            "type": "rotation",
            "rotation": [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
            "input": { "path": "0" },
            "output": { "name": "physical" },
        }],
    });
    refused(
        "rotated-dataset",
        json!([{
            "name": "fixture",
            "coordinateSystems": [system("physical", axes4())],
            "datasets": [rotated],
        }]),
        "not a scale, an identity",
    );
}

#[test]
fn a_future_minor_version_is_refused() {
    ledger();
    let root = directory("future");
    write_root(
        &root,
        "0.9",
        json!([{
            "name": "fixture",
            "coordinateSystems": [system("physical", axes4())],
            "datasets": [dataset("0", "physical")],
        }]),
        &[("0", vec![1, 4, 4, 4])],
        &[],
    );
    let error = refusal(&root, "a 0.9 store is not silently misread as 0.6");
    assert!(
        error.to_string().contains("OME-Zarr 0.9 is not supported"),
        "the refusal names the version: {error}"
    );
}

#[test]
fn a_disconnected_coordinate_system_is_refused() {
    refused(
        "disconnected",
        json!([{
            "name": "fixture",
            "coordinateSystems": [
                system("physical", axes4()),
                system("stage", axes3()),
            ],
            "datasets": [dataset("0", "physical")],
        }]),
        "not connected to the intrinsic coordinate system",
    );
}

#[test]
fn an_undeclared_endpoint_is_refused_even_off_the_display_path() {
    refused(
        "ghost-endpoint",
        json!([{
            "name": "fixture",
            "coordinateSystems": [
                system("physical", axes4()),
                system("stage", axes3()),
            ],
            "datasets": [dataset("0", "physical")],
            "coordinateTransformations": [
                {
                    "type": "sequence",
                    "input": { "name": "physical" },
                    "output": { "name": "stage" },
                    "transformations": [
                        { "type": "projectAxis", "droppedInputs": [0], "createdOutputs": [] },
                        { "type": "scale", "scale": [1.0, 1.0, 1.0] },
                    ],
                },
                {
                    "type": "scale",
                    "scale": [1.0, 1.0, 1.0],
                    "input": { "name": "stage" },
                    "output": { "name": "ghost" },
                },
            ],
        }]),
        "the coordinate system `ghost` is not declared",
    );
}

#[test]
fn an_identity_link_to_a_labels_system_opens_but_an_affine_one_is_refused() {
    let mut multiscale = json!([{
        "name": "fixture",
        "coordinateSystems": [system("physical", axes4())],
        "datasets": [dataset("0", "physical")],
        "coordinateTransformations": [{
            "type": "identity",
            "input": { "name": "physical" },
            "output": { "name": "physical", "path": "labels/cells" },
        }],
    }]);
    let image = opened("labels-identity", multiscale.clone());
    assert_eq!(image.pyramid().level(0).extent().x(), 4);
    multiscale[0]["coordinateTransformations"][0] = json!({
        "type": "affine",
        "affine": [
            [1.0, 0.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0, 0.0],
        ],
        "input": { "name": "physical" },
        "output": { "name": "physical", "path": "labels/cells" },
    });
    refused(
        "labels-affine",
        multiscale,
        "not an identity, a scale or a translation",
    );
}

#[test]
fn a_chained_display_route_opens_at_the_first_system() {
    let image = opened(
        "chained",
        json!([{
            "name": "fixture",
            "coordinateSystems": [
                system("physical", axes4()),
                system("mid", axes3()),
                system("stage", axes3()),
            ],
            "datasets": [dataset("0", "physical")],
            "coordinateTransformations": [
                {
                    "type": "scale",
                    "scale": [2.0, 2.0, 2.0],
                    "input": { "name": "stage" },
                    "output": { "name": "mid" },
                },
                {
                    "type": "sequence",
                    "input": { "name": "physical" },
                    "output": { "name": "mid" },
                    "transformations": [
                        { "type": "projectAxis", "droppedInputs": [0], "createdOutputs": [] },
                        { "type": "scale", "scale": [3.0, 3.0, 3.0] },
                    ],
                },
            ],
        }]),
    );
    assert_eq!(
        image.pyramid().level(0).basis().step(0),
        3.0,
        "the display placement follows the intrinsic to mid scale"
    );
}

fn write_field_image(root: &Path, discrete: Value, component_first: bool) {
    let store: Arc<dyn ReadableWritableStorageTraits> =
        Arc::new(FilesystemStore::new(root).expect("the fixture store opens"));
    let mut attributes = Map::new();
    attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.6",
            "multiscales": [{
                "name": "fixture",
                "coordinateSystems": [
                    { "name": "physical", "axes": axes4() },
                    { "name": "output", "axes": axes4() },
                ],
                "datasets": [dataset("0", "physical")],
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
    let mut builder = GroupBuilder::new();
    builder.attributes(attributes);
    builder
        .build(store.clone(), "/")
        .expect("the fixture group builds")
        .store_metadata()
        .expect("the fixture group metadata writes");
    let component = if discrete.is_null() {
        json!({ "name": "d", "type": "displacement" })
    } else {
        json!({ "name": "d", "type": "displacement", "discrete": discrete })
    };
    let spatial = json!([
        { "name": "z", "type": "space", "unit": "micrometer", "discrete": false },
        { "name": "y", "type": "space", "unit": "micrometer", "discrete": false },
        { "name": "x", "type": "space", "unit": "micrometer", "discrete": false },
    ]);
    let channel = json!({ "name": "c", "type": "channel", "discrete": true });
    let mut field_axes: Vec<Value> = spatial.as_array().expect("the spatial axes list").clone();
    if component_first {
        field_axes.insert(0, channel);
        field_axes.insert(0, component);
    } else {
        field_axes.push(component);
        field_axes.insert(0, channel);
    }
    let shape: Vec<u64> = if component_first {
        vec![4, 1, 4, 4, 4]
    } else {
        vec![1, 4, 4, 4, 4]
    };
    let mut field_attributes = Map::new();
    field_attributes.insert(
        "ome".to_string(),
        json!({
            "version": "0.6",
            "multiscales": [{
                "name": "field",
                "coordinateSystems": [{ "name": "physical", "axes": field_axes }],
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
        vec![1, 4, 4, 4],
        vec![1, 4, 4, 4],
        uint8(),
        FillValue::from(0u8),
    )
    .build(store.clone(), "/0")
    .expect("the image array builds");
    image.store_metadata().expect("the image metadata writes");
    let field = ArrayBuilder::new(
        shape.clone(),
        shape.clone(),
        float32(),
        FillValue::from(0.0f32),
    )
    .build(store.clone(), "/coordinateTransformations/dfield/0")
    .expect("the field array builds");
    field.store_metadata().expect("the field metadata writes");
}

#[test]
fn a_field_whose_vector_axis_is_not_discrete_is_refused() {
    ledger();
    let root = directory("field-continuous");
    write_field_image(&root, json!(false), true);
    let error = refusal(&root, "a continuous vector axis is refused");
    assert!(
        error.to_string().contains("vector axis is not discrete"),
        "the refusal names the discrete requirement: {error}"
    );
    let root = directory("field-discrete-missing");
    write_field_image(&root, Value::Null, true);
    let error = refusal(&root, "a vector axis without discrete is refused");
    assert!(
        error.to_string().contains("vector axis is not discrete"),
        "the refusal names the discrete requirement: {error}"
    );
}

#[test]
fn a_field_whose_vector_axis_follows_the_spatial_axes_is_refused() {
    ledger();
    let root = directory("field-last");
    write_field_image(&root, json!(true), false);
    let error = refusal(&root, "a trailing vector axis is refused");
    assert!(
        error
            .to_string()
            .contains("vector axis follows a spatial axis"),
        "the refusal names the axis order: {error}"
    );
}
