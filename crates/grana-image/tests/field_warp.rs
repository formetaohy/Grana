use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use grana_image::{Image, Source};
use grana_volume::VoxelData;
use grana_warp::Warp;
use serde_json::{Map, json};
use zarrs::array::data_type::{float32, uint8};
use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;
use zarrs::storage::ReadableWritableStorageTraits;

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn directory() -> PathBuf {
    let path = std::env::temp_dir().join(format!("grana-field-warp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path.join("image.ome.zarr")
}

fn axes() -> serde_json::Value {
    json!([
        { "name": "c", "type": "channel" },
        { "name": "z", "type": "space", "unit": "micrometer" },
        { "name": "y", "type": "space", "unit": "micrometer" },
        { "name": "x", "type": "space", "unit": "micrometer" },
    ])
}

fn write_fixture(root: &Path) {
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
    for node in 0..4 * 8 * 8 {
        vectors[node + 768] = 1.0;
    }
    field
        .store_array_subset(
            &ArraySubset::new_with_ranges(&[0..4, 0..1, 0..4, 0..8, 0..8]),
            &vectors,
        )
        .expect("the field vectors write");
}

#[test]
fn a_displacement_field_moves_the_feature_one_voxel_in_the_display() {
    ledger();
    let root = directory();
    write_fixture(&root);
    let image = Image::open(&Source::file(root)).expect("the warped fixture opens");
    let ranges: [Range<u32>; 3] = [0..8, 0..8, 1..2];
    let data = image
        .read_region(0, 0, 0, &ranges, &Warp::IDENTITY)
        .expect("the warped plane reads");
    let VoxelData::U8(values) = data else {
        panic!("the fixture plane holds bytes");
    };
    assert_eq!(
        values[2 * 8 + 4],
        200,
        "the feature lands one voxel along +x in display space"
    );
    assert_eq!(
        values[2 * 8 + 3],
        10,
        "the source voxel no longer holds the feature"
    );
}
