pub(crate) mod decode;

use std::collections::HashSet;
use std::ops::Range;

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
struct RawSchema {
    x: decode::MatrixSchema,
    var: decode::FrameSchema,
    varm: Vec<(String, decode::EmbedSchema)>,
}

#[derive(Clone)]
pub struct Table {
    root: Root,
    group: String,
    pub name: String,
    pub kind: Option<String>,
    pub region_names: Vec<String>,
    pub region_paths: Vec<String>,
    pub region_key: Option<String>,
    pub instance_key: Option<String>,
    obs: decode::FrameSchema,
    var: decode::FrameSchema,
    x: Option<decode::MatrixSchema>,
    layers: Vec<(String, decode::MatrixSchema)>,
    obsm: Vec<(String, decode::EmbedSchema)>,
    varm: Vec<(String, decode::EmbedSchema)>,
    varp: Vec<(String, decode::MatrixSchema)>,
    obsp: Vec<(String, decode::MatrixSchema)>,
    uns: Vec<String>,
    raw: Option<RawSchema>,
}

impl Table {
    pub fn row_count(&self) -> usize {
        self.obs.rows
    }

    pub fn var_count(&self) -> usize {
        self.var.rows
    }

    pub fn annotates(&self) -> bool {
        !self.region_names.is_empty() || !self.region_paths.is_empty()
    }

    pub fn obs_columns(&self) -> Vec<&str> {
        self.obs.column_names()
    }

    pub fn var_columns(&self) -> Vec<&str> {
        self.var.column_names()
    }

    pub fn obs_index_name(&self) -> &str {
        &self.obs.index_name
    }

    pub fn var_index_name(&self) -> &str {
        &self.var.index_name
    }

    pub fn x_shape(&self) -> Option<(usize, usize)> {
        self.x.as_ref().map(|matrix| (matrix.rows, matrix.cols))
    }

    pub fn layer_names(&self) -> Vec<&str> {
        self.layers.iter().map(|(key, _)| key.as_str()).collect()
    }

    pub fn obsm_names(&self) -> Vec<&str> {
        self.obsm.iter().map(|(key, _)| key.as_str()).collect()
    }

    pub fn varm_names(&self) -> Vec<&str> {
        self.varm.iter().map(|(key, _)| key.as_str()).collect()
    }

    pub fn varp_names(&self) -> Vec<&str> {
        self.varp.iter().map(|(key, _)| key.as_str()).collect()
    }

    pub fn obsp_names(&self) -> Vec<&str> {
        self.obsp.iter().map(|(key, _)| key.as_str()).collect()
    }

    pub fn uns_names(&self) -> Vec<&str> {
        self.uns.iter().map(String::as_str).collect()
    }

    pub fn obs_has_column(&self, name: &str) -> bool {
        name == self.obs.index_name || self.obs.columns.iter().any(|column| column.name == name)
    }

    pub fn read_obs(
        &self,
        columns: Option<&[&str]>,
        rows: Range<usize>,
    ) -> Result<DataFrame, Error> {
        decode::frame_page(&self.root, &self.obs, columns, rows)
    }

    pub fn read_var(
        &self,
        columns: Option<&[&str]>,
        rows: Range<usize>,
    ) -> Result<DataFrame, Error> {
        decode::frame_page(&self.root, &self.var, columns, rows)
    }

    pub fn read_obs_column(
        &self,
        name: &str,
        rows: Range<usize>,
    ) -> Result<Option<Vec<Cell>>, Error> {
        if name == self.obs.index_name {
            return Ok(Some(self.read_obs(Some(&[]), rows)?.index));
        }
        if !self.obs.columns.iter().any(|column| column.name == name) {
            return Ok(None);
        }
        let page = self.read_obs(Some(&[name]), rows)?;
        Ok(page.column(name).map(<[Cell]>::to_vec))
    }

    pub fn instance_values(&self) -> Result<Option<Vec<Cell>>, Error> {
        let Some(key) = self.instance_key.as_deref() else {
            return Ok(None);
        };
        self.read_obs_column(key, 0..self.row_count())
    }

    pub fn region_values(&self) -> Result<Option<Vec<Cell>>, Error> {
        let Some(key) = self.region_key.as_deref() else {
            return Ok(None);
        };
        self.read_obs_column(key, 0..self.row_count())
    }

    pub fn x_column(&self, name: &str) -> Result<Option<Vec<f64>>, Error> {
        let Some(matrix) = &self.x else {
            return Ok(None);
        };
        let index = self.read_var(Some(&[]), 0..self.var.rows)?.index;
        let Some(slot) = index
            .iter()
            .position(|cell| matches!(cell, Cell::Text(text) if text == name))
        else {
            return Ok(None);
        };
        let page = decode::matrix_page(&self.root, matrix, 0..matrix.rows, Some(&[slot]))?;
        Ok(Some(page.column(0)))
    }

    pub fn read_x(
        &self,
        rows: Range<usize>,
        columns: Option<&[usize]>,
    ) -> Result<Option<Matrix>, Error> {
        self.x
            .as_ref()
            .map(|matrix| decode::matrix_page(&self.root, matrix, rows, columns))
            .transpose()
    }

    pub fn read_layer(
        &self,
        key: &str,
        rows: Range<usize>,
        columns: Option<&[usize]>,
    ) -> Result<Option<Matrix>, Error> {
        self.layers
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, matrix)| decode::matrix_page(&self.root, matrix, rows, columns))
            .transpose()
    }

    pub fn read_obsm(
        &self,
        key: &str,
        rows: Range<usize>,
        columns: Option<&[usize]>,
    ) -> Result<Option<Embed>, Error> {
        self.obsm
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, embed)| decode::embed_page(&self.root, embed, rows, columns))
            .transpose()
    }

    pub fn read_varm(
        &self,
        key: &str,
        rows: Range<usize>,
        columns: Option<&[usize]>,
    ) -> Result<Option<Embed>, Error> {
        self.varm
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, embed)| decode::embed_page(&self.root, embed, rows, columns))
            .transpose()
    }

    pub fn read_varp(
        &self,
        key: &str,
        rows: Range<usize>,
        columns: Option<&[usize]>,
    ) -> Result<Option<Matrix>, Error> {
        self.varp
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, matrix)| decode::matrix_page(&self.root, matrix, rows, columns))
            .transpose()
    }

    pub fn read_obsp(
        &self,
        key: &str,
        rows: Range<usize>,
        columns: Option<&[usize]>,
    ) -> Result<Option<Matrix>, Error> {
        self.obsp
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, matrix)| decode::matrix_page(&self.root, matrix, rows, columns))
            .transpose()
    }

    pub fn read_uns(&self) -> Result<Vec<(String, Uns)>, Error> {
        let mut notices = Vec::new();
        decode::uns(&self.root, &self.group, &self.name, &mut notices)
    }

    pub fn read_raw_x(
        &self,
        rows: Range<usize>,
        columns: Option<&[usize]>,
    ) -> Result<Option<Matrix>, Error> {
        self.raw
            .as_ref()
            .map(|raw| decode::matrix_page(&self.root, &raw.x, rows, columns))
            .transpose()
    }

    pub fn read_raw_var(
        &self,
        columns: Option<&[&str]>,
        rows: Range<usize>,
    ) -> Result<Option<DataFrame>, Error> {
        self.raw
            .as_ref()
            .map(|raw| decode::frame_page(&self.root, &raw.var, columns, rows))
            .transpose()
    }

    pub fn read_raw_varm(
        &self,
        key: &str,
        rows: Range<usize>,
        columns: Option<&[usize]>,
    ) -> Result<Option<Embed>, Error> {
        self.raw
            .as_ref()
            .and_then(|raw| {
                raw.varm
                    .iter()
                    .find(|(name, _)| name == key)
                    .map(|(_, embed)| decode::embed_page(&self.root, embed, rows, columns))
            })
            .transpose()
    }

    pub fn estimated_bytes(&self) -> u64 {
        let mut total = self
            .obs
            .estimate_bytes()
            .saturating_add(self.var.estimate_bytes());
        if let Some(x) = &self.x {
            total = total.saturating_add(x.estimate_bytes());
        }
        for (_, matrix) in &self.layers {
            total = total.saturating_add(matrix.estimate_bytes());
        }
        for (_, embed) in &self.obsm {
            total = total.saturating_add(embed.estimate_bytes());
        }
        for (_, embed) in &self.varm {
            total = total.saturating_add(embed.estimate_bytes());
        }
        for (_, matrix) in &self.varp {
            total = total.saturating_add(matrix.estimate_bytes());
        }
        for (_, matrix) in &self.obsp {
            total = total.saturating_add(matrix.estimate_bytes());
        }
        if let Some(raw) = &self.raw {
            total = total
                .saturating_add(raw.x.estimate_bytes())
                .saturating_add(raw.var.estimate_bytes());
            for (_, embed) in &raw.varm {
                total = total.saturating_add(embed.estimate_bytes());
            }
        }
        total
    }

    fn summary(&self) -> TableSummary {
        TableSummary {
            name: self.name.clone(),
            rows: self.row_count(),
            vars: self.var_count(),
            obs_columns: self.obs_columns().into_iter().map(str::to_string).collect(),
            var_columns: self.var_columns().into_iter().map(str::to_string).collect(),
            x: self.x_shape(),
            estimated_bytes: self.estimated_bytes(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TableSummary {
    pub(crate) name: String,
    pub(crate) rows: usize,
    pub(crate) vars: usize,
    pub(crate) obs_columns: Vec<String>,
    pub(crate) var_columns: Vec<String>,
    pub(crate) x: Option<(usize, usize)>,
    pub(crate) estimated_bytes: u64,
}

#[derive(Clone, Default)]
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

fn list_names(root: &Root, group: &str) -> Result<Vec<String>, Error> {
    let tables_group = hcs::join(group, "tables");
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
    Ok(names)
}

pub(crate) fn read_at(root: &Root, group: &str) -> Result<Tables, Error> {
    crate::zarr::spatial::validate_namespace(root, group)?;
    let tables_group = hcs::join(group, "tables");
    recover(root, &tables_group)?;
    if !decode::present(root, &tables_group)? {
        return Ok(Tables::empty());
    }
    let names = list_names(root, group)?;
    let mut tables = Vec::with_capacity(names.len());
    let mut notices = Vec::new();
    for name in &names {
        match table(root, group, &tables_group, name, &mut notices, true) {
            Ok(table) => tables.push(table),
            Err(Error::Unsupported { detail, .. }) => {
                notices.push(format!("table `{name}` skipped: {detail}"));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(Tables { tables, notices })
}

pub(crate) fn summaries(
    root: &Root,
    group: &str,
) -> Result<(Vec<TableSummary>, Vec<String>), Error> {
    crate::zarr::spatial::validate_namespace(root, group)?;
    let tables_group = hcs::join(group, "tables");
    recover(root, &tables_group)?;
    if !decode::present(root, &tables_group)? {
        return Ok((Vec::new(), Vec::new()));
    }
    let names = list_names(root, group)?;
    let mut notices = Vec::new();
    let mut summaries = Vec::with_capacity(names.len());
    for name in &names {
        match table(root, group, &tables_group, name, &mut notices, false) {
            Ok(table) => summaries.push(table.summary()),
            Err(Error::Unsupported { detail, .. }) => {
                notices.push(format!("table `{name}` skipped: {detail}"));
            }
            Err(error) => return Err(error),
        }
    }
    Ok((summaries, notices))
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
    validate: bool,
) -> Result<Table, Error> {
    let group = hcs::join(tables_group, name);
    let origin = root.tag(&group);
    let attributes = decode::attributes(root, &group)?;
    let storage04 = crate::zarr::spatial::spatial_standard(root)?;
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
            return Err(Error::Unsupported {
                path: origin.clone(),
                detail: format!("the table `{name}` carries no ngff:regions_table marker"),
            });
        }
        let version = attributes
            .get("version")
            .and_then(Value::as_str)
            .or_else(|| {
                attributes
                    .get("spatialdata_attrs")
                    .and_then(Value::as_object)
                    .and_then(|attrs| attrs.get("version"))
                    .and_then(Value::as_str)
            });
        if !matches!(version, Some("0.2" | "0.3")) {
            return Err(Error::Unsupported {
                path: origin.clone(),
                detail: format!(
                    "the spatial table `{name}` uses version `{}`, which is not supported",
                    version.unwrap_or("missing")
                ),
            });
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
    let obs = decode::frame_schema(root, &group, "obs")?;
    let var = decode::frame_schema(root, &group, "var")?;
    if storage04 {
        validate_frame_names(&origin, "obs", &obs)?;
        validate_frame_names(&origin, "var", &var)?;
    }
    let rows = obs.rows;
    let vars = var.rows;
    let x = if decode::present(root, &hcs::join(&group, "X"))? {
        match optional_decode(notices, name, "X", decode::matrix_schema(root, &group, "X"))? {
            Some(matrix) => {
                agree(&origin, "X", matrix.rows, rows)?;
                agree(&origin, "X", matrix.cols, vars)?;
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
            decode::matrix_schema(root, &group, &format!("layers/{child}")),
        )?
        else {
            continue;
        };
        agree(&origin, &what, matrix.rows, rows)?;
        agree(&origin, &what, matrix.cols, vars)?;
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
            decode::embed_schema(root, &group, &format!("obsm/{child}")),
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
            decode::embed_schema(root, &group, &format!("varm/{child}")),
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
            decode::matrix_schema(root, &group, &format!("varp/{child}")),
        )?
        else {
            continue;
        };
        agree(&origin, &what, matrix.rows, vars)?;
        agree(&origin, &what, matrix.cols, vars)?;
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
            decode::matrix_schema(root, &group, &format!("obsp/{child}")),
        )?
        else {
            continue;
        };
        agree(&origin, &what, matrix.rows, rows)?;
        agree(&origin, &what, matrix.cols, rows)?;
        obsp.push((key.to_string(), matrix));
    }
    let mut uns = Vec::new();
    let uns_group = hcs::join(&group, "uns");
    for entry in decode::mapping_entries(root, &group, "uns")? {
        let key = entry.key();
        if key == "spatialdata_attrs" {
            continue;
        }
        let encoding = decode::encoding_of(root, &uns_group, entry.child())?;
        if encoding != "array" && encoding != "dict" {
            notices.push(format!(
                "table `{name}` skipped uns/{key}: the entry is encoded as `{encoding}`"
            ));
            continue;
        }
        if storage04 {
            validate_mapping_key(&origin, "uns", key)?;
        }
        uns.push(key.to_string());
    }
    let raw = match read_raw_schema(root, &group, name, notices)? {
        Some(raw) => {
            agree(&origin, "raw/X", raw.x.rows, rows)?;
            agree(&origin, "raw/var", raw.var.rows, raw.x.cols)?;
            Some(raw)
        }
        None => None,
    };
    let table = Table {
        root: root.clone(),
        group,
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
    };
    if storage04 && validate {
        validate_bindings(&table, &origin)?;
    }
    Ok(table)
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

fn read_raw_schema(
    root: &Root,
    group: &str,
    table: &str,
    notices: &mut Vec<String>,
) -> Result<Option<RawSchema>, Error> {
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
    let var = decode::frame_schema(root, &path, "var")?;
    let Some(x) = optional_decode(
        notices,
        table,
        "raw/X",
        decode::matrix_schema(root, &path, "X"),
    )?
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
            decode::embed_schema(root, &path, &format!("varm/{child}")),
        )?
        else {
            continue;
        };
        agree(&origin, &what, embed.rows(), var.rows)?;
        varm.push((key.to_string(), embed));
    }
    Ok(Some(RawSchema { x, var, varm }))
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

fn validate_frame_names(
    origin: &str,
    slot: &str,
    frame: &decode::FrameSchema,
) -> Result<(), Error> {
    let mut seen = HashSet::new();
    for column in &frame.columns {
        let name = &column.name;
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

fn validate_bindings(table: &Table, origin: &str) -> Result<(), Error> {
    let region_key = match table.region_key.as_deref() {
        Some(key) => key,
        None => {
            if let Some(copy) =
                decode::copy_attributes(&table.root, &table.group, "uns/spatialdata_attrs")?
            {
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
    let instance_key = table
        .instance_key
        .as_deref()
        .expect("the spatial table sets both keys");
    let encoding =
        decode::column_encoding(&table.root, &hcs::join(&table.group, "obs"), region_key)?;
    if encoding != "categorical" {
        return Err(decode::metadata_error(
            origin,
            format!("the `region_key` column `{region_key}` is not categorical"),
        ));
    }
    if !table.obs_has_column(region_key) {
        return Err(decode::metadata_error(
            origin,
            format!("the `obs` frame carries no `{region_key}` column"),
        ));
    }
    if !table.obs_has_column(instance_key) {
        return Err(decode::metadata_error(
            origin,
            format!("the `obs` frame carries no `{instance_key}` column"),
        ));
    }
    let expected = table.region_names.iter().cloned().collect::<HashSet<_>>();
    let mut observed = HashSet::new();
    let mut pairs = HashSet::new();
    const PAGE: usize = 8192;
    let total = table.row_count();
    let mut start = 0;
    let selected = if instance_key == table.obs.index_name {
        vec![region_key]
    } else {
        vec![region_key, instance_key]
    };
    while start < total {
        let end = (start + PAGE).min(total);
        let page = table.read_obs(Some(&selected), start..end)?;
        let regions = page.column(region_key).ok_or_else(|| {
            decode::metadata_error(
                origin,
                format!("the `obs` frame carries no `{region_key}` column"),
            )
        })?;
        let instances = page.column_or_index(instance_key).ok_or_else(|| {
            decode::metadata_error(
                origin,
                format!("the `obs` frame carries no `{instance_key}` column"),
            )
        })?;
        for offset in 0..(end - start) {
            let row = start + offset;
            let region = match &regions[offset] {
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
            let instance = cell_key(&instances[offset]).ok_or_else(|| {
                decode::metadata_error(
                    origin,
                    format!(
                        "the `instance_key` column `{instance_key}` misses or misstates row {row}"
                    ),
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
        start = end;
    }
    if observed != expected {
        return Err(decode::metadata_error(
            origin,
            "the region_key values do not match the declared regions",
        ));
    }
    let copy = decode::copy_attributes(&table.root, &table.group, "uns/spatialdata_attrs")?
        .ok_or_else(|| {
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
