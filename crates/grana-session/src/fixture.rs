use std::path::PathBuf;
use std::sync::Arc;

use grana_archive::{Block, Channel, Fill, ImageSpec};
use grana_sync::Cancel;
use grana_volume::{
    Calibration, Extent, Intensity, Level, NoData, Spacing, VoxelData, VoxelFormat, VoxelSemantics,
};
use zarrs::array::data_type::uint8;
use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;
use zarrs::storage::ReadableWritableStorageTraits;

type Store = Arc<dyn ReadableWritableStorageTraits>;

fn root(kind: &str, name: &str, leaf: &str) -> (PathBuf, PathBuf) {
    let parent = std::env::temp_dir().join(format!(
        "grana-session-{kind}-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&parent);
    std::fs::create_dir_all(&parent).expect("the fixture directory is created");
    (parent.clone(), parent.join(leaf))
}

fn write_group(store: &Store, path: &str, attributes: serde_json::Value) {
    let mut builder = GroupBuilder::new();
    if let serde_json::Value::Object(object) = attributes {
        builder.attributes(object);
    }
    builder
        .build(store.clone(), path)
        .expect("the fixture group builds")
        .store_metadata()
        .expect("the fixture group metadata writes");
}

fn write_array(store: &Store, path: &str, shape: &[u64], values: &[u8]) {
    let array = ArrayBuilder::new(
        shape.to_vec(),
        shape.to_vec(),
        uint8(),
        FillValue::from(0u8),
    )
    .build(store.clone(), path)
    .expect("the fixture array builds");
    array.store_metadata().expect("the array metadata writes");
    let ranges: Vec<_> = shape.iter().map(|extent| 0..*extent).collect();
    array
        .store_array_subset(&ArraySubset::new_with_ranges(&ranges), values)
        .expect("the fixture values write");
}

pub(crate) fn zarr(name: &str) -> PathBuf {
    zarr_frames(name, 2)
}

pub(crate) fn zarr_frames(name: &str, frames: usize) -> PathBuf {
    let (_, path) = root("fixture", name, "image.ome.zarr");
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    let store: Store = Arc::new(FilesystemStore::new(&path).expect("the fixture store opens"));
    write_group(
        &store,
        "/",
        serde_json::json!({
            "ome": {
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
                "omero": { "channels": [
                    { "label": "signal", "color": "FF0000", "window": { "min": 0, "max": 255 } },
                    { "label": "second", "color": "00FF00", "window": { "min": 0, "max": 255 } },
                ] },
            },
        }),
    );
    let (channels, depth, height, width) = (2usize, 8usize, 32usize, 32usize);
    let mut values = vec![0u8; frames * channels * depth * height * width];
    let blobs = [
        ([3.0f32, 10.0, 11.0], [3.0f32, 20.0, 18.0]),
        ([4.0f32, 11.0, 12.0], [4.0f32, 21.0, 19.0]),
    ];
    let channel_offsets = [0.0f32, 0.5];
    for (frame, frame_blobs) in blobs.iter().take(frames).enumerate() {
        for (channel, offset) in channel_offsets.iter().enumerate() {
            for centre in [frame_blobs.0, frame_blobs.1] {
                let centre = [centre[0], centre[1] + offset, centre[2]];
                for z in 0..depth {
                    for y in 0..height {
                        for x in 0..width {
                            let distance = (z as f32 - centre[0]).powi(2)
                                + (y as f32 - centre[1]).powi(2)
                                + (x as f32 - centre[2]).powi(2);
                            let value = (255.0 * (-distance / 2.0).exp()).round() as u8;
                            let index = (((frame * channels + channel) * depth + z) * height + y)
                                * width
                                + x;
                            values[index] = values[index].saturating_add(value);
                        }
                    }
                }
            }
        }
    }
    write_array(
        &store,
        "/0",
        &[
            frames as u64,
            channels as u64,
            depth as u64,
            height as u64,
            width as u64,
        ],
        &values,
    );
    path
}

pub(crate) fn collection(name: &str) -> PathBuf {
    let (_, path) = root("collection", name, "image.ome.zarr");
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    let store: Store = Arc::new(FilesystemStore::new(&path).expect("the fixture store opens"));
    write_group(
        &store,
        "/",
        serde_json::json!({ "bioformats2raw.layout": 3 }),
    );
    let (frames, channels, depth, height, width) = (2usize, 2usize, 8usize, 32usize, 32usize);
    for series in 0..2usize {
        let group = format!("/{series}");
        write_group(
            &store,
            &group,
            serde_json::json!({
                "ome": {
                    "version": "0.5",
                    "multiscales": [{
                        "name": format!("series-{}", series + 1),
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
                    "omero": { "channels": [
                        { "label": "signal", "color": "FF0000", "window": { "min": 0, "max": 255 } },
                        { "label": "second", "color": "00FF00", "window": { "min": 0, "max": 255 } },
                    ] },
                },
            }),
        );
        let mut values = vec![0u8; frames * channels * depth * height * width];
        let blobs = [
            (
                [3.0f32, 10.0 + series as f32 * 2.0, 11.0],
                [3.0f32, 20.0, 18.0],
            ),
            (
                [4.0f32, 11.0 + series as f32 * 2.0, 12.0],
                [4.0f32, 21.0, 19.0],
            ),
        ];
        for (frame, frame_blobs) in blobs.iter().enumerate() {
            for (channel, offset) in [0.0f32, 0.5].into_iter().enumerate() {
                for centre in [frame_blobs.0, frame_blobs.1] {
                    let centre = [centre[0], centre[1] + offset, centre[2]];
                    for z in 0..depth {
                        for y in 0..height {
                            for x in 0..width {
                                let distance = (z as f32 - centre[0]).powi(2)
                                    + (y as f32 - centre[1]).powi(2)
                                    + (x as f32 - centre[2]).powi(2);
                                let value = (255.0 * (-distance / 2.0).exp()).round() as u8;
                                let index = (((frame * channels + channel) * depth + z) * height
                                    + y)
                                    * width
                                    + x;
                                values[index] = values[index].saturating_add(value);
                            }
                        }
                    }
                }
            }
        }
        write_array(
            &store,
            &format!("{group}/0"),
            &[
                frames as u64,
                channels as u64,
                depth as u64,
                height as u64,
                width as u64,
            ],
            &values,
        );
    }
    path
}

pub(crate) fn tiff(name: &str) -> PathBuf {
    let (_, path) = root("tiff", name, "image.ome.tif");
    let levels = [Level::new(
        Extent::new(48, 48, 3),
        Spacing::new(1.0, 1.0, 1.0),
    )];
    let filler = |block: Block| {
        let mut values = Vec::with_capacity(block.voxels());
        for z in 0..block.extent[2] {
            for y in 0..block.extent[1] {
                for x in 0..block.extent[0] {
                    let px = (block.origin[0] + x) as f32;
                    let py = (block.origin[1] + y) as f32;
                    let pz = (block.origin[2] + z) as f32;
                    let mut value = 8.0f32;
                    for (cx, cy, cz, radius) in [
                        (18.0f32, 18.0f32, 1.0f32, 4.0f32),
                        (32.0f32, 30.0f32, 1.0f32, 3.0f32),
                    ] {
                        let distance = (px - cx).powi(2) + (py - cy).powi(2) + (pz - cz).powi(2);
                        value += 240.0 * (-distance / (radius * radius)).exp();
                    }
                    values.push(value.round().clamp(0.0, 255.0) as u8);
                }
            }
        }
        Ok(VoxelData::U8(values))
    };
    let channel = Channel {
        name: "signal",
        tint: [0.25, 0.55, 1.0],
        data: Intensity::new(0.0, 255.0),
        window: Intensity::new(0.0, 255.0),
        background: 0.0,
        color_table: None,
        illumination: None,
        appearance: None,
        no_data: NoData::zero(VoxelFormat::U8),
        semantics: VoxelSemantics::Scalar,
    };
    let cancel = Cancel::new();
    let mut progress = |_: usize, _: usize| {};
    let mut spec = ImageSpec {
        name,
        channels: std::slice::from_ref(&channel),
        levels: &levels,
        placement: [0.0; 3],
        frames: 1,
        interval: Some(1.0),
        sample: VoxelFormat::U8,
        calibration: Calibration::Declared,
        fill: Fill::EveryLevel(&filler),
        cancel: &cancel,
        progress: &mut progress,
        sidecar: None,
    };
    grana_format::tiff::write_archive(&path, &mut spec).expect("the fixture tiff writes");
    path
}
