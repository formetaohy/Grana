use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, Once};

use grana_image::{Image, Source};
use grana_pipeline::Channels;
use grana_plugin_api::{Digest, Pinned};
use grana_plugin_host::Registry;
use grana_plugin_reference::{reference_manifest, reference_wasm};
use grana_scene::{Dataset, DerivedSpec, Scene};
use grana_volume::{Intensity, VoxelData};
use grana_warp::Warps;
use serde_json::{Map, json};
use zarrs::array::data_type::uint8;
use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;
use zarrs::storage::ReadableWritableStorageTraits;

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn directory() -> PathBuf {
    let path = std::env::temp_dir().join(format!("grana-plugin-channel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path.join("image.ome.zarr")
}

fn write_fixture(root: &std::path::Path) {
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
                    { "name": "c", "type": "channel" },
                    { "name": "z", "type": "space", "unit": "micrometer" },
                    { "name": "y", "type": "space", "unit": "micrometer" },
                    { "name": "x", "type": "space", "unit": "micrometer" },
                ],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [
                        { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0] }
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
        vec![1, 1, 2, 3],
        vec![1, 1, 2, 3],
        uint8(),
        FillValue::from(0u8),
    )
    .build(store.clone(), "/0")
    .expect("the image array builds");
    image
        .store_metadata()
        .expect("the image array metadata writes");
    image
        .store_array_subset(
            &ArraySubset::new_with_ranges(&[0..1, 0..1, 0..2, 0..3]),
            &[1u8, 2, 3, 4, 5, 6],
        )
        .expect("the image voxels write");
}

#[test]
fn the_reference_plugin_processes_a_derived_channel() {
    ledger();
    let mut registry = Registry::default();
    registry.register(reference_manifest(), reference_wasm().to_vec());
    let digest = Digest::of(reference_wasm());
    grana_plugin_api::install(Arc::new(registry)).expect("the test installs its runtime once");

    let root = directory();
    write_fixture(&root);
    let image = Arc::new(Image::open(&Source::file(root)).expect("the fixture opens"));
    let mut scene = Scene::new(Dataset::zarr("fixture", image.pyramid().clone()));
    scene
        .add_derived(DerivedSpec::processed(
            0,
            "plug",
            [1.0, 0.0, 0.0],
            Intensity::new(0.0, 255.0),
            Pinned::new("reference", digest),
            vec![2.0, 1.0],
        ))
        .expect("the plugin channel joins the scene");

    let channels = Channels::render(Arc::clone(&image), &scene);
    let ranges: [Range<u32>; 3] = [0..3, 0..2, 0..1];
    let data = channels
        .read_region(
            0,
            0,
            1,
            &ranges,
            &Warps::uniform(1, grana_warp::Warp::IDENTITY),
            &grana_sync::Cancel::new(),
        )
        .expect("the plugin channel reads");
    assert_eq!(
        data,
        VoxelData::F32(vec![3.0, 5.0, 7.0, 9.0, 11.0, 13.0]),
        "the reference plugin doubles every voxel and adds one"
    );
}
