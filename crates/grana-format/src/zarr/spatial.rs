use std::collections::{HashMap, HashSet};
use std::path::Path;

use arrow_array::cast::AsArray;
use arrow_array::types::{
    Float32Type, Float64Type, Int8Type, Int16Type, Int32Type, Int64Type, UInt8Type, UInt16Type,
    UInt32Type, UInt64Type,
};
use arrow_array::{
    Array, DictionaryArray, FixedSizeListArray, LargeListArray, ListArray, RecordBatch,
    RecordBatchReader, StructArray,
};
use arrow_buffer::ArrowNativeType;
use arrow_schema::DataType;
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use serde_json::{Map, Value};
use zarrs::storage::StoreKey;

use crate::zarr::Error;
use crate::zarr::draft::{self, NamedTransform};
use crate::zarr::hcs;
use crate::zarr::naming;
use crate::zarr::root::Root;
use crate::zarr::tables::{Cell, decode};
use crate::zarr::transform::{self, Affine};

const ELEMENT_LIMIT: u64 = 1 << 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Container {
    Legacy,
    Storage04,
    Storage05,
}

impl Container {
    pub(crate) fn of_root(root: &Root) -> Result<Option<Self>, Error> {
        let attributes = hcs::attributes(root, "/")?;
        let Some(value) = attributes.get("spatialdata_attrs") else {
            return Ok(None);
        };
        let attrs = value.as_object().ok_or_else(|| Error::Metadata {
            path: root.tag("/"),
            detail: "the spatialdata_attrs metadata is not an object".to_string(),
        })?;
        let Some(version) = attrs.get("version") else {
            return Ok(Some(Self::Legacy));
        };
        let version = version.as_str().ok_or_else(|| Error::Metadata {
            path: root.tag("/"),
            detail: "the spatialdata_attrs version is not a string".to_string(),
        })?;
        match version {
            "0.1" => Ok(Some(Self::Legacy)),
            "0.2" => {
                let format = root.zarr_format()?;
                if format != 3 {
                    return Err(Error::Metadata {
                        path: root.tag("/"),
                        detail: format!(
                            "the SpatialData container format 0.2 requires Zarr v3, but the store is Zarr v{format}"
                        ),
                    });
                }
                Ok(Some(Self::Storage04))
            }
            "0.3" | "0.3-dev" => {
                let format = root.zarr_format()?;
                if format != 3 {
                    return Err(Error::Metadata {
                        path: root.tag("/"),
                        detail: format!(
                            "the SpatialData container format 0.3 requires Zarr v3, but the store is Zarr v{format}"
                        ),
                    });
                }
                Ok(Some(Self::Storage05))
            }
            other => Err(Error::Unsupported {
                path: root.tag("/"),
                detail: format!(
                    "the SpatialData container version `{other}` is not supported; storage format 0.4 uses container 0.2 (Zarr v3) and storage format 0.5 uses container 0.3 (Zarr v3)"
                ),
            }),
        }
    }
}

pub(crate) fn storage05(root: &Root) -> Result<bool, Error> {
    Ok(Container::of_root(root)? == Some(Container::Storage05))
}

pub(crate) fn spatial_standard(root: &Root) -> Result<bool, Error> {
    Ok(matches!(
        Container::of_root(root)?,
        Some(Container::Storage04 | Container::Storage05)
    ))
}

pub(crate) fn legacy(root: &Root) -> Result<bool, Error> {
    if Container::of_root(root)? == Some(Container::Legacy) {
        return Ok(true);
    }
    if root.zarr_format()? != 2 {
        return Ok(false);
    }
    for kind in ["images", "labels", "shapes", "points", "tables"] {
        if let Some(children) = root.children_optional(kind)?
            && !children.is_empty()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn nested_version(attributes: &Map<String, Value>) -> Option<&str> {
    attributes
        .get("spatialdata_attrs")
        .and_then(Value::as_object)
        .and_then(|attrs| attrs.get("version"))
        .and_then(Value::as_str)
}

fn version_label(attributes: &Map<String, Value>) -> String {
    let nested = nested_version(attributes);
    let top = attributes.get("version").and_then(Value::as_str);
    let ome = attributes
        .get("ome")
        .and_then(Value::as_object)
        .and_then(|ome| ome.get("version"))
        .and_then(Value::as_str);
    match (top.or(nested), ome) {
        (Some(version), Some(ome)) => format!("version `{version}` with NGFF `{ome}`"),
        (Some(version), None) => format!("version `{version}`"),
        (None, Some(ome)) => format!("NGFF `{ome}`"),
        (None, None) => "no version".to_string(),
    }
}

fn skipped(kind: &str, name: &str, attributes: &Map<String, Value>) -> String {
    format!(
        "the {kind} element `{name}` ({}) is not supported; skipped",
        version_label(attributes)
    )
}

fn raster_supported(attributes: &Map<String, Value>, label: bool) -> bool {
    let Some(spatial) = nested_version(attributes) else {
        return false;
    };
    let Some(ome) = attributes.get("ome").and_then(Value::as_object) else {
        return false;
    };
    let Some(version) = ome.get("version").and_then(Value::as_str) else {
        return false;
    };
    if ome.contains_key("image-label") != label {
        return false;
    }
    matches!(
        (spatial, version),
        ("0.3", crate::zarr::metadata::DRAFT_VERSION) | ("0.4", "0.6")
    )
}

fn shapes_supported(attributes: &Map<String, Value>) -> bool {
    attributes.get("encoding-type").and_then(Value::as_str) == Some("ngff:shapes")
        && matches!(nested_version(attributes), Some("0.3" | "0.4"))
}

fn points_supported(attributes: &Map<String, Value>) -> bool {
    attributes.get("encoding-type").and_then(Value::as_str) == Some("ngff:points")
        && matches!(nested_version(attributes), Some("0.2" | "0.3"))
}

fn require_version(
    root: &Root,
    group: &str,
    attributes: &Map<String, Value>,
    expected04: &str,
    expected05: &str,
) -> Result<(), Error> {
    let attrs = attributes
        .get("spatialdata_attrs")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::Metadata {
            path: root.tag(group),
            detail: "the spatial element carries no spatialdata_attrs metadata".to_string(),
        })?;
    let version = attrs
        .get("version")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Metadata {
            path: root.tag(group),
            detail: "the spatialdata_attrs metadata names no version".to_string(),
        })?;
    if version != expected04 && version != expected05 {
        return Err(Error::Unsupported {
            path: root.tag(group),
            detail: format!("the spatial element version `{version}` is not supported"),
        });
    }
    Ok(())
}

pub(crate) fn validate_namespace(root: &Root, base: &str) -> Result<(), Error> {
    if !spatial_standard(root)? {
        return Ok(());
    }
    let mut seen: HashMap<String, (String, String)> = HashMap::new();
    for kind in ["images", "labels", "shapes", "points", "tables"] {
        let group = hcs::join(base, kind);
        if !decode::present(root, &group)? {
            continue;
        }
        let origin = root.tag(&group);
        let Some(names) = root.children_optional(&group)? else {
            continue;
        };
        for name in names {
            if !naming::valid(&name) {
                return Err(Error::Metadata {
                    path: origin.clone(),
                    detail: format!("the element `{name}` is not a valid SpatialData name"),
                });
            }
            let key = naming::fold(&name);
            if let Some((other_kind, other_name)) = seen.get(&key) {
                return Err(Error::Metadata {
                    path: origin.clone(),
                    detail: format!(
                        "the element `{name}` of `{kind}` collides with `{other_name}` of `{other_kind}`"
                    ),
                });
            }
            seen.insert(key, (kind.to_string(), name));
        }
    }
    Ok(())
}

pub fn validate_spatial(path: &Path) -> Result<(), Error> {
    let root = Root::local(path)?;
    validate(&root)
}

pub(crate) fn validate(root: &Root) -> Result<(), Error> {
    validate_with_notices(root).map(|_| ())
}

pub(crate) fn validate_with_notices(root: &Root) -> Result<Vec<String>, Error> {
    let container = Container::of_root(root)?;
    if !matches!(container, Some(Container::Storage04 | Container::Storage05)) {
        return Err(Error::Unsupported {
            path: root.tag("/"),
            detail: "the store is not a SpatialData storage format 0.4.1 (container 0.2) or 0.5 draft (container 0.3) store".to_string(),
        });
    }
    let format = root.zarr_format()?;
    if format != 3 {
        return Err(Error::Metadata {
            path: root.tag("/"),
            detail: format!(
                "the SpatialData container format requires Zarr v3, but the store is Zarr v{format}"
            ),
        });
    }
    validate_namespace(root, "/")?;
    let mut notices = Vec::new();
    if decode::present(root, "/images")? {
        let _ = attributes(root, "/images")?;
        for name in root.children("/images")? {
            let group = hcs::join("/images", &name);
            let attributes = attributes(root, &group)?;
            if !raster_supported(&attributes, false) {
                notices.push(skipped("images", &name, &attributes));
                continue;
            }
            require_version(root, &group, &attributes, "0.3", "0.4")?;
            crate::zarr::Image::open_spatial(root.clone(), &group)?;
        }
    }
    let labels_group = hcs::join("/", "labels");
    if decode::present(root, &labels_group)? {
        let attributes = attributes(root, &labels_group)?;
        let fields = attributes
            .get("ome")
            .and_then(Value::as_object)
            .unwrap_or(&attributes);
        let names = fields
            .get("labels")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::Metadata {
                path: root.tag(&labels_group),
                detail: "the labels group lists no labels".to_string(),
            })?;
        let mut listed = HashSet::new();
        for name in names {
            let name = name.as_str().ok_or_else(|| Error::Metadata {
                path: root.tag(&labels_group),
                detail: "a label name is not a string".to_string(),
            })?;
            validate_name(root, &labels_group, name)?;
            if !listed.insert(name.to_string()) {
                return Err(Error::Metadata {
                    path: root.tag(&labels_group),
                    detail: format!("the labels group lists `{name}` twice"),
                });
            }
            let group = hcs::join(&labels_group, name);
            let opened = zarrs::group::Group::open(root.listable(), &group).map_err(|error| {
                Error::Open {
                    path: root.tag(&group),
                    detail: error.to_string(),
                }
            })?;
            if !raster_supported(opened.attributes(), true) {
                notices.push(skipped("labels", name, opened.attributes()));
                continue;
            }
            require_version(root, &group, opened.attributes(), "0.3", "0.4")?;
            let metadata = crate::zarr::metadata::parse(root, &group, opened.attributes())
                .map_err(|error| Error::Metadata {
                    path: root.tag(&group),
                    detail: error.to_string(),
                })?;
            if !metadata.label_image {
                return Err(Error::Metadata {
                    path: root.tag(&group),
                    detail: "the labels element carries no image-label metadata".to_string(),
                });
            }
            for dataset in &metadata.datasets {
                let array_path = hcs::join(&group, &dataset.path);
                let array =
                    zarrs::array::Array::open(root.readable(), &array_path).map_err(|error| {
                        Error::Open {
                            path: root.tag(&array_path),
                            detail: error.to_string(),
                        }
                    })?;
                crate::zarr::element::label_type(&root.tag(&array_path), array.data_type())?;
            }
        }
        if let Some(children) = root.children_optional(&labels_group)? {
            for child in children {
                if !listed.contains(&child) {
                    return Err(Error::Metadata {
                        path: root.tag(&labels_group),
                        detail: format!(
                            "the label group `{child}` is not listed in the labels metadata"
                        ),
                    });
                }
            }
        }
    }
    let shapes_group = hcs::join("/", "shapes");
    if decode::present(root, &shapes_group)? {
        let _ = attributes(root, &shapes_group)?;
        for name in root.children(&shapes_group)? {
            validate_name(root, &shapes_group, &name)?;
            let group = hcs::join(&shapes_group, &name);
            let attributes = attributes(root, &group)?;
            if !shapes_supported(&attributes) {
                notices.push(skipped("shapes", &name, &attributes));
                continue;
            }
            match read_shapes(root, &group, &name, None) {
                Ok(_) => {}
                Err(Error::Unsupported { detail, .. }) => {
                    notices.push(format!("the shapes element `{name}` was skipped: {detail}"));
                }
                Err(error) => return Err(error),
            }
        }
    }
    let points_group = hcs::join("/", "points");
    if decode::present(root, &points_group)? {
        let _ = attributes(root, &points_group)?;
        for name in root.children(&points_group)? {
            validate_name(root, &points_group, &name)?;
            let group = hcs::join(&points_group, &name);
            let attributes = attributes(root, &group)?;
            if !points_supported(&attributes) {
                notices.push(skipped("points", &name, &attributes));
                continue;
            }
            match read_points(root, &group, &name, None, true) {
                Ok(_) => {}
                Err(Error::Unsupported { detail, .. }) => {
                    notices.push(format!("the points element `{name}` was skipped: {detail}"));
                }
                Err(error) => return Err(error),
            }
        }
    }
    let tables_group = hcs::join("/", "tables");
    if decode::present(root, &tables_group)? {
        let _ = attributes(root, &tables_group)?;
        if !root.children(&tables_group)?.is_empty() {
            let tables = crate::zarr::tables::read_at(root, "/")?;
            notices.extend(tables.notices().iter().cloned());
        }
    }
    Ok(notices)
}

pub fn images(root: &Root) -> Result<Vec<String>, Error> {
    let names = root.children("/images").map_err(|error| match error {
        Error::Open { path, detail } if !root.can_list() => Error::Unsupported {
            path,
            detail: format!("a remote SpatialData store cannot enumerate its images: {detail}"),
        },
        other => other,
    })?;
    validate_namespace(root, "/")?;
    let mut supported = Vec::new();
    for name in names {
        let group = hcs::join("/images", &name);
        let attributes = attributes(root, &group)?;
        if raster_supported(&attributes, false) {
            supported.push(name);
        }
    }
    Ok(supported)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableInventory {
    name: String,
    rows: usize,
    vars: usize,
    obs_columns: Vec<String>,
    var_columns: Vec<String>,
    x: Option<(usize, usize)>,
    layers: Vec<String>,
    obsm: Vec<String>,
    uns: Vec<String>,
    estimated_bytes: u64,
}

impl TableInventory {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn vars(&self) -> usize {
        self.vars
    }

    pub fn obs_columns(&self) -> &[String] {
        &self.obs_columns
    }

    pub fn var_columns(&self) -> &[String] {
        &self.var_columns
    }

    pub fn x(&self) -> Option<(usize, usize)> {
        self.x
    }

    pub fn layers(&self) -> &[String] {
        &self.layers
    }

    pub fn obsm(&self) -> &[String] {
        &self.obsm
    }

    pub fn uns(&self) -> &[String] {
        &self.uns
    }

    pub fn estimated_bytes(&self) -> u64 {
        self.estimated_bytes
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    images: Vec<String>,
    labels: Vec<String>,
    shapes: Vec<String>,
    points: Vec<String>,
    tables: Vec<TableInventory>,
    notices: Vec<String>,
}

impl Inventory {
    pub fn images(&self) -> &[String] {
        &self.images
    }

    pub fn labels(&self) -> &[String] {
        &self.labels
    }

    pub fn shapes(&self) -> &[String] {
        &self.shapes
    }

    pub fn points(&self) -> &[String] {
        &self.points
    }

    pub fn tables(&self) -> &[TableInventory] {
        &self.tables
    }

    pub fn notices(&self) -> &[String] {
        &self.notices
    }
}

fn kind_names(root: &Root, kind: &str) -> Result<Vec<String>, Error> {
    let group = format!("/{kind}");
    if !decode::present(root, &group)? {
        return Ok(Vec::new());
    }
    root.children(&group)
}

pub fn inventory(root: &Root) -> Result<Option<Inventory>, Error> {
    if Container::of_root(root)?.is_none() {
        return Ok(None);
    }
    validate_namespace(root, "/")?;
    let mut notices = Vec::new();
    let mut images = Vec::new();
    for name in kind_names(root, "images")? {
        let group = hcs::join("/images", &name);
        let attributes = attributes(root, &group)?;
        if raster_supported(&attributes, false) {
            images.push(name);
        } else {
            notices.push(skipped("images", &name, &attributes));
        }
    }
    let mut labels = Vec::new();
    for name in kind_names(root, "labels")? {
        let group = hcs::join("/labels", &name);
        let attributes = attributes(root, &group)?;
        if raster_supported(&attributes, true) {
            labels.push(name);
        } else {
            notices.push(skipped("labels", &name, &attributes));
        }
    }
    let mut shapes = Vec::new();
    for name in kind_names(root, "shapes")? {
        let group = hcs::join("/shapes", &name);
        let attributes = attributes(root, &group)?;
        if shapes_supported(&attributes) {
            shapes.push(name);
        } else {
            notices.push(skipped("shapes", &name, &attributes));
        }
    }
    let mut points = Vec::new();
    for name in kind_names(root, "points")? {
        let group = hcs::join("/points", &name);
        let attributes = attributes(root, &group)?;
        if points_supported(&attributes) {
            points.push(name);
        } else {
            notices.push(skipped("points", &name, &attributes));
        }
    }
    let mut tables = Vec::new();
    let (table_summaries, table_notices) = crate::zarr::tables::summaries(root, "/")?;
    notices.extend(table_notices);
    let summaries = table_summaries
        .into_iter()
        .map(|summary| (summary.name.clone(), summary))
        .collect::<HashMap<_, _>>();
    for name in kind_names(root, "tables")? {
        let Some(summary) = summaries.get(&name) else {
            continue;
        };
        let table = format!("/tables/{name}");
        let keys = |slot: &str| -> Result<Vec<String>, Error> {
            let group = hcs::join(&table, slot);
            if decode::present(root, &group)? {
                match decode::mapping_keys(root, &group)? {
                    Some(keys) => Ok(keys),
                    None => root.children(&group),
                }
            } else {
                Ok(Vec::new())
            }
        };
        let layers = keys("layers")?;
        let obsm = keys("obsm")?;
        let uns = keys("uns")?;
        notices.extend(decode::optional_notices(root, &table, &name)?);
        tables.push(TableInventory {
            name,
            rows: summary.rows,
            vars: summary.vars,
            obs_columns: summary.obs_columns.clone(),
            var_columns: summary.var_columns.clone(),
            x: summary.x,
            layers,
            obsm,
            uns,
            estimated_bytes: summary.estimated_bytes,
        });
    }
    let mut unique = HashSet::new();
    notices.retain(|notice| unique.insert(notice.clone()));
    Ok(Some(Inventory {
        images,
        labels,
        shapes,
        points,
        tables,
        notices,
    }))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Elements {
    shapes: Vec<Shapes>,
    points: Vec<Points>,
    notices: Vec<String>,
}

impl Elements {
    pub fn empty() -> Self {
        Self {
            shapes: Vec::new(),
            points: Vec::new(),
            notices: Vec::new(),
        }
    }

    pub fn shapes(&self) -> &[Shapes] {
        &self.shapes
    }

    pub fn points(&self) -> &[Points] {
        &self.points
    }

    pub fn notices(&self) -> &[String] {
        &self.notices
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty() && self.points.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shapes {
    name: String,
    geometry: ShapeGeometry,
    row_ids: Vec<Cell>,
    columns: Vec<(String, Vec<Cell>)>,
    notices: Vec<String>,
}

impl Shapes {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn notices(&self) -> &[String] {
        &self.notices
    }

    pub fn len(&self) -> usize {
        self.geometry.len()
    }

    pub fn is_empty(&self) -> bool {
        self.geometry.is_empty()
    }

    pub fn shape(&self, index: usize) -> ShapeRef<'_> {
        self.geometry.shape(index)
    }

    pub fn row_ids(&self) -> &[Cell] {
        &self.row_ids
    }

    pub fn columns(&self) -> &[(String, Vec<Cell>)] {
        &self.columns
    }
}

#[derive(Clone, Debug, PartialEq)]
enum ShapeGeometry {
    Circles(Vec<Circle>),
    Polygons(Vec<PolygonShape>),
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

    fn shape(&self, index: usize) -> ShapeRef<'_> {
        match self {
            Self::Circles(circles) => {
                let circle = circles[index];
                ShapeRef::Circle {
                    center: circle.center,
                    radii: circle.radii,
                }
            }
            Self::Polygons(polygons) => {
                let polygon = &polygons[index];
                ShapeRef::Polygon {
                    centroid: polygon.centroid(),
                    area: polygon.area(),
                    polygon,
                }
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
pub struct PolygonShape {
    parts: Vec<Vec<Vec<[f64; 2]>>>,
}

impl PolygonShape {
    fn single(rings: Vec<Vec<[f64; 2]>>) -> Self {
        Self { parts: vec![rings] }
    }

    fn multi(parts: Vec<Vec<Vec<[f64; 2]>>>) -> Self {
        Self { parts }
    }

    pub fn parts(&self) -> &[Vec<Vec<[f64; 2]>>] {
        &self.parts
    }

    pub fn centroid(&self) -> [f64; 2] {
        self.centroid_area().0
    }

    pub fn area(&self) -> f64 {
        self.centroid_area().1
    }

    fn centroid_area(&self) -> ([f64; 2], f64) {
        let mut centroid = [0.0f64; 2];
        let mut area = 0.0f64;
        for rings in &self.parts {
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeRef<'a> {
    Circle {
        center: [f64; 2],
        radii: [f64; 2],
    },
    Polygon {
        centroid: [f64; 2],
        area: f64,
        polygon: &'a PolygonShape,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Points {
    name: String,
    positions: Vec<[f64; 3]>,
    row_ids: Vec<Cell>,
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

    pub fn row_ids(&self) -> &[Cell] {
        &self.row_ids
    }

    pub fn columns(&self) -> &[(String, Vec<Cell>)] {
        &self.columns
    }
}

pub(crate) fn read_at(root: &Root, group: &str) -> Result<Elements, Error> {
    validate_namespace(root, group)?;
    let mut shapes = Vec::new();
    let mut points = Vec::new();
    let mut notices = Vec::new();
    let shapes_group = hcs::join(group, "shapes");
    if decode::present(root, &shapes_group)? {
        for name in root.children(&shapes_group)? {
            validate_name(root, &shapes_group, &name)?;
            let element = hcs::join(&shapes_group, &name);
            let attributes = attributes(root, &element)?;
            if !shapes_supported(&attributes) {
                notices.push(skipped("shapes", &name, &attributes));
                continue;
            }
            match read_shapes(root, &element, &name, None) {
                Ok(shape) => shapes.push(shape),
                Err(Error::Unsupported { detail, .. }) => {
                    notices.push(format!("the shapes element `{name}` was skipped: {detail}"));
                }
                Err(error) => return Err(error),
            }
        }
    }
    let points_group = hcs::join(group, "points");
    if decode::present(root, &points_group)? {
        for name in root.children(&points_group)? {
            validate_name(root, &points_group, &name)?;
            let element = hcs::join(&points_group, &name);
            let attributes = attributes(root, &element)?;
            if !points_supported(&attributes) {
                notices.push(skipped("points", &name, &attributes));
                continue;
            }
            match read_points(root, &element, &name, None, true) {
                Ok(point) => points.push(point),
                Err(Error::Unsupported { detail, .. }) => {
                    notices.push(format!("the points element `{name}` was skipped: {detail}"));
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(Elements {
        shapes,
        points,
        notices,
    })
}

fn validate_name(root: &Root, group: &str, name: &str) -> Result<(), Error> {
    if !naming::valid(name) {
        return Err(Error::Metadata {
            path: root.tag(group),
            detail: format!("the element `{name}` is not a valid SpatialData name"),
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

#[derive(Clone, Debug)]
struct GeometryMap {
    input: Vec<String>,
    output: Vec<String>,
    affine: Affine,
}

struct GeometryCandidate {
    name: String,
    map: GeometryMap,
}

impl GeometryMap {
    fn select(
        root: &Root,
        group: &str,
        attributes: &Map<String, Value>,
        axes: &[String],
        target: Option<&str>,
    ) -> Result<Self, Error> {
        let candidates = match Container::of_root(root)? {
            Some(Container::Storage05) => Self::named_candidates(root, group, attributes, axes)?,
            Some(Container::Storage04) => Self::draft_candidates(root, group, attributes, axes)?,
            _ => Self::legacy_candidates(root, group, attributes, axes)?,
        };
        if let Some(target) = target {
            if let Some(index) = candidates
                .iter()
                .position(|candidate| candidate.name == target)
            {
                return Ok(candidates
                    .into_iter()
                    .nth(index)
                    .expect("the selected candidate exists")
                    .map);
            }
            let names = candidates
                .iter()
                .map(|candidate| candidate.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::Metadata {
                path: root.tag(group),
                detail: format!(
                    "the spatial element maps to coordinate systems [{names}], not `{target}`"
                ),
            });
        }
        let index = candidates
            .iter()
            .position(|candidate| candidate.name == "global")
            .unwrap_or(0);
        let chosen = candidates
            .into_iter()
            .nth(index)
            .ok_or_else(|| Error::Metadata {
                path: root.tag(group),
                detail: "the element maps into no spatial coordinate system".to_string(),
            })?;
        Ok(chosen.map)
    }

    fn legacy_candidates(
        root: &Root,
        group: &str,
        attributes: &Map<String, Value>,
        axes: &[String],
    ) -> Result<Vec<GeometryCandidate>, Error> {
        let origin = root.tag(group);
        let list = attributes
            .get("coordinateTransformations")
            .and_then(Value::as_array)
            .filter(|list| !list.is_empty())
            .ok_or_else(|| Error::Metadata {
                path: origin.clone(),
                detail: "the element lists no coordinate transformations".to_string(),
            })?;
        let matrices = crate::zarr::matrix::Source::new(root, group);
        let mut candidates = Vec::with_capacity(list.len());
        for entry in list {
            let name = entry
                .get("output")
                .and_then(Value::as_object)
                .and_then(|output| output.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let affine = transform::parse(&origin, entry, axes.len(), axes.len(), &matrices)?;
            candidates.push(GeometryCandidate {
                name,
                map: Self {
                    input: axes.to_vec(),
                    output: axes.to_vec(),
                    affine,
                },
            });
        }
        Ok(candidates)
    }

    fn draft_candidates(
        root: &Root,
        group: &str,
        attributes: &Map<String, Value>,
        axes: &[String],
    ) -> Result<Vec<GeometryCandidate>, Error> {
        let origin = root.tag(group);
        let specs = draft::specs_from_attributes(&origin, attributes.get("axes"))?;
        if specs
            .iter()
            .map(|axis| axis.name.clone())
            .collect::<Vec<_>>()
            != axes
        {
            return Err(Error::Metadata {
                path: origin,
                detail: "the element axes disagree with its coordinate transformations".to_string(),
            });
        }
        let transforms = draft::attributes_transforms(&origin, attributes, &specs)?;
        let names = axes
            .iter()
            .filter(|name| matches!(name.as_str(), "x" | "y" | "z"))
            .cloned()
            .collect::<Vec<_>>();
        let suitable = |entry: &NamedTransform| {
            entry.spatial_output()
                && names.iter().all(|name| {
                    entry
                        .output
                        .iter()
                        .any(|axis| !axis.channel && axis.name == *name)
                })
        };
        let candidates = transforms
            .iter()
            .filter(|entry| suitable(entry))
            .map(|entry| GeometryCandidate {
                name: entry.output_name.clone(),
                map: Self {
                    input: entry.input.iter().map(|axis| axis.name.clone()).collect(),
                    output: entry.output.iter().map(|axis| axis.name.clone()).collect(),
                    affine: entry.affine.clone(),
                },
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Err(Error::Unsupported {
                path: origin,
                detail: "the spatial element maps into no spatial coordinate system".to_string(),
            });
        }
        Ok(candidates)
    }

    fn named_candidates(
        root: &Root,
        group: &str,
        attributes: &Map<String, Value>,
        axes: &[String],
    ) -> Result<Vec<GeometryCandidate>, Error> {
        let origin = root.tag(group);
        let systems_value = Value::Object(Map::from_iter([(
            "coordinateSystems".to_string(),
            attributes
                .get("coordinateSystems")
                .cloned()
                .unwrap_or(Value::Null),
        )]));
        let systems = crate::zarr::metadata::coordinate_systems(&origin, &systems_value)?;
        if systems.is_empty() {
            return Err(Error::Metadata {
                path: origin,
                detail: "the element declares no coordinate systems".to_string(),
            });
        }
        let transforms = attributes
            .get("coordinateTransformations")
            .and_then(Value::as_array)
            .filter(|list| !list.is_empty())
            .ok_or_else(|| Error::Metadata {
                path: origin.clone(),
                detail: "the element lists no coordinate transformations".to_string(),
            })?;
        let matrices = crate::zarr::matrix::Source::new(root, group);
        let mut candidates = Vec::with_capacity(transforms.len());
        for transform in transforms {
            let endpoint = |key: &str| -> Result<&str, Error> {
                transform
                    .get(key)
                    .and_then(Value::as_object)
                    .and_then(|object| object.get("name"))
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| Error::Metadata {
                        path: origin.clone(),
                        detail: format!(
                            "a coordinate transformation names no `{key}` coordinate system"
                        ),
                    })
            };
            let input_name = endpoint("input")?;
            let output_name = endpoint("output")?;
            let input = systems
                .iter()
                .find(|system| system.name() == input_name)
                .ok_or_else(|| Error::Metadata {
                    path: origin.clone(),
                    detail: format!("the coordinate system `{input_name}` is not declared"),
                })?;
            let output = systems
                .iter()
                .find(|system| system.name() == output_name)
                .ok_or_else(|| Error::Metadata {
                    path: origin.clone(),
                    detail: format!("the coordinate system `{output_name}` is not declared"),
                })?;
            let input_names = input
                .axes()
                .iter()
                .map(|axis| axis.name().to_string())
                .collect::<Vec<_>>();
            if input_names != axes {
                return Err(Error::Metadata {
                    path: origin.clone(),
                    detail: "the input coordinate system does not describe the element axes"
                        .to_string(),
                });
            }
            let affine = transform::parse(
                &origin,
                transform,
                input.axes().len(),
                output.axes().len(),
                &matrices,
            )?;
            let mut scaled = Affine::zero(affine.rows(), affine.columns());
            for row in 0..affine.rows() {
                let output_factor = output.axes()[row].factor();
                for column in 0..affine.columns() {
                    scaled.set(
                        row,
                        column,
                        affine.linear(row, column) * input.axes()[column].factor() * output_factor,
                    );
                }
                scaled.add_offset(row, affine.offset(row) * output_factor);
            }
            let output_names = output
                .axes()
                .iter()
                .map(|axis| axis.name().to_string())
                .collect::<Vec<_>>();
            candidates.push(GeometryCandidate {
                name: output_name.to_string(),
                map: Self {
                    input: input_names,
                    output: output_names,
                    affine: scaled,
                },
            });
        }
        if candidates.is_empty() {
            return Err(Error::Metadata {
                path: origin,
                detail: "the element maps into no spatial coordinate system".to_string(),
            });
        }
        Ok(candidates)
    }

    fn input_column(&self, name: &str) -> Result<usize, String> {
        self.input
            .iter()
            .position(|held| held == name)
            .ok_or_else(|| format!("the coordinate transformation names no input axis `{name}`"))
    }

    fn output_row(&self, name: &str) -> Result<usize, String> {
        self.output
            .iter()
            .position(|held| held == name)
            .ok_or_else(|| format!("the coordinate transformation names no output axis `{name}`"))
    }

    fn apply(&self, coordinates: &[f64]) -> Vec<f64> {
        assert_eq!(coordinates.len(), self.affine.columns());
        (0..self.affine.rows())
            .map(|row| {
                (0..self.affine.columns())
                    .map(|column| self.affine.linear(row, column) * coordinates[column])
                    .sum::<f64>()
                    + self.affine.offset(row)
            })
            .collect()
    }

    fn plane(&self, x: f64, y: f64) -> Result<[f64; 2], String> {
        let mut input = vec![0.0f64; self.affine.columns()];
        input[self.input_column("x")?] = x;
        input[self.input_column("y")?] = y;
        let output = self.apply(&input);
        Ok([output[self.output_row("x")?], output[self.output_row("y")?]])
    }

    fn point(&self, point: [f64; 3], dimensions: usize) -> Result<[f64; 3], String> {
        let mut input = vec![0.0f64; self.affine.columns()];
        input[self.input_column("x")?] = point[0];
        input[self.input_column("y")?] = point[1];
        if dimensions == 3 {
            input[self.input_column("z")?] = point[2];
        }
        let output = self.apply(&input);
        let x = output[self.output_row("x")?];
        let y = output[self.output_row("y")?];
        let z = if dimensions == 3 {
            output[self.output_row("z")?]
        } else {
            match self.output.iter().position(|held| held == "z") {
                Some(row) => output[row],
                None => 0.0,
            }
        };
        Ok([x, y, z])
    }

    fn radii(&self, radius: f64) -> Result<[f64; 2], String> {
        let x = self.input_column("x")?;
        let y = self.input_column("y")?;
        let norm = |row: usize| {
            (self.affine.linear(row, x).powi(2) + self.affine.linear(row, y).powi(2)).sqrt()
        };
        Ok([
            radius * norm(self.output_row("x")?),
            radius * norm(self.output_row("y")?),
        ])
    }
}

pub(crate) fn read_shapes(
    root: &Root,
    group: &str,
    name: &str,
    target: Option<&str>,
) -> Result<Shapes, Error> {
    let origin = root.tag(group);
    let attributes = attributes(root, group)?;
    let encoding = encoding(root, group, &attributes)?;
    if encoding != "ngff:shapes" {
        return Err(Error::Unsupported {
            path: origin,
            detail: format!("the shapes element `{name}` is encoded as `{encoding}`"),
        });
    }
    require_version(root, group, &attributes, "0.3", "0.4")?;
    let axes = axes(root, group, &attributes)?;
    if axes != ["x", "y"] {
        return Err(Error::Metadata {
            path: origin,
            detail: format!("the shapes element axes are {axes:?}, not x and y"),
        });
    }
    let map = GeometryMap::select(root, group, &attributes, &axes, target)?;
    let payload = hcs::join(group, "shapes.parquet");
    let bytes = read_payload(root, &payload)?.ok_or_else(|| Error::Unsupported {
        path: origin.clone(),
        detail: format!("the shapes element `{name}` stores no shapes.parquet"),
    })?;
    let parquet = ParquetFile::open(&origin, bytes)?;
    if parquet.column("z").is_some() {
        return Err(Error::Metadata {
            path: origin.clone(),
            detail: "the shapes parquet carries a reserved `z` column".to_string(),
        });
    }
    let geo = parquet
        .metadata_value(&origin, "geo")?
        .ok_or_else(|| Error::Metadata {
            path: origin.clone(),
            detail: "the shapes parquet carries no geo metadata".to_string(),
        })?;
    let version = geo
        .get("version")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Metadata {
            path: origin.clone(),
            detail: "the geo metadata names no version".to_string(),
        })?;
    if version != "1.0.0" && version != "1.1.0" {
        return Err(Error::Unsupported {
            path: origin.clone(),
            detail: format!("the GeoParquet version `{version}` is not supported"),
        });
    }
    let primary = geo
        .get("primary_column")
        .and_then(Value::as_str)
        .filter(|held| !held.is_empty())
        .ok_or_else(|| Error::Metadata {
            path: origin.clone(),
            detail: "the geo metadata names no primary column".to_string(),
        })?;
    if primary != "geometry" {
        return Err(Error::Metadata {
            path: origin.clone(),
            detail: format!("the shapes primary column is `{primary}`, not `geometry`"),
        });
    }
    let column_meta = geo
        .get("columns")
        .and_then(|value| value.get(primary))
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
    let rows = parquet.rows();
    if rows == 0 {
        return Err(Error::Metadata {
            path: origin.clone(),
            detail: "the shapes parquet holds no row".to_string(),
        });
    }
    let (row_ids, excluded) = parquet.row_ids(&origin)?;
    let mut circles = Vec::new();
    let mut polygons = Vec::new();
    let mut notices = Vec::new();
    let mut kind: Option<bool> = None;
    let mut push_polygons = |polygon: PolygonShape, row: usize| -> Result<(), Error> {
        let area = polygon.area();
        if !area.is_finite() || area <= 0.0 {
            return Err(Error::Metadata {
                path: origin.clone(),
                detail: format!("the polygon of row {row} has no positive finite area"),
            });
        }
        polygons.push(polygon);
        Ok(())
    };
    match encoding {
        "WKB" => {
            let geometry = parquet.binary_column(&origin, primary)?;
            let radius = match parquet.column("radius") {
                Some(_) => Some(parquet.number_column(&origin, "radius")?),
                None => None,
            };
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
                            detail: "a shapes element of circles carries no radius column"
                                .to_string(),
                        })?;
                        let radius = values[row];
                        if !radius.is_finite() {
                            notices.push(format!(
                                "the circle radius of row {row} is not finite; it is kept as stored"
                            ));
                        } else if radius <= 0.0 {
                            return Err(Error::Metadata {
                                path: origin.clone(),
                                detail: format!(
                                    "the circle radius of row {row} is not a positive length"
                                ),
                            });
                        }
                        let center =
                            map.plane(point[0], point[1])
                                .map_err(|detail| Error::Metadata {
                                    path: origin.clone(),
                                    detail: format!(
                                        "the circle of row {row} does not map: {detail}"
                                    ),
                                })?;
                        let radii = map.radii(radius).map_err(|detail| Error::Metadata {
                            path: origin.clone(),
                            detail: format!("the circle of row {row} does not map: {detail}"),
                        })?;
                        if !center.iter().all(|value| value.is_finite())
                            || (radius.is_finite()
                                && !radii.iter().all(|value| value.is_finite() && *value > 0.0))
                        {
                            return Err(Error::Metadata {
                                path: origin.clone(),
                                detail: format!(
                                    "the circle of row {row} does not map to a finite shape"
                                ),
                            });
                        }
                        circles.push(Circle { center, radii });
                    }
                    Wkb::Polygon(rings) => {
                        let transformed = transform_rings(&map, rings, &origin, row)?;
                        push_polygons(PolygonShape::single(transformed), row)?;
                    }
                    Wkb::MultiPolygon(parts) => {
                        let transformed = parts
                            .into_iter()
                            .map(|rings| transform_rings(&map, rings, &origin, row))
                            .collect::<Result<Vec<_>, Error>>()?;
                        push_polygons(PolygonShape::multi(transformed), row)?;
                    }
                }
            }
        }
        "point" => {
            let geometry = parquet.geometry_arrays(&origin, primary)?;
            if parquet.column("radius").is_none() {
                return Err(Error::Metadata {
                    path: origin.clone(),
                    detail: "a shapes element of circles carries no radius column".to_string(),
                });
            }
            let radius = parquet.number_column(&origin, "radius")?;
            kind = Some(true);
            let mut row = 0usize;
            for array in &geometry {
                for index in 0..array.len() {
                    let point =
                        decode_point(array.as_ref(), index).map_err(|detail| Error::Metadata {
                            path: origin.clone(),
                            detail: format!("the point geometry of row {row} is invalid: {detail}"),
                        })?;
                    let radius = radius[row];
                    if !radius.is_finite() {
                        notices.push(format!(
                            "the circle radius of row {row} is not finite; it is kept as stored"
                        ));
                    } else if radius <= 0.0 {
                        return Err(Error::Metadata {
                            path: origin.clone(),
                            detail: format!(
                                "the circle radius of row {row} is not a positive length"
                            ),
                        });
                    }
                    let center =
                        map.plane(point[0], point[1])
                            .map_err(|detail| Error::Metadata {
                                path: origin.clone(),
                                detail: format!("the circle of row {row} does not map: {detail}"),
                            })?;
                    let radii = map.radii(radius).map_err(|detail| Error::Metadata {
                        path: origin.clone(),
                        detail: format!("the circle of row {row} does not map: {detail}"),
                    })?;
                    if !center.iter().all(|value| value.is_finite())
                        || (radius.is_finite()
                            && !radii.iter().all(|value| value.is_finite() && *value > 0.0))
                    {
                        return Err(Error::Metadata {
                            path: origin.clone(),
                            detail: format!(
                                "the circle of row {row} does not map to a finite shape"
                            ),
                        });
                    }
                    circles.push(Circle { center, radii });
                    row += 1;
                }
            }
        }
        "polygon" | "multipolygon" => {
            let geometry = parquet.geometry_arrays(&origin, primary)?;
            kind = Some(false);
            let mut row = 0usize;
            for array in &geometry {
                for index in 0..array.len() {
                    let parts = if encoding == "polygon" {
                        vec![decode_polygon(array.as_ref(), index).map_err(|detail| {
                            Error::Metadata {
                                path: origin.clone(),
                                detail: format!(
                                    "the polygon geometry of row {row} is invalid: {detail}"
                                ),
                            }
                        })?]
                    } else {
                        decode_multipolygon(array.as_ref(), index).map_err(|detail| {
                            Error::Metadata {
                                path: origin.clone(),
                                detail: format!(
                                    "the multipolygon geometry of row {row} is invalid: {detail}"
                                ),
                            }
                        })?
                    };
                    let transformed = parts
                        .into_iter()
                        .map(|rings| transform_rings(&map, rings, &origin, row))
                        .collect::<Result<Vec<_>, Error>>()?;
                    if encoding == "polygon" {
                        let rings = transformed
                            .into_iter()
                            .next()
                            .expect("a polygon holds its rings");
                        push_polygons(PolygonShape::single(rings), row)?;
                    } else {
                        push_polygons(PolygonShape::multi(transformed), row)?;
                    }
                    row += 1;
                }
            }
        }
        other => {
            return Err(Error::Unsupported {
                path: origin.clone(),
                detail: format!("the geo column `{primary}` uses the `{other}` encoding"),
            });
        }
    }
    if kind.is_none() {
        return Err(Error::Metadata {
            path: origin.clone(),
            detail: "the shapes element records no geometry".to_string(),
        });
    }
    let is_circles = kind == Some(true);
    let geometry = match is_circles {
        true => ShapeGeometry::Circles(circles),
        false => ShapeGeometry::Polygons(polygons),
    };
    check_row_ids(&origin, &row_ids, true)?;
    let names = parquet.column_names();
    let mut columns = Vec::new();
    for name in names {
        if name == primary || (is_circles && name == "radius") || excluded.contains(&name) {
            continue;
        }
        let values = parquet.cells(&origin, &name)?;
        columns.push((name, values));
    }
    Ok(Shapes {
        name: name.to_string(),
        geometry,
        row_ids,
        columns,
        notices,
    })
}

fn check_row_ids(origin: &str, row_ids: &[Cell], unique: bool) -> Result<(), Error> {
    let mut keys = HashSet::new();
    for (row, id) in row_ids.iter().enumerate() {
        let key = cell_key(id).ok_or_else(|| Error::Metadata {
            path: origin.to_string(),
            detail: format!("the row identifier of row {row} is missing or not finite"),
        })?;
        if unique && !keys.insert(key) {
            return Err(Error::Metadata {
                path: origin.to_string(),
                detail: format!("the row identifier of row {row} repeats"),
            });
        }
    }
    Ok(())
}

fn cell_key(cell: &Cell) -> Option<String> {
    match cell {
        Cell::Missing => None,
        Cell::Text(text) => Some(format!("t:{text}")),
        Cell::Number(value) if value.is_finite() && value.fract() == 0.0 => {
            Some(format!("n:{}", *value as i128))
        }
        Cell::Number(value) if value.is_finite() => Some(format!("n:{value}")),
        Cell::Number(_) => None,
    }
}

fn transform_rings(
    map: &GeometryMap,
    rings: Vec<Vec<[f64; 2]>>,
    origin: &str,
    row: usize,
) -> Result<Vec<Vec<[f64; 2]>>, Error> {
    rings
        .into_iter()
        .map(|ring| {
            ring.into_iter()
                .map(|point| {
                    let mapped =
                        map.plane(point[0], point[1])
                            .map_err(|detail| Error::Metadata {
                                path: origin.to_string(),
                                detail: format!("the polygon of row {row} does not map: {detail}"),
                            })?;
                    if !mapped.iter().all(|value| value.is_finite()) {
                        return Err(Error::Metadata {
                            path: origin.to_string(),
                            detail: format!(
                                "the polygon of row {row} does not map to finite points"
                            ),
                        });
                    }
                    Ok(mapped)
                })
                .collect()
        })
        .collect()
}

fn read_points(
    root: &Root,
    group: &str,
    name: &str,
    target: Option<&str>,
    attributes_present: bool,
) -> Result<Points, Error> {
    let origin = root.tag(group);
    let attributes = attributes(root, group)?;
    let encoding = encoding(root, group, &attributes)?;
    if encoding != "ngff:points" {
        return Err(Error::Unsupported {
            path: origin,
            detail: format!("the points element `{name}` is encoded as `{encoding}`"),
        });
    }
    require_version(root, group, &attributes, "0.2", "0.3")?;
    let mut named_columns = Vec::new();
    if attributes_present
        && spatial_standard(root)?
        && let Some(attrs) = attributes
            .get("spatialdata_attrs")
            .and_then(Value::as_object)
    {
        for key in ["feature_key", "instance_key"] {
            if let Some(value) = attrs.get(key) {
                let Some(name) = value.as_str().filter(|name| !name.is_empty()) else {
                    return Err(Error::Metadata {
                        path: origin.clone(),
                        detail: format!("the points `{key}` is not a column name"),
                    });
                };
                named_columns.push((key, name.to_string()));
            }
        }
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
    let map = GeometryMap::select(root, group, &attributes, &axes, target)?;
    let payload = hcs::join(group, "points.parquet");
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
    let mut row_ids: Vec<Cell> = Vec::new();
    let mut columns: Option<Vec<(String, Vec<Cell>)>> = None;
    let mut schema: Option<Vec<(String, DataType)>> = None;
    for part in parts {
        let path = hcs::join(&payload, &part);
        let bytes = read_payload(root, &path)?.ok_or_else(|| Error::Metadata {
            path: root.tag(&path),
            detail: "a points parquet part listed by the group is missing".to_string(),
        })?;
        let parquet = match attributes_present {
            true => ParquetFile::open(&root.tag(&path), bytes)?,
            false => {
                let projection: Vec<&str> = match dims {
                    3 => vec!["x", "y", "z"],
                    _ => vec!["x", "y"],
                };
                ParquetFile::open_projected(&root.tag(&path), bytes, Some(&projection))?
            }
        };
        if attributes_present {
            if dims == 2 && parquet.column("z").is_some() {
                return Err(Error::Metadata {
                    path: origin.clone(),
                    detail: "a two-dimensional points element carries a `z` column".to_string(),
                });
            }
            let part_schema = parquet.schema_fields();
            if let Some(expected) = &schema {
                if expected != &part_schema {
                    return Err(Error::Metadata {
                        path: origin.clone(),
                        detail: "the points parquet parts do not share one schema".to_string(),
                    });
                }
            } else {
                schema = Some(part_schema);
            }
        }
        let rows = parquet.rows();
        if (positions.len() as u64).saturating_add(rows as u64) > ELEMENT_LIMIT {
            return Err(Error::Unsupported {
                path: origin.clone(),
                detail: format!("the points element `{name}` holds more values than can be held"),
            });
        }
        let x = parquet.coordinate_column(&origin, "x")?;
        let y = parquet.coordinate_column(&origin, "y")?;
        let z = if dims == 3 {
            Some(parquet.coordinate_column(&origin, "z")?)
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
            let mapped = map.point(raw, dims).map_err(|detail| Error::Metadata {
                path: origin.clone(),
                detail: format!("a point coordinate does not map: {detail}"),
            })?;
            if ![mapped[0], mapped[1], mapped[2]]
                .iter()
                .all(|value| value.is_finite())
            {
                return Err(Error::Metadata {
                    path: origin.clone(),
                    detail: "a point coordinate does not map to a finite position".to_string(),
                });
            }
            positions.push(mapped);
        }
        if attributes_present {
            let (part_ids, excluded) = parquet.row_ids(&origin)?;
            row_ids.extend(part_ids);
            let reserved = |name: &str| {
                name == "x" || name == "y" || (dims == 3 && name == "z") || excluded.contains(name)
            };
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
    }
    if attributes_present {
        check_row_ids(&origin, &row_ids, false)?;
        let columns = columns.unwrap_or_default();
        for (key, column) in &named_columns {
            if !columns.iter().any(|(name, _)| name == column) {
                return Err(Error::Metadata {
                    path: origin.clone(),
                    detail: format!("the points `{key}` names the missing column `{column}`"),
                });
            }
        }
        return Ok(Points {
            name: name.to_string(),
            positions,
            row_ids,
            columns,
        });
    }
    let columns = Vec::new();
    Ok(Points {
        name: name.to_string(),
        positions,
        row_ids: Vec::new(),
        columns,
    })
}

pub(crate) fn shape_element(
    root: &Root,
    group: &str,
    name: &str,
    target: Option<&str>,
) -> Result<Shapes, Error> {
    read_shapes(root, group, name, target)
}

pub(crate) fn point_positions(
    root: &Root,
    group: &str,
    name: &str,
    target: Option<&str>,
) -> Result<Vec<[f64; 3]>, Error> {
    Ok(read_points(root, group, name, target, false)?.positions)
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
        Self::open_projected(origin, bytes, None)
    }

    fn open_projected(
        origin: &str,
        bytes: Vec<u8>,
        columns: Option<&[&str]>,
    ) -> Result<Self, Error> {
        let mut builder =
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
        if let Some(columns) = columns {
            let schema = builder.schema();
            let indices = columns
                .iter()
                .map(|name| {
                    schema.index_of(name).map_err(|_| Error::Metadata {
                        path: origin.to_string(),
                        detail: format!("the parquet file carries no `{name}` column"),
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mask = parquet::arrow::ProjectionMask::roots(
                builder.metadata().file_metadata().schema_descr(),
                indices,
            );
            builder = builder.with_projection(mask);
        }
        let reader = builder.build().map_err(|error| Error::Metadata {
            path: origin.to_string(),
            detail: format!("the parquet reader failed: {error}"),
        })?;
        let schema = reader.schema().clone();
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

    fn schema_fields(&self) -> Vec<(String, DataType)> {
        self.schema
            .fields()
            .iter()
            .map(|field| (field.name().clone(), field.data_type().clone()))
            .collect()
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

    fn geometry_arrays(
        &self,
        origin: &str,
        name: &str,
    ) -> Result<Vec<arrow_array::ArrayRef>, Error> {
        let index = self.column(name).ok_or_else(|| Error::Metadata {
            path: origin.to_string(),
            detail: format!("the parquet file carries no `{name}` column"),
        })?;
        Ok(self
            .batches
            .iter()
            .map(|batch| batch.column(index).clone())
            .collect())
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

    fn coordinate_column(&self, origin: &str, name: &str) -> Result<Vec<f64>, Error> {
        let index = self.column(name).ok_or_else(|| Error::Metadata {
            path: origin.to_string(),
            detail: format!("the parquet file carries no `{name}` column"),
        })?;
        let data_type = self.schema.field(index).data_type();
        if !matches!(
            data_type,
            DataType::Int32 | DataType::Int64 | DataType::Float32 | DataType::Float64
        ) {
            return Err(Error::Metadata {
                path: origin.to_string(),
                detail: format!("the coordinate column `{name}` has type `{data_type}`"),
            });
        }
        self.number_column(origin, name)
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

    fn row_ids(&self, origin: &str) -> Result<(Vec<Cell>, HashSet<String>), Error> {
        let rows = self.rows();
        let mut excluded = HashSet::new();
        let Some(pandas) = self.metadata_value(origin, "pandas")? else {
            return Ok((
                (0..rows)
                    .map(|row| Cell::Number(row as f64))
                    .collect::<Vec<_>>(),
                excluded,
            ));
        };
        let columns = pandas
            .get("index_columns")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if columns.is_empty() {
            return Ok((
                (0..rows)
                    .map(|row| Cell::Number(row as f64))
                    .collect::<Vec<_>>(),
                excluded,
            ));
        }
        if columns.len() > 1 {
            return Err(Error::Metadata {
                path: origin.to_string(),
                detail: "a parquet file carries a multi-level row index".to_string(),
            });
        }
        match &columns[0] {
            Value::String(name) => {
                if self.column(name).is_none() {
                    return Err(Error::Metadata {
                        path: origin.to_string(),
                        detail: format!("the pandas row index column `{name}` is missing"),
                    });
                }
                let ids = self.cells(origin, name)?;
                excluded.insert(name.clone());
                for id in &ids {
                    if cell_key(id).is_none() {
                        return Err(Error::Metadata {
                            path: origin.to_string(),
                            detail: format!(
                                "the pandas row index column `{name}` carries a missing value"
                            ),
                        });
                    }
                }
                Ok((ids, excluded))
            }
            Value::Object(range) if range.get("kind").and_then(Value::as_str) == Some("range") => {
                let integer = |key: &str| -> Result<i64, Error> {
                    let value = range
                        .get(key)
                        .and_then(Value::as_f64)
                        .filter(|value| value.is_finite() && value.fract() == 0.0)
                        .ok_or_else(|| Error::Metadata {
                            path: origin.to_string(),
                            detail: format!("the pandas range index `{key}` is not an integer"),
                        })?;
                    Ok(value as i64)
                };
                let start = integer("start")?;
                let step = integer("step")?;
                let stop = integer("stop")?;
                if step == 0 {
                    return Err(Error::Metadata {
                        path: origin.to_string(),
                        detail: "the pandas range index step is zero".to_string(),
                    });
                }
                let mut ids = Vec::with_capacity(rows);
                let mut value = start;
                while (step > 0 && value < stop) || (step < 0 && value > stop) {
                    ids.push(Cell::Number(value as f64));
                    match value.checked_add(step) {
                        Some(next) => value = next,
                        None => break,
                    }
                }
                if ids.len() != rows {
                    return Err(Error::Metadata {
                        path: origin.to_string(),
                        detail: format!(
                            "the pandas range index describes {} rows but the file holds {rows}",
                            ids.len()
                        ),
                    });
                }
                Ok((ids, excluded))
            }
            _ => Err(Error::Metadata {
                path: origin.to_string(),
                detail: "the pandas index_columns entry is not a column name or range".to_string(),
            }),
        }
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

fn list_value(array: &dyn Array, row: usize) -> Result<arrow_array::ArrayRef, String> {
    if array.is_null(row) {
        return Err("a geometry value is missing".to_string());
    }
    match array.data_type() {
        DataType::List(_) => {
            let list = array
                .as_any()
                .downcast_ref::<ListArray>()
                .ok_or_else(|| "the list array has another type".to_string())?;
            Ok(list.value(row))
        }
        DataType::LargeList(_) => {
            let list = array
                .as_any()
                .downcast_ref::<LargeListArray>()
                .ok_or_else(|| "the large list array has another type".to_string())?;
            Ok(list.value(row))
        }
        DataType::FixedSizeList(_, _) => {
            let list = array
                .as_any()
                .downcast_ref::<FixedSizeListArray>()
                .ok_or_else(|| "the fixed size list array has another type".to_string())?;
            Ok(list.value(row))
        }
        other => Err(format!("the geometry node is a `{other}`, not a list")),
    }
}

fn decode_point(array: &dyn Array, row: usize) -> Result<[f64; 2], String> {
    let structure = match array.data_type() {
        DataType::Struct(_) => array
            .as_any()
            .downcast_ref::<StructArray>()
            .ok_or_else(|| "the point array has another type".to_string())?,
        _ => {
            return Err("a native point geometry is not a coordinate struct".to_string());
        }
    };
    if structure.is_null(row) {
        return Err("a point coordinate is missing".to_string());
    }
    let field = |name: &str| -> Result<arrow_array::ArrayRef, String> {
        let index = structure
            .fields()
            .iter()
            .position(|field| field.name() == name)
            .ok_or_else(|| format!("a point coordinate struct carries no `{name}` field"))?;
        Ok(structure.column(index).clone())
    };
    let x = field("x")?;
    let y = field("y")?;
    let coordinate = |values: &dyn Array| -> Result<f64, String> {
        let numbers = values
            .as_any()
            .downcast_ref::<arrow_array::Float64Array>()
            .ok_or_else(|| "a point coordinate is not a double".to_string())?;
        numbers
            .is_valid(row)
            .then(|| numbers.value(row))
            .filter(|value| value.is_finite())
            .ok_or_else(|| "a point coordinate is missing or not finite".to_string())
    };
    Ok([coordinate(x.as_ref())?, coordinate(y.as_ref())?])
}

fn decode_ring(array: &dyn Array, row: usize) -> Result<Vec<[f64; 2]>, String> {
    let points = list_value(array, row)?;
    if points.is_empty() {
        return Err("a polygon ring holds no point".to_string());
    }
    let mut ring = Vec::with_capacity(points.len());
    for index in 0..points.len() {
        ring.push(decode_point(points.as_ref(), index)?);
    }
    if ring.len() < 3 {
        return Err("a polygon ring holds fewer than three points".to_string());
    }
    Ok(ring)
}

fn decode_polygon(array: &dyn Array, row: usize) -> Result<Vec<Vec<[f64; 2]>>, String> {
    let rings = list_value(array, row)?;
    if rings.is_empty() {
        return Err("a polygon holds no ring".to_string());
    }
    let mut held = Vec::with_capacity(rings.len());
    for index in 0..rings.len() {
        held.push(decode_ring(rings.as_ref(), index)?);
    }
    Ok(held)
}

fn decode_multipolygon(array: &dyn Array, row: usize) -> Result<Vec<Vec<Vec<[f64; 2]>>>, String> {
    let polygons = list_value(array, row)?;
    if polygons.is_empty() {
        return Err("a multipolygon holds no polygon".to_string());
    }
    let mut held = Vec::with_capacity(polygons.len());
    for index in 0..polygons.len() {
        held.push(decode_polygon(polygons.as_ref(), index)?);
    }
    Ok(held)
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
