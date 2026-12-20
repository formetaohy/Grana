pub(crate) mod decode;

use std::collections::HashSet;

use serde_json::Value;

use crate::zarr::Error;
use crate::zarr::hcs;
use crate::zarr::naming;
use crate::zarr::root::Root;

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Number(f64),
    Text(String),
    Missing,
}

impl Cell {
    pub fn number(&self) -> Option<f64> {
        match self {
            Cell::Number(value) => Some(*value),
            Cell::Text(_) | Cell::Missing => None,
        }
    }

    pub fn finite(&self) -> Option<f64> {
        self.number().filter(|value| value.is_finite())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DataFrame {
    pub index_name: String,
    pub index: Vec<Cell>,
    pub columns: Vec<(String, Vec<Cell>)>,
}

impl DataFrame {
    pub fn rows(&self) -> usize {
        self.index.len()
    }

    pub fn column(&self, name: &str) -> Option<&[Cell]> {
        self.columns
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, values)| values.as_slice())
    }

    pub fn column_or_index(&self, name: &str) -> Option<&[Cell]> {
        if name == self.index_name {
            Some(&self.index)
        } else {
            self.column(name)
        }
    }

    pub fn names(&self) -> Vec<&str> {
        self.columns.iter().map(|(name, _)| name.as_str()).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Matrix {
    Dense {
        rows: usize,
        cols: usize,
        values: Vec<f64>,
    },
    Csr {
        rows: usize,
        cols: usize,
        data: Vec<f64>,
        indices: Vec<usize>,
        indptr: Vec<usize>,
    },
    Csc {
        rows: usize,
        cols: usize,
        data: Vec<f64>,
        indices: Vec<usize>,
        indptr: Vec<usize>,
    },
}

impl Matrix {
    pub fn rows(&self) -> usize {
        match self {
            Matrix::Dense { rows, .. } | Matrix::Csr { rows, .. } | Matrix::Csc { rows, .. } => {
                *rows
            }
        }
    }

    pub fn cols(&self) -> usize {
        match self {
            Matrix::Dense { cols, .. } | Matrix::Csr { cols, .. } | Matrix::Csc { cols, .. } => {
                *cols
            }
        }
    }

    pub fn value(&self, row: usize, col: usize) -> f64 {
        match self {
            Matrix::Dense { cols, values, .. } => values[row * cols + col],
            Matrix::Csr {
                data,
                indices,
                indptr,
                ..
            } => {
                let span = &indices[indptr[row]..indptr[row + 1]];
                match span.iter().position(|held| *held == col) {
                    Some(slot) => data[indptr[row] + slot],
                    None => 0.0,
                }
            }
            Matrix::Csc {
                data,
                indices,
                indptr,
                ..
            } => {
                let span = &indices[indptr[col]..indptr[col + 1]];
                match span.iter().position(|held| *held == row) {
                    Some(slot) => data[indptr[col] + slot],
                    None => 0.0,
                }
            }
        }
    }

    pub fn column(&self, col: usize) -> Vec<f64> {
        match self {
            Matrix::Dense { rows, cols, values } => {
                (0..*rows).map(|row| values[row * cols + col]).collect()
            }
            Matrix::Csr { .. } => (0..self.rows()).map(|row| self.value(row, col)).collect(),
            Matrix::Csc {
                rows,
                data,
                indices,
                indptr,
                ..
            } => {
                let mut values = vec![0.0; *rows];
                for slot in indptr[col]..indptr[col + 1] {
                    values[indices[slot]] = data[slot];
                }
                values
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Raw {
    pub x: Matrix,
    pub var: DataFrame,
    pub varm: Vec<(String, Embed)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Embed {
    Matrix(Matrix),
    Frame(DataFrame),
}

impl Embed {
    pub fn rows(&self) -> usize {
        match self {
            Embed::Matrix(matrix) => matrix.rows(),
            Embed::Frame(frame) => frame.rows(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Uns {
    Text(String),
    Number(f64),
    Boolean(bool),
    Texts(Vec<String>),
    Numbers(Vec<f64>),
    Booleans(Vec<bool>),
    Mapping(Vec<(String, Uns)>),
}

#[derive(Clone, Debug)]
pub struct Table {
    pub name: String,
    pub kind: Option<String>,
    pub region_names: Vec<String>,
    pub region_paths: Vec<String>,
    pub region_key: Option<String>,
    pub instance_key: Option<String>,
    pub obs: DataFrame,
    pub var: DataFrame,
    pub x: Option<Matrix>,
    pub layers: Vec<(String, Matrix)>,
    pub obsm: Vec<(String, Embed)>,
    pub varm: Vec<(String, Embed)>,
    pub varp: Vec<(String, Matrix)>,
    pub obsp: Vec<(String, Matrix)>,
    pub uns: Vec<(String, Uns)>,
    pub raw: Option<Raw>,
}

impl Table {
    pub fn row_count(&self) -> usize {
        self.obs.rows()
    }

    pub fn annotates(&self) -> bool {
        !self.region_names.is_empty() || !self.region_paths.is_empty()
    }

    pub fn x_column(&self, name: &str) -> Option<Vec<f64>> {
        let matrix = self.x.as_ref()?;
        let slot = self
            .var
            .index
            .iter()
            .position(|cell| matches!(cell, Cell::Text(text) if text == name))?;
        Some(matrix.column(slot))
    }

    pub fn region_values(&self) -> Option<&[Cell]> {
        let key = self.region_key.as_deref()?;
        self.obs.column(key)
    }

    pub fn instance_column(&self) -> Option<&[Cell]> {
        let key = self.instance_key.as_deref()?;
        self.obs.column_or_index(key)
    }

    pub fn instance_values(&self) -> Option<Vec<Cell>> {
        self.instance_column().map(<[Cell]>::to_vec)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Tables {
    tables: Vec<Table>,
    notices: Vec<String>,
}

impl Tables {
    pub fn empty() -> Self {
        Self {
            tables: Vec::new(),
            notices: Vec::new(),
        }
    }

    pub fn tables(&self) -> &[Table] {
        &self.tables
    }

    pub fn get(&self, name: &str) -> Option<&Table> {
        self.tables.iter().find(|table| table.name == name)
    }

    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    pub fn notices(&self) -> &[String] {
        &self.notices
    }
}

pub(crate) fn read_at(root: &Root, group: &str) -> Result<Tables, Error> {
    crate::zarr::spatial::validate_namespace(root, group)?;
    let tables_group = hcs::join(group, "tables");
    recover(root, &tables_group)?;
    if !decode::present(root, &tables_group)? {
        return Ok(Tables::empty());
    }
    let origin = root.tag(&tables_group);
    let attributes = decode::attributes(root, &tables_group)?;
    let names: Vec<String> = match attributes.get("tables").and_then(Value::as_array) {
        Some(list) => list
            .iter()
            .map(|name| {
                name.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| decode::metadata_error(&origin, "a table name is not a string"))
            })
            .collect::<Result<Vec<_>, Error>>()?,
        None if attributes.contains_key("tables") => {
            return Err(decode::metadata_error(
                &origin,
                "the tables group lists its tables as neither a list",
            ));
        }
        None => {
            let Some(found) = decode::children(root, &tables_group)? else {
                return Err(decode::metadata_error(
                    &origin,
                    format!(
                        "the remote tables group cannot be enumerated without consolidated metadata, a table list, a grana manifest or a server listing; write consolidated metadata or a grana manifest beside the dataset, or open an s3:// location that supports listing, or select explicit tables with {}",
                        root.selection_hint(&tables_group)
                    ),
                ));
            };
            if found.is_empty() {
                return Err(decode::metadata_error(
                    &origin,
                    "the tables group lists no table",
                ));
            }
            found
        }
    };
    for name in &names {
        named(&origin, name)?;
    }
    if names
        .iter()
        .enumerate()
        .any(|(slot, name)| names[..slot].iter().any(|held| held == name))
    {
        return Err(decode::metadata_error(
            &origin,
            "the tables group names a table twice",
        ));
    }
    let mut tables = Vec::with_capacity(names.len());
    let mut notices = Vec::new();
    for name in &names {
        tables.push(table(root, group, &tables_group, name, &mut notices)?);
    }
    Ok(Tables { tables, notices })
}

fn named(origin: &str, name: &str) -> Result<(), Error> {
    if !naming::valid(name) {
        return Err(decode::metadata_error(
            origin,
            format!("the table `{name}` is not a valid SpatialData name"),
        ));
    }
    Ok(())
}

fn recover(root: &Root, group: &str) -> Result<(), Error> {
    let Some(path) = root.path() else {
        return Ok(());
    };
    grana_file::recover_inside(&path.join(group.trim_start_matches('/'))).map_err(|error| {
        Error::Open {
            path: root.tag(group),
            detail: format!("failed to recover the tables: {error}"),
        }
    })
}

fn table(
    root: &Root,
    image_group: &str,
    tables_group: &str,
    name: &str,
    notices: &mut Vec<String>,
) -> Result<Table, Error> {
    let group = hcs::join(tables_group, name);
    let origin = root.tag(&group);
    let attributes = decode::attributes(root, &group)?;
    let storage04 = crate::zarr::spatial::storage04(root)?;
    let encoding = attributes
        .get("encoding-type")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            decode::metadata_error(
                &origin,
                format!("the table `{name}` names no encoding type"),
            )
        })?;
    if encoding != "anndata" {
        return Err(Error::Unsupported {
            path: origin.clone(),
            detail: format!("the table `{name}` is encoded as `{encoding}`, not anndata"),
        });
    }
    let kind = attributes
        .get("type")
        .and_then(Value::as_str)
        .map(str::to_string);
    let regions = if storage04 {
        if attributes
            .get("spatialdata-encoding-type")
            .and_then(Value::as_str)
            != Some("ngff:regions_table")
        {
            return Err(decode::metadata_error(
                &origin,
                "the table carries no ngff:regions_table marker",
            ));
        }
        if attributes.get("version").and_then(Value::as_str) != Some("0.2") {
            return Err(decode::metadata_error(
                &origin,
                "the spatial table is not version 0.2",
            ));
        }
        if attributes.contains_key("coordinateTransformations") {
            return Err(decode::metadata_error(
                &origin,
                "a table carries coordinate transformations",
            ));
        }
        spatial_regions(&attributes, &origin)?
    } else {
        let (mut region_name, region_path) = region_of(&attributes, image_group, tables_group);
        let mut region_key = attributes
            .get("region_key")
            .and_then(Value::as_str)
            .map(str::to_string);
        let mut instance_key = attributes
            .get("instance_key")
            .and_then(Value::as_str)
            .map(str::to_string);
        if region_name.is_none() && region_path.is_none()
            || region_key.is_none()
            || instance_key.is_none()
        {
            for (key, value) in decode::text_attributes(root, &group, "uns/spatialdata_attrs")? {
                match key.as_str() {
                    "region" if region_name.is_none() && region_path.is_none() => {
                        region_name = Some(value)
                    }
                    "region_key" if region_key.is_none() => region_key = Some(value),
                    "instance_key" if instance_key.is_none() => instance_key = Some(value),
                    _ => {}
                }
            }
        }
        TableRegions {
            names: region_name.into_iter().collect::<Vec<_>>(),
            paths: region_path.into_iter().collect::<Vec<_>>(),
            region_key,
            instance_key,
        }
    };
    let region_names = regions.names;
    let region_paths = regions.paths;
    let region_key = regions.region_key;
    let instance_key = regions.instance_key;
    let obs = decode::frame(root, &group, "obs")?;
    let var = decode::frame(root, &group, "var")?;
    if storage04 {
        validate_frame_names(&origin, "obs", &obs)?;
        validate_frame_names(&origin, "var", &var)?;
        validate_bindings(
            root,
            &group,
            &origin,
            &obs,
            &region_names,
            region_key.as_deref(),
            instance_key.as_deref(),
        )?;
    }
    let rows = obs.rows();
    let vars = var.rows();
    let x = if decode::present(root, &hcs::join(&group, "X"))? {
        match optional_decode(notices, name, "X", decode::matrix(root, &group, "X"))? {
            Some(matrix) => {
                agree(&origin, "X", matrix.rows(), rows)?;
                agree(&origin, "X", matrix.cols(), vars)?;
                Some(matrix)
            }
            None => None,
        }
    } else {
        None
    };
    let mut layers = Vec::new();
    for entry in decode::mapping_entries(root, &group, "layers")? {
        let key = entry.key();
        let child = entry.child();
        if storage04 {
            validate_mapping_key(&origin, "layers", key)?;
        }
        let what = format!("layers/{key}");
        let Some(matrix) = optional_decode(
            notices,
            name,
            &what,
            decode::matrix(root, &group, &format!("layers/{child}")),
        )?
        else {
            continue;
        };
        agree(&origin, &what, matrix.rows(), rows)?;
        agree(&origin, &what, matrix.cols(), vars)?;
        layers.push((key.to_string(), matrix));
    }
    let mut obsm = Vec::new();
    for entry in decode::mapping_entries(root, &group, "obsm")? {
        let key = entry.key();
        let child = entry.child();
        if storage04 {
            validate_mapping_key(&origin, "obsm", key)?;
        }
        let what = format!("obsm/{key}");
        let Some(embed) = optional_decode(
            notices,
            name,
            &what,
            decode::embed(root, &group, &format!("obsm/{child}")),
        )?
        else {
            continue;
        };
        if embed.rows() != rows {
            return Err(decode::metadata_error(
                &origin,
                format!(
                    "the obsm entry `{key}` holds {} rows for {rows} observations",
                    embed.rows()
                ),
            ));
        }
        obsm.push((key.to_string(), embed));
    }
    let mut varm = Vec::new();
    for entry in decode::mapping_entries(root, &group, "varm")? {
        let key = entry.key();
        let child = entry.child();
        if storage04 {
            validate_mapping_key(&origin, "varm", key)?;
        }
        let what = format!("varm/{key}");
        let Some(embed) = optional_decode(
            notices,
            name,
            &what,
            decode::embed(root, &group, &format!("varm/{child}")),
        )?
        else {
            continue;
        };
        if embed.rows() != vars {
            return Err(decode::metadata_error(
                &origin,
                format!(
                    "the varm entry `{key}` holds {} rows for {vars} variables",
                    embed.rows()
                ),
            ));
        }
        varm.push((key.to_string(), embed));
    }
    let mut varp = Vec::new();
    for entry in decode::mapping_entries(root, &group, "varp")? {
        let key = entry.key();
        let child = entry.child();
        if storage04 {
            validate_mapping_key(&origin, "varp", key)?;
        }
        let what = format!("varp/{key}");
        let Some(matrix) = optional_decode(
            notices,
            name,
            &what,
            decode::matrix(root, &group, &format!("varp/{child}")),
        )?
        else {
            continue;
        };
        agree(&origin, &what, matrix.rows(), vars)?;
        agree(&origin, &what, matrix.cols(), vars)?;
        varp.push((key.to_string(), matrix));
    }
    let mut obsp = Vec::new();
    for entry in decode::mapping_entries(root, &group, "obsp")? {
        let key = entry.key();
        let child = entry.child();
        if storage04 {
            validate_mapping_key(&origin, "obsp", key)?;
        }
        let what = format!("obsp/{key}");
        let Some(matrix) = optional_decode(
            notices,
            name,
            &what,
            decode::matrix(root, &group, &format!("obsp/{child}")),
        )?
        else {
            continue;
        };
        agree(&origin, &what, matrix.rows(), rows)?;
        agree(&origin, &what, matrix.cols(), rows)?;
        obsp.push((key.to_string(), matrix));
    }
    let uns = decode::uns(root, &group, name, notices)?;
    if storage04 {
        for (key, _) in &uns {
            validate_mapping_key(&origin, "uns", key)?;
        }
    }
    let raw = match read_raw(root, &group, name, notices)? {
        Some(raw) => {
            agree(&origin, "raw/X", raw.x.rows(), rows)?;
            agree(&origin, "raw/var", raw.var.rows(), raw.x.cols())?;
            Some(raw)
        }
        None => None,
    };
    Ok(Table {
        name: name.to_string(),
        kind,
        region_names,
        region_paths,
        region_key,
        instance_key,
        obs,
        var,
        x,
        layers,
        obsm,
        varm,
        varp,
        obsp,
        uns,
        raw,
    })
}

fn optional_decode<T>(
    notices: &mut Vec<String>,
    table: &str,
    what: &str,
    result: Result<T, Error>,
) -> Result<Option<T>, Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::Unsupported { detail, .. }) => {
            notices.push(format!("table `{table}` skipped {what}: {detail}"));
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn read_raw(
    root: &Root,
    group: &str,
    table: &str,
    notices: &mut Vec<String>,
) -> Result<Option<Raw>, Error> {
    let path = hcs::join(group, "raw");
    if !decode::present(root, &path)? {
        return Ok(None);
    }
    let origin = root.tag(&path);
    let attributes = decode::attributes(root, &path)?;
    let encoding = attributes
        .get("encoding-type")
        .and_then(Value::as_str)
        .unwrap_or("");
    if encoding != "raw" {
        notices.push(format!(
            "table `{table}` skipped raw: encoded as `{encoding}`"
        ));
        return Ok(None);
    }
    if !decode::present(root, &hcs::join(&path, "X"))? {
        return Err(decode::metadata_error(
            &origin,
            "the raw slot names no X matrix",
        ));
    }
    if !decode::present(root, &hcs::join(&path, "var"))? {
        return Err(decode::metadata_error(
            &origin,
            "the raw slot names no var frame",
        ));
    }
    let var = decode::frame(root, &path, "var")?;
    let Some(x) = optional_decode(notices, table, "raw/X", decode::matrix(root, &path, "X"))?
    else {
        return Ok(None);
    };
    let mut varm = Vec::new();
    for entry in decode::mapping_entries(root, &path, "varm")? {
        let key = entry.key();
        let child = entry.child();
        let what = format!("raw/varm/{key}");
        let Some(embed) = optional_decode(
            notices,
            table,
            &what,
            decode::embed(root, &path, &format!("varm/{child}")),
        )?
        else {
            continue;
        };
        agree(&origin, &what, embed.rows(), var.rows())?;
        varm.push((key.to_string(), embed));
    }
    Ok(Some(Raw { x, var, varm }))
}

struct TableRegions {
    names: Vec<String>,
    paths: Vec<String>,
    region_key: Option<String>,
    instance_key: Option<String>,
}

fn spatial_regions(
    attributes: &serde_json::Map<String, Value>,
    origin: &str,
) -> Result<TableRegions, Error> {
    for key in ["region", "region_key", "instance_key"] {
        if !attributes.contains_key(key) {
            return Err(decode::metadata_error(
                origin,
                format!("the spatial table names no `{key}` attribute"),
            ));
        }
    }
    let region = attributes.get("region").expect("the key was checked");
    let (names, annotates) = match region {
        Value::Null => (Vec::new(), false),
        Value::String(name) => (vec![checked_region(origin, name)?], true),
        Value::Array(entries) => {
            let mut names = Vec::with_capacity(entries.len());
            for entry in entries {
                let name = entry.as_str().ok_or_else(|| {
                    decode::metadata_error(origin, "a spatial table region name is not a string")
                })?;
                let name = checked_region(origin, name)?;
                if names.contains(&name) {
                    return Err(decode::metadata_error(
                        origin,
                        format!("the spatial table names the region `{name}` twice"),
                    ));
                }
                names.push(name);
            }
            (names, true)
        }
        _ => {
            return Err(decode::metadata_error(
                origin,
                "the spatial table region is neither a name, a list of names nor null",
            ));
        }
    };
    let region_key = optional_key(attributes.get("region_key"), origin, "region_key")?;
    let instance_key = optional_key(attributes.get("instance_key"), origin, "instance_key")?;
    if annotates != region_key.is_some() || annotates != instance_key.is_some() {
        return Err(decode::metadata_error(
            origin,
            "the region, region_key and instance_key attributes are not all null or all set",
        ));
    }
    Ok(TableRegions {
        names,
        paths: Vec::new(),
        region_key,
        instance_key,
    })
}

fn checked_region(origin: &str, name: &str) -> Result<String, Error> {
    if !naming::valid(name) {
        return Err(decode::metadata_error(
            origin,
            format!("the region `{name}` is not a valid SpatialData name"),
        ));
    }
    Ok(name.to_string())
}

fn optional_key(value: Option<&Value>, origin: &str, key: &str) -> Result<Option<String>, Error> {
    match value {
        Some(Value::Null) => Ok(None),
        Some(Value::String(name)) if !name.is_empty() => Ok(Some(name.clone())),
        Some(Value::String(_)) => Err(decode::metadata_error(
            origin,
            format!("the spatial table `{key}` is empty"),
        )),
        Some(_) => Err(decode::metadata_error(
            origin,
            format!("the spatial table `{key}` is not a string or null"),
        )),
        None => Ok(None),
    }
}

fn validate_frame_names(origin: &str, slot: &str, frame: &DataFrame) -> Result<(), Error> {
    let mut seen = HashSet::new();
    for (name, _) in &frame.columns {
        if name == "_index" || !naming::valid(name) {
            return Err(decode::metadata_error(
                origin,
                format!("the `{slot}` column `{name}` is not a valid SpatialData name"),
            ));
        }
        if !seen.insert(naming::fold(name)) {
            return Err(decode::metadata_error(
                origin,
                format!("the `{slot}` frame names the column `{name}` twice"),
            ));
        }
    }
    Ok(())
}

fn validate_mapping_key(origin: &str, slot: &str, key: &str) -> Result<(), Error> {
    if !naming::valid(key) {
        return Err(decode::metadata_error(
            origin,
            format!("the `{slot}` key `{key}` is not a valid SpatialData name"),
        ));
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

fn validate_bindings(
    root: &Root,
    group: &str,
    origin: &str,
    obs: &DataFrame,
    region_names: &[String],
    region_key: Option<&str>,
    instance_key: Option<&str>,
) -> Result<(), Error> {
    let region_key = match region_key {
        Some(key) => key,
        None => {
            if let Some(copy) = decode::copy_attributes(root, group, "uns/spatialdata_attrs")? {
                let copy_region = copy.get("region").and_then(Value::as_str);
                if copy_region.is_some()
                    || copy.get("region_key").is_some_and(|value| !value.is_null())
                    || copy
                        .get("instance_key")
                        .is_some_and(|value| !value.is_null())
                {
                    return Err(decode::metadata_error(
                        origin,
                        "the spatialdata_attrs copy is set on an unannotated table",
                    ));
                }
            }
            return Ok(());
        }
    };
    let instance_key = instance_key.expect("the spatial table sets both keys");
    let encoding = decode::column_encoding(root, &hcs::join(group, "obs"), region_key)?;
    if encoding != "categorical" {
        return Err(decode::metadata_error(
            origin,
            format!("the `region_key` column `{region_key}` is not categorical"),
        ));
    }
    let regions = obs.column(region_key).ok_or_else(|| {
        decode::metadata_error(
            origin,
            format!("the `obs` frame carries no `{region_key}` column"),
        )
    })?;
    let instances = obs.column_or_index(instance_key).ok_or_else(|| {
        decode::metadata_error(
            origin,
            format!("the `obs` frame carries no `{instance_key}` column"),
        )
    })?;
    let expected = region_names.iter().cloned().collect::<HashSet<_>>();
    let mut observed = HashSet::new();
    let mut pairs = HashSet::new();
    for row in 0..obs.rows() {
        let region = match &regions[row] {
            Cell::Text(text) if !text.is_empty() => text.clone(),
            Cell::Missing => {
                return Err(decode::metadata_error(
                    origin,
                    format!("the `region_key` column `{region_key}` misses row {row}"),
                ));
            }
            _ => {
                return Err(decode::metadata_error(
                    origin,
                    format!("the `region_key` column `{region_key}` is not text at row {row}"),
                ));
            }
        };
        let instance = cell_key(&instances[row]).ok_or_else(|| {
            decode::metadata_error(
                origin,
                format!("the `instance_key` column `{instance_key}` misses or misstates row {row}"),
            )
        })?;
        if !pairs.insert((region.clone(), instance)) {
            return Err(decode::metadata_error(
                origin,
                format!("the observation at row {row} repeats a region and instance pair"),
            ));
        }
        observed.insert(region);
    }
    if observed != expected {
        return Err(decode::metadata_error(
            origin,
            "the region_key values do not match the declared regions",
        ));
    }
    let copy = decode::copy_attributes(root, group, "uns/spatialdata_attrs")?.ok_or_else(|| {
        decode::metadata_error(
            origin,
            "an annotating spatial table carries no uns/spatialdata_attrs copy",
        )
    })?;
    let copy_names = match copy.get("region") {
        Some(Value::String(name)) => vec![name.clone()],
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| entry.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                decode::metadata_error(origin, "the spatialdata_attrs region copy is not text")
            })?,
        Some(Value::Null) | None => {
            return Err(decode::metadata_error(
                origin,
                "the spatialdata_attrs copy names no region",
            ));
        }
        Some(_) => {
            return Err(decode::metadata_error(
                origin,
                "the spatialdata_attrs region copy is not a name or list",
            ));
        }
    };
    let copy_set = copy_names.iter().cloned().collect::<HashSet<_>>();
    if copy_set != expected {
        return Err(decode::metadata_error(
            origin,
            "the spatialdata_attrs region copy disagrees with the table attributes",
        ));
    }
    if copy.get("region_key").and_then(Value::as_str) != Some(region_key) {
        return Err(decode::metadata_error(
            origin,
            "the spatialdata_attrs region_key copy disagrees with the table attributes",
        ));
    }
    if copy.get("instance_key").and_then(Value::as_str) != Some(instance_key) {
        return Err(decode::metadata_error(
            origin,
            "the spatialdata_attrs instance_key copy disagrees with the table attributes",
        ));
    }
    Ok(())
}

fn agree(origin: &str, what: &str, held: usize, expected: usize) -> Result<(), Error> {
    if held == expected {
        Ok(())
    } else {
        Err(decode::metadata_error(
            origin,
            format!("the {what} holds {held} entries where {expected} are required"),
        ))
    }
}

fn region_of(
    attributes: &serde_json::Map<String, Value>,
    image_group: &str,
    tables_group: &str,
) -> (Option<String>, Option<String>) {
    match attributes.get("region") {
        Some(Value::String(name)) if !name.is_empty() => (Some(name.clone()), None),
        Some(Value::Object(region)) => match region.get("path").and_then(Value::as_str) {
            Some(stored) if !stored.is_empty() => {
                (None, resolve(image_group, tables_group, stored))
            }
            _ => (None, None),
        },
        _ => (None, None),
    }
}

fn resolve(image_group: &str, tables_group: &str, stored: &str) -> Option<String> {
    if stored.starts_with('/') || stored.contains('\\') {
        return None;
    }
    let mut parts: Vec<&str> = tables_group
        .trim_matches('/')
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for part in stored.trim_matches('/').split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            held => parts.push(held),
        }
    }
    let resolved = parts.join("/");
    let base = image_group.trim_matches('/');
    if base.is_empty() {
        return Some(resolved);
    }
    resolved
        .strip_prefix(&format!("{base}/"))
        .map(str::to_string)
        .or_else(|| (resolved == base).then(String::new))
}
