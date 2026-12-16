use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use arrow_array::{ArrayRef, BinaryArray, Float32Array, Float64Array, RecordBatch, StringArray};
use arrow_schema::{Field, Schema};
use grana_image::{Image, ShapeRef, Source};
use parquet::arrow::ArrowWriter;
use parquet::file::metadata::KeyValue;
use parquet::file::properties::WriterProperties;
use serde_json::{Map, Value, json};
use zarrs::array::data_type::{float32, int64, string, uint8, uint16};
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
        std::env::temp_dir().join(format!("grana-zarr-spatial-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path.join("sample.zarr")
}

type Store = Arc<dyn ReadableWritableStorageTraits>;

fn group(store: &Store, path: &str, attributes: Value) {
    let mut builder = GroupBuilder::new();
    let mut map = Map::new();
    if let Value::Object(object) = attributes {
        map = object;
    }
    builder.attributes(map);
    builder
        .build(store.clone(), path)
        .expect("the fixture group builds")
        .store_metadata()
        .expect("the fixture group metadata writes");
}

fn fill<T>(
    store: &Store,
    path: &str,
    shape: &[u64],
    dtype: zarrs::array::DataType,
    fill: FillValue,
    values: &[T],
) where
    T: zarrs::array::Element,
{
    let array = ArrayBuilder::new(shape.to_vec(), shape.to_vec(), dtype, fill)
        .build(store.clone(), path)
        .expect("the fixture array builds");
    array.store_metadata().expect("the array metadata writes");
    let ranges: Vec<_> = shape.iter().map(|extent| 0..*extent).collect();
    array
        .store_array_subset(&ArraySubset::new_with_ranges(&ranges), values)
        .expect("the values write");
}

fn write_fixture(root: &Path) {
    let store: Store = Arc::new(FilesystemStore::new(root).expect("the fixture store opens"));
    group(
        &store,
        "/",
        json!({
            "spatialdata_attrs": {
                "spatialdata_software_version": "0.3.1",
                "version": "0.1",
            },
        }),
    );
    group(&store, "/images", json!({}));
    group(
        &store,
        "/images/raw_image",
        json!({
            "multiscales": [{
                "axes": [
                    { "name": "c", "type": "channel" },
                    { "name": "y", "type": "space" },
                    { "name": "x", "type": "space" },
                ],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [
                        { "type": "scale", "scale": [1.0, 1.0, 1.0] },
                    ],
                }],
            }],
        }),
    );
    fill::<u8>(
        &store,
        "/images/raw_image/0",
        &[1, 4, 4],
        uint8(),
        FillValue::from(0u8),
        &[1u8; 16],
    );
    group(&store, "/labels", json!({ "labels": ["mask"] }));
    group(
        &store,
        "/labels/mask",
        json!({
            "image-label": { "version": "0.4" },
            "multiscales": [{
                "axes": [
                    { "name": "y", "type": "space" },
                    { "name": "x", "type": "space" },
                ],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [
                        { "type": "scale", "scale": [1.0, 1.0] },
                    ],
                }],
            }],
        }),
    );
    fill::<u16>(
        &store,
        "/labels/mask/0",
        &[4, 4],
        uint16(),
        FillValue::from(0u16),
        &[1u16; 16],
    );
    group(&store, "/shapes", json!({}));
    group(
        &store,
        "/shapes/cells",
        json!({
            "encoding-type": "ngff:shapes",
            "axes": ["x", "y"],
            "coordinateTransformations": [
                { "type": "translation", "translation": [0.25, 0.5] },
            ],
        }),
    );
    let circles = [point_wkb(0.5, 0.75), point_wkb(1.0, 1.0)];
    write_parquet(
        &root.join("shapes/cells/shapes.parquet"),
        vec![
            (
                "geometry",
                Arc::new(BinaryArray::from(vec![
                    circles[0].as_slice(),
                    circles[1].as_slice(),
                ])) as ArrayRef,
            ),
            (
                "radius",
                Arc::new(Float64Array::from(vec![0.5, 1.0])) as ArrayRef,
            ),
            (
                "score",
                Arc::new(Float32Array::from(vec![10.0, 20.0])) as ArrayRef,
            ),
        ],
        vec![(
            "geo".to_string(),
            json!({
                "version": "1.0.0",
                "primary_column": "geometry",
                "columns": { "geometry": { "encoding": "WKB", "geometry_types": ["Point"] } },
            })
            .to_string(),
        )],
    );
    group(
        &store,
        "/shapes/regions",
        json!({
            "encoding-type": "ngff:shapes",
            "axes": ["x", "y"],
            "coordinateTransformations": [
                { "type": "scale", "scale": [1.0, 1.0] },
            ],
        }),
    );
    let regions = [polygon_wkb(&[
        (0.0, 0.0),
        (2.0, 0.0),
        (2.0, 2.0),
        (0.0, 2.0),
    ])];
    write_parquet(
        &root.join("shapes/regions/shapes.parquet"),
        vec![(
            "geometry",
            Arc::new(BinaryArray::from(vec![regions[0].as_slice()])) as ArrayRef,
        )],
        vec![(
            "geo".to_string(),
            json!({
                "version": "1.0.0",
                "primary_column": "geometry",
                "columns": { "geometry": { "encoding": "WKB", "geometry_types": ["Polygon"] } },
            })
            .to_string(),
        )],
    );
    group(&store, "/points", json!({}));
    group(
        &store,
        "/points/centroids",
        json!({
            "encoding-type": "ngff:points",
            "axes": ["x", "y"],
            "coordinateTransformations": [
                { "type": "translation", "translation": [0.25, 0.5] },
            ],
            "spatialdata_attrs": { "version": "0.2", "feature_key": "gene" },
        }),
    );
    std::fs::create_dir_all(root.join("points/centroids/points.parquet"))
        .expect("the points parquet directory creates");
    write_parquet(
        &root.join("points/centroids/points.parquet/part.0.parquet"),
        vec![
            (
                "x",
                Arc::new(Float64Array::from(vec![1.0, 2.0])) as ArrayRef,
            ),
            (
                "y",
                Arc::new(Float64Array::from(vec![3.0, 4.0])) as ArrayRef,
            ),
            (
                "gene",
                Arc::new(StringArray::from(vec!["Actb", "Gapdh"])) as ArrayRef,
            ),
            (
                "score",
                Arc::new(Float32Array::from(vec![1.5, 2.5])) as ArrayRef,
            ),
        ],
        Vec::new(),
    );
    write_parquet(
        &root.join("points/centroids/points.parquet/part.1.parquet"),
        vec![
            ("x", Arc::new(Float64Array::from(vec![3.0])) as ArrayRef),
            ("y", Arc::new(Float64Array::from(vec![5.0])) as ArrayRef),
            (
                "gene",
                Arc::new(StringArray::from(vec!["Actb"])) as ArrayRef,
            ),
            ("score", Arc::new(Float32Array::from(vec![3.5])) as ArrayRef),
        ],
        Vec::new(),
    );
    group(&store, "/tables", json!({}));
    group(
        &store,
        "/tables/table",
        json!({
            "encoding-type": "anndata",
            "encoding-version": "0.1.0",
            "instance_key": "cell_ID",
            "region": "nucleus_boundaries",
            "region_key": "fov_labels",
        }),
    );
    group(
        &store,
        "/tables/table/obs",
        json!({
            "_index": "_index",
            "column-order": ["cell_ID"],
            "encoding-type": "dataframe",
            "encoding-version": "0.2.0",
        }),
    );
    fill::<i64>(
        &store,
        "/tables/table/obs/_index",
        &[2],
        int64(),
        FillValue::from(0i64),
        &[0, 1],
    );
    fill::<String>(
        &store,
        "/tables/table/obs/cell_ID",
        &[2],
        string(),
        FillValue::from(String::new()),
        &["1".to_string(), "2".to_string()],
    );
    group(
        &store,
        "/tables/table/var",
        json!({
            "_index": "_index",
            "column-order": [],
            "encoding-type": "dataframe",
            "encoding-version": "0.2.0",
        }),
    );
    fill::<String>(
        &store,
        "/tables/table/var/_index",
        &[1],
        string(),
        FillValue::from(String::new()),
        &["gene1".to_string()],
    );
    fill::<f32>(
        &store,
        "/tables/table/X",
        &[2, 1],
        float32(),
        FillValue::from(0.0f32),
        &[3.5, 4.5],
    );
}

fn write_parquet(path: &Path, columns: Vec<(&str, ArrayRef)>, metadata: Vec<(String, String)>) {
    std::fs::create_dir_all(path.parent().expect("the parquet file has a parent"))
        .expect("the parquet directory creates");
    let fields = columns
        .iter()
        .map(|(name, values)| Field::new(*name, values.data_type().clone(), true))
        .collect::<Vec<_>>();
    let schema = Arc::new(Schema::new(fields));
    let mut properties = WriterProperties::builder();
    if !metadata.is_empty() {
        properties = properties.set_key_value_metadata(Some(
            metadata
                .into_iter()
                .map(|(key, value)| KeyValue::new(key, value))
                .collect(),
        ));
    }
    let file = std::fs::File::create(path).expect("the parquet file creates");
    let mut writer = ArrowWriter::try_new(file, schema.clone(), Some(properties.build()))
        .expect("the parquet writer starts");
    let arrays = columns.into_iter().map(|(_, values)| values).collect();
    let batch = RecordBatch::try_new(schema, arrays).expect("the batch builds");
    writer.write(&batch).expect("the batch writes");
    writer.close().expect("the parquet file closes");
}

fn point_wkb(x: f64, y: f64) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.push(1);
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&x.to_le_bytes());
    bytes.extend_from_slice(&y.to_le_bytes());
    bytes
}

fn polygon_wkb(ring: &[(f64, f64)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.push(1);
    bytes.extend_from_slice(&3u32.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&(ring.len() as u32).to_le_bytes());
    for (x, y) in ring {
        bytes.extend_from_slice(&x.to_le_bytes());
        bytes.extend_from_slice(&y.to_le_bytes());
    }
    bytes
}

#[test]
fn a_spatialdata_root_opens_its_image_labels_and_tables() {
    ledger();
    let root = directory("fixture");
    write_fixture(&root);
    let image = Image::open_with_cache(&Source::file(root), None).expect("the store opens");
    assert_eq!(image.series().len(), 1);
    assert_eq!(image.series()[0].name(), Some("raw_image"));
    let level = image.pyramid().level(0);
    assert_eq!(level.extent().x(), 4);
    assert_eq!(level.extent().y(), 4);
    assert_eq!(level.extent().z(), 1);
    let labels = image.labels().expect("the root labels read");
    assert_eq!(labels.names().collect::<Vec<_>>(), ["mask"]);
    let tables = image.tables().expect("the root tables read");
    let table = tables.get("table").expect("the root table is listed");
    assert_eq!(table.region_name.as_deref(), Some("nucleus_boundaries"));
    assert_eq!(table.region_key.as_deref(), Some("fov_labels"));
    assert_eq!(table.instance_key.as_deref(), Some("cell_ID"));
    assert_eq!(table.row_count(), 2);
    assert_eq!(table.x_column("gene1"), Some(vec![3.5, 4.5]));
    let elements = image.elements().expect("the root elements read");
    let shapes = elements.shapes();
    assert_eq!(
        shapes.iter().map(|held| held.name()).collect::<Vec<_>>(),
        ["cells", "regions"]
    );
    let cells = &shapes[0];
    assert_eq!(cells.len(), 2);
    assert_eq!(
        cells.shape(0),
        ShapeRef::Circle {
            center: [0.75, 1.25],
            radii: [0.5, 0.5],
        }
    );
    assert_eq!(
        cells.shape(1),
        ShapeRef::Circle {
            center: [1.25, 1.5],
            radii: [1.0, 1.0],
        }
    );
    let score = cells
        .columns()
        .iter()
        .find(|(name, _)| name == "score")
        .expect("the score column decodes");
    assert_eq!(score.1[0].number(), Some(10.0));
    assert_eq!(score.1[1].number(), Some(20.0));
    let regions = &shapes[1];
    assert_eq!(regions.len(), 1);
    let ShapeRef::Polygon { centroid, area } = regions.shape(0) else {
        panic!("a polygon shape stays a polygon");
    };
    assert!((centroid[0] - 1.0).abs() < 1e-6);
    assert!((centroid[1] - 1.0).abs() < 1e-6);
    assert!((area - 4.0).abs() < 1e-6);
    let points = elements.points();
    assert_eq!(
        points.iter().map(|held| held.name()).collect::<Vec<_>>(),
        ["centroids"]
    );
    assert_eq!(
        points[0].positions(),
        [[1.25, 3.5, 0.0], [2.25, 4.5, 0.0], [3.25, 5.5, 0.0],]
    );
    let gene = points[0]
        .columns()
        .iter()
        .find(|(name, _)| name == "gene")
        .expect("the gene column decodes");
    assert_eq!(gene.1[0], grana_image::Cell::Text("Actb".to_string()));
    assert_eq!(gene.1[1], grana_image::Cell::Text("Gapdh".to_string()));
    assert_eq!(gene.1[2], grana_image::Cell::Text("Actb".to_string()));
}

fn serve(root: PathBuf) -> String {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").expect("the fixture server binds");
    let port = listener.local_addr().expect("the fixture port").port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let root = root.clone();
            std::thread::spawn(move || {
                let mut received = Vec::new();
                let mut byte = [0u8; 1];
                while !received.ends_with(b"\r\n\r\n") && received.len() < 1 << 16 {
                    match stream.read(&mut byte) {
                        Ok(0) | Err(_) => return,
                        Ok(_) => received.push(byte[0]),
                    }
                }
                let head = String::from_utf8_lossy(&received).into_owned();
                let mut parts = head.split_whitespace();
                let method = parts.next().unwrap_or_default();
                let target = parts.next().unwrap_or_default();
                let key = target.split('?').next().unwrap_or_default();
                let relative = key.trim_start_matches('/');
                let path = root.join(
                    relative
                        .split('/')
                        .filter(|part| !part.is_empty() && *part != "..")
                        .collect::<PathBuf>(),
                );
                let (status, body) = match std::fs::read(&path) {
                    Ok(bytes) => ("200 OK", bytes),
                    Err(_) => ("404 Not Found", Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\ncontent-type: application/octet-stream\r\netag: \"fixture\"\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                if method != "HEAD" {
                    let _ = stream.write_all(&body);
                }
            });
        }
    });
    format!("http://127.0.0.1:{port}/sample.zarr")
}

#[test]
fn shapes_and_points_decode_and_a_remote_explicit_image_opens_alone() {
    ledger();
    let root = directory("elements");
    write_fixture(&root);
    let image = Image::open_with_cache(&Source::file(root.clone()), None).expect("the store opens");
    let elements = image.elements().expect("the root elements read");
    assert_eq!(elements.shapes().len(), 2);
    assert_eq!(elements.points().len(), 1);
    let served = root.parent().expect("the fixture parent").to_path_buf();
    let url = serve(served);
    let remote = Image::open(&Source::remote_group(
        url.clone(),
        0,
        "images/raw_image".to_string(),
    ))
    .expect("the explicit remote image opens");
    assert_eq!(remote.series().len(), 1);
    assert_eq!(remote.series()[0].name(), Some("raw_image"));
    assert_eq!(remote.pyramid().level(0).extent().x(), 4);
    let refused = match Image::open(&Source::remote(url)) {
        Ok(_) => panic!("the unlisted remote root refuses"),
        Err(error) => error,
    };
    assert!(
        refused.to_string().contains("cannot enumerate"),
        "the refusal names the enumeration gap: {refused}"
    );
}

#[test]
fn the_spatialdata_example_store_opens_when_supplied() {
    let Some(root) = std::env::var_os("GRANA_SPATIALDATA_SAMPLE") else {
        return;
    };
    ledger();
    let image =
        Image::open_with_cache(&Source::file(PathBuf::from(root)), None).expect("the store opens");
    let level = image.pyramid().level(0);
    assert_eq!(level.extent().x(), 6432);
    assert_eq!(level.extent().y(), 6432);
    let labels = image.labels().expect("the root labels read");
    assert_eq!(labels.names().collect::<Vec<_>>(), ["segmentation_mask"]);
    let tables = image.tables().expect("the root tables read");
    let table = tables.get("table").expect("the example table is listed");
    assert_eq!(table.row_count(), 3375);
    assert_eq!(table.var.rows(), 99);
}
