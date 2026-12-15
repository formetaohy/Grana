mod decode;

use serde_json::Value;

use crate::zarr::Error;
use crate::zarr::hcs;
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

#[derive(Clone, Debug)]
pub struct Table {
    pub name: String,
    pub kind: Option<String>,
    pub region_name: Option<String>,
    pub region_path: Option<String>,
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
}

impl Table {
    pub fn row_count(&self) -> usize {
        self.obs.rows()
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

    pub fn instance_values(&self) -> Option<Vec<Cell>> {
        let key = self.instance_key.as_deref()?;
        if key == self.obs.index_name {
            return Some(self.obs.index.clone());
        }
        self.obs.column(key).map(<[Cell]>::to_vec)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Tables {
    tables: Vec<Table>,
    unsupported: Vec<String>,
}

impl Tables {
    pub fn empty() -> Self {
        Self {
            tables: Vec::new(),
            unsupported: Vec::new(),
        }
    }

    pub fn unsupported(&self) -> &[String] {
        &self.unsupported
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
}

pub(crate) fn read_at(root: &Root, group: &str) -> Result<Tables, Error> {
    let tables_group = hcs::join(group, "tables");
    recover(root, &tables_group)?;
    let unsupported = unsupported_elements(root, group)?;
    if !decode::present(root, &tables_group)? {
        return Ok(Tables {
            tables: Vec::new(),
            unsupported,
        });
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
            let found = decode::children(root, &tables_group)?;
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
    for name in &names {
        tables.push(table(root, group, &tables_group, name)?);
    }
    Ok(Tables {
        tables,
        unsupported,
    })
}

fn unsupported_elements(root: &Root, group: &str) -> Result<Vec<String>, Error> {
    if !group.trim_matches('/').is_empty() {
        return Ok(Vec::new());
    }
    let mut held = Vec::new();
    for section in ["shapes", "points"] {
        for name in root.children(&format!("/{section}"))? {
            held.push(format!("{section}/{name}"));
        }
    }
    Ok(held)
}

fn named(origin: &str, name: &str) -> Result<(), Error> {
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return Err(decode::metadata_error(
            origin,
            format!("the table `{name}` is not a group name"),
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

fn table(root: &Root, image_group: &str, tables_group: &str, name: &str) -> Result<Table, Error> {
    let group = hcs::join(tables_group, name);
    let origin = root.tag(&group);
    let attributes = decode::attributes(root, &group)?;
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
    let obs = decode::frame(root, &group, "obs")?;
    let var = decode::frame(root, &group, "var")?;
    let rows = obs.rows();
    let vars = var.rows();
    let x = if decode::present(root, &hcs::join(&group, "X"))? {
        let matrix = decode::matrix(root, &group, "X")?;
        agree(&origin, "X", matrix.rows(), rows)?;
        agree(&origin, "X", matrix.cols(), vars)?;
        Some(matrix)
    } else {
        None
    };
    let mut layers = Vec::new();
    for entry in decode::mapping_entries(root, &group, "layers")? {
        let matrix = decode::matrix(root, &group, &format!("layers/{entry}"))?;
        agree(&origin, &format!("layers/{entry}"), matrix.rows(), rows)?;
        agree(&origin, &format!("layers/{entry}"), matrix.cols(), vars)?;
        layers.push((entry, matrix));
    }
    let mut obsm = Vec::new();
    for entry in decode::mapping_entries(root, &group, "obsm")? {
        let embed = decode::embed(root, &group, &format!("obsm/{entry}"))?;
        if embed.rows() != rows {
            return Err(decode::metadata_error(
                &origin,
                format!(
                    "the obsm entry `{entry}` holds {} rows for {rows} observations",
                    embed.rows()
                ),
            ));
        }
        obsm.push((entry, embed));
    }
    let mut varm = Vec::new();
    for entry in decode::mapping_entries(root, &group, "varm")? {
        let embed = decode::embed(root, &group, &format!("varm/{entry}"))?;
        if embed.rows() != vars {
            return Err(decode::metadata_error(
                &origin,
                format!(
                    "the varm entry `{entry}` holds {} rows for {vars} variables",
                    embed.rows()
                ),
            ));
        }
        varm.push((entry, embed));
    }
    let mut varp = Vec::new();
    for entry in decode::mapping_entries(root, &group, "varp")? {
        let matrix = decode::matrix(root, &group, &format!("varp/{entry}"))?;
        agree(&origin, &format!("varp/{entry}"), matrix.rows(), vars)?;
        agree(&origin, &format!("varp/{entry}"), matrix.cols(), vars)?;
        varp.push((entry, matrix));
    }
    let mut obsp = Vec::new();
    for entry in decode::mapping_entries(root, &group, "obsp")? {
        let matrix = decode::matrix(root, &group, &format!("obsp/{entry}"))?;
        agree(&origin, &format!("obsp/{entry}"), matrix.rows(), rows)?;
        agree(&origin, &format!("obsp/{entry}"), matrix.cols(), rows)?;
        obsp.push((entry, matrix));
    }
    Ok(Table {
        name: name.to_string(),
        kind,
        region_name,
        region_path,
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
    })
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
