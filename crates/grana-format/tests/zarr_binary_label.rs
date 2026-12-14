use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use grana_format::zarr::Image;
use grana_volume::{Reduction, VoxelSemantics};
use serde_json::json;
use zarrs::array::data_type::uint8;
use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn directory(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("grana-zarr-label-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path.join("image.ome.zarr")
}

fn write_dataset(path: &Path, labelled: bool, window_max: f64, values: &[u8]) {
    let store = Arc::new(FilesystemStore::new(path).expect("the fixture store opens"));
    let mut builder = GroupBuilder::new();
    let mut attributes = serde_json::Map::new();
    attributes.insert(
        "multiscales".to_string(),
        json!([{
            "version": "0.4",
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
        }]),
    );
    attributes.insert(
        "omero".to_string(),
        json!({
            "channels": [{
                "label": "mask",
                "window": { "min": 0.0, "max": window_max },
            }],
        }),
    );
    if labelled {
        attributes.insert(
            "image-label".to_string(),
            json!({ "version": "0.1", "source": "fixture" }),
        );
    }
    builder.attributes(attributes);
    let group = builder
        .build(store.clone(), "/")
        .expect("the fixture group builds");
    group
        .store_metadata()
        .expect("the fixture group metadata writes");
    let array = ArrayBuilder::new(
        vec![1, 2, 16, 16],
        vec![1, 2, 16, 16],
        uint8(),
        FillValue::from(0u8),
    )
    .build(store.clone(), "/0")
    .expect("the fixture array builds");
    array
        .store_metadata()
        .expect("the fixture array metadata writes");
    let subset = ArraySubset::new_with_ranges(&[0..1, 0..2, 0..16, 0..16]);
    array
        .store_array_subset(&subset, values)
        .expect("the fixture voxels write");
}

fn binary_values() -> Vec<u8> {
    (0..2 * 16 * 16)
        .map(|index| ((index % 16) / 8) as u8)
        .collect()
}

fn multi_values() -> Vec<u8> {
    (0..2 * 16 * 16)
        .map(|index| {
            let x = (index % 16) / 8;
            let y = ((index / 16) % 16) / 8;
            (x + 2 * y) as u8
        })
        .collect()
}

#[test]
fn a_binary_label_image_opens_as_a_presence_domain() {
    ledger();
    let root = directory("binary");
    write_dataset(&root, true, 1.0, &binary_values());
    let image = Image::open(&root).expect("the binary label fixture opens");
    let channels = image.pyramid().channels();
    assert_eq!(channels.len(), 1);
    let channel = &channels[0];
    assert_eq!(
        channel.semantics(),
        VoxelSemantics::Presence,
        "a binary label domain reduces by presence, not by vote"
    );
    assert_eq!(
        channel.semantics().reduction(),
        Reduction::Presence,
        "one foreground voxel survives every coarsening"
    );
    assert_eq!(
        channel.labels(),
        Some(1),
        "the domain names its single foreground"
    );
    assert!(channel.indexed(), "the domain keeps label colouring");
}

#[test]
fn a_multi_label_image_keeps_the_dominant_domain() {
    ledger();
    let root = directory("multi");
    write_dataset(&root, true, 3.0, &multi_values());
    let image = Image::open(&root).expect("the multi label fixture opens");
    let channels = image.pyramid().channels();
    assert_eq!(channels.len(), 1);
    let channel = &channels[0];
    assert_eq!(
        channel.semantics(),
        VoxelSemantics::Label,
        "a domain reaching label three still votes"
    );
    assert_eq!(
        channel.semantics().reduction(),
        Reduction::Dominant,
        "several labels reduce by majority"
    );
    assert_eq!(
        channel.labels(),
        Some(3),
        "the domain names its three labels"
    );
    assert!(channel.indexed(), "the domain keeps label colouring");
}
