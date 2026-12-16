use arrow_array::cast::AsArray;
use arrow_array::types::{
    Float32Type, Float64Type, Int8Type, Int16Type, Int32Type, Int64Type, UInt8Type, UInt16Type,
    UInt32Type, UInt64Type,
};
use arrow_array::{Array, DictionaryArray, RecordBatch};
use arrow_buffer::ArrowNativeType;
use arrow_schema::DataType;
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use serde_json::{Map, Value};
use zarrs::storage::StoreKey;

use crate::zarr::Error;
use crate::zarr::hcs;
use crate::zarr::root::Root;
use crate::zarr::tables::{Cell, decode};
use crate::zarr::transform::{self, Affine};

const ELEMENT_LIMIT: u64 = 1 << 24;

pub fn images(root: &Root) -> Result<Vec<String>, Error> {
    root.children("/images").map_err(|error| match error {
        Error::Open { path, detail } if root.path().is_none() => Error::Unsupported {
            path,
            detail: format!("a remote SpatialData store cannot enumerate its images: {detail}"),
        },
        other => other,
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Elements {
    shapes: Vec<Shapes>,
    points: Vec<Points>,
}

impl Elements {
    pub fn empty() -> Self {
        Self {
            shapes: Vec::new(),
            points: Vec::new(),
        }
    }

    pub fn shapes(&self) -> &[Shapes] {
        &self.shapes
    }

    pub fn points(&self) -> &[Points] {
        &self.points
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty() && self.points.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shapes {
    name: String,
    geometry: ShapeGeometry,
    columns: Vec<(String, Vec<Cell>)>,
}

impl Shapes {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn len(&self) -> usize {
        self.geometry.len()
    }

    pub fn is_empty(&self) -> bool {
        self.geometry.is_empty()
    }

    pub fn shape(&self, index: usize) -> ShapeRef {
        self.geometry.shape(index)
    }

    pub fn columns(&self) -> &[(String, Vec<Cell>)] {
        &self.columns
    }
}

#[derive(Clone, Debug, PartialEq)]
enum ShapeGeometry {
    Circles(Vec<Circle>),
    Polygons(Vec<Polygons>),
}

impl ShapeGeometry {
    fn len(&self) -> usize {
        match self {
            Self::Circles(circles) => circles.len(),
            Self::Polygons(polygons) => polygons.len(),
        }
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn shape(&self, index: usize) -> ShapeRef {
        match self {
            Self::Circles(circles) => {
                let circle = circles[index];
                ShapeRef::Circle {
                    center: circle.center,
                    radii: circle.radii,
                }
            }
            Self::Polygons(polygons) => {
                let (centroid, area) = polygons[index].centroid_area();
                ShapeRef::Polygon { centroid, area }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Circle {
    center: [f64; 2],
    radii: [f64; 2],
}

#[derive(Clone, Debug, PartialEq)]
enum Polygons {
    Single(Vec<Vec<[f64; 2]>>),
    Multi(Vec<Vec<Vec<[f64; 2]>>>),
}

impl Polygons {
    fn centroid_area(&self) -> ([f64; 2], f64) {
        match self {
            Self::Single(rings) => polygon_centroid_area(rings),
            Self::Multi(polygons) => {
                let mut centroid = [0.0f64; 2];
                let mut area = 0.0f64;
                for rings in polygons {
                    let (part_centroid, part_area) = polygon_centroid_area(rings);
                    centroid[0] += part_centroid[0] * part_area;
                    centroid[1] += part_centroid[1] * part_area;
                    area += part_area;
                }
                if area > 0.0 {
                    centroid = [centroid[0] / area, centroid[1] / area];
                }
                (centroid, area)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeRef {
    Circle { center: [f64; 2], radii: [f64; 2] },
    Polygon { centroid: [f64; 2], area: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Points {
    name: String,
    positions: Vec<[f64; 3]>,
    columns: Vec<(String, Vec<Cell>)>,
}

impl Points {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn len(&self) -> usize {
        self.positions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    pub fn positions(&self) -> &[[f64; 3]] {
        &self.positions
    }

    pub fn columns(&self) -> &[(String, Vec<Cell>)] {
        &self.columns
    }
}

pub(crate) fn read_at(root: &Root, group: &str) -> Result<Elements, Error> {
    let mut shapes = Vec::new();
    let shapes_group = hcs::join(group, "shapes");
    if decode::present(root, &shapes_group)? {
        for name in root.children(&shapes_group)? {
            validate_name(root, &shapes_group, &name)?;
            shapes.push(read_shapes(root, &hcs::join(&shapes_group, &name), &name)?);
        }
    }
    let mut points = Vec::new();
    let points_group = hcs::join(group, "points");
    if decode::present(root, &points_group)? {
        for name in root.children(&points_group)? {
            validate_name(root, &points_group, &name)?;
            points.push(read_points(root, &hcs::join(&points_group, &name), &name)?);
        }
    }
    Ok(Elements { shapes, points })
}

fn validate_name(root: &Root, group: &str, name: &str) -> Result<(), Error> {
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return Err(Error::Metadata {
            path: root.tag(group),
            detail: format!("the element `{name}` is not a group name"),
        });
    }
    Ok(())
}

fn attributes(root: &Root, group: &str) -> Result<Map<String, Value>, Error> {
    let origin = root.tag(group);
    zarrs::group::Group::open(root.listable(), group)
        .map(|opened| opened.attributes().clone())
        .map_err(|error| Error::Open {
            path: origin,
            detail: error.to_string(),
        })
}

fn encoding(root: &Root, group: &str, attributes: &Map<String, Value>) -> Result<String, Error> {
    attributes
        .get("encoding-type")
        .and_then(Value::as_str)
        .filter(|held| !held.is_empty())
        .map(str::to_string)
        .ok_or_else(|| Error::Metadata {
            path: root.tag(group),
            detail: "the element names no encoding type".to_string(),
        })
}

fn axes(root: &Root, group: &str, attributes: &Map<String, Value>) -> Result<Vec<String>, Error> {
    let origin = root.tag(group);
    let values = attributes
        .get("axes")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Metadata {
            path: origin.clone(),
            detail: "the element lists no axes".to_string(),
        })?;
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| Error::Metadata {
                    path: origin.clone(),
                    detail: "an element axis is not a string".to_string(),
                })
        })
        .collect()
}

fn affine(
    root: &Root,
    group: &str,
    attributes: &Map<String, Value>,
    dims: usize,
) -> Result<Affine, Error> {
    let origin = root.tag(group);
    let list = attributes
        .get("coordinateTransformations")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
        .ok_or_else(|| Error::Metadata {
            path: origin.clone(),
            detail: "the element lists no coordinate transformations".to_string(),
        })?;
    let global = list.iter().find(|entry| {
        entry
            .get("output")
            .and_then(Value::as_object)
            .and_then(|output| output.get("name"))
            .and_then(Value::as_str)
            == Some("global")
    });
    let chosen = global.unwrap_or(&list[0]);
    let matrices = crate::zarr::matrix::Source::new(root, group);
    transform::parse(&origin, chosen, dims, dims, &matrices)
}

fn map_point(affine: &Affine, point: [f64; 2]) -> [f64; 2] {
    let map = |row: usize| {
        affine.linear(row, 0) * point[0] + affine.linear(row, 1) * point[1] + affine.offset(row)
    };
    [map(0), map(1)]
}

fn scaled_radii(affine: &Affine, radius: f64) -> [f64; 2] {
    let norm = |column: usize| {
        (affine.linear(0, column).powi(2) + affine.linear(1, column).powi(2)).sqrt()
    };
    [radius * norm(0), radius * norm(1)]
}

fn read_shapes(root: &Root, group: &str, name: &str) -> Result<Shapes, Error> {
    let origin = root.tag(group);
    let attributes = attributes(root, group)?;
    let encoding = encoding(root, group, &attributes)?;
    if encoding != "ngff:shapes" {
        return Err(Error::Unsupported {
            path: origin,
            detail: format!("the shapes element `{name}` is encoded as `{encoding}`"),
        });
    }
    let axes = axes(root, group, &attributes)?;
    if axes != ["x", "y"] {
        return Err(Error::Metadata {
            path: origin,
            detail: format!("the shapes element axes are {axes:?}, not x and y"),
        });
    }
    let affine = affine(root, group, &attributes, 2)?;
    let payload = hcs::join(group, "shapes.parquet");
    let bytes = read_payload(root, &payload)?.ok_or_else(|| Error::Unsupported {
        path: origin.clone(),
        detail: format!("the shapes element `{name}` stores no shapes.parquet"),
    })?;
    let parquet = ParquetFile::open(&origin, bytes)?;
    let geo = parquet
        .metadata_value(&origin, "geo")?
        .ok_or_else(|| Error::Metadata {
            path: origin.clone(),
            detail: "the shapes parquet carries no geo metadata".to_string(),
        })?;
    let primary = geo
        .get("primary_column")
        .and_then(Value::as_str)
        .filter(|held| !held.is_empty())
        .ok_or_else(|| Error::Metadata {
            path: origin.clone(),
            detail: "the geo metadata names no primary column".to_string(),
        })?
        .to_string();
    let column_meta = geo
        .get("columns")
        .and_then(|value| value.get(&primary))
        .ok_or_else(|| Error::Metadata {
            path: origin.clone(),
            detail: format!("the geo metadata describes no column `{primary}`"),
        })?;
    let encoding = column_meta
        .get("encoding")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Metadata {
            path: origin.clone(),
            detail: format!("the geo column `{primary}` names no encoding"),
        })?;
    if encoding != "WKB" {
        return Err(Error::Unsupported {
            path: origin.clone(),
            detail: format!("the geo column `{primary}` uses the `{encoding}` encoding, not WKB"),
        });
    }
    let rows = parquet.rows();
    if rows == 0 {
        return Err(Error::Metadata {
            path: origin.clone(),
            detail: "the shapes parquet holds no row".to_string(),
        });
    }
    let geometry = parquet.binary_column(&origin, &primary)?;
    let radius = match parquet.column("radius") {
        Some(_) => Some(parquet.number_column(&origin, "radius")?),
        None => None,
    };
    let mut circles = Vec::new();
    let mut polygons = Vec::new();
    let mut kind: Option<bool> = None;
    for (row, value) in geometry.iter().enumerate() {
        let bytes = value.as_deref().ok_or_else(|| Error::Metadata {
            path: origin.clone(),
            detail: format!("the geometry of row {row} is missing"),
        })?;
        let parsed = parse_wkb(bytes).map_err(|detail| Error::Metadata {
            path: origin.clone(),
            detail: format!("row {row} holds invalid WKB geometry: {detail}"),
        })?;
        let is_circle = matches!(parsed, Wkb::Point(_));
        if let Some(expected) = kind {
            if expected != is_circle {
                return Err(Error::Metadata {
                    path: origin.clone(),
                    detail: "the shapes element mixes circles and polygons".to_string(),
                });
            }
        } else {
            kind = Some(is_circle);
        }
        match parsed {
            Wkb::Point(point) => {
                let values = radius.as_ref().ok_or_else(|| Error::Metadata {
                    path: origin.clone(),
                    detail: "a shapes element of circles carries no radius column".to_string(),
                })?;
                let radius = values[row];
                if !radius.is_finite() || radius <= 0.0 {
                    return Err(Error::Metadata {
                        path: origin.clone(),
                        detail: format!("the circle radius of row {row} is not a positive length"),
                    });
                }
                let center = map_point(&affine, point);
                let radii = scaled_radii(&affine, radius);
                if !center.iter().all(|value| value.is_finite())
                    || !radii.iter().all(|value| value.is_finite() && *value > 0.0)
                {
                    return Err(Error::Metadata {
                        path: origin.clone(),
                        detail: format!("the circle of row {row} does not map to a finite shape"),
                    });
                }
                circles.push(Circle { center, radii });
            }
            Wkb::Polygon(rings) => {
                let transformed = transform_rings(&affine, rings);
                let (_, area) = Polygons::Single(transformed.clone()).centroid_area();
                if !area.is_finite() || area <= 0.0 {
                    return Err(Error::Metadata {
                        path: origin.clone(),
                        detail: format!("the polygon of row {row} has no positive finite area"),
                    });
                }
                polygons.push(Polygons::Single(transformed));
            }
            Wkb::MultiPolygon(polygons_raw) => {
                let transformed = polygons_raw
                    .into_iter()
                    .map(|rings| transform_rings(&affine, rings))
                    .collect::<Vec<_>>();
                let (_, area) = Polygons::Multi(transformed.clone()).centroid_area();
                if !area.is_finite() || area <= 0.0 {
                    return Err(Error::Metadata {
                        path: origin.clone(),
                        detail: format!(
                            "the multipolygon of row {row} has no positive finite area"
                        ),
                    });
                }
                polygons.push(Polygons::Multi(transformed));
            }
        }
    }
    let is_circles = kind != Some(false);
    let geometry = match is_circles {
        true => ShapeGeometry::Circles(circles),
        false => ShapeGeometry::Polygons(polygons),
    };
    let names = parquet.column_names();
    let mut columns = Vec::new();
    for name in names {
        if name == primary || (is_circles && name == "radius") {
            continue;
        }
        let values = parquet.cells(&origin, &name)?;
        columns.push((name, values));
    }
    Ok(Shapes {
        name: name.to_string(),
        geometry,
        columns,
    })
}

fn transform_rings(affine: &Affine, rings: Vec<Vec<[f64; 2]>>) -> Vec<Vec<[f64; 2]>> {
    rings
        .into_iter()
        .map(|ring| {
            ring.into_iter()
                .map(|point| map_point(affine, point))
                .collect()
        })
        .collect()
}

fn read_points(root: &Root, group: &str, name: &str) -> Result<Points, Error> {
    let origin = root.tag(group);
    let attributes = attributes(root, group)?;
    let encoding = encoding(root, group, &attributes)?;
    if encoding != "ngff:points" {
        return Err(Error::Unsupported {
            path: origin,
            detail: format!("the points element `{name}` is encoded as `{encoding}`"),
        });
    }
    let axes = axes(root, group, &attributes)?;
    let dims = match axes
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["x", "y"] => 2,
        ["x", "y", "z"] => 3,
        other => {
            return Err(Error::Metadata {
                path: origin,
                detail: format!("the points element axes are {other:?}, not x, y or x, y, z"),
            });
        }
    };
    let affine = affine(root, group, &attributes, dims)?;
    let payload = hcs::join(group, "points.parquet");
    if root.path().is_none() {
        return Err(Error::Unsupported {
            path: origin,
            detail: format!("a remote points element `{name}` cannot enumerate its parquet parts"),
        });
    }
    let mut parts = root.children(&payload)?;
    parts.retain(|entry| part_number(entry).is_some());
    if parts.is_empty() {
        return Err(Error::Metadata {
            path: origin,
            detail: format!("the points element `{name}` holds no part parquet file"),
        });
    }
    parts.sort_by_key(|entry| part_number(entry).expect("a retained point part is numbered"));
    let mut positions = Vec::new();
    let mut columns: Option<Vec<(String, Vec<Cell>)>> = None;
    for part in parts {
        let path = hcs::join(&payload, &part);
        let bytes = read_payload(root, &path)?.ok_or_else(|| Error::Metadata {
            path: root.tag(&path),
            detail: "a points parquet part listed by the group is missing".to_string(),
        })?;
        let parquet = ParquetFile::open(&root.tag(&path), bytes)?;
        let rows = parquet.rows();
        if (positions.len() as u64).saturating_add(rows as u64) > ELEMENT_LIMIT {
            return Err(Error::Unsupported {
                path: origin.clone(),
                detail: format!("the points element `{name}` holds more values than can be held"),
            });
        }
        let x = parquet.number_column(&origin, "x")?;
        let y = parquet.number_column(&origin, "y")?;
        let z = if dims == 3 {
            Some(parquet.number_column(&origin, "z")?)
        } else {
            None
        };
        for row in 0..rows {
            let raw = [x[row], y[row], z.as_ref().map_or(0.0, |values| values[row])];
            if raw.iter().any(|value| !value.is_finite()) {
                return Err(Error::Metadata {
                    path: origin.clone(),
                    detail: "a point coordinate is missing or not finite".to_string(),
                });
            }
            let mapped = |row_axis: usize| {
                (0..dims)
                    .map(|column| affine.linear(row_axis, column) * raw[column])
                    .sum::<f64>()
                    + affine.offset(row_axis)
            };
            let px = mapped(0);
            let py = mapped(1);
            let pz = if dims == 3 { mapped(2) } else { 0.0 };
            if ![px, py, pz].iter().all(|value| value.is_finite()) {
                return Err(Error::Metadata {
                    path: origin.clone(),
                    detail: "a point coordinate does not map to a finite position".to_string(),
                });
            }
            positions.push([px, py, pz]);
        }
        let reserved = |name: &str| name == "x" || name == "y" || (dims == 3 && name == "z");
        let names = parquet.column_names();
        if let Some(existing) = columns.as_mut() {
            let expected = existing.len();
            let extras = names.iter().filter(|name| !reserved(name)).count();
            if extras != expected {
                return Err(Error::Metadata {
                    path: origin.clone(),
                    detail: "the points parquet parts do not share one schema".to_string(),
                });
            }
            for name in names {
                if reserved(&name) {
                    continue;
                }
                let values = parquet.cells(&origin, &name)?;
                let target = existing
                    .iter_mut()
                    .find(|(held, _)| held == &name)
                    .ok_or_else(|| Error::Metadata {
                        path: origin.clone(),
                        detail: "the points parquet parts do not share one schema".to_string(),
                    })?;
                target.1.extend(values);
            }
        } else {
            let mut held = Vec::new();
            for name in names {
                if reserved(&name) {
                    continue;
                }
                let values = parquet.cells(&origin, &name)?;
                held.push((name, values));
            }
            columns = Some(held);
        }
    }
    Ok(Points {
        name: name.to_string(),
        positions,
        columns: columns.unwrap_or_default(),
    })
}

fn part_number(name: &str) -> Option<u64> {
    let number = name.strip_prefix("part.")?.strip_suffix(".parquet")?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    number.parse().ok()
}

fn read_payload(root: &Root, path: &str) -> Result<Option<Vec<u8>>, Error> {
    let key = StoreKey::new(path.trim_start_matches('/')).map_err(|error| Error::Metadata {
        path: root.tag(path),
        detail: error.to_string(),
    })?;
    let value = root.readable().get(&key).map_err(|error| Error::Read {
        array: root.tag(path),
        detail: error.to_string(),
    })?;
    Ok(value.map(|bytes| bytes.to_vec()))
}

struct ParquetFile {
    schema: arrow_schema::SchemaRef,
    metadata: Vec<(String, String)>,
    batches: Vec<RecordBatch>,
}

impl ParquetFile {
    fn open(origin: &str, bytes: Vec<u8>) -> Result<Self, Error> {
        let builder =
            ParquetRecordBatchReaderBuilder::try_new(Bytes::from(bytes)).map_err(|error| {
                Error::Metadata {
                    path: origin.to_string(),
                    detail: format!("the parquet file is invalid: {error}"),
                }
            })?;
        let metadata = builder
            .metadata()
            .file_metadata()
            .key_value_metadata()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| (entry.key.clone(), entry.value.clone().unwrap_or_default()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let schema = builder.schema().clone();
        let reader = builder.build().map_err(|error| Error::Metadata {
            path: origin.to_string(),
            detail: format!("the parquet reader failed: {error}"),
        })?;
        let mut batches = Vec::new();
        for batch in reader {
            let batch = batch.map_err(|error| Error::Read {
                array: origin.to_string(),
                detail: error.to_string(),
            })?;
            batches.push(batch);
        }
        Ok(Self {
            schema,
            metadata,
            batches,
        })
    }

    fn rows(&self) -> usize {
        self.batches.iter().map(RecordBatch::num_rows).sum()
    }

    fn metadata_value(&self, origin: &str, key: &str) -> Result<Option<Value>, Error> {
        let Some((_, value)) = self.metadata.iter().find(|(held, _)| held == key) else {
            return Ok(None);
        };
        serde_json::from_str(value)
            .map(Some)
            .map_err(|error| Error::Metadata {
                path: origin.to_string(),
                detail: format!("the parquet `{key}` metadata is not JSON: {error}"),
            })
    }

    fn column_names(&self) -> Vec<String> {
        self.schema
            .fields()
            .iter()
            .map(|field| field.name().clone())
            .collect()
    }

    fn column(&self, name: &str) -> Option<usize> {
        self.schema
            .fields()
            .iter()
            .position(|field| field.name() == name)
    }

    fn cells(&self, origin: &str, name: &str) -> Result<Vec<Cell>, Error> {
        let index = self.column(name).ok_or_else(|| Error::Metadata {
            path: origin.to_string(),
            detail: format!("the parquet file carries no `{name}` column"),
        })?;
        let mut held = Vec::with_capacity(self.rows());
        for batch in &self.batches {
            let mut values =
                decode_cells(batch.column(index).as_ref()).map_err(|detail| Error::Metadata {
                    path: origin.to_string(),
                    detail: format!("the column `{name}` is not decodable: {detail}"),
                })?;
            held.append(&mut values);
        }
        Ok(held)
    }

    fn number_column(&self, origin: &str, name: &str) -> Result<Vec<f64>, Error> {
        let index = self.column(name).ok_or_else(|| Error::Metadata {
            path: origin.to_string(),
            detail: format!("the parquet file carries no `{name}` column"),
        })?;
        let mut held = Vec::with_capacity(self.rows());
        for batch in &self.batches {
            let mut values =
                decode_numbers(batch.column(index).as_ref()).map_err(|detail| Error::Metadata {
                    path: origin.to_string(),
                    detail: format!("the column `{name}` is not numeric: {detail}"),
                })?;
            held.append(&mut values);
        }
        Ok(held)
    }

    fn binary_column(&self, origin: &str, name: &str) -> Result<Vec<Option<Vec<u8>>>, Error> {
        let index = self.column(name).ok_or_else(|| Error::Metadata {
            path: origin.to_string(),
            detail: format!("the parquet file carries no `{name}` column"),
        })?;
        let mut held = Vec::with_capacity(self.rows());
        for batch in &self.batches {
            let mut values =
                decode_binary(batch.column(index).as_ref()).map_err(|detail| Error::Metadata {
                    path: origin.to_string(),
                    detail: format!("the column `{name}` is not binary: {detail}"),
                })?;
            held.append(&mut values);
        }
        Ok(held)
    }
}

fn primitive<F: arrow_array::types::ArrowPrimitiveType>(
    array: &dyn Array,
) -> Result<Vec<Option<F::Native>>, String>
where
    F::Native: Copy,
{
    let held = array
        .as_any()
        .downcast_ref::<arrow_array::PrimitiveArray<F>>()
        .ok_or_else(|| "the primitive array has another type".to_string())?;
    Ok(held.iter().collect())
}

fn decode_numbers(array: &dyn Array) -> Result<Vec<f64>, String> {
    macro_rules! numeric {
        ($ty:ty) => {
            primitive::<$ty>(array)?
                .into_iter()
                .map(|value| {
                    value
                        .map(|v| v as f64)
                        .ok_or_else(|| "a number is missing".to_string())
                })
                .collect()
        };
    }
    match array.data_type() {
        DataType::Float64 => numeric!(Float64Type),
        DataType::Float32 => numeric!(Float32Type),
        DataType::Int64 => numeric!(Int64Type),
        DataType::Int32 => numeric!(Int32Type),
        DataType::Int16 => numeric!(Int16Type),
        DataType::Int8 => numeric!(Int8Type),
        DataType::UInt64 => numeric!(UInt64Type),
        DataType::UInt32 => numeric!(UInt32Type),
        DataType::UInt16 => numeric!(UInt16Type),
        DataType::UInt8 => numeric!(UInt8Type),
        other => Err(format!("unsupported numeric type {other}")),
    }
}

fn decode_binary(array: &dyn Array) -> Result<Vec<Option<Vec<u8>>>, String> {
    Ok(match array.data_type() {
        DataType::Binary => array
            .as_binary::<i32>()
            .iter()
            .map(|value| value.map(<[u8]>::to_vec))
            .collect(),
        DataType::LargeBinary => array
            .as_binary::<i64>()
            .iter()
            .map(|value| value.map(<[u8]>::to_vec))
            .collect(),
        DataType::BinaryView => array
            .as_binary_view()
            .iter()
            .map(|value| value.map(<[u8]>::to_vec))
            .collect(),
        DataType::FixedSizeBinary(_) => array
            .as_fixed_size_binary()
            .iter()
            .map(|value| value.map(<[u8]>::to_vec))
            .collect(),
        other => return Err(format!("unsupported binary type {other}")),
    })
}

fn decode_cells(array: &dyn Array) -> Result<Vec<Cell>, String> {
    let len = array.len();
    macro_rules! numeric {
        ($ty:ty) => {
            Ok(primitive::<$ty>(array)?
                .into_iter()
                .map(|value| value.map_or(Cell::Missing, |value| Cell::Number(value as f64)))
                .collect())
        };
    }
    match array.data_type() {
        DataType::Null => Ok(vec![Cell::Missing; len]),
        DataType::Float64 => numeric!(Float64Type),
        DataType::Float32 => numeric!(Float32Type),
        DataType::Int64 => numeric!(Int64Type),
        DataType::Int32 => numeric!(Int32Type),
        DataType::Int16 => numeric!(Int16Type),
        DataType::Int8 => numeric!(Int8Type),
        DataType::UInt64 => numeric!(UInt64Type),
        DataType::UInt32 => numeric!(UInt32Type),
        DataType::UInt16 => numeric!(UInt16Type),
        DataType::UInt8 => numeric!(UInt8Type),
        DataType::Boolean => {
            let held = array
                .as_any()
                .downcast_ref::<arrow_array::BooleanArray>()
                .ok_or_else(|| "the boolean array has another type".to_string())?;
            Ok(held
                .iter()
                .map(|value| match value {
                    Some(value) => Cell::Number(f64::from(u8::from(value))),
                    None => Cell::Missing,
                })
                .collect())
        }
        DataType::Utf8 => Ok(array
            .as_string::<i32>()
            .iter()
            .map(|value| value.map_or(Cell::Missing, |text| Cell::Text(text.to_string())))
            .collect()),
        DataType::LargeUtf8 => Ok(array
            .as_string::<i64>()
            .iter()
            .map(|value| value.map_or(Cell::Missing, |text| Cell::Text(text.to_string())))
            .collect()),
        DataType::Utf8View => Ok(array
            .as_string_view()
            .iter()
            .map(|value| value.map_or(Cell::Missing, |text| Cell::Text(text.to_string())))
            .collect()),
        DataType::Dictionary(_, _) => decode_dictionary(array),
        other => Err(format!("unsupported column type {other}")),
    }
}

fn decode_dictionary(array: &dyn Array) -> Result<Vec<Cell>, String> {
    macro_rules! attempt {
        ($key:ty) => {
            if let Some(dictionary) = array.as_any().downcast_ref::<DictionaryArray<$key>>() {
                let mapped = decode_cells(dictionary.values().as_ref())?;
                return dictionary
                    .keys()
                    .iter()
                    .map(|key| match key {
                        Some(key) => mapped
                            .get(key.as_usize())
                            .cloned()
                            .ok_or_else(|| "a dictionary key lies outside its values".to_string()),
                        None => Ok(Cell::Missing),
                    })
                    .collect();
            }
        };
    }
    attempt!(Int8Type);
    attempt!(Int16Type);
    attempt!(Int32Type);
    attempt!(Int64Type);
    attempt!(UInt8Type);
    attempt!(UInt16Type);
    attempt!(UInt32Type);
    attempt!(UInt64Type);
    Err("a dictionary column uses an unsupported key type".to_string())
}

enum Wkb {
    Point([f64; 2]),
    Polygon(Vec<Vec<[f64; 2]>>),
    MultiPolygon(Vec<Vec<Vec<[f64; 2]>>>),
}

struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let end = self
            .offset
            .checked_add(count)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| "the WKB geometry ends early".to_string())?;
        let held = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(held)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes form a u32"),
        ))
    }

    fn f64(&mut self, little: bool) -> Result<f64, String> {
        let bytes: [u8; 8] = self.take(8)?.try_into().expect("eight bytes form an f64");
        Ok(if little {
            f64::from_le_bytes(bytes)
        } else {
            f64::from_be_bytes(bytes)
        })
    }

    fn point(&mut self, little: bool) -> Result<[f64; 2], String> {
        let x = self.f64(little)?;
        let y = self.f64(little)?;
        if !x.is_finite() || !y.is_finite() {
            return Err("a geometry coordinate is not finite".to_string());
        }
        Ok([x, y])
    }

    fn polygon(&mut self, little: bool) -> Result<Vec<Vec<[f64; 2]>>, String> {
        let ring_count = self.u32()?;
        if ring_count == 0 {
            return Err("a polygon holds no ring".to_string());
        }
        let mut rings = Vec::with_capacity(ring_count as usize);
        for _ in 0..ring_count {
            let point_count = self.u32()?;
            if point_count < 3 {
                return Err("a polygon ring holds fewer than three points".to_string());
            }
            let mut ring = Vec::with_capacity(point_count as usize);
            for _ in 0..point_count {
                ring.push(self.point(little)?);
            }
            rings.push(ring);
        }
        Ok(rings)
    }

    fn geometry(&mut self) -> Result<Wkb, String> {
        let byte = self.u8()?;
        let little = match byte {
            0 => false,
            1 => true,
            _ => return Err("a WKB byte order flag is not zero or one".to_string()),
        };
        let kind = u32::from_le_bytes(self.take(4)?.try_into().expect("four bytes form a u32"));
        match kind {
            1 => Ok(Wkb::Point(self.point(little)?)),
            2 => Err("a linestring is not a shape geometry".to_string()),
            3 => Ok(Wkb::Polygon(self.polygon(little)?)),
            6 => {
                let count = self.u32()?;
                if count == 0 {
                    return Err("a multipolygon holds no polygon".to_string());
                }
                let mut polygons = Vec::with_capacity(count as usize);
                for _ in 0..count {
                    let byte = self.u8()?;
                    let inner_little = match byte {
                        0 => false,
                        1 => true,
                        _ => return Err("a WKB byte order flag is not zero or one".to_string()),
                    };
                    let inner_kind = u32::from_le_bytes(
                        self.take(4)?.try_into().expect("four bytes form a u32"),
                    );
                    if inner_kind != 3 {
                        return Err("a multipolygon member is not a polygon".to_string());
                    }
                    polygons.push(self.polygon(inner_little)?);
                }
                Ok(Wkb::MultiPolygon(polygons))
            }
            other => Err(format!(
                "the WKB geometry type {other} is not a shape geometry"
            )),
        }
    }
}

fn parse_wkb(bytes: &[u8]) -> Result<Wkb, String> {
    let mut cursor = Cursor::new(bytes);
    let geometry = cursor.geometry()?;
    if cursor.offset != bytes.len() {
        return Err("the WKB geometry carries trailing bytes".to_string());
    }
    Ok(geometry)
}

fn polygon_centroid_area(rings: &[Vec<[f64; 2]>]) -> ([f64; 2], f64) {
    let mut centroid = [0.0f64; 2];
    let mut total = 0.0f64;
    for (index, ring) in rings.iter().enumerate() {
        let (ring_centroid, signed) = ring_centroid_area(ring);
        let magnitude = signed.abs();
        let weight = if index == 0 { magnitude } else { -magnitude };
        if magnitude == 0.0 {
            continue;
        }
        centroid[0] += ring_centroid[0] * weight;
        centroid[1] += ring_centroid[1] * weight;
        total += weight;
    }
    if total.abs() > f64::EPSILON {
        centroid = [centroid[0] / total, centroid[1] / total];
    } else {
        total = 0.0;
    }
    (centroid, total.abs())
}

fn ring_centroid_area(ring: &[[f64; 2]]) -> ([f64; 2], f64) {
    let mut cross_sum = 0.0f64;
    let mut x_sum = 0.0f64;
    let mut y_sum = 0.0f64;
    for index in 0..ring.len() {
        let current = ring[index];
        let next = ring[(index + 1) % ring.len()];
        let cross = current[0] * next[1] - next[0] * current[1];
        cross_sum += cross;
        x_sum += (current[0] + next[0]) * cross;
        y_sum += (current[1] + next[1]) * cross;
    }
    let area = 0.5 * cross_sum;
    if area.abs() <= f64::EPSILON {
        ([ring[0][0], ring[0][1]], 0.0)
    } else {
        ([x_sum / (6.0 * area), y_sum / (6.0 * area)], area)
    }
}
