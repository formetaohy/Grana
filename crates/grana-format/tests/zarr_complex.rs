use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use grana_format::zarr::Image;
use grana_volume::VoxelData;
use serde_json::{Value, json};
use zarrs::array::data_type::{complex64, complex128, float32};
use zarrs::array::{ArrayBuilder, ArraySubset, DataType, FillValue};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn directory(name: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("grana-zarr-complex-{name}-{}", std::process::id()));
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

fn dataset(path: &str, scale: f64) -> Value {
    json!({
        "path": path,
        "coordinateTransformations": [
            { "type": "scale", "scale": [1.0, scale, scale, scale] }
        ],
    })
}

struct Fixture {
    levels: Vec<(u64, u64, u64, u64)>,
    data_type: DataType,
    fill: FillValue,
    chunk: [u64; 4],
    channels: Option<Value>,
}

fn write_group(path: &Path, fixture: &Fixture) {
    let store = Arc::new(FilesystemStore::new(path).expect("the fixture store opens"));
    let mut builder = GroupBuilder::new();
    let multiscales = json!([{
        "version": "0.4",
        "name": "fixture",
        "axes": axes(),
        "datasets": fixture
            .levels
            .iter()
            .enumerate()
            .map(|(level, _)| dataset(&level.to_string(), 2f64.powi(level as i32)))
            .collect::<Vec<_>>(),
    }]);
    let mut attributes = serde_json::Map::new();
    attributes.insert("multiscales".to_string(), multiscales);
    if let Some(channels) = &fixture.channels {
        attributes.insert("omero".to_string(), json!({ "channels": channels }));
    }
    builder.attributes(attributes);
    let group = builder
        .build(store.clone(), "/")
        .expect("the fixture group builds");
    group
        .store_metadata()
        .expect("the fixture group metadata writes");
    for (level, (channels, z, y, x)) in fixture.levels.iter().enumerate() {
        let array = ArrayBuilder::new(
            vec![*channels, *z, *y, *x],
            fixture
                .chunk
                .iter()
                .zip([*channels, *z, *y, *x])
                .map(|(chunk, side)| (*chunk).min(side))
                .collect::<Vec<_>>(),
            fixture.data_type.clone(),
            fixture.fill.clone(),
        )
        .build(store.clone(), &format!("/{level}"))
        .expect("the fixture array builds");
        array
            .store_metadata()
            .expect("the fixture array metadata writes");
    }
}

fn write_complex32(path: &Path, fixture: &Fixture, values: Vec<num_complex::Complex32>) {
    write_group(path, fixture);
    let store = Arc::new(FilesystemStore::new(path).expect("the fixture store opens"));
    let (channels, z, y, x) = fixture.levels[0];
    let array = zarrs::array::Array::open(store, "/0").expect("the fixture array opens");
    let ranges: Vec<std::ops::Range<u64>> = [0..channels, 0..z, 0..y, 0..x].to_vec();
    let subset = ArraySubset::new_with_ranges(&ranges);
    array
        .store_array_subset(&subset, values.as_slice())
        .expect("the fixture voxels write");
}

fn wave(channel: u64, z: u64, y: u64, x: u64) -> (f32, f32) {
    let index = x + 16 * y + 64 * z + 1024 * channel;
    (10.0 + index as f32, 100.0 + index as f32)
}

fn complex_fixture(channels: u64, fill: num_complex::Complex32) -> Fixture {
    Fixture {
        levels: vec![(channels, 4, 6, 8)],
        data_type: complex64(),
        fill: FillValue::from(fill),
        chunk: [1, 2, 3, 4],
        channels: Some(json!([{ "label": "scattering" }])),
    }
}

fn write_wave(path: &Path, fixture: &Fixture) {
    let (channels, z, y, x) = fixture.levels[0];
    let mut values = Vec::new();
    for channel in 0..channels {
        for depth in 0..z {
            for row in 0..y {
                for column in 0..x {
                    let (re, im) = wave(channel, depth, row, column);
                    values.push(num_complex::Complex32::new(re, im));
                }
            }
        }
    }
    write_complex32(path, fixture, values);
}

fn read(
    image: &Image,
    channel: usize,
    x: std::ops::Range<u32>,
    y: std::ops::Range<u32>,
    z: std::ops::Range<u32>,
) -> Vec<f32> {
    match image
        .read_region(0, 0, channel, x, y, z)
        .expect("the fixture region reads")
    {
        VoxelData::F32(values) => values,
        other => panic!("a complex64 view holds f32 components, not {other:?}"),
    }
}

fn expected(
    channel: u64,
    x: std::ops::Range<u32>,
    y: std::ops::Range<u32>,
    z: std::ops::Range<u32>,
    component: usize,
) -> Vec<f32> {
    let mut values = Vec::new();
    for depth in z {
        for row in y.clone() {
            for column in x.clone() {
                let (re, im) = wave(channel, u64::from(depth), u64::from(row), u64::from(column));
                values.push(if component == 0 { re } else { im });
            }
        }
    }
    values
}

#[test]
fn complex64_splits_real_and_imaginary_views() {
    ledger();
    let root = directory("split");
    let fixture = complex_fixture(1, num_complex::Complex32::new(0.0, 0.0));
    write_wave(&root, &fixture);
    let image = Image::open(&root).expect("the complex fixture opens");
    assert_eq!(image.pyramid().channel_count(), 2);
    assert_eq!(
        read(&image, 0, 0..8, 0..6, 0..4),
        expected(0, 0..8, 0..6, 0..4, 0)
    );
    assert_eq!(
        read(&image, 1, 0..8, 0..6, 0..4),
        expected(0, 0..8, 0..6, 0..4, 1)
    );
}

#[test]
fn complex_channel_names_carry_real_and_imaginary_suffixes() {
    ledger();
    let root = directory("names");
    let fixture = complex_fixture(1, num_complex::Complex32::new(0.0, 0.0));
    write_wave(&root, &fixture);
    let image = Image::open(&root).expect("the complex fixture opens");
    let channels = image.pyramid().channels();
    assert_eq!(channels[0].name(), "scattering Real");
    assert_eq!(channels[1].name(), "scattering Imaginary");
}

#[test]
fn complex_channels_without_labels_use_default_names() {
    ledger();
    let root = directory("default-names");
    let mut fixture = complex_fixture(1, num_complex::Complex32::new(0.0, 0.0));
    fixture.channels = None;
    write_wave(&root, &fixture);
    let image = Image::open(&root).expect("the complex fixture opens");
    let channels = image.pyramid().channels();
    assert_eq!(channels[0].name(), "Channel 1 Real");
    assert_eq!(channels[1].name(), "Channel 1 Imaginary");
}

#[test]
fn complex64_views_interleave_per_channel() {
    ledger();
    let root = directory("paired");
    let mut fixture = complex_fixture(2, num_complex::Complex32::new(0.0, 0.0));
    fixture.channels = Some(json!([{ "label": "first" }, { "label": "second" }]));
    write_wave(&root, &fixture);
    let image = Image::open(&root).expect("the complex fixture opens");
    assert_eq!(image.pyramid().channel_count(), 4);
    assert_eq!(
        read(&image, 0, 0..8, 0..6, 0..4),
        expected(0, 0..8, 0..6, 0..4, 0)
    );
    assert_eq!(
        read(&image, 1, 0..8, 0..6, 0..4),
        expected(0, 0..8, 0..6, 0..4, 1)
    );
    assert_eq!(
        read(&image, 2, 0..8, 0..6, 0..4),
        expected(1, 0..8, 0..6, 0..4, 0)
    );
    assert_eq!(
        read(&image, 3, 0..8, 0..6, 0..4),
        expected(1, 0..8, 0..6, 0..4, 1)
    );
    let channels = image.pyramid().channels();
    assert_eq!(channels[2].name(), "second Real");
    assert_eq!(channels[3].name(), "second Imaginary");
}

#[test]
fn complex64_partial_regions_extract_their_components() {
    ledger();
    let root = directory("partial");
    let fixture = complex_fixture(1, num_complex::Complex32::new(0.0, 0.0));
    write_wave(&root, &fixture);
    let image = Image::open(&root).expect("the complex fixture opens");
    for channel in 0..2 {
        assert_eq!(
            read(&image, channel, 1..7, 2..5, 1..4),
            expected(0, 1..7, 2..5, 1..4, channel)
        );
        assert_eq!(
            read(&image, channel, 3..4, 0..1, 0..2),
            expected(0, 3..4, 0..1, 0..2, channel)
        );
    }
}

#[test]
fn complex64_zero_fill_is_invisible_to_no_data() {
    ledger();
    let root = directory("zero-fill");
    let fixture = complex_fixture(1, num_complex::Complex32::new(0.0, 0.0));
    write_wave(&root, &fixture);
    let image = Image::open(&root).expect("the complex fixture opens");
    for channel in image.pyramid().channels() {
        assert_eq!(channel.no_data(), None);
    }
}

#[test]
fn complex64_nan_fill_survives_as_no_data() {
    ledger();
    let root = directory("nan-fill");
    let fixture = complex_fixture(1, num_complex::Complex32::new(f32::NAN, f32::NAN));
    write_wave(&root, &fixture);
    let image = Image::open(&root).expect("the nan-filled fixture opens");
    for channel in image.pyramid().channels() {
        match channel.no_data() {
            Some(grana_volume::NoData::F32(value)) => assert!(value.is_nan()),
            other => panic!("a nan-filled complex view declares its fill, not {other:?}"),
        }
    }
}

#[test]
fn complex64_diverging_fill_is_refused() {
    ledger();
    let root = directory("diverging");
    let fixture = complex_fixture(1, num_complex::Complex32::new(1.0, 2.0));
    write_wave(&root, &fixture);
    let error = match Image::open(&root) {
        Ok(_) => panic!("a diverging fill cannot serve scalar channels"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("real and imaginary"),
        "the failure names the diverging components: {error}"
    );
}

#[test]
fn complex128_splits_real_and_imaginary_views() {
    ledger();
    let root = directory("wide");
    let fixture = Fixture {
        levels: vec![(1, 2, 3, 4)],
        data_type: complex128(),
        fill: FillValue::from(num_complex::Complex64::new(0.0, 0.0)),
        chunk: [1, 2, 3, 4],
        channels: None,
    };
    write_group(&root, &fixture);
    let store = Arc::new(FilesystemStore::new(&root).expect("the fixture store opens"));
    let array = zarrs::array::Array::open(store, "/0").expect("the fixture array opens");
    let mut values = Vec::new();
    for index in 0..24u64 {
        values.push(num_complex::Complex64::new(
            10.0 + index as f64,
            100.0 + index as f64,
        ));
    }
    let ranges: Vec<std::ops::Range<u64>> = [0..1, 0..2, 0..3, 0..4].to_vec();
    array
        .store_array_subset(&ArraySubset::new_with_ranges(&ranges), values.as_slice())
        .expect("the fixture voxels write");
    let image = Image::open(&root).expect("the complex128 fixture opens");
    assert_eq!(image.pyramid().channel_count(), 2);
    let planar = |component: usize| -> Vec<f64> {
        (0..24u64)
            .map(|index| {
                if component == 0 {
                    10.0 + index as f64
                } else {
                    100.0 + index as f64
                }
            })
            .collect()
    };
    match image
        .read_region(0, 0, 0, 0..4, 0..3, 0..2)
        .expect("the real view reads")
    {
        VoxelData::F64(values) => assert_eq!(values, planar(0)),
        other => panic!("a complex128 real view holds f64 components, not {other:?}"),
    }
    match image
        .read_region(0, 0, 1, 0..4, 0..3, 0..2)
        .expect("the imaginary view reads")
    {
        VoxelData::F64(values) => assert_eq!(values, planar(1)),
        other => panic!("a complex128 imaginary view holds f64 components, not {other:?}"),
    }
}

#[test]
fn multiscale_complex_levels_split_consistently() {
    ledger();
    let root = directory("multiscale");
    let fixture = Fixture {
        levels: vec![(1, 4, 8, 8), (1, 2, 4, 4)],
        data_type: complex64(),
        fill: FillValue::from(num_complex::Complex32::new(0.0, 0.0)),
        chunk: [1, 2, 4, 4],
        channels: None,
    };
    write_group(&root, &fixture);
    let store = Arc::new(FilesystemStore::new(&root).expect("the fixture store opens"));
    for (level, (_, z, y, x)) in fixture.levels.iter().enumerate() {
        let array = zarrs::array::Array::open(store.clone(), &format!("/{level}"))
            .expect("the fixture array opens");
        let count = z * y * x;
        let values = (0..count)
            .map(|index| num_complex::Complex32::new(10.0 + index as f32, 100.0 + index as f32))
            .collect::<Vec<_>>();
        let ranges: Vec<std::ops::Range<u64>> = [0..1, 0..*z, 0..*y, 0..*x].to_vec();
        array
            .store_array_subset(&ArraySubset::new_with_ranges(&ranges), values.as_slice())
            .expect("the fixture voxels write");
    }
    let image = Image::open(&root).expect("the multiscale fixture opens");
    assert_eq!(image.pyramid().channel_count(), 2);
    assert_eq!(image.pyramid().level_count(), 2);
    for (level, (_, z, y, x)) in fixture.levels.iter().enumerate() {
        let count = (z * y * x) as usize;
        for (channel, component) in [(0usize, 0usize), (1, 1)] {
            match image
                .read_region(0, level, channel, 0..*x as u32, 0..*y as u32, 0..*z as u32)
                .expect("the level view reads")
            {
                VoxelData::F32(values) => {
                    assert_eq!(values.len(), count);
                    for (index, value) in values.iter().enumerate() {
                        let expected = if component == 0 {
                            10.0 + index as f32
                        } else {
                            100.0 + index as f32
                        };
                        assert_eq!(
                            *value, expected,
                            "level {level} view {channel} voxel {index}"
                        );
                    }
                }
                other => panic!("a complex view holds f32 components, not {other:?}"),
            }
        }
    }
}

#[test]
fn multiscale_levels_of_mixed_element_types_are_refused() {
    ledger();
    let root = directory("mixed");
    let fixture = Fixture {
        levels: vec![(1, 4, 8, 8), (1, 2, 4, 4)],
        data_type: complex64(),
        fill: FillValue::from(num_complex::Complex32::new(0.0, 0.0)),
        chunk: [1, 2, 4, 4],
        channels: None,
    };
    write_group(&root, &fixture);
    let store = Arc::new(FilesystemStore::new(&root).expect("the fixture store opens"));
    std::fs::remove_dir_all(root.join("1")).expect("the scalar level is replaced");
    let scalar = ArrayBuilder::new(
        vec![1u64, 2, 4, 4],
        vec![1u64, 2, 4, 4],
        float32(),
        FillValue::from(0.0f32),
    )
    .build(store, "/1")
    .expect("the scalar level builds");
    scalar
        .store_metadata()
        .expect("the scalar level metadata writes");
    let error = match Image::open(&root) {
        Ok(_) => panic!("mixed element types cannot form one pyramid"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("disagree on the voxel data type"),
        "the failure names the disagreement: {error}"
    );
}
