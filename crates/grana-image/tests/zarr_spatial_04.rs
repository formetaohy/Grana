use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use arrow_array::{
    ArrayRef, Float32Array, Float64Array, Int64Array, ListArray, RecordBatch, StringArray,
    StructArray,
};
use arrow_buffer::{OffsetBuffer, ScalarBuffer};
use arrow_schema::{DataType, Field, Fields, Schema};
use grana_image::{Cell, Image, ShapeRef, Source};
use parquet::arrow::ArrowWriter;
use parquet::file::metadata::KeyValue;
use parquet::file::properties::WriterProperties;
use serde_json::{Map, Value, json};
use zarrs::array::data_type::{float32, int8, int64, string, uint8, uint16};
use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;
use zarrs::storage::ReadableWritableStorageTraits;

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

type Store = Arc<dyn ReadableWritableStorageTraits>;

fn group(store: &Store, path: &str, attributes: Value) {
    let mut builder = GroupBuilder::new();
    if let Value::Object(object) = attributes {
        let mut map = Map::new();
        map.extend(object);
        builder.attributes(map);
    }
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

fn write_parquet(path: &Path, columns: Vec<(&str, ArrayRef)>, metadata: Vec<(String, String)>) {
    std::fs::create_dir_all(path.parent().expect("the parquet file has a parent"))
        .expect("the parquet directory creates");
    let fields = columns
        .iter()
        .map(|(name, values)| Field::new(*name, values.data_type().clone(), true))
        .collect::<Vec<_>>();
    let schema = Arc::new(Schema::new(fields));
    let properties = if metadata.is_empty() {
        WriterProperties::builder().build()
    } else {
        WriterProperties::builder()
            .set_key_value_metadata(Some(
                metadata
                    .into_iter()
                    .map(|(key, value)| KeyValue::new(key, value))
                    .collect(),
            ))
            .build()
    };
    let file = std::fs::File::create(path).expect("the parquet file creates");
    let mut writer = ArrowWriter::try_new(file, schema.clone(), Some(properties))
        .expect("the parquet writer starts");
    let arrays = columns.into_iter().map(|(_, values)| values).collect();
    let batch = RecordBatch::try_new(schema, arrays).expect("the batch builds");
    writer.write(&batch).expect("the batch writes");
    writer.close().expect("the parquet file closes");
}

fn point_struct(points: &[[f64; 2]]) -> ArrayRef {
    let x: ArrayRef = Arc::new(Float64Array::from(
        points.iter().map(|point| point[0]).collect::<Vec<_>>(),
    ));
    let y: ArrayRef = Arc::new(Float64Array::from(
        points.iter().map(|point| point[1]).collect::<Vec<_>>(),
    ));
    let fields = Fields::from(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
    ]);
    Arc::new(StructArray::new(fields, vec![x, y], None))
}

fn ring_list(rings: &[Vec<[f64; 2]>]) -> ArrayRef {
    let mut points = Vec::new();
    let mut offsets = vec![0i32];
    for ring in rings {
        points.extend_from_slice(ring);
        offsets.push(points.len() as i32);
    }
    let child = point_struct(&points);
    let field = Arc::new(Field::new("element", child.data_type().clone(), false));
    Arc::new(ListArray::new(
        field,
        OffsetBuffer::new(ScalarBuffer::from(offsets)),
        child,
        None,
    ))
}

fn polygon_list(rows: &[Vec<Vec<[f64; 2]>>]) -> ArrayRef {
    let mut rings = Vec::new();
    let mut offsets = vec![0i32];
    for row in rows {
        rings.extend(row.iter().cloned());
        offsets.push(rings.len() as i32);
    }
    let child = ring_list(&rings);
    let field = Arc::new(Field::new("element", child.data_type().clone(), false));
    Arc::new(ListArray::new(
        field,
        OffsetBuffer::new(ScalarBuffer::from(offsets)),
        child,
        None,
    ))
}

fn multipolygon_list(rows: &[Vec<Vec<Vec<[f64; 2]>>>]) -> ArrayRef {
    let mut polygons = Vec::new();
    let mut offsets = vec![0i32];
    for row in rows {
        polygons.extend(row.iter().cloned());
        offsets.push(polygons.len() as i32);
    }
    let child = polygon_list(&polygons);
    let field = Arc::new(Field::new("element", child.data_type().clone(), false));
    Arc::new(ListArray::new(
        field,
        OffsetBuffer::new(ScalarBuffer::from(offsets)),
        child,
        None,
    ))
}

fn axis(name: &str, kind: &str, unit: bool) -> Value {
    if unit {
        json!({ "name": name, "type": kind, "unit": "micrometer" })
    } else {
        json!({ "name": name, "type": kind })
    }
}

fn system(name: &str, axes: Vec<Value>) -> Value {
    json!({ "name": name, "axes": axes })
}

fn spatial_04_fixture(tag: &str) -> PathBuf {
    let root = std::env::temp_dir()
        .join(format!("grana-zarr-spatial04-{tag}-{}", std::process::id()))
        .join("sample.zarr");
    let _ = std::fs::remove_dir_all(root.parent().expect("the fixture has a parent"));
    std::fs::create_dir_all(&root).expect("the fixture directory is created");
    let store: Store = Arc::new(FilesystemStore::new(&root).expect("the fixture store opens"));
    group(
        &store,
        "/",
        json!({
            "spatialdata_attrs": {
                "version": "0.2",
                "spatialdata_software_version": "0.6.0",
            },
        }),
    );
    group(&store, "/images", json!({}));
    let cyx_space = vec![
        axis("c", "channel", false),
        axis("y", "space", true),
        axis("x", "space", true),
    ];
    group(
        &store,
        "/images/raw_image",
        json!({
            "ome": {
                "version": "0.5-dev-spatialdata",
                "multiscales": [{
                    "datasets": [{
                        "path": "s0",
                        "coordinateTransformations": [
                            { "type": "scale", "scale": [1.0, 1.0, 1.0] },
                        ],
                    }],
                    "axes": [
                        { "name": "c", "type": "channel" },
                        { "name": "y", "type": "space" },
                        { "name": "x", "type": "space" },
                    ],
                    "coordinateTransformations": [{
                        "type": "scale",
                        "scale": [1.0, 2.0, 3.0],
                        "input": system("cyx", cyx_space.clone()),
                        "output": system("global", cyx_space.clone()),
                    }],
                }],
                "omero": { "channels": [{ "label": "DAPI" }] },
            },
            "spatialdata_attrs": { "version": "0.3" },
        }),
    );
    fill::<u8>(
        &store,
        "/images/raw_image/s0",
        &[1, 4, 4],
        uint8(),
        FillValue::from(0u8),
        &[5u8; 16],
    );
    let yx_space = vec![axis("y", "space", true), axis("x", "space", true)];
    group(&store, "/labels", json!({ "ome": { "labels": ["mask"] } }));
    group(
        &store,
        "/labels/mask",
        json!({
            "ome": {
                "version": "0.5-dev-spatialdata",
                "multiscales": [{
                    "datasets": [{
                        "path": "s0",
                        "coordinateTransformations": [
                            { "type": "scale", "scale": [1.0, 1.0] },
                        ],
                    }],
                    "axes": [
                        { "name": "y", "type": "space" },
                        { "name": "x", "type": "space" },
                    ],
                    "coordinateTransformations": [{
                        "type": "identity",
                        "input": system("yx", yx_space.clone()),
                        "output": system("global", yx_space.clone()),
                    }],
                }],
                "image-label": { "version": "0.5" },
            },
            "spatialdata_attrs": { "version": "0.3" },
        }),
    );
    fill::<u16>(
        &store,
        "/labels/mask/s0",
        &[4, 4],
        uint16(),
        FillValue::from(0u16),
        &[0, 0, 0, 7, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 0],
    );
    group(&store, "/shapes", json!({}));
    let xy_space = vec![axis("x", "space", true), axis("y", "space", true)];
    let map_space = |name: &str| system(name, xy_space.clone());
    group(
        &store,
        "/shapes/circles",
        json!({
            "encoding-type": "ngff:shapes",
            "axes": ["x", "y"],
            "coordinateTransformations": [{
                "type": "sequence",
                "input": map_space("xy"),
                "output": map_space("global"),
                "transformations": [
                    {
                        "type": "scale",
                        "scale": [2.0, 3.0],
                        "input": map_space("xy"),
                        "output": map_space("xy"),
                    },
                    {
                        "type": "translation",
                        "translation": [1.0, 2.0],
                        "input": map_space("xy"),
                        "output": map_space("global"),
                    },
                ],
            }],
            "spatialdata_attrs": { "version": "0.3" },
        }),
    );
    write_parquet(
        &root.join("shapes/circles/shapes.parquet"),
        vec![
            ("geometry", point_struct(&[[0.5, 0.75], [1.0, 1.0]])),
            (
                "radius",
                Arc::new(Float64Array::from(vec![1.0, 0.5])) as ArrayRef,
            ),
            (
                "score",
                Arc::new(Float32Array::from(vec![10.0, 20.0])) as ArrayRef,
            ),
            (
                "__index_level_0__",
                Arc::new(Int64Array::from(vec![10, 11])) as ArrayRef,
            ),
        ],
        vec![
            (
                "geo".to_string(),
                json!({
                    "version": "1.1.0",
                    "primary_column": "geometry",
                    "columns": { "geometry": { "encoding": "point", "geometry_types": ["Point"] } },
                })
                .to_string(),
            ),
            (
                "pandas".to_string(),
                json!({ "index_columns": ["__index_level_0__"], "columns": [] }).to_string(),
            ),
        ],
    );
    group(
        &store,
        "/shapes/regions",
        json!({
            "encoding-type": "ngff:shapes",
            "axes": ["x", "y"],
            "coordinateTransformations": [{
                "type": "sequence",
                "input": map_space("xy"),
                "output": map_space("global"),
                "transformations": [
                    {
                        "type": "scale",
                        "scale": [2.0, 3.0],
                        "input": map_space("xy"),
                        "output": map_space("xy"),
                    },
                    {
                        "type": "translation",
                        "translation": [1.0, 2.0],
                        "input": map_space("xy"),
                        "output": map_space("global"),
                    },
                ],
            }],
            "spatialdata_attrs": { "version": "0.3" },
        }),
    );
    write_parquet(
        &root.join("shapes/regions/shapes.parquet"),
        vec![(
            "geometry",
            polygon_list(&[vec![vec![
                [0.0, 0.0],
                [1.0, 0.0],
                [1.0, 1.0],
                [0.0, 1.0],
            ]]])
        )],
        vec![
            (
                "geo".to_string(),
                json!({
                    "version": "1.1.0",
                    "primary_column": "geometry",
                    "columns": { "geometry": { "encoding": "polygon", "geometry_types": ["Polygon"] } },
                })
                .to_string(),
            ),
            (
                "pandas".to_string(),
                json!({ "index_columns": [{ "kind": "range", "start": 5, "step": 1, "stop": 6 }] })
                    .to_string(),
            ),
        ],
    );
    group(
        &store,
        "/shapes/islands",
        json!({
            "encoding-type": "ngff:shapes",
            "axes": ["x", "y"],
            "coordinateTransformations": [{
                "type": "identity",
                "input": map_space("xy"),
                "output": map_space("global"),
            }],
            "spatialdata_attrs": { "version": "0.3" },
        }),
    );
    write_parquet(
        &root.join("shapes/islands/shapes.parquet"),
        vec![(
            "geometry",
            multipolygon_list(&[vec![
                vec![vec![
                    [0.0, 0.0],
                    [1.0, 0.0],
                    [1.0, 1.0],
                    [0.0, 1.0],
                ]],
                vec![vec![
                    [2.0, 2.0],
                    [4.0, 2.0],
                    [4.0, 4.0],
                    [2.0, 4.0],
                ]],
            ]])
        )],
        vec![
            (
                "geo".to_string(),
                json!({
                    "version": "1.1.0",
                    "primary_column": "geometry",
                    "columns": { "geometry": { "encoding": "multipolygon", "geometry_types": ["MultiPolygon"] } },
                })
                .to_string(),
            ),
            (
                "pandas".to_string(),
                json!({ "index_columns": [] }).to_string(),
            ),
        ],
    );
    group(&store, "/points", json!({}));
    let xy_points = vec![axis("x", "space", true), axis("y", "space", true)];
    group(
        &store,
        "/points/transcripts",
        json!({
            "encoding-type": "ngff:points",
            "axes": ["x", "y"],
            "coordinateTransformations": [{
                "type": "mapAxis",
                "mapAxis": { "x": "y", "y": "x" },
                "input": system("xy", xy_points.clone()),
                "output": system("global", xy_points.clone()),
            }],
            "spatialdata_attrs": {
                "version": "0.2",
                "feature_key": "gene",
                "instance_key": "cell",
            },
        }),
    );
    let point_part = |path: &Path,
                      xs: Vec<f64>,
                      ys: Vec<f64>,
                      genes: Vec<&str>,
                      scores: Vec<f32>,
                      ids: Vec<i64>| {
        let base = |name: &str| name.to_string();
        write_parquet(
            path,
            vec![
                ("x", Arc::new(Float64Array::from(xs)) as ArrayRef),
                ("y", Arc::new(Float64Array::from(ys)) as ArrayRef),
                ("gene", Arc::new(StringArray::from(genes)) as ArrayRef),
                ("score", Arc::new(Float32Array::from(scores)) as ArrayRef),
                (
                    "__index_level_0__",
                    Arc::new(Int64Array::from(ids)) as ArrayRef,
                ),
            ],
            vec![(
                base("pandas"),
                json!({ "index_columns": ["__index_level_0__"], "columns": [] }).to_string(),
            )],
        );
    };
    point_part(
        &root.join("points/transcripts/points.parquet/part.0.parquet"),
        vec![2.0, 3.0],
        vec![4.0, 5.0],
        vec!["Actb", "Gapdh"],
        vec![1.0, 2.0],
        vec![100, 101],
    );
    point_part(
        &root.join("points/transcripts/points.parquet/part.1.parquet"),
        vec![6.0],
        vec![7.0],
        vec!["Actb"],
        vec![3.0],
        vec![200],
    );
    group(&store, "/tables", json!({}));
    group(
        &store,
        "/tables/features",
        json!({
            "encoding-type": "anndata",
            "encoding-version": "0.1.0",
            "spatialdata-encoding-type": "ngff:regions_table",
            "version": "0.2",
            "region": ["circles", "transcripts"],
            "region_key": "region",
            "instance_key": "instance_id",
        }),
    );
    group(
        &store,
        "/tables/features/obs",
        json!({
            "_index": "row_id",
            "column-order": ["region", "instance_id", "score"],
            "encoding-type": "dataframe",
            "encoding-version": "0.2.0",
        }),
    );
    fill::<String>(
        &store,
        "/tables/features/obs/row_id",
        &[3],
        string(),
        FillValue::from(String::new()),
        &["a".to_string(), "b".to_string(), "c".to_string()],
    );
    group(
        &store,
        "/tables/features/obs/region",
        json!({
            "encoding-type": "categorical",
            "encoding-version": "0.2.0",
            "ordered": false,
        }),
    );
    fill::<String>(
        &store,
        "/tables/features/obs/region/categories",
        &[2],
        string(),
        FillValue::from(String::new()),
        &["circles".to_string(), "transcripts".to_string()],
    );
    fill::<i8>(
        &store,
        "/tables/features/obs/region/codes",
        &[3],
        int8(),
        FillValue::from(0i8),
        &[0, 0, 1],
    );
    fill::<i64>(
        &store,
        "/tables/features/obs/instance_id",
        &[3],
        int64(),
        FillValue::from(0i64),
        &[10, 11, 100],
    );
    fill::<f32>(
        &store,
        "/tables/features/obs/score",
        &[3],
        float32(),
        FillValue::from(0.0f32),
        &[1.5, 2.5, 3.5],
    );
    group(
        &store,
        "/tables/features/var",
        json!({
            "_index": "_index",
            "column-order": [],
            "encoding-type": "dataframe",
            "encoding-version": "0.2.0",
        }),
    );
    fill::<String>(
        &store,
        "/tables/features/var/_index",
        &[1],
        string(),
        FillValue::from(String::new()),
        &["unused".to_string()],
    );
    group(
        &store,
        "/tables/features/uns",
        json!({
            "encoding-type": "dict",
            "encoding-version": "0.1.0",
        }),
    );
    group(
        &store,
        "/tables/features/uns/spatialdata_attrs",
        json!({
            "encoding-type": "dict",
            "encoding-version": "0.1.0",
            "region": ["circles", "transcripts"],
            "region_key": "region",
            "instance_key": "instance_id",
        }),
    );
    root
}

#[test]
fn a_storage_format_04_store_reads_raster_elements_and_tables() {
    ledger();
    let root = spatial_04_fixture("positive");
    let image = Image::open_with_cache(&Source::file(root.clone()), None).expect("the store opens");
    assert_eq!(image.series().len(), 1);
    assert_eq!(image.series()[0].name(), Some("raw_image"));
    let level = image.pyramid().level(0);
    assert_eq!(level.extent().x(), 4);
    assert_eq!(level.extent().y(), 4);
    let voxel = level.voxel();
    assert!(
        (voxel[0] - 3.0).abs() < 1.0e-6,
        "x scale applies: {voxel:?}"
    );
    assert!(
        (voxel[1] - 2.0).abs() < 1.0e-6,
        "y scale applies: {voxel:?}"
    );
    let labels = image.labels().expect("the labels read");
    assert_eq!(labels.names().collect::<Vec<_>>(), ["mask"]);
    let mask = labels.get("mask").expect("the mask label exists");
    let values = mask
        .read(0, 0, &[0..4, 0..4, 0..1], [0, 0, 0])
        .expect("the mask reads");
    assert_eq!(values.iter().filter(|value| **value == 7).count(), 2);
    let tables = image.tables().expect("the tables read");
    let table = tables
        .get("features")
        .expect("the features table is listed");
    assert_eq!(table.region_names, ["circles", "transcripts"]);
    assert_eq!(table.region_key.as_deref(), Some("region"));
    assert_eq!(table.instance_key.as_deref(), Some("instance_id"));
    assert_eq!(
        table.instance_values(),
        Some(vec![
            Cell::Number(10.0),
            Cell::Number(11.0),
            Cell::Number(100.0),
        ])
    );
    let elements = image.elements().expect("the elements read");
    let shapes = elements.shapes();
    assert_eq!(
        shapes.iter().map(|held| held.name()).collect::<Vec<_>>(),
        ["circles", "islands", "regions"]
    );
    let circles = &shapes[0];
    assert_eq!(circles.len(), 2);
    assert_eq!(circles.row_ids(), &[Cell::Number(10.0), Cell::Number(11.0)]);
    assert_eq!(
        circles.shape(0),
        ShapeRef::Circle {
            center: [2.0, 4.25],
            radii: [2.0, 3.0],
        }
    );
    assert!(
        circles
            .columns()
            .iter()
            .all(|(name, _)| name != "__index_level_0__"),
        "the row index column is not data"
    );
    assert_eq!(
        circles
            .columns()
            .iter()
            .find(|(name, _)| name == "score")
            .map(|(_, values)| values.clone()),
        Some(vec![Cell::Number(10.0), Cell::Number(20.0)])
    );
    let regions = &shapes[2];
    assert_eq!(regions.row_ids(), &[Cell::Number(5.0)]);
    let ShapeRef::Polygon {
        centroid,
        area,
        polygon,
    } = regions.shape(0)
    else {
        panic!("a native polygon stays a polygon");
    };
    assert!((centroid[0] - 2.0).abs() < 1e-6);
    assert!((centroid[1] - 3.5).abs() < 1e-6);
    assert!((area - 6.0).abs() < 1e-6);
    assert_eq!(
        polygon.parts(),
        [vec![vec![[1.0, 2.0], [3.0, 2.0], [3.0, 5.0], [1.0, 5.0],]]]
    );
    let islands = &shapes[1];
    let ShapeRef::Polygon { polygon, .. } = islands.shape(0) else {
        panic!("a native multipolygon stays a polygon");
    };
    assert_eq!(polygon.parts().len(), 2);
    assert!(polygon.area() > 0.0);
    let points = elements.points();
    assert_eq!(points.len(), 1);
    let transcripts = &points[0];
    assert_eq!(
        transcripts.positions(),
        [[4.0, 2.0, 0.0], [5.0, 3.0, 0.0], [7.0, 6.0, 0.0]]
    );
    assert_eq!(
        transcripts.row_ids(),
        &[
            Cell::Number(100.0),
            Cell::Number(101.0),
            Cell::Number(200.0),
        ]
    );
    assert_eq!(
        transcripts
            .columns()
            .iter()
            .find(|(name, _)| name == "gene")
            .map(|(_, values)| values.clone()),
        Some(vec![
            Cell::Text("Actb".to_string()),
            Cell::Text("Gapdh".to_string()),
            Cell::Text("Actb".to_string()),
        ])
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("the fixture has a parent"));
}

fn rewrite_attributes(root: &Path, group: &str, edit: impl FnOnce(&mut Map<String, Value>)) {
    let path = root.join(group).join("zarr.json");
    let mut document: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("the group metadata reads"))
            .expect("the group metadata parses");
    edit(
        document
            .get_mut("attributes")
            .and_then(Value::as_object_mut)
            .expect("the group carries attributes"),
    );
    std::fs::write(
        &path,
        serde_json::to_string(&document).expect("the metadata serializes"),
    )
    .expect("the metadata writes");
}

#[test]
fn storage_format_04_rejects_malformed_endpoints_tables_and_names() {
    ledger();
    let root = spatial_04_fixture("endpoint");
    rewrite_attributes(&root, "images/raw_image", |attrs| {
        let ome = attrs.get_mut("ome").and_then(Value::as_object_mut).unwrap();
        let multiscale = &mut ome.get_mut("multiscales").unwrap()[0];
        multiscale["coordinateTransformations"][0]["type"] = Value::String("rotation".to_string());
    });
    let error = Image::open_with_cache(&Source::file(root.clone()), None)
        .err()
        .expect("a rotation transform is not part of the format");
    assert!(
        error.to_string().contains("rotation"),
        "the refusal names the unsupported transform: {error}"
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("the fixture has a parent"));

    let root = spatial_04_fixture("endpoint-name");
    rewrite_attributes(&root, "shapes/circles", |attrs| {
        let transforms = attrs
            .get_mut("coordinateTransformations")
            .and_then(Value::as_array_mut)
            .unwrap();
        transforms[0]["output"]["name"] = Value::String("__global".to_string());
    });
    let image = Image::open_with_cache(&Source::file(root.clone()), None).expect("the image opens");
    let error = image
        .elements()
        .expect_err("an output coordinate system name follows the naming rules");
    assert!(
        error.to_string().contains("valid name"),
        "the refusal names the naming rule: {error}"
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("the fixture has a parent"));

    let root = spatial_04_fixture("table-rule");
    rewrite_attributes(&root, "tables/features", |attrs| {
        attrs.insert(
            "region_key".to_string(),
            Value::String("absent".to_string()),
        );
        let uns_region = attrs.get_mut("region").unwrap();
        *uns_region = Value::String("circles".to_string());
    });
    let image = Image::open_with_cache(&Source::file(root.clone()), None).expect("the image opens");
    let error = image
        .tables()
        .expect_err("a region_key column must exist and be categorical");
    assert!(
        error.to_string().contains("absent"),
        "the refusal names the missing region_key column: {error}"
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("the fixture has a parent"));

    let root = spatial_04_fixture("name-collision");
    std::fs::rename(root.join("shapes/islands"), root.join("shapes/RAW_IMAGE"))
        .expect("the shapes group renames");
    let error = Image::open_with_cache(&Source::file(root.clone()), None)
        .err()
        .expect("two elements may not collide case-insensitively");
    assert!(
        error.to_string().contains("collides"),
        "the refusal names the collision: {error}"
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("the fixture has a parent"));
}
