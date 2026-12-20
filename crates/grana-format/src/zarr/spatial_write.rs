use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_archive::{Channel, Filler};
use grana_sync::Cancel;
use grana_volume::{Calibration, Level, Orientation, VoxelFormat};
use serde_json::{Map, Value, json};
use zarrs::array::codec::ZstdCodec;
use zarrs::array::{
    Array, ArrayBuilder, ArrayBytes, ArraySubset, DataType, Element, FillValue, data_type,
};
use zarrs::filesystem::FilesystemStore;

use crate::zarr::Error;
use crate::zarr::chunk::Chunk;
use crate::zarr::metadata::DRAFT_VERSION;
use crate::zarr::naming;
use crate::zarr::parallel;
use crate::zarr::plan::Located;
use crate::zarr::shape;

mod shapes;
mod table;

const CANCELLED: &str = "the write was cancelled";
const LABEL_LIMIT: usize = u32::MAX as usize;

#[derive(Clone, Debug)]
pub struct CircleRow {
    pub row_id: i64,
    pub center: [f64; 2],
    pub radius: f64,
}

#[derive(Clone, Debug)]
pub struct PolygonRow {
    pub row_id: i64,
    pub parts: Vec<Vec<Vec<[f64; 2]>>>,
}

#[derive(Clone, Debug)]
pub enum ShapeKind {
    Circles(Vec<CircleRow>),
    Polygons(Vec<PolygonRow>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpatialFormat {
    Storage04,
    Storage05Draft,
}

impl SpatialFormat {
    fn container_version(self) -> &'static str {
        match self {
            Self::Storage04 => "0.2",
            Self::Storage05Draft => "0.3-dev",
        }
    }

    fn raster_element_version(self) -> &'static str {
        match self {
            Self::Storage04 => "0.3",
            Self::Storage05Draft => "0.4",
        }
    }

    fn shapes_version(self) -> &'static str {
        match self {
            Self::Storage04 => "0.3",
            Self::Storage05Draft => "0.4",
        }
    }

    fn points_version(self) -> &'static str {
        match self {
            Self::Storage04 => "0.2",
            Self::Storage05Draft => "0.3",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ShapesSpec {
    pub name: String,
    pub kind: ShapeKind,
    pub calibration: Calibration,
}

#[derive(Clone, Debug)]
pub struct PointRow {
    pub row_id: i64,
    pub position: [f64; 3],
}

#[derive(Clone, Debug)]
pub struct PointsSpec {
    pub name: String,
    pub rows: Vec<PointRow>,
    pub calibration: Calibration,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TableColumn {
    Numeric {
        name: String,
        values: Vec<f64>,
    },
    Integer {
        name: String,
        values: Vec<i64>,
    },
    Categorical {
        name: String,
        categories: Vec<String>,
        codes: Vec<i32>,
    },
}

impl TableColumn {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Numeric { name, .. }
            | Self::Integer { name, .. }
            | Self::Categorical { name, .. } => name,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableMatrix {
    pub rows: usize,
    pub columns: usize,
    pub values: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TableEmbed {
    Matrix(TableMatrix),
    Frame(Vec<TableColumn>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum TableUns {
    Text(String),
    Number(f64),
    Boolean(bool),
    Texts(Vec<String>),
    Numbers(Vec<f64>),
}

#[derive(Clone, Debug)]
pub struct TableSpec {
    pub name: String,
    pub regions: Vec<String>,
    pub region_key: String,
    pub instance_key: String,
    pub rows: usize,
    pub columns: Vec<TableColumn>,
    pub variables: Vec<String>,
    pub layers: Vec<(String, TableMatrix)>,
    pub obsm: Vec<(String, TableEmbed)>,
    pub uns: Vec<(String, TableUns)>,
}

pub struct SpatialImageSpec<'a> {
    pub name: &'a str,
    pub channels: &'a [Channel<'a>],
    pub levels: &'a [Level],
    pub placement: [f32; 3],
    pub sample: VoxelFormat,
    pub calibration: Calibration,
    pub orientations: [Option<Orientation>; 3],
    pub fill: &'a Filler<'a>,
    pub cancel: &'a Cancel,
    pub progress: &'a mut dyn FnMut(usize, usize),
}

pub type LabelFill<'a> =
    dyn Fn(usize, u32, [u32; 3], [u32; 3], &mut [u32]) -> Result<(), String> + Send + Sync + 'a;

pub struct SpatialLabelSpec<'a> {
    pub name: &'a str,
    pub labels: usize,
    pub color: [f32; 3],
    pub opacity: f32,
    pub properties: &'a [(u32, String)],
    pub levels: &'a [Level],
    pub placement: [f32; 3],
    pub orientations: [Option<Orientation>; 3],
    pub calibration: Calibration,
    pub fill: &'a LabelFill<'a>,
    pub cancel: &'a Cancel,
    pub progress: &'a mut dyn FnMut(usize, usize),
}

pub struct SpatialStore {
    root: PathBuf,
    staging: PathBuf,
    atomic: Option<grana_file::Atomic>,
    cleanup: Option<PathBuf>,
    archive: bool,
    format: SpatialFormat,
    labels: Vec<String>,
    names: HashSet<String>,
    children: BTreeMap<String, BTreeSet<String>>,
}

impl Drop for SpatialStore {
    fn drop(&mut self) {
        if let Some(path) = self.cleanup.take() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

impl SpatialStore {
    pub fn create(path: &Path) -> Result<Self, Error> {
        Self::create_with_format(path, SpatialFormat::Storage04)
    }

    pub fn create_with_format(path: &Path, format: SpatialFormat) -> Result<Self, Error> {
        if crate::zarr::ozx::is_archive(path) {
            if path.is_dir() {
                return Err(fault(path, "the destination is a folder".to_string()));
            }
            let staging =
                crate::zarr::ozx::staging_path(path).map_err(|detail| fault(path, detail))?;
            write_group(&staging, Path::new("images"), json!({}))
                .map_err(|detail| fault(path, detail))?;
            let mut children = BTreeMap::new();
            children.insert(String::new(), BTreeSet::from(["images".to_string()]));
            return Ok(Self {
                root: path.to_path_buf(),
                staging: staging.clone(),
                atomic: None,
                cleanup: Some(staging),
                archive: true,
                format,
                labels: Vec::new(),
                names: HashSet::new(),
                children,
            });
        }
        if path.is_file() {
            return Err(fault(path, "the destination is a file".to_string()));
        }
        let atomic =
            grana_file::Atomic::directory(path).map_err(|error| fault(path, error.to_string()))?;
        let staging = atomic.staging().to_path_buf();
        write_group(&staging, Path::new("images"), json!({}))
            .map_err(|detail| fault(path, detail))?;
        let mut children = BTreeMap::new();
        children.insert(String::new(), BTreeSet::from(["images".to_string()]));
        Ok(Self {
            root: path.to_path_buf(),
            staging,
            atomic: Some(atomic),
            cleanup: None,
            archive: false,
            format,
            labels: Vec::new(),
            names: HashSet::new(),
            children,
        })
    }

    fn link(&mut self, parent: &str, child: &str) {
        self.children
            .entry(parent.to_string())
            .or_default()
            .insert(child.to_string());
    }

    fn staging(&self) -> &Path {
        &self.staging
    }

    fn claim(&mut self, name: &str) -> Result<(), Error> {
        if !naming::valid(name) {
            return Err(fault(
                &self.root,
                format!("the SpatialData element name `{name}` is not valid"),
            ));
        }
        if !self.names.insert(naming::fold(name)) {
            return Err(fault(
                &self.root,
                format!("the SpatialData name `{name}` is used twice"),
            ));
        }
        Ok(())
    }

    pub fn image(&mut self, spec: &mut SpatialImageSpec<'_>) -> Result<(), Error> {
        self.claim(spec.name)?;
        image(self.staging(), spec, self.format).map_err(|detail| fault(&self.root, detail))?;
        self.link("images", spec.name);
        Ok(())
    }

    pub fn label(&mut self, spec: &mut SpatialLabelSpec<'_>) -> Result<(), Error> {
        self.claim(spec.name)?;
        label(self.staging(), spec, self.format).map_err(|detail| fault(&self.root, detail))?;
        self.labels.push(spec.name.to_string());
        self.link("", "labels");
        self.link("labels", spec.name);
        Ok(())
    }

    pub fn shapes(&mut self, spec: &ShapesSpec) -> Result<(), Error> {
        self.claim(&spec.name)?;
        self.link("", "shapes");
        self.link("shapes", &spec.name);
        write_group(self.staging(), Path::new("shapes"), json!({}))
            .map_err(|detail| fault(&self.root, detail))?;
        let attributes = match self.format {
            SpatialFormat::Storage04 => {
                let (axes, transform) = element_transform(&["x", "y"]);
                json!({
                    "encoding-type": "ngff:shapes",
                    "axes": axes,
                    "coordinateTransformations": [transform],
                    "spatialdata_attrs": { "version": self.format.shapes_version() },
                })
            }
            SpatialFormat::Storage05Draft => named_element_attributes(
                "ngff:shapes",
                &["x", "y"],
                unit_of(spec.calibration),
                self.format.shapes_version(),
            ),
        };
        write_group(
            self.staging(),
            &Path::new("shapes").join(&spec.name),
            attributes,
        )
        .map_err(|detail| fault(&self.root, detail))?;
        shapes::shapes(self.staging(), spec).map_err(|detail| fault(&self.root, detail))
    }

    pub fn points(&mut self, spec: &PointsSpec) -> Result<(), Error> {
        self.claim(&spec.name)?;
        self.link("", "points");
        self.link("points", &spec.name);
        let element = format!("points/{}", spec.name);
        self.link(&element, "points.parquet");
        self.link(&format!("{element}/points.parquet"), "part.0.parquet");
        write_group(self.staging(), Path::new("points"), json!({}))
            .map_err(|detail| fault(&self.root, detail))?;
        let attributes = match self.format {
            SpatialFormat::Storage04 => {
                let (axes, transform) = element_transform(&["x", "y", "z"]);
                json!({
                    "encoding-type": "ngff:points",
                    "axes": axes,
                    "coordinateTransformations": [transform],
                    "spatialdata_attrs": { "version": self.format.points_version() },
                })
            }
            SpatialFormat::Storage05Draft => named_element_attributes(
                "ngff:points",
                &["x", "y", "z"],
                unit_of(spec.calibration),
                self.format.points_version(),
            ),
        };
        write_group(
            self.staging(),
            &Path::new("points").join(&spec.name),
            attributes,
        )
        .map_err(|detail| fault(&self.root, detail))?;
        shapes::points(self.staging(), spec).map_err(|detail| fault(&self.root, detail))
    }

    pub fn table(&mut self, spec: &TableSpec) -> Result<(), Error> {
        self.claim(&spec.name)?;
        self.link("", "tables");
        self.link("tables", &spec.name);
        let element = format!("tables/{}", spec.name);
        self.link(&element, "obs");
        self.link(&element, "var");
        self.link(&element, "uns");
        let obs = format!("{element}/obs");
        self.link(&obs, "_index");
        for column in &spec.columns {
            let name = column.name();
            self.link(&obs, name);
            if matches!(column, TableColumn::Categorical { .. }) {
                let path = format!("{obs}/{name}");
                self.link(&path, "categories");
                self.link(&path, "codes");
            }
        }
        self.link(&format!("{element}/var"), "_index");
        if !spec.layers.is_empty() {
            self.link(&element, "layers");
            let layers = format!("{element}/layers");
            for (name, _) in &spec.layers {
                self.link(&layers, name);
            }
        }
        if !spec.obsm.is_empty() {
            self.link(&element, "obsm");
            let obsm = format!("{element}/obsm");
            for (name, embed) in &spec.obsm {
                self.link(&obsm, name);
                if let TableEmbed::Frame(columns) = embed {
                    let group = format!("{obsm}/{name}");
                    self.link(&group, "_index");
                    for column in columns {
                        let column_name = column.name();
                        self.link(&group, column_name);
                        if matches!(column, TableColumn::Categorical { .. }) {
                            let path = format!("{group}/{column_name}");
                            self.link(&path, "categories");
                            self.link(&path, "codes");
                        }
                    }
                }
            }
        }
        let uns = format!("{element}/uns");
        self.link(&uns, "spatialdata_attrs");
        for (name, _) in &spec.uns {
            self.link(&uns, name);
        }
        let attributes = format!("{uns}/spatialdata_attrs");
        self.link(&attributes, "region");
        self.link(&attributes, "region_key");
        self.link(&attributes, "instance_key");
        write_group(self.staging(), Path::new("tables"), json!({}))
            .map_err(|detail| fault(&self.root, detail))?;
        table::write(self.staging(), spec, self.format).map_err(|detail| fault(&self.root, detail))
    }

    pub fn commit(mut self) -> Result<u64, Error> {
        let Self {
            root,
            staging,
            atomic,
            cleanup,
            archive,
            format,
            labels,
            children,
            ..
        } = &mut self;
        if !labels.is_empty() {
            let ome = match *format {
                SpatialFormat::Storage04 => json!({
                    "labels": labels,
                }),
                SpatialFormat::Storage05Draft => json!({
                    "version": "0.6",
                    "labels": labels,
                }),
            };
            write_group(staging, Path::new("labels"), json!({ "ome": ome }))
                .map_err(|detail| fault(root, detail))?;
        }
        let manifest = children
            .iter()
            .map(|(parent, names)| {
                (
                    parent.clone(),
                    Value::Array(
                        names
                            .iter()
                            .map(|name| Value::String(name.clone()))
                            .collect(),
                    ),
                )
            })
            .collect::<Map<String, Value>>();
        write_group(
            staging,
            Path::new(""),
            json!({
                "spatialdata_attrs": {
                    "version": format.container_version(),
                    "spatialdata_software_version": format!("grana {}", env!("CARGO_PKG_VERSION")),
                },
                "grana": { "children": manifest },
            }),
        )
        .map_err(|detail| fault(root, detail))?;
        crate::zarr::consolidate::refresh(staging).map_err(|detail| fault(root, detail))?;
        if *archive {
            let bytes =
                crate::zarr::ozx::pack(staging, root).map_err(|detail| fault(root, detail))?;
            if let Some(path) = cleanup.take() {
                let _ = std::fs::remove_dir_all(path);
            }
            return Ok(bytes);
        }
        let bytes = grana_file::bytes(staging)
            .map_err(|error| fault(root, format!("failed to measure the store: {error}")))?;
        let atomic = atomic.take().expect("the directory store is open");
        atomic.commit().map_err(|error| {
            fault(
                root,
                format!("failed to move the store into place: {error}"),
            )
        })?;
        Ok(bytes)
    }
}

fn fault(path: &Path, detail: String) -> Error {
    Error::Write {
        path: path.display().to_string(),
        detail,
    }
}

pub(super) fn write_group(root: &Path, group: &Path, attributes: Value) -> Result<(), String> {
    let directory = if group.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(group)
    };
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let text = json!({
        "zarr_format": 3,
        "node_type": "group",
        "attributes": attributes,
    });
    let bytes = serde_json::to_vec(&text).map_err(|error| error.to_string())?;
    std::fs::write(directory.join("zarr.json"), bytes).map_err(|error| error.to_string())
}

fn encoding_attributes(kind: &str, version: &str) -> Map<String, Value> {
    let mut attributes = Map::new();
    attributes.insert("encoding-type".to_string(), Value::String(kind.to_string()));
    attributes.insert(
        "encoding-version".to_string(),
        Value::String(version.to_string()),
    );
    attributes
}

pub(super) fn write_string_array(
    root: &Path,
    path: &Path,
    values: &[String],
) -> Result<(), String> {
    let store = store(root)?;
    let len = values.len() as u64;
    let array = ArrayBuilder::new(vec![len], vec![len.max(1)], data_type::string(), "")
        .attributes(encoding_attributes("string-array", "0.2.0"))
        .dimension_names(Some(vec!["values".to_string()]))
        .build(store, &group_path(path))
        .map_err(|error| error.to_string())?;
    array.store_metadata().map_err(|error| error.to_string())?;
    if !values.is_empty() {
        array
            .store_array_subset(&ArraySubset::new_with_shape(vec![len]), values)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub(super) fn write_scalar_string(root: &Path, path: &Path, value: &str) -> Result<(), String> {
    let store = store(root)?;
    let array = ArrayBuilder::new(
        Vec::<u64>::new(),
        Vec::<u64>::new(),
        data_type::string(),
        "",
    )
    .attributes(encoding_attributes("string", "0.2.0"))
    .build(store, &group_path(path))
    .map_err(|error| error.to_string())?;
    array.store_metadata().map_err(|error| error.to_string())?;
    let values = [value.to_string()];
    array
        .store_array_subset(&ArraySubset::new_with_shape(vec![]), values.as_slice())
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn write_f64_array(root: &Path, path: &Path, values: &[f64]) -> Result<(), String> {
    let store = store(root)?;
    let len = values.len() as u64;
    let array = ArrayBuilder::new(
        vec![len],
        vec![len.clamp(1, 4096)],
        data_type::float64(),
        FillValue::from(0.0f64),
    )
    .attributes(encoding_attributes("array", "0.2.0"))
    .dimension_names(Some(vec!["values".to_string()]))
    .build(store, &group_path(path))
    .map_err(|error| error.to_string())?;
    array.store_metadata().map_err(|error| error.to_string())?;
    if !values.is_empty() {
        array
            .store_array_subset(&ArraySubset::new_with_shape(vec![len]), values)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub(super) fn write_f64_matrix(
    root: &Path,
    path: &Path,
    matrix: &TableMatrix,
) -> Result<(), String> {
    let store = store(root)?;
    let rows = matrix.rows as u64;
    let columns = matrix.columns as u64;
    let array = ArrayBuilder::new(
        vec![rows, columns],
        vec![rows.clamp(1, 1024), columns.clamp(1, 1024)],
        data_type::float64(),
        FillValue::from(0.0f64),
    )
    .attributes(encoding_attributes("array", "0.2.0"))
    .dimension_names(Some(vec!["rows".to_string(), "columns".to_string()]))
    .build(store, &group_path(path))
    .map_err(|error| error.to_string())?;
    array.store_metadata().map_err(|error| error.to_string())?;
    if rows > 0 && columns > 0 {
        array
            .store_array_subset(
                &ArraySubset::new_with_shape(vec![rows, columns]),
                matrix.values.as_slice(),
            )
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub(super) fn write_scalar_f64(root: &Path, path: &Path, value: f64) -> Result<(), String> {
    let store = store(root)?;
    let array = ArrayBuilder::new(
        Vec::<u64>::new(),
        Vec::<u64>::new(),
        data_type::float64(),
        FillValue::from(0.0f64),
    )
    .attributes(encoding_attributes("numeric-scalar", "0.2.0"))
    .build(store, &group_path(path))
    .map_err(|error| error.to_string())?;
    array.store_metadata().map_err(|error| error.to_string())?;
    let values = [value];
    array
        .store_array_subset(&ArraySubset::new_with_shape(vec![]), values.as_slice())
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn write_scalar_bool(root: &Path, path: &Path, value: bool) -> Result<(), String> {
    let store = store(root)?;
    let array = ArrayBuilder::new(
        Vec::<u64>::new(),
        Vec::<u64>::new(),
        data_type::bool(),
        FillValue::from(false),
    )
    .attributes(encoding_attributes("numeric-scalar", "0.2.0"))
    .build(store, &group_path(path))
    .map_err(|error| error.to_string())?;
    array.store_metadata().map_err(|error| error.to_string())?;
    let values = [value];
    array
        .store_array_subset(&ArraySubset::new_with_shape(vec![]), values.as_slice())
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn write_i32_array(root: &Path, path: &Path, values: &[i32]) -> Result<(), String> {
    let store = store(root)?;
    let len = values.len() as u64;
    let array = ArrayBuilder::new(
        vec![len],
        vec![len.clamp(1, 4096)],
        data_type::int32(),
        FillValue::from(0i32),
    )
    .attributes(encoding_attributes("array", "0.2.0"))
    .dimension_names(Some(vec!["values".to_string()]))
    .build(store, &group_path(path))
    .map_err(|error| error.to_string())?;
    array.store_metadata().map_err(|error| error.to_string())?;
    if !values.is_empty() {
        array
            .store_array_subset(&ArraySubset::new_with_shape(vec![len]), values)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub(super) fn write_i64_array(root: &Path, path: &Path, values: &[i64]) -> Result<(), String> {
    let store = store(root)?;
    let len = values.len() as u64;
    let array = ArrayBuilder::new(
        vec![len],
        vec![len.clamp(1, 4096)],
        data_type::int64(),
        FillValue::from(0i64),
    )
    .attributes(encoding_attributes("array", "0.2.0"))
    .dimension_names(Some(vec!["values".to_string()]))
    .build(store, &group_path(path))
    .map_err(|error| error.to_string())?;
    array.store_metadata().map_err(|error| error.to_string())?;
    if !values.is_empty() {
        array
            .store_array_subset(&ArraySubset::new_with_shape(vec![len]), values)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn store(root: &Path) -> Result<Arc<FilesystemStore>, String> {
    FilesystemStore::new(root)
        .map(Arc::new)
        .map_err(|error| format!("failed to open the store: {error}"))
}

fn group_path(path: &Path) -> String {
    let mut text = String::new();
    for component in path.components() {
        let part = component.as_os_str().to_string_lossy();
        text.push('/');
        text.push_str(&part);
    }
    text
}

fn unit_of(calibration: Calibration) -> &'static str {
    if calibration.measured() {
        "micrometer"
    } else {
        "unit"
    }
}

fn element_transform(axes: &[&str]) -> (Vec<Value>, Value) {
    let specs = axes.iter().map(|axis| json!(axis)).collect::<Vec<_>>();
    let input_axes = axes
        .iter()
        .map(|axis| match *axis {
            "c" => json!({ "name": "c", "type": "channel" }),
            other => json!({ "name": other, "type": "space", "unit": "unit" }),
        })
        .collect::<Vec<_>>();
    let output_axes = ["x", "y", "z"]
        .into_iter()
        .filter(|axis| axes.contains(axis))
        .map(|axis| json!({ "name": axis, "type": "space", "unit": "unit" }))
        .collect::<Vec<_>>();
    let mut rows = vec![vec![0.0; axes.len() + 1]; output_axes.len()];
    for (row, axis) in output_axes.iter().enumerate() {
        let name = axis["name"].as_str().expect("an output axis is named");
        let input = axes
            .iter()
            .position(|held| *held == name)
            .expect("an output axis names an input axis");
        rows[row][input] = 1.0;
    }
    (
        specs,
        json!({
            "type": "affine",
            "input": { "name": "physical", "axes": input_axes },
            "output": { "name": "global", "axes": output_axes },
            "affine": rows,
        }),
    )
}

fn named_element_attributes(kind: &str, axes: &[&str], unit: &str, version: &str) -> Value {
    let input_axes = axes
        .iter()
        .map(|axis| spatial_axis(axis, Some(unit), None))
        .collect::<Vec<_>>();
    let output_axes = ["x", "y", "z"]
        .into_iter()
        .filter(|axis| axes.contains(axis))
        .map(|axis| spatial_axis(axis, Some(unit), None))
        .collect::<Vec<_>>();
    let mut rows = vec![vec![0.0; axes.len() + 1]; output_axes.len()];
    for (row, axis) in output_axes.iter().enumerate() {
        let name = axis["name"].as_str().expect("an output axis is named");
        let input = axes
            .iter()
            .position(|held| *held == name)
            .expect("an output axis names an input axis");
        rows[row][input] = 1.0;
    }
    json!({
        "encoding-type": kind,
        "axes": axes.iter().map(|axis| json!(axis)).collect::<Vec<_>>(),
        "coordinateSystems": [
            { "name": "physical", "axes": input_axes },
            { "name": "global", "axes": output_axes },
        ],
        "coordinateTransformations": [{
            "type": "affine",
            "input": { "name": "physical" },
            "output": { "name": "global" },
            "affine": rows,
        }],
        "spatialdata_attrs": { "version": version },
    })
}

struct RasterTransform {
    axes: Vec<Value>,
    input_axes: Vec<Value>,
    output_axes: Vec<Value>,
    rows: Vec<Vec<f64>>,
    scales: Vec<Vec<f64>>,
}

fn spatial_axis(name: &str, unit: Option<&str>, orientation: Option<Orientation>) -> Value {
    let mut axis = Map::new();
    axis.insert("name".to_string(), Value::String(name.to_string()));
    axis.insert("type".to_string(), Value::String("space".to_string()));
    if let Some(unit) = unit {
        axis.insert("unit".to_string(), Value::String(unit.to_string()));
    }
    if let Some(orientation) = orientation {
        axis.insert(
            "orientation".to_string(),
            json!({ "type": "anatomical", "value": orientation.name() }),
        );
    }
    Value::Object(axis)
}

fn component_orientation(
    orientations: [Option<Orientation>; 3],
    name: &str,
) -> Option<Orientation> {
    match name {
        "x" => orientations[0],
        "y" => orientations[1],
        "z" => orientations[2],
        _ => None,
    }
}

fn raster_transform(
    levels: &[Level],
    placement: [f32; 3],
    image: bool,
    orientations: [Option<Orientation>; 3],
    unit: &str,
) -> Result<RasterTransform, String> {
    if levels.is_empty() {
        return Err("a SpatialData raster holds at least one level".to_string());
    }
    let first = levels[0].basis();
    let columns = [0, 1, 2].map(|axis| first.column(axis).map(f64::from));
    let axes = if image {
        ["c", "z", "y", "x"].as_slice()
    } else {
        ["z", "y", "x"].as_slice()
    };
    let matrix = crate::zarr::schema::placement(levels[0], 3);
    let output_orientations = crate::zarr::schema::oriented(orientations, matrix, 3);
    let axis_json = axes
        .iter()
        .map(|axis| match *axis {
            "c" => json!({ "name": "c", "type": "channel" }),
            other => spatial_axis(other, None, component_orientation(orientations, other)),
        })
        .collect::<Vec<_>>();
    let input_axes = axes
        .iter()
        .map(|axis| match *axis {
            "c" => json!({ "name": "c", "type": "channel" }),
            other => spatial_axis(
                other,
                Some(unit),
                component_orientation(orientations, other),
            ),
        })
        .collect::<Vec<_>>();
    let output_axes = ["x", "y", "z"]
        .into_iter()
        .enumerate()
        .map(|(component, axis)| spatial_axis(axis, Some(unit), output_orientations[component]))
        .collect::<Vec<_>>();
    let centre = levels[0].voxel_center([0.0, 0.0, 0.0]);
    let origin =
        [0, 1, 2].map(|component| f64::from(placement[component]) + f64::from(centre[component]));
    let mut rows = vec![vec![0.0; axes.len() + 1]; 3];
    for component in 0..3 {
        let bz = columns[2][component];
        let by = columns[1][component];
        let bx = columns[0][component];
        rows[component] = if image {
            vec![0.0, bz, by, bx, origin[component]]
        } else {
            vec![bz, by, bx, origin[component]]
        };
    }
    let base = shape::extent(levels[0]);
    let mut scales = Vec::with_capacity(levels.len());
    for level in levels {
        let extent = shape::extent(*level);
        let ratio = [0, 1, 2].map(|axis| f64::from(base[axis]) / f64::from(extent[axis]));
        let scale = if image {
            vec![1.0, ratio[2], ratio[1], ratio[0]]
        } else {
            vec![ratio[2], ratio[1], ratio[0]]
        };
        scales.push(scale);
    }
    Ok(RasterTransform {
        axes: axis_json,
        input_axes,
        output_axes,
        rows,
        scales,
    })
}

fn multiscale(name: &str, transform: RasterTransform) -> Value {
    let datasets = transform
        .scales
        .iter()
        .enumerate()
        .map(|(index, scale)| {
            json!({
                "path": index.to_string(),
                "coordinateTransformations": [{ "type": "scale", "scale": scale }],
            })
        })
        .collect::<Vec<_>>();
    json!([{
        "name": name,
        "axes": transform.axes,
        "datasets": datasets,
        "coordinateTransformations": [{
            "type": "affine",
            "input": { "name": "physical", "axes": transform.input_axes },
            "output": { "name": "global", "axes": transform.output_axes },
            "affine": transform.rows,
        }],
    }])
}

fn multiscale_named(name: &str, transform: RasterTransform) -> Value {
    let image = transform.axes.len() == 4;
    let rows = if image {
        transform
            .rows
            .iter()
            .map(|row| vec![row[1], row[2], row[3], row[4]])
            .collect::<Vec<_>>()
    } else {
        transform.rows.clone()
    };
    let mut transformations = Vec::new();
    if image {
        transformations.push(json!({
            "type": "projectAxis",
            "droppedInputs": [0],
            "createdOutputs": [],
        }));
    }
    transformations.push(json!({ "type": "affine", "affine": rows }));
    let datasets = transform
        .scales
        .iter()
        .enumerate()
        .map(|(index, scale)| {
            crate::zarr::schema::dataset(
                crate::zarr::schema::Schema::Named,
                &index.to_string(),
                scale,
                &vec![0.0; scale.len()],
            )
        })
        .collect::<Vec<_>>();
    json!([{
        "name": name,
        "coordinateSystems": [
            { "name": "physical", "axes": transform.input_axes },
            { "name": "global", "axes": transform.output_axes },
        ],
        "datasets": datasets,
        "coordinateTransformations": [{
            "type": "sequence",
            "input": { "name": "physical" },
            "output": { "name": "global" },
            "transformations": transformations,
        }],
    }])
}

fn image(
    root: &Path,
    spec: &mut SpatialImageSpec<'_>,
    format: SpatialFormat,
) -> Result<(), String> {
    assert!(
        !spec.name.trim().is_empty(),
        "a SpatialData image carries a name"
    );
    assert!(
        !spec.channels.is_empty(),
        "a SpatialData image carries at least one channel"
    );
    assert!(
        !spec.levels.is_empty(),
        "a SpatialData image carries at least one level"
    );
    assert!(
        spec.placement.iter().all(|value| value.is_finite()),
        "a SpatialData image is placed at a finite origin"
    );
    assert!(
        spec.channels.iter().all(|channel| {
            !channel.name.trim().is_empty()
                && channel.window.span() > 0.0
                && channel.background.is_finite()
                && channel.background >= channel.data.min()
                && channel.background <= channel.data.max()
                && (channel.color_table.is_none() || spec.sample == VoxelFormat::U8)
        }),
        "a SpatialData channel is displayable"
    );
    let first_fill = spec.channels[0].no_data;
    assert!(
        spec.channels.iter().all(|channel| {
            channel.no_data.format() == spec.sample && channel.no_data.same(first_fill)
        }),
        "every SpatialData channel shares the sample format and fill value"
    );
    let unit = unit_of(spec.calibration);
    let transform = raster_transform(spec.levels, spec.placement, true, spec.orientations, unit)?;
    let (version, multiscales) = match format {
        SpatialFormat::Storage04 => (DRAFT_VERSION, multiscale(spec.name, transform)),
        SpatialFormat::Storage05Draft => ("0.6", multiscale_named(spec.name, transform)),
    };
    let mut attributes = Map::new();
    attributes.insert(
        "ome".to_string(),
        json!({
            "version": version,
            "multiscales": multiscales,
            "omero": super::write::omero(spec.channels),
        }),
    );
    attributes.insert(
        "spatialdata_attrs".to_string(),
        json!({ "version": format.raster_element_version() }),
    );
    attributes.insert(
        grana_archive::ANNOTATION.to_string(),
        Value::Object(super::write::annotations(spec.channels, spec.calibration)),
    );
    let group = Path::new("images").join(spec.name);
    write_group(root, &group, Value::Object(attributes))?;
    let store = store(root)?;
    let channels = spec.channels.len();
    let sample = spec.sample;
    let no_data = first_fill;
    let fill_value = super::write::fill_value(no_data);
    let data_type = super::write::sample_type(sample);
    let mut plans = Vec::with_capacity(spec.levels.len());
    let mut element_total = 0usize;
    for level in spec.levels {
        let extent = shape::extent(*level);
        let block_shape = shape::shard(extent);
        let counts = [
            extent[0].div_ceil(block_shape[0]) as usize,
            extent[1].div_ceil(block_shape[1]) as usize,
            extent[2].div_ceil(block_shape[2]) as usize,
        ];
        let chunks = channels * counts[0] * counts[1] * counts[2];
        element_total += chunks;
        plans.push((extent, block_shape, counts, chunks));
    }
    let mut base = 0usize;
    for (level_index, (extent, block_shape, counts, level_total)) in plans.iter().enumerate() {
        if spec.cancel.cancelled() {
            return Err(CANCELLED.to_string());
        }
        let block = Chunk::new(*block_shape);
        let inner = shape::inner(*extent);
        let array_shape = vec![
            channels as u64,
            u64::from(extent[2]),
            u64::from(extent[1]),
            u64::from(extent[0]),
        ];
        let chunk_shape = vec![
            1u64,
            u64::from(block_shape[2]),
            u64::from(block_shape[1]),
            u64::from(block_shape[0]),
        ];
        let subchunk_shape = vec![
            1u64,
            u64::from(inner[2]),
            u64::from(inner[1]),
            u64::from(inner[0]),
        ];
        let array = ArrayBuilder::new(
            array_shape,
            chunk_shape,
            data_type.clone(),
            fill_value.clone(),
        )
        .subchunk_shape(subchunk_shape)
        .bytes_to_bytes_codecs(vec![Arc::new(ZstdCodec::new(3, false))])
        .dimension_names(Some(
            ["c", "z", "y", "x"]
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>(),
        ))
        .build(
            store.clone(),
            &group_path(&group.join(level_index.to_string())),
        )
        .map_err(|error| error.to_string())?;
        array.store_metadata().map_err(|error| error.to_string())?;
        let fill = spec.fill;
        let cancel = spec.cancel;
        let progress: &mut dyn FnMut(usize, usize) = &mut *spec.progress;
        let level_base = base;
        let total = element_total;
        let mut report = |done: usize, _total: usize| progress(level_base + done, total);
        parallel::write_each(*level_total, &mut report, |index| {
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            let spatial_chunks = counts[0] * counts[1] * counts[2];
            let channel = index / spatial_chunks;
            let held = index % spatial_chunks;
            let cx = held % counts[0];
            let cy = (held % (counts[0] * counts[1])) / counts[0];
            let cz = held / (counts[0] * counts[1]);
            let origin = [
                (cx * block_shape[0] as usize) as u32,
                (cy * block_shape[1] as usize) as u32,
                (cz * block_shape[2] as usize) as u32,
            ];
            let length = [
                block_shape[0].min(extent[0] - origin[0]),
                block_shape[1].min(extent[1] - origin[1]),
                block_shape[2].min(extent[2] - origin[2]),
            ];
            let located = Located {
                frame: 0,
                channel: channel as u32,
                coords: [cx as u32, cy as u32, cz as u32],
                origin,
                length,
            };
            let data = super::write::staged(block, &located, level_index, sample, fill, no_data)?;
            array
                .store_chunk(
                    &[channel as u64, cz as u64, cy as u64, cx as u64],
                    ArrayBytes::new_flen(data.to_le_bytes()),
                )
                .map_err(|error| format!("failed to write a chunk: {error}"))?;
            Ok((block.voxels() * sample.bytes()) as u64)
        })?;
        base += *level_total;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LabelKind {
    U8,
    U16,
    U32,
}

impl LabelKind {
    fn of(labels: usize) -> Self {
        if labels <= usize::from(u8::MAX) {
            Self::U8
        } else if labels <= usize::from(u16::MAX) {
            Self::U16
        } else {
            Self::U32
        }
    }

    fn data_type(self) -> DataType {
        match self {
            Self::U8 => data_type::uint8(),
            Self::U16 => data_type::uint16(),
            Self::U32 => data_type::uint32(),
        }
    }

    fn fill(self) -> FillValue {
        match self {
            Self::U8 => FillValue::from(0u8),
            Self::U16 => FillValue::from(0u16),
            Self::U32 => FillValue::from(0u32),
        }
    }
}

trait Sample: Element + Copy + Default {
    fn of(value: u32) -> Result<Self, String>;
}

impl Sample for u8 {
    fn of(value: u32) -> Result<Self, String> {
        u8::try_from(value)
            .map_err(|_| format!("a uint8 label image cannot hold the label {value}"))
    }
}

impl Sample for u16 {
    fn of(value: u32) -> Result<Self, String> {
        u16::try_from(value)
            .map_err(|_| format!("a uint16 label image cannot hold the label {value}"))
    }
}

impl Sample for u32 {
    fn of(value: u32) -> Result<Self, String> {
        Ok(value)
    }
}

fn label(
    root: &Path,
    spec: &mut SpatialLabelSpec<'_>,
    format: SpatialFormat,
) -> Result<(), String> {
    assert!(
        !spec.name.trim().is_empty() && !spec.name.contains('/') && !spec.name.contains('\\'),
        "a SpatialData label image name is a path segment"
    );
    if spec.labels == 0 {
        return Err("a SpatialData label image holds at least one label".to_string());
    }
    if spec.labels > LABEL_LIMIT {
        return Err(format!(
            "a SpatialData label image addresses at most {LABEL_LIMIT} labels"
        ));
    }
    assert!(
        spec.color.iter().all(|value| (0.0..=1.0).contains(value)),
        "a SpatialData label color is a unit rgb triple"
    );
    assert!(
        (0.0..=1.0).contains(&spec.opacity),
        "a SpatialData label opacity is a unit fraction"
    );
    assert!(
        !spec.levels.is_empty(),
        "a SpatialData label image holds at least one level"
    );
    let transform = raster_transform(
        spec.levels,
        spec.placement,
        false,
        spec.orientations,
        unit_of(spec.calibration),
    )?;
    let (version, multiscales, label_version) = match format {
        SpatialFormat::Storage04 => (DRAFT_VERSION, multiscale(spec.name, transform), "0.5"),
        SpatialFormat::Storage05Draft => ("0.6", multiscale_named(spec.name, transform), "0.6"),
    };
    let colors = (1..=spec.labels)
        .map(|label| {
            json!({
                "label-value": label,
                "rgba": [
                    (spec.color[0] * 255.0).round() as u8,
                    (spec.color[1] * 255.0).round() as u8,
                    (spec.color[2] * 255.0).round() as u8,
                    (spec.opacity * 255.0).round() as u8,
                ],
            })
        })
        .collect::<Vec<_>>();
    let properties = spec
        .properties
        .iter()
        .map(|(label, name)| json!({ "label-value": label, "name": name }))
        .collect::<Vec<_>>();
    let group = Path::new("labels").join(spec.name);
    write_group(
        root,
        &group,
        json!({
            "ome": {
                "version": version,
                "multiscales": multiscales,
                "image-label": {
                    "version": label_version,
                    "colors": colors,
                    "properties": properties,
                },
            },
            "spatialdata_attrs": { "version": format.raster_element_version() },
        }),
    )?;
    let store = store(root)?;
    let kind = LabelKind::of(spec.labels);
    let mut plans = Vec::with_capacity(spec.levels.len());
    let mut element_total = 0usize;
    for level in spec.levels {
        let extent = shape::extent(*level);
        let block_shape = shape::shard(extent);
        let counts = [
            extent[0].div_ceil(block_shape[0]) as usize,
            extent[1].div_ceil(block_shape[1]) as usize,
            extent[2].div_ceil(block_shape[2]) as usize,
        ];
        let chunks = counts[0] * counts[1] * counts[2];
        element_total += chunks;
        plans.push((extent, block_shape, counts, chunks));
    }
    let mut base = 0usize;
    for (level_index, (extent, block_shape, counts, level_total)) in plans.iter().enumerate() {
        if spec.cancel.cancelled() {
            return Err(CANCELLED.to_string());
        }
        let block = Chunk::new(*block_shape);
        let inner = shape::inner(*extent);
        let array_shape = vec![
            u64::from(extent[2]),
            u64::from(extent[1]),
            u64::from(extent[0]),
        ];
        let chunk_shape = vec![
            u64::from(block_shape[2]),
            u64::from(block_shape[1]),
            u64::from(block_shape[0]),
        ];
        let subchunk_shape = vec![
            u64::from(inner[2]),
            u64::from(inner[1]),
            u64::from(inner[0]),
        ];
        let array = ArrayBuilder::new(array_shape, chunk_shape, kind.data_type(), kind.fill())
            .subchunk_shape(subchunk_shape)
            .bytes_to_bytes_codecs(vec![Arc::new(ZstdCodec::new(3, false))])
            .dimension_names(Some(
                ["z", "y", "x"]
                    .iter()
                    .map(|name| (*name).to_string())
                    .collect::<Vec<_>>(),
            ))
            .build(
                store.clone(),
                &group_path(&group.join(level_index.to_string())),
            )
            .map_err(|error| error.to_string())?;
        array.store_metadata().map_err(|error| error.to_string())?;
        let fill = spec.fill;
        let cancel = spec.cancel;
        let progress: &mut dyn FnMut(usize, usize) = &mut *spec.progress;
        let level_base = base;
        let total = element_total;
        let mut report = |done: usize, _total: usize| progress(level_base + done, total);
        let context = LabelLevel {
            array: &array,
            block,
            extent: *extent,
            counts: *counts,
            fill,
            cancel,
            level: level_index,
        };
        match kind {
            LabelKind::U8 => write_label_level::<u8>(&context, &mut report)?,
            LabelKind::U16 => write_label_level::<u16>(&context, &mut report)?,
            LabelKind::U32 => write_label_level::<u32>(&context, &mut report)?,
        }
        base += *level_total;
    }
    Ok(())
}

struct LabelLevel<'a> {
    array: &'a Array<FilesystemStore>,
    block: Chunk,
    extent: [u32; 3],
    counts: [usize; 3],
    fill: &'a LabelFill<'a>,
    cancel: &'a Cancel,
    level: usize,
}

fn write_label_level<T>(
    level: &LabelLevel<'_>,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), String>
where
    T: Element + Copy + Default + Sample,
{
    let total = level.counts[0] * level.counts[1] * level.counts[2];
    let shape = level.block.shape();
    parallel::write_each(total, progress, |index| {
        if level.cancel.cancelled() {
            return Err(CANCELLED.to_string());
        }
        let cx = index % level.counts[0];
        let cy = (index % (level.counts[0] * level.counts[1])) / level.counts[0];
        let cz = index / (level.counts[0] * level.counts[1]);
        let origin_xyz = [
            (cx * shape[0] as usize) as u32,
            (cy * shape[1] as usize) as u32,
            (cz * shape[2] as usize) as u32,
        ];
        let length_xyz = [
            shape[0].min(level.extent[0] - origin_xyz[0]),
            shape[1].min(level.extent[1] - origin_xyz[1]),
            shape[2].min(level.extent[2] - origin_xyz[2]),
        ];
        let voxels = length_xyz[0] as usize * length_xyz[1] as usize * length_xyz[2] as usize;
        let mut region = vec![0u32; voxels];
        (level.fill)(level.level, 0, origin_xyz, length_xyz, &mut region)?;
        let mut samples = Vec::with_capacity(voxels);
        for value in region {
            samples.push(T::of(value)?);
        }
        let mut data = vec![T::default(); level.block.voxels()];
        level.block.stage(length_xyz, &samples, &mut data);
        level
            .array
            .store_chunk(&[cz as u64, cy as u64, cx as u64], data)
            .map_err(|error| error.to_string())?;
        Ok((level.block.voxels() * size_of::<T>()) as u64)
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_archive::Block;
    use grana_volume::{Extent, Intensity, NoData, Spacing, VoxelData};

    #[test]
    fn spatial_store_round_trips_through_the_reader() {
        let root =
            std::env::temp_dir().join(format!("grana-spatial-write-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let levels = vec![
            Level::new(Extent::new(4, 3, 2), Spacing::new(0.5, 0.7, 1.5)),
            Level::new(Extent::new(2, 2, 1), Spacing::new(1.0, 1.05, 3.0)),
        ];
        let placement = [1.0, 2.0, 3.0];
        let channel = Channel {
            name: "DAPI",
            tint: [0.2, 0.4, 0.8],
            data: Intensity::new(0.0, 2000.0),
            window: Intensity::new(0.0, 2000.0),
            background: 100.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U16(0),
            semantics: grana_volume::VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            let length = block.extent;
            let mut data = Vec::with_capacity((length[0] * length[1] * length[2]) as usize);
            for z in 0..length[2] {
                for y in 0..length[1] {
                    for x in 0..length[0] {
                        data.push(
                            (block.origin[0]
                                + x
                                + 10 * (block.origin[1] + y)
                                + 100 * (block.origin[2] + z)) as u16,
                        );
                    }
                }
            }
            Ok(VoxelData::U16(data))
        };
        let mut progress = |_: usize, _: usize| {};
        let mut store = SpatialStore::create(&root).unwrap();
        let orientations = [
            Some(Orientation::RightToLeft),
            Some(Orientation::SuperiorToInferior),
            None,
        ];
        let mut image = SpatialImageSpec {
            name: "img-t0000",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement,
            sample: VoxelFormat::U16,
            calibration: Calibration::Recorded,
            orientations,
            fill: &fill,
            cancel: &cancel,
            progress: &mut progress,
        };
        store.image(&mut image).unwrap();
        let label_fill = |_: usize,
                          _: u32,
                          origin: [u32; 3],
                          extent: [u32; 3],
                          data: &mut [u32]|
         -> Result<(), String> {
            for z in 0..extent[2] {
                for y in 0..extent[1] {
                    for x in 0..extent[0] {
                        let index = (x + extent[0] * (y + extent[1] * z)) as usize;
                        data[index] = 1 + ((origin[0] + x + origin[1] + y) % 2);
                    }
                }
            }
            Ok(())
        };
        let properties = vec![(1, "Object 1".to_string()), (2, "Object 2".to_string())];
        let mut label_progress = |_: usize, _: usize| {};
        let mut label = SpatialLabelSpec {
            name: "spots-t0000",
            labels: 2,
            color: [1.0, 0.0, 0.0],
            opacity: 1.0,
            properties: &properties,
            levels: &levels,
            placement,
            orientations,
            calibration: Calibration::Recorded,
            fill: &label_fill,
            cancel: &cancel,
            progress: &mut label_progress,
        };
        store.label(&mut label).unwrap();
        store
            .shapes(&ShapesSpec {
                name: "shapes-spots".to_string(),
                kind: ShapeKind::Polygons(vec![PolygonRow {
                    row_id: 7,
                    parts: vec![vec![vec![
                        [0.0, 0.0],
                        [2.0, 0.0],
                        [2.0, 2.0],
                        [0.0, 2.0],
                        [0.0, 0.0],
                    ]]],
                }]),
                calibration: Calibration::Recorded,
            })
            .unwrap();
        store
            .points(&PointsSpec {
                name: "points-spots".to_string(),
                calibration: Calibration::Recorded,
                rows: vec![PointRow {
                    row_id: 8,
                    position: [1.5, 2.5, 3.5],
                }],
            })
            .unwrap();
        store
            .table(&TableSpec {
                name: "shapes-spots-table".to_string(),
                regions: vec!["shapes-spots".to_string()],
                region_key: "region".to_string(),
                instance_key: "object".to_string(),
                rows: 1,
                columns: vec![
                    TableColumn::Categorical {
                        name: "region".to_string(),
                        categories: vec!["shapes-spots".to_string()],
                        codes: vec![0],
                    },
                    TableColumn::Integer {
                        name: "object".to_string(),
                        values: vec![7],
                    },
                    TableColumn::Numeric {
                        name: "area_um2".to_string(),
                        values: vec![4.0],
                    },
                    TableColumn::Categorical {
                        name: "class".to_string(),
                        categories: vec!["A".to_string(), "B".to_string()],
                        codes: vec![1],
                    },
                ],
                variables: Vec::new(),
                layers: Vec::new(),
                obsm: Vec::new(),
                uns: Vec::new(),
            })
            .unwrap();
        store
            .table(&TableSpec {
                name: "points-spots-table".to_string(),
                regions: vec!["points-spots".to_string()],
                region_key: "region".to_string(),
                instance_key: "object".to_string(),
                rows: 1,
                columns: vec![
                    TableColumn::Categorical {
                        name: "region".to_string(),
                        categories: vec!["points-spots".to_string()],
                        codes: vec![0],
                    },
                    TableColumn::Integer {
                        name: "object".to_string(),
                        values: vec![8],
                    },
                ],
                variables: Vec::new(),
                layers: Vec::new(),
                obsm: Vec::new(),
                uns: Vec::new(),
            })
            .unwrap();
        store
            .table(&TableSpec {
                name: "combined-table".to_string(),
                regions: vec!["shapes-spots".to_string(), "points-spots".to_string()],
                region_key: "region".to_string(),
                instance_key: "object".to_string(),
                rows: 2,
                columns: vec![
                    TableColumn::Categorical {
                        name: "region".to_string(),
                        categories: vec!["shapes-spots".to_string(), "points-spots".to_string()],
                        codes: vec![0, 1],
                    },
                    TableColumn::Integer {
                        name: "object".to_string(),
                        values: vec![7, 8],
                    },
                    TableColumn::Numeric {
                        name: "area_um2".to_string(),
                        values: vec![4.0, 1.5],
                    },
                ],
                variables: vec!["area".to_string(), "intensity".to_string()],
                layers: vec![(
                    "scaled".to_string(),
                    TableMatrix {
                        rows: 2,
                        columns: 2,
                        values: vec![1.0, 2.0, 3.0, 4.0],
                    },
                )],
                obsm: vec![
                    (
                        "centroid".to_string(),
                        TableEmbed::Matrix(TableMatrix {
                            rows: 2,
                            columns: 3,
                            values: vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0],
                        }),
                    ),
                    (
                        "meta".to_string(),
                        TableEmbed::Frame(vec![TableColumn::Numeric {
                            name: "score".to_string(),
                            values: vec![0.25, 0.75],
                        }]),
                    ),
                ],
                uns: vec![
                    ("method".to_string(), TableUns::Text("mean".to_string())),
                    ("scale".to_string(), TableUns::Number(2.0)),
                    ("flag".to_string(), TableUns::Boolean(true)),
                    (
                        "labels".to_string(),
                        TableUns::Texts(vec!["a".to_string(), "b".to_string()]),
                    ),
                    ("weights".to_string(), TableUns::Numbers(vec![0.5, 1.5])),
                ],
            })
            .unwrap();
        store.commit().unwrap();

        let root_handle = crate::zarr::Root::local(&root).unwrap();
        assert_eq!(
            crate::zarr::group_kind(&root_handle).unwrap(),
            crate::zarr::GroupKind::Spatial
        );
        assert_eq!(
            crate::zarr::spatial_images(&root_handle).unwrap(),
            vec!["img-t0000".to_string()]
        );
        let inventory = crate::zarr::spatial_inventory(&root_handle)
            .unwrap()
            .expect("the SpatialData store carries an inventory");
        assert_eq!(inventory.images(), &["img-t0000".to_string()]);
        assert_eq!(inventory.labels(), &["spots-t0000".to_string()]);
        assert_eq!(inventory.shapes(), &["shapes-spots".to_string()]);
        assert_eq!(inventory.points(), &["points-spots".to_string()]);
        let names = inventory
            .tables()
            .iter()
            .map(|table| table.name())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec!["combined-table", "points-spots-table", "shapes-spots-table"]
        );
        let combined = inventory
            .tables()
            .iter()
            .find(|table| table.name() == "combined-table")
            .unwrap();
        assert_eq!(combined.rows(), 2);
        assert_eq!(combined.vars(), 2);
        assert_eq!(
            combined.obs_columns(),
            &[
                "region".to_string(),
                "object".to_string(),
                "area_um2".to_string()
            ]
        );
        assert!(combined.var_columns().is_empty());
        assert!(combined.estimated_bytes() > 0);
        assert_eq!(combined.layers(), &["scaled".to_string()]);
        assert_eq!(
            combined.obsm(),
            &["centroid".to_string(), "meta".to_string()]
        );
        for key in ["flag", "labels", "method", "scale", "weights"] {
            assert!(
                combined.uns().iter().any(|held| held == key),
                "the inventory lists the uns key {key}"
            );
        }
        let reader = crate::zarr::Image::open_spatial(root_handle, "/images/img-t0000").unwrap();
        let pyramid = reader.pyramid();
        assert_eq!(pyramid.orientations(), orientations);
        assert_eq!(pyramid.channel_count(), 1);
        assert_eq!(pyramid.frame_count(), 1);
        assert_eq!(pyramid.level(0).extent(), Extent::new(4, 3, 2));
        assert_eq!(pyramid.level(1).extent(), Extent::new(2, 2, 1));
        for (got, want) in pyramid.placement().into_iter().zip([1.0f32, 2.0, 3.0]) {
            assert!((got - want).abs() < 1.0e-4, "{got} != {want}");
        }
        let spacing = pyramid.level(0).spacing();
        for (got, want) in spacing.axes().into_iter().zip([0.5f32, 0.7, 1.5]) {
            assert!((got - want).abs() < 1.0e-4, "{got} != {want}");
        }
        let data = reader.read_region(0, 0, 0, 1..3, 0..2, 0..2).unwrap();
        let VoxelData::U16(values) = data else {
            panic!("expected uint16 voxels");
        };
        assert_eq!(values[0], 1);
        assert_eq!(values[1], 2);
        assert_eq!(values[2], 11);
        assert_eq!(values[4], 101);
        let labels = reader.labels().unwrap();
        let names = labels.names().map(str::to_string).collect::<Vec<_>>();
        assert_eq!(names, vec!["spots-t0000".to_string()]);
        let label = labels.get("spots-t0000").unwrap();
        assert_eq!(label.frames(), 1);
        let read = label.read(0, 0, &[0..2, 0..1, 0..1], [0, 0, 0]).unwrap();
        assert_eq!(read, vec![1, 2]);
        let elements = reader.elements().unwrap();
        assert_eq!(elements.shapes().len(), 1);
        assert_eq!(elements.shapes()[0].name(), "shapes-spots");
        assert_eq!(elements.shapes()[0].len(), 1);
        assert_eq!(
            elements.shapes()[0].row_ids(),
            &[crate::zarr::Cell::Number(7.0)]
        );
        assert_eq!(elements.points().len(), 1);
        assert_eq!(elements.points()[0].name(), "points-spots");
        assert_eq!(elements.points()[0].positions(), &[[1.5, 2.5, 3.5]]);
        let tables = reader.tables().unwrap();
        let table = tables.get("shapes-spots-table").unwrap();
        assert_eq!(table.row_count(), 1);
        assert_eq!(table.region_names, vec!["shapes-spots".to_string()]);
        assert_eq!(
            table.instance_values().unwrap(),
            Some(vec![crate::zarr::Cell::Number(7.0)])
        );
        let obs = table.read_obs(None, 0..table.row_count()).unwrap();
        assert_eq!(
            obs.column("area_um2"),
            Some(&[crate::zarr::Cell::Number(4.0)][..])
        );
        assert_eq!(
            obs.column("class"),
            Some(&[crate::zarr::Cell::Text("B".to_string())][..])
        );
        let table = tables.get("points-spots-table").unwrap();
        assert_eq!(table.row_count(), 1);
        assert_eq!(
            table.instance_values().unwrap(),
            Some(vec![crate::zarr::Cell::Number(8.0)])
        );
        assert!(table.layer_names().is_empty());
        assert!(table.obsm_names().is_empty());
        assert!(table.uns_names().is_empty());
        let combined = tables.get("combined-table").unwrap();
        assert_eq!(
            combined.region_names,
            vec!["shapes-spots".to_string(), "points-spots".to_string()]
        );
        assert_eq!(combined.row_count(), 2);
        assert_eq!(
            combined
                .read_var(None, 0..combined.var_count())
                .unwrap()
                .index,
            vec![
                crate::zarr::Cell::Text("area".to_string()),
                crate::zarr::Cell::Text("intensity".to_string())
            ]
        );
        let page = combined.read_obs(Some(&["area_um2"]), 1..2).unwrap();
        assert_eq!(page.rows(), 1);
        assert_eq!(
            page.column("area_um2"),
            Some(&[crate::zarr::Cell::Number(1.5)][..])
        );
        assert_eq!(combined.layer_names(), vec!["scaled"]);
        let scaled = combined.read_layer("scaled", 0..2, None).unwrap().unwrap();
        assert_eq!(scaled.rows(), 2);
        assert_eq!(scaled.cols(), 2);
        assert_eq!(scaled.value(1, 0), 3.0);
        let partial = combined
            .read_layer("scaled", 1..2, Some(&[1]))
            .unwrap()
            .unwrap();
        assert_eq!(partial.rows(), 1);
        assert_eq!(partial.cols(), 1);
        assert_eq!(partial.value(0, 0), 4.0);
        assert_eq!(combined.obsm_names(), vec!["centroid", "meta"]);
        let centroid = combined.read_obsm("centroid", 0..2, None).unwrap().unwrap();
        assert_eq!(centroid.rows(), 2);
        let centroid_page = combined
            .read_obsm("centroid", 1..2, Some(&[2]))
            .unwrap()
            .unwrap();
        assert_eq!(centroid_page.rows(), 1);
        match centroid_page {
            crate::zarr::Embed::Matrix(matrix) => {
                assert_eq!(matrix.cols(), 1);
                assert_eq!(matrix.value(0, 0), 5.0);
            }
            other => panic!("expected a matrix obsm, got {other:?}"),
        }
        match combined.read_obsm("meta", 0..2, None).unwrap().unwrap() {
            crate::zarr::Embed::Frame(frame) => {
                assert_eq!(
                    frame.column("score"),
                    Some(
                        &[
                            crate::zarr::Cell::Number(0.25),
                            crate::zarr::Cell::Number(0.75)
                        ][..]
                    )
                );
            }
            other => panic!("expected a frame obsm, got {other:?}"),
        }
        assert_eq!(
            combined.read_uns().unwrap(),
            vec![
                ("flag".to_string(), crate::zarr::Uns::Boolean(true)),
                (
                    "labels".to_string(),
                    crate::zarr::Uns::Texts(vec!["a".to_string(), "b".to_string()])
                ),
                (
                    "method".to_string(),
                    crate::zarr::Uns::Text("mean".to_string())
                ),
                ("scale".to_string(), crate::zarr::Uns::Number(2.0)),
                (
                    "weights".to_string(),
                    crate::zarr::Uns::Numbers(vec![0.5, 1.5])
                ),
            ]
        );
        crate::zarr::validate_spatial(&root).unwrap();
        let report = crate::zarr::validate_store(&root).unwrap();
        assert_eq!(report.kind(), crate::zarr::ValidationKind::SpatialData);
        assert!(report.consolidated());
        let root_json = root.join("zarr.json");
        let mut document: Value =
            serde_json::from_slice(&std::fs::read(&root_json).unwrap()).unwrap();
        document
            .as_object_mut()
            .unwrap()
            .remove("consolidated_metadata");
        document["attributes"]["grana"]["children"]
            .as_object_mut()
            .unwrap()
            .remove("points/points-spots/points.parquet");
        std::fs::write(&root_json, serde_json::to_vec(&document).unwrap()).unwrap();
        let url = serve(root.clone());
        {
            let remote = crate::zarr::Root::remote(&url).unwrap();
            assert_eq!(
                crate::zarr::spatial_images(&remote).unwrap(),
                vec!["img-t0000".to_string()]
            );
            let reader = crate::zarr::Image::open_spatial(remote, "/images/img-t0000").unwrap();
            assert_eq!(reader.pyramid().orientations(), orientations);
            let data = reader.read_region(0, 0, 0, 1..3, 0..2, 0..2).unwrap();
            let VoxelData::U16(values) = data else {
                panic!("expected uint16 voxels");
            };
            assert_eq!(values, vec![1, 2, 11, 12, 101, 102, 111, 112]);
            let labels = reader.labels().unwrap();
            assert_eq!(
                labels.names().map(str::to_string).collect::<Vec<_>>(),
                vec!["spots-t0000".to_string()]
            );
            let elements = reader.elements().unwrap();
            assert_eq!(elements.shapes().len(), 1);
            assert_eq!(elements.points().len(), 1);
            assert_eq!(elements.points()[0].positions(), &[[1.5, 2.5, 3.5]]);
            let tables = reader.tables().unwrap();
            assert_eq!(tables.tables().len(), 3);
            assert_eq!(tables.get("shapes-spots-table").unwrap().row_count(), 1);
            assert_eq!(
                tables
                    .get("points-spots-table")
                    .unwrap()
                    .instance_values()
                    .unwrap(),
                Some(vec![crate::zarr::Cell::Number(8.0)])
            );
            let combined = tables.get("combined-table").unwrap();
            assert_eq!(combined.row_count(), 2);
            assert_eq!(combined.region_names.len(), 2);
            assert_eq!(combined.layer_names().len(), 1);
            assert_eq!(combined.obsm_names().len(), 2);
            assert_eq!(combined.uns_names().len(), 5);
        }
        let mut document: Value =
            serde_json::from_slice(&std::fs::read(&root_json).unwrap()).unwrap();
        document["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("grana");
        std::fs::write(&root_json, serde_json::to_vec(&document).unwrap()).unwrap();
        let url = serve(root.clone());
        let remote = crate::zarr::Root::remote(&url).unwrap();
        let error = crate::zarr::spatial_images(&remote)
            .unwrap_err()
            .to_string();
        assert!(error.contains("cannot be enumerated"), "{error}");
        assert!(error.contains("--select images/<name>"), "{error}");
        let selection = crate::zarr::Selection::from_paths([
            "images/img-t0000",
            "shapes/shapes-spots",
            "points/points-spots",
            "tables/shapes-spots-table",
            "tables/shapes-spots-table/uns/spatialdata_attrs",
            "tables/points-spots-table",
            "tables/points-spots-table/uns/spatialdata_attrs",
            "tables/combined-table",
            "tables/combined-table/layers/scaled",
            "tables/combined-table/obsm/centroid",
            "tables/combined-table/obsm/meta",
            "tables/combined-table/uns/method",
            "tables/combined-table/uns/scale",
            "tables/combined-table/uns/flag",
            "tables/combined-table/uns/labels",
            "tables/combined-table/uns/weights",
        ])
        .unwrap();
        let remote = remote.with_selection(selection);
        assert_eq!(
            crate::zarr::spatial_images(&remote).unwrap(),
            vec!["img-t0000".to_string()]
        );
        let reader = crate::zarr::Image::open_spatial(remote, "/images/img-t0000").unwrap();
        assert_eq!(reader.pyramid().orientations(), orientations);
        let elements = reader.elements().unwrap();
        assert_eq!(elements.shapes().len(), 1);
        assert_eq!(elements.points().len(), 1);
        let tables = reader.tables().unwrap();
        assert_eq!(tables.tables().len(), 3);
        let combined = tables.get("combined-table").unwrap();
        assert_eq!(combined.layer_names().len(), 1);
        assert_eq!(combined.obsm_names().len(), 2);
        assert_eq!(combined.uns_names().len(), 5);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn serve(root: PathBuf) -> String {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buffer = [0u8; 4096];
                let Ok(read) = stream.read(&mut buffer) else {
                    continue;
                };
                let request = String::from_utf8_lossy(&buffer[..read]);
                let mut lines = request.lines();
                let Some(first) = lines.next() else {
                    continue;
                };
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("/");
                let path = path.split('?').next().unwrap_or("/");
                let file = root.join(path.trim_start_matches('/'));
                let response = if file.is_file() {
                    let bytes = std::fs::read(&file).unwrap_or_default();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"{}\"\r\nConnection: close\r\n\r\n",
                        bytes.len(),
                        bytes.len()
                    );
                    let mut out = head.into_bytes();
                    if method != "HEAD" {
                        out.extend_from_slice(&bytes);
                    }
                    out
                } else {
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_vec()
                };
                let _ = stream.write_all(&response);
            }
        });
        format!("http://{address}")
    }

    #[test]
    fn spatial_store_round_trips_rotated_raster_and_labels() {
        let root = std::env::temp_dir().join(format!(
            "grana-spatial-rotation-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let basis = grana_volume::Basis::new([[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
        let level = Level::of(Extent::new(4, 3, 2), basis);
        let levels = [level];
        let channel = Channel {
            name: "DAPI",
            tint: [0.2, 0.4, 0.8],
            data: Intensity::new(0.0, 2000.0),
            window: Intensity::new(0.0, 2000.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U16(0),
            semantics: grana_volume::VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U16(vec![1; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let orientations = [
            Some(Orientation::LeftToRight),
            Some(Orientation::AnteriorToPosterior),
            Some(Orientation::InferiorToSuperior),
        ];
        let mut store = SpatialStore::create(&root).unwrap();
        let mut image = SpatialImageSpec {
            name: "img-t0000",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [10.0, 20.0, 30.0],
            sample: VoxelFormat::U16,
            calibration: Calibration::Declared,
            orientations,
            fill: &fill,
            cancel: &cancel,
            progress: &mut progress,
        };
        store.image(&mut image).unwrap();
        let label_fill = |_: usize,
                          _: u32,
                          _: [u32; 3],
                          extent: [u32; 3],
                          data: &mut [u32]|
         -> Result<(), String> {
            let count = (extent[0] * extent[1] * extent[2]) as usize;
            for value in data.iter_mut().take(count) {
                *value = 1;
            }
            Ok(())
        };
        let properties = vec![(1, "Object 1".to_string())];
        let mut label_progress = |_: usize, _: usize| {};
        let mut label = SpatialLabelSpec {
            name: "spots-t0000",
            labels: 1,
            color: [1.0, 0.0, 0.0],
            opacity: 1.0,
            properties: &properties,
            levels: &levels,
            placement: [10.0, 20.0, 30.0],
            orientations,
            calibration: Calibration::Declared,
            fill: &label_fill,
            cancel: &cancel,
            progress: &mut label_progress,
        };
        store.label(&mut label).unwrap();
        store.commit().unwrap();
        let report = crate::zarr::validate_store(&root).unwrap();
        assert_eq!(report.kind(), crate::zarr::ValidationKind::SpatialData);
        assert_eq!(report.version(), "0.4");
        let handle = crate::zarr::Root::local(&root).unwrap();
        let reader = crate::zarr::Image::open_spatial(handle, "/images/img-t0000").unwrap();
        assert_eq!(reader.pyramid().orientations(), orientations);
        let read = reader.pyramid().level(0);
        for axis in 0..3 {
            for component in 0..3 {
                let got = read.basis().column(axis)[component];
                let want = level.basis().column(axis)[component];
                assert!((got - want).abs() < 1.0e-4, "{got} != {want}");
            }
        }
        for (got, want) in reader
            .pyramid()
            .placement()
            .into_iter()
            .zip([10.0f32, 20.0, 30.0])
        {
            assert!((got - want).abs() < 1.0e-4, "{got} != {want}");
        }
        let label_meta: Value = serde_json::from_slice(
            &std::fs::read(root.join("labels/spots-t0000/0/zarr.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(label_meta["data_type"], json!("uint8"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn spatial_store_round_trips_through_an_ozx_archive() {
        let root = std::env::temp_dir().join(format!(
            "grana-spatial-ozx-test-{}.spatialdata.ozx",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&root);
        let levels = vec![Level::new(
            Extent::new(4, 3, 2),
            Spacing::new(0.5, 0.7, 1.5),
        )];
        let channel = Channel {
            name: "DAPI",
            tint: [0.2, 0.4, 0.8],
            data: Intensity::new(0.0, 2000.0),
            window: Intensity::new(0.0, 2000.0),
            background: 100.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U16(0),
            semantics: grana_volume::VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            let extent = block.extent;
            let values = vec![1u16; (extent[0] * extent[1] * extent[2]) as usize];
            Ok(VoxelData::U16(values))
        };
        let mut progress = |_: usize, _: usize| {};
        let mut store = SpatialStore::create(&root).unwrap();
        let mut image = SpatialImageSpec {
            name: "img-t0000",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [1.0, 2.0, 3.0],
            sample: VoxelFormat::U16,
            calibration: Calibration::Recorded,
            orientations: [None; 3],
            fill: &fill,
            cancel: &cancel,
            progress: &mut progress,
        };
        store.image(&mut image).unwrap();
        let bytes = store.commit().unwrap();
        assert!(bytes > 0);
        assert!(root.is_file());
        crate::zarr::validate_spatial(&root).unwrap();
        let handle = crate::zarr::Root::local(&root).unwrap();
        assert_eq!(
            crate::zarr::spatial_images(&handle).unwrap(),
            vec!["img-t0000".to_string()]
        );
        let reader = crate::zarr::Image::open_spatial(handle, "/images/img-t0000").unwrap();
        assert_eq!(reader.pyramid().level(0).extent(), Extent::new(4, 3, 2));
        let data = reader.read_region(0, 0, 0, 0..2, 0..2, 0..1).unwrap();
        let VoxelData::U16(values) = data else {
            panic!("expected uint16 voxels");
        };
        assert_eq!(values, vec![1, 1, 1, 1]);
        let _ = std::fs::remove_file(&root);
    }

    #[test]
    fn remote_spatial_tables_derive_mapping_keys_from_metadata() {
        let root =
            std::env::temp_dir().join(format!("grana-spatial-mapping-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let levels = vec![Level::new(
            Extent::new(2, 2, 1),
            Spacing::new(1.0, 1.0, 1.0),
        )];
        let channel = Channel {
            name: "DAPI",
            tint: [0.2, 0.4, 0.8],
            data: Intensity::new(0.0, 100.0),
            window: Intensity::new(0.0, 100.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U16(0),
            semantics: grana_volume::VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            let extent = block.extent;
            Ok(VoxelData::U16(vec![
                1u16;
                (extent[0] * extent[1] * extent[2])
                    as usize
            ]))
        };
        let mut progress = |_: usize, _: usize| {};
        let mut store = SpatialStore::create(&root).unwrap();
        let mut image = SpatialImageSpec {
            name: "img-t0000",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [0.0, 0.0, 0.0],
            sample: VoxelFormat::U16,
            calibration: Calibration::Recorded,
            orientations: [None; 3],
            fill: &fill,
            cancel: &cancel,
            progress: &mut progress,
        };
        store.image(&mut image).unwrap();
        store
            .shapes(&ShapesSpec {
                name: "spots".to_string(),
                kind: ShapeKind::Polygons(vec![PolygonRow {
                    row_id: 7,
                    parts: vec![vec![vec![
                        [0.0, 0.0],
                        [2.0, 0.0],
                        [2.0, 2.0],
                        [0.0, 2.0],
                        [0.0, 0.0],
                    ]]],
                }]),
                calibration: Calibration::Recorded,
            })
            .unwrap();
        store
            .table(&TableSpec {
                name: "combined".to_string(),
                regions: vec!["spots".to_string()],
                region_key: "region".to_string(),
                instance_key: "object".to_string(),
                rows: 1,
                columns: vec![
                    TableColumn::Categorical {
                        name: "region".to_string(),
                        categories: vec!["spots".to_string()],
                        codes: vec![0],
                    },
                    TableColumn::Integer {
                        name: "object".to_string(),
                        values: vec![7],
                    },
                ],
                variables: vec!["area".to_string(), "intensity".to_string()],
                layers: vec![(
                    "scaled".to_string(),
                    TableMatrix {
                        rows: 1,
                        columns: 2,
                        values: vec![1.0, 2.0],
                    },
                )],
                obsm: vec![
                    (
                        "centroid".to_string(),
                        TableEmbed::Matrix(TableMatrix {
                            rows: 1,
                            columns: 3,
                            values: vec![0.0, 1.0, 2.0],
                        }),
                    ),
                    (
                        "meta".to_string(),
                        TableEmbed::Frame(vec![TableColumn::Numeric {
                            name: "score".to_string(),
                            values: vec![0.25],
                        }]),
                    ),
                ],
                uns: vec![
                    ("method".to_string(), TableUns::Text("mean".to_string())),
                    ("scale".to_string(), TableUns::Number(2.0)),
                ],
            })
            .unwrap();
        store.commit().unwrap();
        let root_json = root.join("zarr.json");
        let mut document: Value =
            serde_json::from_slice(&std::fs::read(&root_json).unwrap()).unwrap();
        document
            .as_object_mut()
            .unwrap()
            .remove("consolidated_metadata");
        document["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("grana");
        std::fs::write(&root_json, serde_json::to_vec(&document).unwrap()).unwrap();
        let url = serve(root.clone());
        let selection = crate::zarr::Selection::from_paths([
            "images/img-t0000",
            "shapes/spots",
            "tables/combined",
        ])
        .unwrap();
        let remote = crate::zarr::Root::remote(&url)
            .unwrap()
            .with_selection(selection);
        let inventory = crate::zarr::spatial_inventory(&remote)
            .unwrap()
            .expect("the remote store carries an inventory");
        let table = inventory
            .tables()
            .first()
            .expect("the inventory lists the table");
        assert_eq!(table.name(), "combined");
        assert_eq!(table.layers(), &["scaled".to_string()]);
        assert_eq!(table.obsm(), &["centroid".to_string(), "meta".to_string()]);
        for key in ["method", "scale", "spatialdata_attrs"] {
            assert!(
                table.uns().iter().any(|held| held == key),
                "the inventory lists the uns key {key}"
            );
        }
        let tables = crate::zarr::tables::read_at(&remote, "/").unwrap();
        let combined = tables
            .get("combined")
            .expect("the remote table is readable");
        assert_eq!(combined.layer_names(), vec!["scaled"]);
        assert_eq!(combined.obsm_names(), vec!["centroid", "meta"]);
        assert_eq!(
            combined.read_uns().unwrap(),
            vec![
                (
                    "method".to_string(),
                    crate::zarr::Uns::Text("mean".to_string())
                ),
                ("scale".to_string(), crate::zarr::Uns::Number(2.0)),
            ]
        );
        let layers_json = root.join("tables/combined/layers/zarr.json");
        let mut layers: Value =
            serde_json::from_slice(&std::fs::read(&layers_json).unwrap()).unwrap();
        let attributes = layers["attributes"].as_object_mut().unwrap();
        attributes.remove("keys");
        attributes.insert("encoding-version".to_string(), json!("0.2.0"));
        attributes.insert("dict:keys".to_string(), json!(["scaled"]));
        std::fs::write(&layers_json, serde_json::to_vec(&layers).unwrap()).unwrap();
        std::fs::rename(
            root.join("tables/combined/layers/scaled"),
            root.join("tables/combined/layers/item_0"),
        )
        .unwrap();
        let url = serve(root.clone());
        let selection = crate::zarr::Selection::from_paths([
            "images/img-t0000",
            "shapes/spots",
            "tables/combined",
        ])
        .unwrap();
        let remote = crate::zarr::Root::remote(&url)
            .unwrap()
            .with_selection(selection);
        let tables = crate::zarr::tables::read_at(&remote, "/").unwrap();
        let combined = tables
            .get("combined")
            .expect("the indexed mapping table is readable");
        assert_eq!(combined.layer_names(), vec!["scaled"]);
        assert_eq!(
            combined
                .read_layer("scaled", 0..combined.row_count(), None)
                .unwrap()
                .unwrap()
                .value(0, 1),
            2.0
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tables_read_dataframe_0_3_raw_and_skip_unknown_optional_encodings() {
        let root = std::env::temp_dir().join(format!(
            "grana-spatial-table-compat-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = SpatialStore::create(&root).unwrap();
        let polygon = |row_id: i64| PolygonRow {
            row_id,
            parts: vec![vec![vec![
                [0.0, 0.0],
                [2.0, 0.0],
                [2.0, 2.0],
                [0.0, 2.0],
                [0.0, 0.0],
            ]]],
        };
        store
            .shapes(&ShapesSpec {
                name: "spots".to_string(),
                kind: ShapeKind::Polygons(vec![polygon(7), polygon(8)]),
                calibration: Calibration::Declared,
            })
            .unwrap();
        store
            .table(&TableSpec {
                name: "combined".to_string(),
                regions: vec!["spots".to_string()],
                region_key: "region".to_string(),
                instance_key: "object".to_string(),
                rows: 2,
                columns: vec![
                    TableColumn::Categorical {
                        name: "region".to_string(),
                        categories: vec!["spots".to_string()],
                        codes: vec![0, 0],
                    },
                    TableColumn::Integer {
                        name: "object".to_string(),
                        values: vec![7, 8],
                    },
                    TableColumn::Numeric {
                        name: "area_um2".to_string(),
                        values: vec![4.0, 1.5],
                    },
                ],
                variables: vec!["area".to_string(), "intensity".to_string()],
                layers: vec![(
                    "scaled".to_string(),
                    TableMatrix {
                        rows: 2,
                        columns: 2,
                        values: vec![1.0, 2.0, 3.0, 4.0],
                    },
                )],
                obsm: Vec::new(),
                uns: vec![("method".to_string(), TableUns::Text("mean".to_string()))],
            })
            .unwrap();
        store.commit().unwrap();
        let obs = root.join("tables/combined/obs");
        let obs_json = obs.join("zarr.json");
        let mut obs_meta: Value =
            serde_json::from_slice(&std::fs::read(&obs_json).unwrap()).unwrap();
        let order = obs_meta["attributes"]["column-order"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        std::fs::rename(obs.join("_index"), obs.join("column_0")).unwrap();
        for (index, name) in order.iter().enumerate() {
            std::fs::rename(obs.join(name), obs.join(format!("column_{}", index + 1))).unwrap();
        }
        let mut names = vec![String::new()];
        names.extend(order.clone());
        obs_meta["attributes"] = json!({
            "encoding-type": "dataframe",
            "encoding-version": "0.3.0",
            "df:shape": [2, names.len()],
            "df:index": 0,
            "df:columns": names,
        });
        std::fs::write(&obs_json, serde_json::to_vec(&obs_meta).unwrap()).unwrap();

        let raw = Path::new("tables/combined/raw");
        write_group(
            &root,
            raw,
            json!({ "encoding-type": "raw", "encoding-version": "0.1.0" }),
        )
        .unwrap();
        let raw_var = raw.join("var");
        write_group(
            &root,
            &raw_var,
            json!({
                "encoding-type": "dataframe",
                "encoding-version": "0.2.0",
                "_index": "_index",
                "column-order": ["symbol"],
            }),
        )
        .unwrap();
        write_string_array(&root, &raw_var.join("_index"), &["g1".into(), "g2".into()]).unwrap();
        write_string_array(&root, &raw_var.join("symbol"), &["A".into(), "B".into()]).unwrap();
        write_f64_matrix(
            &root,
            &raw.join("X"),
            &TableMatrix {
                rows: 2,
                columns: 2,
                values: vec![1.0, 2.0, 3.0, 4.0],
            },
        )
        .unwrap();

        let layers_json = root.join("tables/combined/layers/zarr.json");
        let mut layers: Value =
            serde_json::from_slice(&std::fs::read(&layers_json).unwrap()).unwrap();
        layers["attributes"]["keys"] = json!(["future", "scaled"]);
        std::fs::write(&layers_json, serde_json::to_vec(&layers).unwrap()).unwrap();
        write_group(
            &root,
            Path::new("tables/combined/layers/future"),
            json!({ "encoding-type": "future-matrix", "encoding-version": "0.1.0" }),
        )
        .unwrap();
        let uns_json = root.join("tables/combined/uns/zarr.json");
        let mut uns: Value = serde_json::from_slice(&std::fs::read(&uns_json).unwrap()).unwrap();
        uns["attributes"]["keys"] = json!(["future", "method", "spatialdata_attrs"]);
        std::fs::write(&uns_json, serde_json::to_vec(&uns).unwrap()).unwrap();
        write_group(
            &root,
            Path::new("tables/combined/uns/future"),
            json!({ "encoding-type": "future-value", "encoding-version": "0.1.0" }),
        )
        .unwrap();

        let local = crate::zarr::Root::local(&root).unwrap();
        let tables = crate::zarr::tables::read_at(&local, "/").unwrap();
        assert!(
            tables
                .notices()
                .iter()
                .any(|notice| notice.contains("skipped layers/future")),
            "{:?}",
            tables.notices()
        );
        assert!(
            tables
                .notices()
                .iter()
                .any(|notice| notice.contains("skipped uns/future")),
            "{:?}",
            tables.notices()
        );
        let combined = tables.get("combined").expect("the table is readable");
        assert_eq!(combined.row_count(), 2);
        assert_eq!(combined.obs_index_name(), "");
        assert_eq!(
            combined
                .read_obs(Some(&["area_um2"]), 0..2)
                .unwrap()
                .column("area_um2"),
            Some(
                &[
                    crate::zarr::Cell::Number(4.0),
                    crate::zarr::Cell::Number(1.5)
                ][..]
            )
        );
        assert_eq!(combined.layer_names(), vec!["scaled"]);
        assert_eq!(combined.uns_names(), vec!["method"]);
        let raw_x = combined.read_raw_x(0..2, None).unwrap().unwrap();
        assert_eq!(raw_x.value(1, 0), 3.0);
        assert_eq!(
            combined.read_raw_var(None, 0..2).unwrap().unwrap().index,
            vec![
                crate::zarr::Cell::Text("g1".to_string()),
                crate::zarr::Cell::Text("g2".to_string())
            ]
        );

        let root_json = root.join("zarr.json");
        let mut document: Value =
            serde_json::from_slice(&std::fs::read(&root_json).unwrap()).unwrap();
        document
            .as_object_mut()
            .unwrap()
            .remove("consolidated_metadata");
        document["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("grana");
        std::fs::write(&root_json, serde_json::to_vec(&document).unwrap()).unwrap();
        let tables_json = root.join("tables/zarr.json");
        let mut tables_meta: Value =
            serde_json::from_slice(&std::fs::read(&tables_json).unwrap()).unwrap();
        tables_meta["attributes"] = json!({ "tables": ["combined"] });
        std::fs::write(&tables_json, serde_json::to_vec(&tables_meta).unwrap()).unwrap();
        std::fs::remove_dir_all(root.join("images")).unwrap();
        let url = serve(root.clone());
        let remote = crate::zarr::Root::remote(&url).unwrap();
        let inventory = crate::zarr::spatial_inventory(&remote)
            .unwrap()
            .expect("the remote store carries an inventory");
        assert_eq!(inventory.shapes(), &["spots".to_string()]);
        assert_eq!(inventory.tables().len(), 1);
        assert_eq!(inventory.tables()[0].name(), "combined");
        assert!(
            inventory
                .notices()
                .iter()
                .any(|notice| notice.contains("skipped layers/future")),
            "{:?}",
            inventory.notices()
        );
        let tables = crate::zarr::tables::read_at(&remote, "/").unwrap();
        let combined = tables
            .get("combined")
            .expect("the remote dataframe 0.3 table is readable");
        assert_eq!(combined.row_count(), 2);
        assert_eq!(
            combined
                .read_obs(Some(&["area_um2"]), 0..2)
                .unwrap()
                .column("area_um2"),
            Some(
                &[
                    crate::zarr::Cell::Number(4.0),
                    crate::zarr::Cell::Number(1.5)
                ][..]
            )
        );
        assert_eq!(combined.layer_names().len(), 1);
        assert_eq!(combined.uns_names().len(), 1);
        assert_eq!(
            combined
                .read_raw_x(0..2, None)
                .unwrap()
                .expect("the remote raw slot")
                .value(0, 1),
            2.0
        );
        assert!(
            tables
                .notices()
                .iter()
                .any(|notice| notice.contains("skipped layers/future")),
            "{:?}",
            tables.notices()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn spatial_store_writes_and_reads_storage_05_draft_with_named_systems() {
        let root =
            std::env::temp_dir().join(format!("grana-spatial-05-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let levels = [Level::new(
            Extent::new(4, 3, 2),
            Spacing::new(0.5, 0.7, 1.5),
        )];
        let placement = [1.0, 2.0, 3.0];
        let channel = Channel {
            name: "DAPI",
            tint: [0.2, 0.4, 0.8],
            data: Intensity::new(0.0, 2000.0),
            window: Intensity::new(0.0, 2000.0),
            background: 100.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U16(0),
            semantics: grana_volume::VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U16(vec![7; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let mut store =
            SpatialStore::create_with_format(&root, SpatialFormat::Storage05Draft).unwrap();
        let mut image = SpatialImageSpec {
            name: "img-t0000",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement,
            sample: VoxelFormat::U16,
            calibration: Calibration::Recorded,
            orientations: [None; 3],
            fill: &fill,
            cancel: &cancel,
            progress: &mut progress,
        };
        store.image(&mut image).unwrap();
        let label_fill = |_: usize,
                          _: u32,
                          _: [u32; 3],
                          extent: [u32; 3],
                          data: &mut [u32]|
         -> Result<(), String> {
            let count = (extent[0] * extent[1] * extent[2]) as usize;
            for value in data.iter_mut().take(count) {
                *value = 1;
            }
            Ok(())
        };
        let properties = vec![(1, "Object 1".to_string())];
        let mut label_progress = |_: usize, _: usize| {};
        let mut label = SpatialLabelSpec {
            name: "spots-t0000",
            labels: 1,
            color: [1.0, 0.0, 0.0],
            opacity: 1.0,
            properties: &properties,
            levels: &levels,
            placement,
            orientations: [None; 3],
            calibration: Calibration::Recorded,
            fill: &label_fill,
            cancel: &cancel,
            progress: &mut label_progress,
        };
        store.label(&mut label).unwrap();
        store
            .shapes(&ShapesSpec {
                name: "spots-shapes".to_string(),
                kind: ShapeKind::Circles(vec![CircleRow {
                    row_id: 7,
                    center: [1.5, 2.5],
                    radius: 1.5,
                }]),
                calibration: Calibration::Recorded,
            })
            .unwrap();
        store
            .points(&PointsSpec {
                name: "spots-points".to_string(),
                rows: vec![PointRow {
                    row_id: 8,
                    position: [1.5, 2.5, 3.5],
                }],
                calibration: Calibration::Recorded,
            })
            .unwrap();
        store.commit().unwrap();
        let report = crate::zarr::validate_store(&root).unwrap();
        assert_eq!(report.kind(), crate::zarr::ValidationKind::SpatialData);
        assert_eq!(report.version(), "0.5");
        let root_meta: Value =
            serde_json::from_slice(&std::fs::read(root.join("zarr.json")).unwrap()).unwrap();
        assert_eq!(
            root_meta["attributes"]["spatialdata_attrs"]["version"],
            json!("0.3-dev")
        );
        let image_meta: Value = serde_json::from_slice(
            &std::fs::read(root.join("images/img-t0000/zarr.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(image_meta["attributes"]["ome"]["version"], json!("0.6"));
        assert_eq!(
            image_meta["attributes"]["ome"]["multiscales"][0]["coordinateSystems"][0]["axes"][1]["unit"],
            json!("micrometer")
        );
        assert_eq!(
            image_meta["attributes"]["spatialdata_attrs"]["version"],
            json!("0.4")
        );
        let label_meta: Value = serde_json::from_slice(
            &std::fs::read(root.join("labels/spots-t0000/zarr.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(label_meta["attributes"]["ome"]["version"], json!("0.6"));
        let label_array: Value = serde_json::from_slice(
            &std::fs::read(root.join("labels/spots-t0000/0/zarr.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(label_array["data_type"], json!("uint8"));
        let handle = crate::zarr::Root::local(&root).unwrap();
        let reader = crate::zarr::Image::open_spatial(handle.clone(), "/images/img-t0000").unwrap();
        assert_eq!(reader.pyramid().level(0).extent(), Extent::new(4, 3, 2));
        let data = reader.read_region(0, 0, 0, 0..2, 0..2, 0..1).unwrap();
        let VoxelData::U16(values) = data else {
            panic!("expected uint16 voxels");
        };
        assert_eq!(values, vec![7; 4]);
        let labels = reader.labels().unwrap();
        assert_eq!(labels.images().len(), 1);
        let label = labels.get("spots-t0000").unwrap();
        assert_eq!(
            label.read(0, 0, &[0..1, 0..1, 0..1], [0, 0, 0]).unwrap(),
            vec![1]
        );
        let elements = reader.elements().unwrap();
        assert_eq!(elements.shapes().len(), 1);
        match elements.shapes()[0].shape(0) {
            crate::zarr::ShapeRef::Circle { center, radii } => {
                assert!((center[0] - 1.5).abs() < 1e-4, "{center:?}");
                assert!((center[1] - 2.5).abs() < 1e-4, "{center:?}");
                assert!((radii[0] - 1.5).abs() < 1e-4, "{radii:?}");
            }
            other => panic!("expected a circle, got {other:?}"),
        }
        assert_eq!(elements.points().len(), 1);
        assert_eq!(elements.points()[0].positions(), &[[1.5, 2.5, 3.5]]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shapes_radius_non_finite_is_warned_not_rejected() {
        use arrow_array::{ArrayRef, BinaryArray, Float64Array, Int64Array, RecordBatch};
        use arrow_schema::{DataType, Field, Schema};
        use parquet::arrow::ArrowWriter;
        use parquet::file::metadata::KeyValue;
        use parquet::file::properties::WriterProperties;
        use std::sync::Arc;

        let root = std::env::temp_dir().join(format!(
            "grana-spatial-nan-radius-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = SpatialStore::create(&root).unwrap();
        store
            .shapes(&ShapesSpec {
                name: "spots".to_string(),
                kind: ShapeKind::Circles(vec![CircleRow {
                    row_id: 7,
                    center: [1.0, 2.0],
                    radius: 1.0,
                }]),
                calibration: Calibration::Declared,
            })
            .unwrap();
        store.commit().unwrap();
        let mut wkb = vec![1u8];
        wkb.extend_from_slice(&1u32.to_le_bytes());
        wkb.extend_from_slice(&1.0f64.to_le_bytes());
        wkb.extend_from_slice(&2.0f64.to_le_bytes());
        let schema = Arc::new(Schema::new(vec![
            Field::new("geometry", DataType::Binary, false),
            Field::new("_row_id", DataType::Int64, false),
            Field::new("radius", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(BinaryArray::from_iter_values([wkb.as_slice()])) as ArrayRef,
                Arc::new(Int64Array::from(vec![7i64])),
                Arc::new(Float64Array::from(vec![f64::NAN])),
            ],
        )
        .unwrap();
        let geo = json!({
            "version": "1.1.0",
            "primary_column": "geometry",
            "columns": {
                "geometry": {
                    "encoding": "WKB",
                    "geometry_types": ["Point"],
                    "crs": null
                }
            }
        });
        let properties = WriterProperties::builder()
            .set_key_value_metadata(Some(vec![KeyValue::new(
                "geo".to_string(),
                geo.to_string(),
            )]))
            .build();
        let file = std::fs::File::create(root.join("shapes/spots/shapes.parquet")).unwrap();
        let mut writer = ArrowWriter::try_new(file, schema, Some(properties)).unwrap();
        writer.write(&batch).unwrap();
        writer.close().unwrap();
        let handle = crate::zarr::Root::local(&root).unwrap();
        let elements = crate::zarr::spatial::read_at(&handle, "/").unwrap();
        assert_eq!(elements.shapes().len(), 1);
        let shapes = &elements.shapes()[0];
        assert!(
            shapes
                .notices()
                .iter()
                .any(|notice| notice.contains("not finite")),
            "{:?}",
            shapes.notices()
        );
        match shapes.shape(0) {
            crate::zarr::ShapeRef::Circle { radii, .. } => {
                assert!(radii[0].is_nan(), "{radii:?}");
            }
            other => panic!("expected a circle, got {other:?}"),
        }
        crate::zarr::spatial::validate(&handle).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    fn write_test_group(root: &Path, group: &str, attributes: Value) {
        let directory = root.join(group);
        std::fs::create_dir_all(&directory).unwrap();
        let document = json!({
            "zarr_format": 3,
            "node_type": "group",
            "attributes": attributes,
        });
        std::fs::write(
            directory.join("zarr.json"),
            serde_json::to_vec(&document).unwrap(),
        )
        .unwrap();
    }

    fn test_channel() -> Channel<'static> {
        Channel {
            name: "DAPI",
            tint: [0.2, 0.4, 0.8],
            data: Intensity::new(0.0, 255.0),
            window: Intensity::new(0.0, 255.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U8(0),
            semantics: grana_volume::VoxelSemantics::Scalar,
        }
    }

    #[test]
    fn spatial_draft_table_version_moves_under_spatialdata_attrs_and_validates_without_raster() {
        let root =
            std::env::temp_dir().join(format!("grana-spatial-05-table-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut store =
            SpatialStore::create_with_format(&root, SpatialFormat::Storage05Draft).unwrap();
        store
            .shapes(&ShapesSpec {
                name: "spots-shapes".to_string(),
                kind: ShapeKind::Circles(vec![CircleRow {
                    row_id: 7,
                    center: [1.5, 2.5],
                    radius: 1.5,
                }]),
                calibration: Calibration::Declared,
            })
            .unwrap();
        store
            .table(&TableSpec {
                name: "spots-table".to_string(),
                regions: vec!["spots-shapes".to_string()],
                region_key: "region".to_string(),
                instance_key: "object".to_string(),
                rows: 1,
                columns: vec![
                    TableColumn::Categorical {
                        name: "region".to_string(),
                        categories: vec!["spots-shapes".to_string()],
                        codes: vec![0],
                    },
                    TableColumn::Integer {
                        name: "object".to_string(),
                        values: vec![7],
                    },
                    TableColumn::Numeric {
                        name: "area".to_string(),
                        values: vec![2.5],
                    },
                ],
                variables: Vec::new(),
                layers: Vec::new(),
                obsm: Vec::new(),
                uns: Vec::new(),
            })
            .unwrap();
        store.commit().unwrap();
        let metadata: Value = serde_json::from_slice(
            &std::fs::read(root.join("tables/spots-table/zarr.json")).unwrap(),
        )
        .unwrap();
        assert!(metadata["attributes"].get("version").is_none());
        assert_eq!(
            metadata["attributes"]["spatialdata_attrs"]["version"],
            json!("0.3")
        );
        let report = crate::zarr::validate_store(&root).unwrap();
        assert_eq!(report.kind(), crate::zarr::ValidationKind::SpatialData);
        assert_eq!(report.version(), "0.5");
        assert_eq!(report.images(), 0);
        assert_eq!(report.labels(), 0);
        assert_eq!(report.shapes(), 1);
        assert_eq!(report.tables(), 1);
        assert!(report.notices().is_empty(), "{:?}", report.notices());
        let handle = crate::zarr::Root::local(&root).unwrap();
        let tables = crate::zarr::tables::read_at(&handle, "/").unwrap();
        assert_eq!(tables.tables().len(), 1);
        assert_eq!(tables.tables()[0].row_count(), 1);
        assert_eq!(tables.tables()[0].region_names, vec!["spots-shapes"]);
        assert!(tables.notices().is_empty(), "{:?}", tables.notices());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn spatial_reader_skips_unknown_element_versions_with_notices() {
        let root =
            std::env::temp_dir().join(format!("grana-spatial-skip-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let levels = [Level::new(
            Extent::new(4, 3, 1),
            Spacing::new(1.0, 1.0, 1.0),
        )];
        let placement = [0.0; 3];
        let channel = test_channel();
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U8(vec![4; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let mut store = SpatialStore::create(&root).unwrap();
        let mut image = SpatialImageSpec {
            name: "known-image",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement,
            sample: VoxelFormat::U8,
            calibration: Calibration::Declared,
            orientations: [None; 3],
            fill: &fill,
            cancel: &cancel,
            progress: &mut progress,
        };
        store.image(&mut image).unwrap();
        store
            .shapes(&ShapesSpec {
                name: "known-shapes".to_string(),
                kind: ShapeKind::Circles(vec![CircleRow {
                    row_id: 7,
                    center: [1.0, 2.0],
                    radius: 1.0,
                }]),
                calibration: Calibration::Declared,
            })
            .unwrap();
        store
            .points(&PointsSpec {
                name: "known-points".to_string(),
                rows: vec![PointRow {
                    row_id: 8,
                    position: [1.0, 2.0, 3.0],
                }],
                calibration: Calibration::Declared,
            })
            .unwrap();
        store
            .table(&TableSpec {
                name: "known-table".to_string(),
                regions: vec!["known-shapes".to_string()],
                region_key: "region".to_string(),
                instance_key: "object".to_string(),
                rows: 1,
                columns: vec![
                    TableColumn::Categorical {
                        name: "region".to_string(),
                        categories: vec!["known-shapes".to_string()],
                        codes: vec![0],
                    },
                    TableColumn::Integer {
                        name: "object".to_string(),
                        values: vec![7],
                    },
                ],
                variables: Vec::new(),
                layers: Vec::new(),
                obsm: Vec::new(),
                uns: Vec::new(),
            })
            .unwrap();
        store.commit().unwrap();
        write_test_group(
            &root,
            "images/future-image",
            json!({
                "ome": { "version": "0.5-dev-spatialdata", "multiscales": [] },
                "spatialdata_attrs": { "version": "9.9" },
            }),
        );
        write_test_group(
            &root,
            "shapes/future-shapes",
            json!({
                "encoding-type": "ngff:shapes",
                "axes": ["x", "y"],
                "spatialdata_attrs": { "version": "9.9" },
            }),
        );
        write_test_group(
            &root,
            "points/future-points",
            json!({
                "encoding-type": "ngff:points",
                "axes": ["x", "y"],
                "spatialdata_attrs": { "version": "9.9" },
            }),
        );
        write_test_group(
            &root,
            "tables/future-table",
            json!({
                "encoding-type": "anndata",
                "encoding-version": "0.1.0",
                "spatialdata-encoding-type": "ngff:regions_table",
                "version": "9.9",
                "region": null,
                "region_key": null,
                "instance_key": null,
            }),
        );
        crate::zarr::consolidate::refresh(&root).unwrap();
        let report = crate::zarr::validate_store(&root).unwrap();
        assert_eq!(report.kind(), crate::zarr::ValidationKind::SpatialData);
        assert_eq!(report.version(), "0.4");
        assert_eq!(report.images(), 1);
        assert_eq!(report.shapes(), 1);
        assert_eq!(report.points(), 1);
        assert_eq!(report.tables(), 1);
        assert_eq!(report.notices().len(), 4, "{:?}", report.notices());
        assert!(
            report
                .notices()
                .iter()
                .all(|notice| notice.contains("skipped")),
            "{:?}",
            report.notices()
        );
        let handle = crate::zarr::Root::local(&root).unwrap();
        assert_eq!(
            crate::zarr::spatial::images(&handle).unwrap(),
            vec!["known-image".to_string()]
        );
        let inventory = crate::zarr::spatial::inventory(&handle).unwrap().unwrap();
        assert_eq!(inventory.images(), &["known-image".to_string()]);
        assert_eq!(inventory.shapes(), &["known-shapes".to_string()]);
        assert_eq!(inventory.points(), &["known-points".to_string()]);
        assert_eq!(inventory.tables().len(), 1);
        assert_eq!(inventory.notices().len(), 4, "{:?}", inventory.notices());
        let elements = crate::zarr::spatial::read_at(&handle, "/").unwrap();
        assert_eq!(elements.shapes().len(), 1);
        assert_eq!(elements.points().len(), 1);
        assert_eq!(elements.notices().len(), 2, "{:?}", elements.notices());
        let tables = crate::zarr::tables::read_at(&handle, "/").unwrap();
        assert_eq!(tables.tables().len(), 1);
        assert_eq!(tables.notices().len(), 1, "{:?}", tables.notices());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn spatial_reader_accepts_numeric_and_missing_omero_labels() {
        let root =
            std::env::temp_dir().join(format!("grana-spatial-label-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let levels = [Level::new(
            Extent::new(4, 3, 1),
            Spacing::new(1.0, 1.0, 1.0),
        )];
        let channel = test_channel();
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U8(vec![4; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let mut store = SpatialStore::create(&root).unwrap();
        let mut image = SpatialImageSpec {
            name: "img",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [0.0; 3],
            sample: VoxelFormat::U8,
            calibration: Calibration::Declared,
            orientations: [None; 3],
            fill: &fill,
            cancel: &cancel,
            progress: &mut progress,
        };
        store.image(&mut image).unwrap();
        store.commit().unwrap();
        let metadata_path = root.join("images/img/zarr.json");
        let mut document: Value =
            serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
        document["attributes"]["ome"]["omero"]["channels"][0]["label"] = json!(7);
        std::fs::write(&metadata_path, serde_json::to_vec(&document).unwrap()).unwrap();
        let handle = crate::zarr::Root::local(&root).unwrap();
        let reader = crate::zarr::Image::open_spatial(handle.clone(), "/images/img").unwrap();
        assert_eq!(reader.pyramid().channels()[0].name(), "7");
        document["attributes"]["ome"]["omero"]["channels"][0]
            .as_object_mut()
            .unwrap()
            .remove("label");
        std::fs::write(&metadata_path, serde_json::to_vec(&document).unwrap()).unwrap();
        let handle = crate::zarr::Root::local(&root).unwrap();
        let reader = crate::zarr::Image::open_spatial(handle, "/images/img").unwrap();
        assert_eq!(reader.pyramid().channels()[0].name(), "0");
        let _ = std::fs::remove_dir_all(&root);
    }
}
