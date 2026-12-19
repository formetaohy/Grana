use std::fs::File;
use std::io::BufWriter;
use std::sync::Arc;

use arrow_array::{ArrayRef, BinaryArray, Float64Array, Int64Array, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use parquet::arrow::ArrowWriter;
use parquet::file::metadata::KeyValue;
use parquet::file::properties::WriterProperties;
use serde_json::{Value, json};

use super::{PointsSpec, PolygonRow, ShapeKind, ShapesSpec};

pub(crate) fn shapes(root: &std::path::Path, spec: &ShapesSpec) -> Result<(), String> {
    let directory = root.join("shapes").join(&spec.name);
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let rows = match &spec.kind {
        ShapeKind::Circles(circles) => circles.len(),
        ShapeKind::Polygons(polygons) => polygons.len(),
    };
    if rows == 0 {
        return Err("a shapes element holds at least one shape".to_string());
    }
    let mut wkb = Vec::with_capacity(rows);
    let mut ids = Vec::with_capacity(rows);
    let mut radii = Vec::new();
    match &spec.kind {
        ShapeKind::Circles(circles) => {
            for circle in circles {
                assert!(
                    circle.center.iter().all(|value| value.is_finite())
                        && circle.radius.is_finite()
                        && circle.radius > 0.0,
                    "a shape circle holds a finite center and a positive radius"
                );
                wkb.push(point_wkb(circle.center));
                ids.push(circle.row_id);
                radii.push(circle.radius);
            }
        }
        ShapeKind::Polygons(polygons) => {
            for polygon in polygons {
                wkb.push(polygon_wkb(polygon));
                ids.push(polygon.row_id);
            }
        }
    }
    let mut fields = vec![
        Field::new("geometry", DataType::Binary, false),
        Field::new("_row_id", DataType::Int64, false),
    ];
    let mut columns: Vec<ArrayRef> = vec![
        Arc::new(BinaryArray::from_iter_values(wkb.iter().map(Vec::as_slice))),
        Arc::new(Int64Array::from(ids)),
    ];
    if matches!(spec.kind, ShapeKind::Circles(_)) {
        fields.push(Field::new("radius", DataType::Float64, false));
        columns.push(Arc::new(Float64Array::from(radii)));
    }
    let schema = Arc::new(Schema::new(fields));
    let geo = match &spec.kind {
        ShapeKind::Circles(_) => {
            json!({
                "version": "1.1.0",
                "primary_column": "geometry",
                "columns": {
                    "geometry": {
                        "encoding": "WKB",
                        "geometry_types": ["Point"],
                        "crs": null
                    }
                }
            })
        }
        ShapeKind::Polygons(polygons) => {
            let multipart = polygons.iter().any(|polygon| polygon.parts.len() > 1);
            let single = polygons.iter().any(|polygon| polygon.parts.len() == 1);
            let types = match (single, multipart) {
                (true, true) => vec!["Polygon", "MultiPolygon"],
                (false, true) => vec!["MultiPolygon"],
                (true, false) => vec!["Polygon"],
                (false, false) => Vec::new(),
            };
            json!({
                "version": "1.1.0",
                "primary_column": "geometry",
                "columns": {
                    "geometry": {
                        "encoding": "WKB",
                        "geometry_types": types,
                        "crs": null
                    }
                }
            })
        }
    };
    let pandas = pandas_metadata(&schema, "_row_id");
    let properties = WriterProperties::builder()
        .set_key_value_metadata(Some(vec![
            KeyValue::new("geo".to_string(), geo.to_string()),
            KeyValue::new("pandas".to_string(), pandas.to_string()),
        ]))
        .build();
    let batch = RecordBatch::try_new(schema.clone(), columns).map_err(|error| error.to_string())?;
    let file = File::create(directory.join("shapes.parquet")).map_err(|error| error.to_string())?;
    let mut writer = ArrowWriter::try_new(BufWriter::new(file), schema, Some(properties))
        .map_err(|error| error.to_string())?;
    writer.write(&batch).map_err(|error| error.to_string())?;
    writer.close().map_err(|error| error.to_string())?;
    Ok(())
}

pub(crate) fn points(root: &std::path::Path, spec: &PointsSpec) -> Result<(), String> {
    let directory = root.join("points").join(&spec.name).join("points.parquet");
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    if spec.rows.is_empty() {
        return Err("a points element holds at least one point".to_string());
    }
    for row in &spec.rows {
        assert!(
            row.position.iter().all(|value| value.is_finite()),
            "a written point lies at a finite position"
        );
    }
    let xs: Vec<f64> = spec.rows.iter().map(|row| row.position[0]).collect();
    let ys: Vec<f64> = spec.rows.iter().map(|row| row.position[1]).collect();
    let zs: Vec<f64> = spec.rows.iter().map(|row| row.position[2]).collect();
    let ids: Vec<i64> = spec.rows.iter().map(|row| row.row_id).collect();
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
        Field::new("z", DataType::Float64, false),
        Field::new("_row_id", DataType::Int64, false),
    ]));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(Float64Array::from(xs)),
            Arc::new(Float64Array::from(ys)),
            Arc::new(Float64Array::from(zs)),
            Arc::new(Int64Array::from(ids)),
        ],
    )
    .map_err(|error| error.to_string())?;
    let pandas = pandas_metadata(&schema, "_row_id");
    let properties = WriterProperties::builder()
        .set_key_value_metadata(Some(vec![KeyValue::new(
            "pandas".to_string(),
            pandas.to_string(),
        )]))
        .build();
    let file = File::create(directory.join("part.0.parquet")).map_err(|error| error.to_string())?;
    let mut writer = ArrowWriter::try_new(BufWriter::new(file), schema, Some(properties))
        .map_err(|error| error.to_string())?;
    writer.write(&batch).map_err(|error| error.to_string())?;
    writer.close().map_err(|error| error.to_string())?;
    Ok(())
}

fn pandas_metadata(schema: &Schema, index: &str) -> Value {
    let columns = schema
        .fields()
        .iter()
        .map(|field| {
            let (pandas_type, numpy_type) = match field.data_type() {
                DataType::Float64 => ("float64", "float64"),
                DataType::Int64 => ("int64", "int64"),
                DataType::Binary => ("bytes", "object"),
                _ => ("object", "object"),
            };
            json!({
                "name": field.name(),
                "field_name": field.name(),
                "pandas_type": pandas_type,
                "numpy_type": numpy_type,
                "metadata": null,
            })
        })
        .collect::<Vec<_>>();
    json!({
        "index_columns": [index],
        "column_indexes": [{
            "name": null,
            "field_name": null,
            "pandas_type": "unicode",
            "numpy_type": "object",
            "metadata": { "encoding": "UTF-8" }
        }],
        "columns": columns,
        "creator": { "library": "grana" },
        "pandas_version": "2.0.0"
    })
}

fn point_wkb(center: [f64; 2]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(21);
    bytes.push(1);
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&center[0].to_le_bytes());
    bytes.extend_from_slice(&center[1].to_le_bytes());
    bytes
}

fn polygon_wkb(polygon: &PolygonRow) -> Vec<u8> {
    assert!(
        !polygon.parts.is_empty(),
        "a written polygon holds at least one part"
    );
    for part in &polygon.parts {
        assert!(!part.is_empty(), "a polygon part holds at least one ring");
        for ring in part {
            assert!(
                ring.len() >= 3,
                "a polygon ring holds at least three points"
            );
            for point in ring {
                assert!(
                    point[0].is_finite() && point[1].is_finite(),
                    "a written polygon coordinate is finite"
                );
            }
        }
    }
    let mut bytes = Vec::new();
    if polygon.parts.len() == 1 {
        bytes.push(1);
        bytes.extend_from_slice(&3u32.to_le_bytes());
        polygon_body(&mut bytes, &polygon.parts[0]);
    } else {
        bytes.push(1);
        bytes.extend_from_slice(&6u32.to_le_bytes());
        bytes.extend_from_slice(&(polygon.parts.len() as u32).to_le_bytes());
        for part in &polygon.parts {
            bytes.push(1);
            bytes.extend_from_slice(&3u32.to_le_bytes());
            polygon_body(&mut bytes, part);
        }
    }
    bytes
}

fn polygon_body(bytes: &mut Vec<u8>, rings: &[Vec<[f64; 2]>]) {
    bytes.extend_from_slice(&(rings.len() as u32).to_le_bytes());
    for ring in rings {
        let closed = ring.first() != ring.last();
        let count = ring.len() + usize::from(closed);
        bytes.extend_from_slice(&(count as u32).to_le_bytes());
        for point in ring {
            bytes.extend_from_slice(&point[0].to_le_bytes());
            bytes.extend_from_slice(&point[1].to_le_bytes());
        }
        if closed {
            let first = ring[0];
            bytes.extend_from_slice(&first[0].to_le_bytes());
            bytes.extend_from_slice(&first[1].to_le_bytes());
        }
    }
}
