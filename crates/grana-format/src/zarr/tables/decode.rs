use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use serde_json::{Map, Value};
use zarrs::array::data_type::string;
use zarrs::array::{Array, ArraySubset};
use zarrs::group::Group;
use zarrs::storage::{ReadableStorageTraits, StoreKey};

use crate::zarr::Error;
use crate::zarr::element;
use crate::zarr::hcs;
use crate::zarr::naming;
use crate::zarr::root::Root;
use crate::zarr::tables::{Cell, DataFrame, Embed, Matrix, Uns};

const MARKERS: [&str; 3] = ["zarr.json", ".zgroup", ".zattrs"];
const ELEMENT_LIMIT: u64 = 1 << 24;

#[derive(Clone, Debug)]
pub(super) struct ColumnSchema {
    pub(super) name: String,
    pub(super) child: String,
}

impl ColumnSchema {
    fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.child
        } else {
            &self.name
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct FrameSchema {
    pub(super) group: String,
    pub(super) index_name: String,
    pub(super) index: Option<ColumnSchema>,
    pub(super) rows: usize,
    pub(super) columns: Vec<ColumnSchema>,
}

impl FrameSchema {
    pub(super) fn column_names(&self) -> Vec<&str> {
        self.columns
            .iter()
            .map(|column| column.name.as_str())
            .collect()
    }

    pub(super) fn estimate_bytes(&self) -> u64 {
        self.rows
            .saturating_mul(self.columns.len().saturating_add(1)) as u64
            * 8
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MatrixEncoding {
    Dense,
    Csr,
    Csc,
}

#[derive(Clone, Debug)]
pub(super) struct MatrixSchema {
    pub(super) path: String,
    pub(super) encoding: MatrixEncoding,
    pub(super) rows: usize,
    pub(super) cols: usize,
}

impl MatrixSchema {
    pub(super) fn estimate_bytes(&self) -> u64 {
        self.rows.saturating_mul(self.cols) as u64 * 8
    }
}

#[derive(Clone, Debug)]
pub(super) enum EmbedSchema {
    Matrix(MatrixSchema),
    Frame(FrameSchema),
}

impl EmbedSchema {
    pub(super) fn rows(&self) -> usize {
        match self {
            Self::Matrix(matrix) => matrix.rows,
            Self::Frame(frame) => frame.rows,
        }
    }

    pub(super) fn estimate_bytes(&self) -> u64 {
        match self {
            Self::Matrix(matrix) => matrix.estimate_bytes(),
            Self::Frame(frame) => frame.estimate_bytes(),
        }
    }
}

pub(super) fn frame_schema(root: &Root, group: &str, slot: &str) -> Result<FrameSchema, Error> {
    let path = hcs::join(group, slot);
    frame_schema_at(root, &path)
}

pub(super) fn frame_schema_at(root: &Root, path: &str) -> Result<FrameSchema, Error> {
    let origin = root.tag(path);
    let attributes = attributes(root, path)?;
    let encoding = encoding(&origin, &attributes)?;
    if encoding != "dataframe" {
        return Err(metadata_error(
            &origin,
            format!("the frame is encoded as `{encoding}`, not a dataframe"),
        ));
    }
    if attributes.get("encoding-version").and_then(Value::as_str) == Some("0.3.0") {
        return frame_schema_v03(root, path, &origin, &attributes);
    }
    let index_name = attributes
        .get("_index")
        .and_then(Value::as_str)
        .filter(|held| !held.is_empty())
        .ok_or_else(|| metadata_error(&origin, "the frame names no index"))
        .map(str::to_string)?;
    let rows = column_len(root, path, &index_name, &index_name)?;
    let columns = match attributes.get("column-order") {
        Some(Value::Array(order)) => order
            .iter()
            .map(|name| {
                let name = name.as_str().ok_or_else(|| {
                    metadata_error(&origin, "the frame column order is not strings")
                })?;
                if name == index_name {
                    return Err(metadata_error(
                        &origin,
                        format!("the frame lists its index `{name}` as a column"),
                    ));
                }
                Ok(ColumnSchema {
                    name: name.to_string(),
                    child: name.to_string(),
                })
            })
            .collect::<Result<Vec<_>, Error>>()?,
        Some(_) => {
            return Err(metadata_error(
                &origin,
                "the frame column order is not a list",
            ));
        }
        None => {
            let Some(names) = children(root, path)? else {
                return Err(metadata_error(
                    &origin,
                    format!(
                        "the remote frame cannot be enumerated without consolidated metadata, a grana manifest or a server listing; write consolidated metadata or a grana manifest beside the dataset, or open an s3:// location that supports listing, or select explicit columns with {}",
                        root.selection_hint(path)
                    ),
                ));
            };
            names
                .into_iter()
                .filter(|name| name != &index_name)
                .map(|name| ColumnSchema {
                    child: name.clone(),
                    name,
                })
                .collect()
        }
    };
    Ok(FrameSchema {
        group: path.to_string(),
        index_name: index_name.clone(),
        index: Some(ColumnSchema {
            name: index_name.clone(),
            child: index_name,
        }),
        rows,
        columns,
    })
}

fn frame_schema_v03(
    root: &Root,
    path: &str,
    origin: &str,
    attributes: &Map<String, Value>,
) -> Result<FrameSchema, Error> {
    let names = frame_columns(root, path, origin, attributes)?;
    let shape = attributes
        .get("df:shape")
        .and_then(Value::as_array)
        .ok_or_else(|| metadata_error(origin, "the dataframe 0.3 names no df:shape"))?;
    let sizes = shape
        .iter()
        .map(|value| {
            value
                .as_u64()
                .and_then(|value| usize::try_from(value).ok())
                .ok_or_else(|| metadata_error(origin, "the df:shape is not a pair of sizes"))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    if sizes.len() != 2 {
        return Err(metadata_error(
            origin,
            "the df:shape is not a pair of sizes",
        ));
    }
    let (rows, total) = (sizes[0], sizes[1]);
    if names.len() != total {
        return Err(metadata_error(
            origin,
            format!(
                "the dataframe 0.3 names {} columns where df:shape holds {total}",
                names.len()
            ),
        ));
    }
    let index_position = match attributes.get("df:index") {
        Some(value) => {
            let position = value
                .as_u64()
                .and_then(|value| usize::try_from(value).ok())
                .ok_or_else(|| metadata_error(origin, "the df:index is not a position"))?;
            if position >= total {
                return Err(metadata_error(
                    origin,
                    "the df:index lies outside the dataframe columns",
                ));
            }
            Some(position)
        }
        None => None,
    };
    let mut index_name = String::new();
    let mut index = None;
    let mut columns = Vec::with_capacity(total.saturating_sub(1));
    for (position, name) in names.iter().enumerate() {
        let child = format!("column_{position}");
        let column = ColumnSchema {
            name: name.clone(),
            child,
        };
        if index_position == Some(position) {
            index_name = name.clone();
            index = Some(column);
        } else {
            columns.push(column);
        }
    }
    Ok(FrameSchema {
        group: path.to_string(),
        index_name,
        index,
        rows,
        columns,
    })
}

fn column_len(root: &Root, group: &str, child: &str, name: &str) -> Result<usize, Error> {
    let path = hcs::join(group, child);
    let origin = root.tag(&path);
    match open_array(root, &path) {
        Ok(array) => {
            let shape = array.shape();
            if shape.len() != 1 {
                return Err(metadata_error(
                    &origin,
                    "a table column is not one dimensional",
                ));
            }
            usize::try_from(shape[0])
                .map_err(|_| metadata_error(&origin, "the table column is too large"))
        }
        Err(_) => {
            let attributes = attributes(root, &path)?;
            let encoding = encoding(&origin, &attributes)?;
            match encoding.as_str() {
                "categorical" => column_len(root, &path, "codes", "codes"),
                "nullable-string-array" | "nullable-integer" | "nullable-boolean" => {
                    column_len(root, &path, "values", "values")
                }
                other => Err(unsupported(
                    &origin,
                    format!("the column `{name}` is encoded as `{other}`"),
                )),
            }
        }
    }
}

pub(super) fn frame_page(
    root: &Root,
    schema: &FrameSchema,
    selected: Option<&[&str]>,
    rows: Range<usize>,
) -> Result<DataFrame, Error> {
    if rows.start > rows.end || rows.end > schema.rows {
        return Err(metadata_error(
            &root.tag(&schema.group),
            format!(
                "the requested rows {}..{} lie outside the {} rows",
                rows.start, rows.end, schema.rows
            ),
        ));
    }
    let index = match &schema.index {
        Some(column) => column_page(root, &schema.group, column, &rows)?,
        None => vec![Cell::Missing; rows.end - rows.start],
    };
    let chosen = match selected {
        None => schema.columns.iter().collect::<Vec<_>>(),
        Some(names) => {
            let mut chosen = Vec::with_capacity(names.len());
            for name in names {
                let column = schema
                    .columns
                    .iter()
                    .find(|held| held.name == *name)
                    .ok_or_else(|| {
                        metadata_error(
                            &root.tag(&schema.group),
                            format!("the frame carries no `{name}` column"),
                        )
                    })?;
                chosen.push(column);
            }
            chosen
        }
    };
    let length = rows.end - rows.start;
    let mut columns = Vec::with_capacity(chosen.len());
    for column in chosen {
        let values = column_page(root, &schema.group, column, &rows)?;
        if values.len() != length {
            return Err(metadata_error(
                &root.tag(&schema.group),
                format!(
                    "the column `{}` holds {} values for {length} requested rows",
                    column.label(),
                    values.len()
                ),
            ));
        }
        columns.push((column.name.clone(), values));
    }
    Ok(DataFrame {
        index_name: schema.index_name.clone(),
        index,
        columns,
    })
}

fn column_page(
    root: &Root,
    frame_group: &str,
    column: &ColumnSchema,
    rows: &Range<usize>,
) -> Result<Vec<Cell>, Error> {
    column_page_at(root, frame_group, &column.child, column.label(), rows)
}

fn column_page_at(
    root: &Root,
    frame_group: &str,
    child: &str,
    name: &str,
    rows: &Range<usize>,
) -> Result<Vec<Cell>, Error> {
    if rows.start == rows.end {
        return Ok(Vec::new());
    }
    let path = hcs::join(frame_group, child);
    let origin = root.tag(&path);
    match open_array(root, &path) {
        Ok(array) => cells_page(&origin, &array, rows),
        Err(_) => {
            let attributes = attributes(root, &path)?;
            let encoding = encoding(&origin, &attributes)?;
            match encoding.as_str() {
                "categorical" => categorical_page(root, &path, &origin, rows),
                "nullable-string-array" | "nullable-integer" | "nullable-boolean" => {
                    nullable_page(root, &path, &origin, &encoding, rows)
                }
                other => Err(unsupported(
                    &origin,
                    format!("the column `{name}` is encoded as `{other}`"),
                )),
            }
        }
    }
}

fn nullable_page(
    root: &Root,
    group: &str,
    origin: &str,
    encoding: &str,
    rows: &Range<usize>,
) -> Result<Vec<Cell>, Error> {
    let values = column_page_at(root, group, "values", "values", rows)?;
    let mask = column_page_at(root, group, "mask", "mask", rows)?;
    if values.len() != mask.len() {
        return Err(metadata_error(
            origin,
            format!("the `{encoding}` column values and mask hold different lengths"),
        ));
    }
    values
        .into_iter()
        .zip(mask)
        .map(|(value, flag)| match flag {
            Cell::Number(0.0) => Ok(value),
            Cell::Number(1.0) => Ok(Cell::Missing),
            _ => Err(metadata_error(
                origin,
                format!("the `{encoding}` column carries a mask that is not boolean"),
            )),
        })
        .collect()
}

fn categorical_page(
    root: &Root,
    group: &str,
    origin: &str,
    rows: &Range<usize>,
) -> Result<Vec<Cell>, Error> {
    let categories = column(root, group, "categories")?;
    let codes = column_page_at(root, group, "codes", "codes", rows)?;
    codes
        .iter()
        .map(|code| match code {
            Cell::Number(value) => {
                if !value.is_finite() || value.fract() != 0.0 || *value < -1.0 {
                    return Err(metadata_error(
                        origin,
                        "a categorical code is not a missing flag or a category index",
                    ));
                }
                if *value == -1.0 {
                    return Ok(Cell::Missing);
                }
                let slot = *value as usize;
                categories.get(slot).cloned().ok_or_else(|| {
                    metadata_error(origin, "a categorical code lies outside the categories")
                })
            }
            _ => Err(metadata_error(origin, "a categorical code is not a number")),
        })
        .collect()
}

fn cells_page(
    origin: &str,
    array: &Array<dyn ReadableStorageTraits>,
    rows: &Range<usize>,
) -> Result<Vec<Cell>, Error> {
    let shape = array.shape();
    if shape.len() != 1 {
        return Err(metadata_error(
            origin,
            "a table column is not one dimensional",
        ));
    }
    let elements = usize::try_from(shape[0])
        .map_err(|_| metadata_error(origin, "the table column is too large"))?;
    if rows.start > rows.end || rows.end > elements {
        return Err(metadata_error(
            origin,
            format!(
                "the column holds {elements} values and rows {}..{} were requested",
                rows.start, rows.end
            ),
        ));
    }
    if rows.start == rows.end {
        return Ok(Vec::new());
    }
    let subset = ArraySubset::new_with_start_shape(
        vec![rows.start as u64],
        vec![(rows.end - rows.start) as u64],
    )
    .expect("a one dimensional page subset keeps matching dimensions");
    if array.data_type() == &string() {
        let values = array
            .retrieve_array_subset::<Vec<String>>(&subset)
            .map_err(|error| Error::Read {
                array: origin.to_string(),
                detail: error.to_string(),
            })?;
        return Ok(values.into_iter().map(Cell::Text).collect());
    }
    let element = element::of(origin, array)?;
    if element.components() != 1 {
        return Err(unsupported(origin, "a table column holds complex values"));
    }
    let data = element::retrieve(array, &subset, origin)?;
    Ok(numbers(&data).into_iter().map(Cell::Number).collect())
}

pub(super) fn matrix_schema(root: &Root, group: &str, name: &str) -> Result<MatrixSchema, Error> {
    let path = hcs::join(group, name);
    matrix_schema_at(root, &path, name)
}

fn matrix_schema_at(root: &Root, path: &str, name: &str) -> Result<MatrixSchema, Error> {
    let origin = root.tag(path);
    match open_array(root, path) {
        Ok(array) => {
            let shape = array.shape();
            if shape.len() != 2 {
                return Err(metadata_error(
                    &origin,
                    "a table matrix is not two dimensional",
                ));
            }
            let rows = usize::try_from(shape[0])
                .map_err(|_| unsupported(&origin, "the matrix is too large"))?;
            let cols = usize::try_from(shape[1])
                .map_err(|_| unsupported(&origin, "the matrix is too large"))?;
            if array.data_type() == &string() {
                return Err(unsupported(&origin, "a table matrix holds strings"));
            }
            let element = element::of(&origin, &array)?;
            if element.components() != 1 {
                return Err(unsupported(&origin, "a table matrix holds complex values"));
            }
            Ok(MatrixSchema {
                path: path.to_string(),
                encoding: MatrixEncoding::Dense,
                rows,
                cols,
            })
        }
        Err(_) => {
            let attributes = attributes(root, path)?;
            let encoding = encoding(&origin, &attributes)?;
            match encoding.as_str() {
                "csr_matrix" => {
                    sparse_schema(root, &origin, path, &attributes, MatrixEncoding::Csr)
                }
                "csc_matrix" => {
                    sparse_schema(root, &origin, path, &attributes, MatrixEncoding::Csc)
                }
                other => Err(unsupported(
                    &origin,
                    format!("the matrix `{name}` is encoded as `{other}`"),
                )),
            }
        }
    }
}

fn sparse_schema(
    root: &Root,
    origin: &str,
    path: &str,
    attributes: &Map<String, Value>,
    encoding: MatrixEncoding,
) -> Result<MatrixSchema, Error> {
    let shape = attributes
        .get("shape")
        .and_then(Value::as_array)
        .ok_or_else(|| metadata_error(origin, "a sparse matrix names no shape"))?;
    let pair = shape
        .iter()
        .map(|value| {
            value
                .as_u64()
                .and_then(|value| usize::try_from(value).ok())
                .ok_or_else(|| metadata_error(origin, "a sparse matrix shape is not a size"))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    if pair.len() != 2 {
        return Err(metadata_error(
            origin,
            "a sparse matrix shape is not a pair",
        ));
    }
    let (rows, cols) = (pair[0], pair[1]);
    let major = match encoding {
        MatrixEncoding::Csr => rows,
        MatrixEncoding::Csc => cols,
        MatrixEncoding::Dense => unreachable!("a sparse schema names a sparse encoding"),
    };
    let data = array_len(root, path, "data", origin)?;
    let indices = array_len(root, path, "indices", origin)?;
    let indptr = array_len(root, path, "indptr", origin)?;
    if data != indices {
        return Err(metadata_error(
            origin,
            "a sparse matrix data and indices hold different lengths",
        ));
    }
    if indptr != major + 1 {
        return Err(metadata_error(
            origin,
            format!("a sparse matrix indptr holds {indptr} entries for {major} major entries"),
        ));
    }
    Ok(MatrixSchema {
        path: path.to_string(),
        encoding,
        rows,
        cols,
    })
}

fn array_len(root: &Root, group: &str, name: &str, origin: &str) -> Result<usize, Error> {
    let path = hcs::join(group, name);
    let array = open_array(root, &path).map_err(|_| {
        metadata_error(origin, format!("the sparse matrix names no `{name}` array"))
    })?;
    let shape = array.shape();
    if shape.len() != 1 {
        return Err(metadata_error(
            origin,
            format!("the sparse matrix `{name}` is not one dimensional"),
        ));
    }
    usize::try_from(shape[0]).map_err(|_| metadata_error(origin, "the sparse matrix is too large"))
}

pub(super) fn matrix_page(
    root: &Root,
    schema: &MatrixSchema,
    rows: Range<usize>,
    columns: Option<&[usize]>,
) -> Result<Matrix, Error> {
    let origin = root.tag(&schema.path);
    if rows.start > rows.end || rows.end > schema.rows {
        return Err(metadata_error(
            &origin,
            format!(
                "the requested rows {}..{} lie outside the {} rows",
                rows.start, rows.end, schema.rows
            ),
        ));
    }
    let selected = match columns {
        None => (0..schema.cols).collect::<Vec<_>>(),
        Some(columns) => {
            for column in columns {
                if *column >= schema.cols {
                    return Err(metadata_error(
                        &origin,
                        format!(
                            "the requested column {column} lies outside the {} columns",
                            schema.cols
                        ),
                    ));
                }
            }
            columns.to_vec()
        }
    };
    let page_rows = rows.end - rows.start;
    if page_rows == 0 || selected.is_empty() {
        return Ok(match schema.encoding {
            MatrixEncoding::Dense => Matrix::Dense {
                rows: page_rows,
                cols: selected.len(),
                values: Vec::new(),
            },
            MatrixEncoding::Csr => Matrix::Csr {
                rows: page_rows,
                cols: selected.len(),
                data: Vec::new(),
                indices: Vec::new(),
                indptr: vec![0; page_rows + 1],
            },
            MatrixEncoding::Csc => Matrix::Csc {
                rows: page_rows,
                cols: selected.len(),
                data: Vec::new(),
                indices: Vec::new(),
                indptr: vec![0; selected.len() + 1],
            },
        });
    }
    match schema.encoding {
        MatrixEncoding::Dense => {
            let array = open_array(root, &schema.path)?;
            let contiguous = selected.windows(2).all(|pair| pair[1] == pair[0] + 1);
            if contiguous {
                let first = selected[0] as u64;
                let last = selected[selected.len() - 1] as u64 + 1;
                let subset = ArraySubset::new_with_ranges(&[
                    rows.start as u64..rows.end as u64,
                    first..last,
                ]);
                let data = element::retrieve(&array, &subset, &origin)?;
                Ok(Matrix::Dense {
                    rows: page_rows,
                    cols: selected.len(),
                    values: numbers(&data),
                })
            } else {
                let mut values = vec![0.0; page_rows * selected.len()];
                for (slot, column) in selected.iter().enumerate() {
                    let subset = ArraySubset::new_with_ranges(&[
                        rows.start as u64..rows.end as u64,
                        *column as u64..*column as u64 + 1,
                    ]);
                    let data = element::retrieve(&array, &subset, &origin)?;
                    let column_values = numbers(&data);
                    for (row, value) in column_values.into_iter().enumerate() {
                        values[row * selected.len() + slot] = value;
                    }
                }
                Ok(Matrix::Dense {
                    rows: page_rows,
                    cols: selected.len(),
                    values,
                })
            }
        }
        MatrixEncoding::Csr => {
            let ptrs = numeric_array_page(
                root,
                &schema.path,
                "indptr",
                rows.start,
                rows.end + 1,
                &origin,
            )?;
            let mut indptr = Vec::with_capacity(page_rows + 1);
            for value in &ptrs {
                if *value < 0.0 || value.fract() != 0.0 {
                    return Err(metadata_error(
                        &origin,
                        "a sparse matrix indptr is not a list of indices",
                    ));
                }
                indptr.push(*value as usize);
            }
            if indptr.windows(2).any(|pair| pair[0] > pair[1]) {
                return Err(metadata_error(
                    &origin,
                    "a sparse matrix indptr is not a rising range",
                ));
            }
            let base = indptr[0];
            let end = *indptr.last().expect("the indptr holds an entry");
            let data = numeric_array_page(root, &schema.path, "data", base, end, &origin)?;
            let raw_indices =
                numeric_array_page(root, &schema.path, "indices", base, end, &origin)?;
            let projected = columns.is_some();
            let mut mapping = std::collections::HashMap::new();
            if projected {
                for (slot, column) in selected.iter().enumerate() {
                    mapping.insert(*column, slot);
                }
            }
            let mut out_data = Vec::with_capacity(data.len());
            let mut out_indices = Vec::with_capacity(raw_indices.len());
            let mut out_indptr = Vec::with_capacity(page_rows + 1);
            out_indptr.push(0);
            for row in 0..page_rows {
                for entry in indptr[row]..indptr[row + 1] {
                    let raw = raw_indices[entry - base];
                    if raw < 0.0 || raw.fract() != 0.0 {
                        return Err(metadata_error(
                            &origin,
                            "a sparse matrix index is not a list of indices",
                        ));
                    }
                    let column = raw as usize;
                    if column >= schema.cols {
                        return Err(metadata_error(
                            &origin,
                            "a sparse matrix index lies outside its minor dimension",
                        ));
                    }
                    let slot = match projected {
                        true => match mapping.get(&column) {
                            Some(slot) => *slot,
                            None => continue,
                        },
                        false => column,
                    };
                    out_indices.push(slot);
                    out_data.push(data[entry - base]);
                }
                out_indptr.push(out_data.len());
            }
            Ok(Matrix::Csr {
                rows: page_rows,
                cols: match projected {
                    true => selected.len(),
                    false => schema.cols,
                },
                data: out_data,
                indices: out_indices,
                indptr: out_indptr,
            })
        }
        MatrixEncoding::Csc => {
            let mut data_out = Vec::new();
            let mut indices_out = Vec::new();
            let mut indptr_out = Vec::with_capacity(selected.len() + 1);
            indptr_out.push(0);
            for column in &selected {
                let ptrs = numeric_array_page(
                    root,
                    &schema.path,
                    "indptr",
                    *column,
                    *column + 2,
                    &origin,
                )?;
                if ptrs
                    .iter()
                    .any(|value| *value < 0.0 || value.fract() != 0.0)
                {
                    return Err(metadata_error(
                        &origin,
                        "a sparse matrix indptr is not a list of indices",
                    ));
                }
                let (start, end) = (ptrs[0] as usize, ptrs[1] as usize);
                if start > end {
                    return Err(metadata_error(
                        &origin,
                        "a sparse matrix indptr is not a rising range",
                    ));
                }
                let data = numeric_array_page(root, &schema.path, "data", start, end, &origin)?;
                let indices =
                    numeric_array_page(root, &schema.path, "indices", start, end, &origin)?;
                for (value, raw) in data.into_iter().zip(indices) {
                    if raw < 0.0 || raw.fract() != 0.0 {
                        return Err(metadata_error(
                            &origin,
                            "a sparse matrix index is not a list of indices",
                        ));
                    }
                    let row = raw as usize;
                    if row >= schema.rows {
                        return Err(metadata_error(
                            &origin,
                            "a sparse matrix index lies outside its minor dimension",
                        ));
                    }
                    if row >= rows.start && row < rows.end {
                        indices_out.push(row - rows.start);
                        data_out.push(value);
                    }
                }
                indptr_out.push(data_out.len());
            }
            Ok(Matrix::Csc {
                rows: page_rows,
                cols: selected.len(),
                data: data_out,
                indices: indices_out,
                indptr: indptr_out,
            })
        }
    }
}

fn numeric_array_page(
    root: &Root,
    group: &str,
    name: &str,
    start: usize,
    end: usize,
    origin: &str,
) -> Result<Vec<f64>, Error> {
    let path = hcs::join(group, name);
    let array = open_array(root, &path)?;
    let shape = array.shape();
    if shape.len() != 1 {
        return Err(metadata_error(
            origin,
            format!("the sparse matrix `{name}` is not one dimensional"),
        ));
    }
    let len = usize::try_from(shape[0])
        .map_err(|_| metadata_error(origin, "the sparse matrix is too large"))?;
    if start > end || end > len {
        return Err(metadata_error(
            origin,
            format!("the sparse matrix `{name}` slice {start}..{end} lies outside {len} entries"),
        ));
    }
    if start == end {
        return Ok(Vec::new());
    }
    if array.data_type() == &string() {
        return Err(metadata_error(
            origin,
            format!("the sparse matrix `{name}` is not numeric"),
        ));
    }
    let element = element::of(&path, &array)?;
    if element.components() != 1 {
        return Err(unsupported(origin, "a sparse matrix holds complex values"));
    }
    let subset = ArraySubset::new_with_start_shape(vec![start as u64], vec![(end - start) as u64])
        .expect("a one dimensional slice subset keeps matching dimensions");
    let data = element::retrieve(&array, &subset, &path)?;
    Ok(numbers(&data))
}

pub(super) fn embed_schema(root: &Root, group: &str, name: &str) -> Result<EmbedSchema, Error> {
    let path = hcs::join(group, name);
    let origin = root.tag(&path);
    match open_array(root, &path) {
        Ok(_) => Ok(EmbedSchema::Matrix(matrix_schema_at(root, &path, name)?)),
        Err(_) => {
            let attributes = attributes(root, &path)?;
            let encoding = encoding(&origin, &attributes)?;
            match encoding.as_str() {
                "dataframe" => Ok(EmbedSchema::Frame(frame_schema_at(root, &path)?)),
                "csr_matrix" => Ok(EmbedSchema::Matrix(sparse_schema(
                    root,
                    &origin,
                    &path,
                    &attributes,
                    MatrixEncoding::Csr,
                )?)),
                "csc_matrix" => Ok(EmbedSchema::Matrix(sparse_schema(
                    root,
                    &origin,
                    &path,
                    &attributes,
                    MatrixEncoding::Csc,
                )?)),
                other => Err(unsupported(
                    &origin,
                    format!("the embedding `{name}` is encoded as `{other}`"),
                )),
            }
        }
    }
}

pub(super) fn embed_page(
    root: &Root,
    schema: &EmbedSchema,
    rows: Range<usize>,
    columns: Option<&[usize]>,
) -> Result<Embed, Error> {
    match schema {
        EmbedSchema::Matrix(matrix) => Ok(Embed::Matrix(matrix_page(root, matrix, rows, columns)?)),
        EmbedSchema::Frame(frame) => Ok(Embed::Frame(frame_page(root, frame, None, rows)?)),
    }
}

pub(super) fn metadata_error(path: &str, detail: impl Into<String>) -> Error {
    Error::Metadata {
        path: path.to_string(),
        detail: detail.into(),
    }
}

fn unsupported(path: &str, detail: impl Into<String>) -> Error {
    Error::Unsupported {
        path: path.to_string(),
        detail: detail.into(),
    }
}

pub(crate) fn present(root: &Root, group: &str) -> Result<bool, Error> {
    let store = root.readable();
    present_in(&store, group)
}

fn present_in(store: &Arc<dyn ReadableStorageTraits>, group: &str) -> Result<bool, Error> {
    for marker in MARKERS {
        let path = hcs::join(group, marker);
        let key = StoreKey::new(path.trim_start_matches('/')).map_err(|error| Error::Open {
            path: group.to_string(),
            detail: error.to_string(),
        })?;
        let value = store.get(&key).map_err(|error| Error::Read {
            array: path.clone(),
            detail: error.to_string(),
        })?;
        if value.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn attributes(root: &Root, group: &str) -> Result<Map<String, Value>, Error> {
    let origin = root.tag(group);
    Group::open(root.listable(), group)
        .map(|opened| opened.attributes().clone())
        .map_err(|error| Error::Open {
            path: origin,
            detail: error.to_string(),
        })
}

pub(crate) fn children(root: &Root, group: &str) -> Result<Option<Vec<String>>, Error> {
    root.children_optional(group)
}

fn frame_columns(
    root: &Root,
    path: &str,
    origin: &str,
    attributes: &Map<String, Value>,
) -> Result<Vec<String>, Error> {
    let attribute = attributes.get("df:columns");
    let columns_path = hcs::join(path, "columns");
    let child = open_array(root, &columns_path).ok();
    match (attribute, child) {
        (Some(_), Some(_)) => Err(metadata_error(
            origin,
            "the dataframe 0.3 names its columns both in df:columns and in a columns array",
        )),
        (Some(value), None) => string_list(value, origin, "df:columns"),
        (None, Some(array)) => {
            if array.data_type() != &string() || array.shape().len() != 1 {
                return Err(metadata_error(
                    origin,
                    "the dataframe 0.3 columns array is not a list of strings",
                ));
            }
            let values = array
                .retrieve_array_subset::<Vec<String>>(&whole(&array))
                .map_err(|error| Error::Read {
                    array: columns_path,
                    detail: error.to_string(),
                })?;
            if values.len() as u64 != array.shape()[0] {
                return Err(metadata_error(
                    origin,
                    "the dataframe 0.3 columns array does not hold its declared length",
                ));
            }
            Ok(values)
        }
        (None, None) => Err(metadata_error(
            origin,
            "the dataframe 0.3 names neither df:columns nor a columns array",
        )),
    }
}

pub(super) fn encoding_of(root: &Root, group: &str, name: &str) -> Result<String, Error> {
    let path = hcs::join(group, name);
    let origin = root.tag(&path);
    if open_array(root, &path).is_ok() {
        return Ok("array".to_string());
    }
    let attributes = attributes(root, &path)?;
    encoding(&origin, &attributes)
}

pub(super) fn column(root: &Root, group: &str, name: &str) -> Result<Vec<Cell>, Error> {
    column_at(root, group, name, name)
}

fn column_at(root: &Root, group: &str, child: &str, name: &str) -> Result<Vec<Cell>, Error> {
    let path = hcs::join(group, child);
    let origin = root.tag(&path);
    match open_array(root, &path) {
        Ok(array) => cells(&origin, &array),
        Err(_) => {
            let attributes = attributes(root, &path)?;
            let encoding = encoding(&origin, &attributes)?;
            match encoding.as_str() {
                "categorical" => categorical(root, &path, &origin),
                "nullable-string-array" | "nullable-integer" | "nullable-boolean" => {
                    nullable(root, &path, &origin, &encoding)
                }
                other => Err(unsupported(
                    &origin,
                    format!("the column `{name}` is encoded as `{other}`"),
                )),
            }
        }
    }
}

pub(super) fn column_encoding(root: &Root, frame_group: &str, name: &str) -> Result<String, Error> {
    let attributes = attributes(root, frame_group)?;
    if attributes.get("encoding-version").and_then(Value::as_str) == Some("0.3.0") {
        let origin = root.tag(frame_group);
        let names = frame_columns(root, frame_group, &origin, &attributes)?;
        let position = names.iter().position(|held| held == name).ok_or_else(|| {
            metadata_error(&origin, format!("the frame carries no `{name}` column"))
        })?;
        let child = format!("column_{position}");
        return encoding_of(root, frame_group, &child);
    }
    encoding_of(root, frame_group, name)
}

fn nullable(root: &Root, group: &str, origin: &str, encoding: &str) -> Result<Vec<Cell>, Error> {
    let values = column(root, group, "values")?;
    let mask = column(root, group, "mask")?;
    if values.len() != mask.len() {
        return Err(metadata_error(
            origin,
            format!("the `{encoding}` column values and mask hold different lengths"),
        ));
    }
    values
        .into_iter()
        .zip(mask)
        .map(|(value, flag)| match flag {
            Cell::Number(0.0) => Ok(value),
            Cell::Number(1.0) => Ok(Cell::Missing),
            _ => Err(metadata_error(
                origin,
                format!("the `{encoding}` column carries a mask that is not boolean"),
            )),
        })
        .collect()
}

fn categorical(root: &Root, group: &str, origin: &str) -> Result<Vec<Cell>, Error> {
    let categories = column(root, group, "categories")?;
    let codes = column(root, group, "codes")?;
    codes
        .iter()
        .map(|code| match code {
            Cell::Number(value) => {
                if !value.is_finite() || value.fract() != 0.0 || *value < -1.0 {
                    return Err(metadata_error(
                        origin,
                        "a categorical code is not a missing flag or a category index".to_string(),
                    ));
                }
                if *value == -1.0 {
                    return Ok(Cell::Missing);
                }
                let slot = *value as usize;
                categories.get(slot).cloned().ok_or_else(|| {
                    metadata_error(origin, "a categorical code lies outside the categories")
                })
            }
            _ => Err(metadata_error(
                origin,
                "a categorical code is not a number".to_string(),
            )),
        })
        .collect()
}

pub(super) fn uns(
    root: &Root,
    group: &str,
    table: &str,
    notices: &mut Vec<String>,
) -> Result<Vec<(String, Uns)>, Error> {
    uns_mapping(root, &hcs::join(group, "uns"), true, table, "uns", notices)
}

fn uns_mapping(
    root: &Root,
    path: &str,
    skip_attributes: bool,
    table: &str,
    label: &str,
    notices: &mut Vec<String>,
) -> Result<Vec<(String, Uns)>, Error> {
    if !present(root, path)? {
        return Ok(Vec::new());
    }
    let origin = root.tag(path);
    let entries = mapping_entries_at(root, path)?.ok_or_else(|| {
        metadata_error(
            &origin,
            format!(
                "the remote `{label}` mapping cannot be enumerated without consolidated metadata, a grana manifest, a server listing or mapping keys metadata; write consolidated metadata or a grana manifest beside the dataset, or open an s3:// location that supports listing, or select explicit entries with {}",
                root.selection_hint(path)
            ),
        )
    })?;
    let mut held = Vec::new();
    for entry in entries {
        if skip_attributes && entry.key == "spatialdata_attrs" {
            continue;
        }
        let child = hcs::join(path, &entry.child);
        let what = format!("{label}/{}", entry.key);
        match uns_value(root, &child, table, &what, notices) {
            Ok(value) => held.push((entry.key, value)),
            Err(Error::Unsupported { detail, .. }) => {
                notices.push(format!("table `{table}` skipped {what}: {detail}"));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(held)
}

fn uns_value(
    root: &Root,
    path: &str,
    table: &str,
    label: &str,
    notices: &mut Vec<String>,
) -> Result<Uns, Error> {
    let origin = root.tag(path);
    match open_array(root, path) {
        Ok(array) => uns_array(&origin, &array),
        Err(_) => {
            let attributes = attributes(root, path)?;
            let encoding = encoding(&origin, &attributes)?;
            if encoding == "dict" {
                return uns_mapping(root, path, false, table, label, notices).map(Uns::Mapping);
            }
            Err(unsupported(
                &origin,
                format!("the uns entry is encoded as `{encoding}`"),
            ))
        }
    }
}

fn uns_array(origin: &str, array: &Array<dyn ReadableStorageTraits>) -> Result<Uns, Error> {
    let shape = array.shape();
    let data_type = array.data_type();
    if data_type == &string() {
        let values = array
            .retrieve_array_subset::<Vec<String>>(&whole(array))
            .map_err(|error| Error::Read {
                array: origin.to_string(),
                detail: error.to_string(),
            })?;
        return match shape.len() {
            0 => values
                .into_iter()
                .next()
                .map(Uns::Text)
                .ok_or_else(|| metadata_error(origin, "the uns string scalar is empty")),
            1 => Ok(Uns::Texts(values)),
            _ => Err(metadata_error(
                origin,
                "a uns string entry is not a scalar or list",
            )),
        };
    }
    let is_bool = data_type == &zarrs::array::data_type::bool();
    let element = element::of(origin, array)?;
    if element.components() != 1 {
        return Err(unsupported(origin, "a uns entry holds complex values"));
    }
    let data = element::retrieve(array, &whole(array), origin)?;
    let values = numbers(&data);
    if is_bool {
        let flags = values
            .into_iter()
            .map(|value| value != 0.0)
            .collect::<Vec<_>>();
        return match shape.len() {
            0 => flags
                .into_iter()
                .next()
                .map(Uns::Boolean)
                .ok_or_else(|| metadata_error(origin, "the uns boolean scalar is empty")),
            1 => Ok(Uns::Booleans(flags)),
            _ => Err(metadata_error(
                origin,
                "a uns boolean entry is not a scalar or list",
            )),
        };
    }
    match shape.len() {
        0 => values
            .into_iter()
            .next()
            .map(Uns::Number)
            .ok_or_else(|| metadata_error(origin, "the uns numeric scalar is empty")),
        1 => Ok(Uns::Numbers(values)),
        _ => Err(metadata_error(
            origin,
            "a uns numeric entry is not a scalar or list",
        )),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MappingEntry {
    key: String,
    child: String,
}

impl MappingEntry {
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn child(&self) -> &str {
        &self.child
    }
}

fn string_list(value: &Value, origin: &str, name: &str) -> Result<Vec<String>, Error> {
    let list = value
        .as_array()
        .ok_or_else(|| metadata_error(origin, format!("the `{name}` attribute is not a list")))?;
    list.iter()
        .map(|entry| {
            entry.as_str().map(str::to_string).ok_or_else(|| {
                metadata_error(
                    origin,
                    format!("the `{name}` attribute holds a non-string entry"),
                )
            })
        })
        .collect()
}

fn unique_entries(
    origin: &str,
    keys: Vec<String>,
    prefix: Option<&str>,
) -> Result<Vec<MappingEntry>, Error> {
    let mut seen = HashSet::new();
    let mut entries = Vec::with_capacity(keys.len());
    for (index, key) in keys.into_iter().enumerate() {
        if key.is_empty() {
            return Err(metadata_error(origin, "a mapping key is empty"));
        }
        if !seen.insert(naming::fold(&key)) {
            return Err(metadata_error(
                origin,
                format!("the mapping key `{key}` is repeated"),
            ));
        }
        let child = match prefix {
            Some(prefix) => format!("{prefix}_{index}"),
            None => key.clone(),
        };
        entries.push(MappingEntry { key, child });
    }
    entries.sort_by(|left, right| left.key.cmp(&right.key));
    Ok(entries)
}

pub(crate) fn mapping_entries_at(
    root: &Root,
    path: &str,
) -> Result<Option<Vec<MappingEntry>>, Error> {
    let origin = root.tag(path);
    let attributes = attributes(root, path)?;
    if attributes.get("encoding-type").and_then(Value::as_str) == Some("dict") {
        if let Some(keys) = attributes.get("dict:keys") {
            return unique_entries(
                &origin,
                string_list(keys, &origin, "dict:keys")?,
                Some("item"),
            )
            .map(Some);
        }
        if let Some(keys) = attributes.get("keys") {
            return unique_entries(&origin, string_list(keys, &origin, "keys")?, None).map(Some);
        }
        if attributes.get("encoding-version").and_then(Value::as_str) == Some("0.2.0") {
            let keys_path = hcs::join(path, "keys");
            if open_array(root, &keys_path).is_ok() {
                let mut keys = Vec::new();
                for value in column(root, path, "keys")? {
                    match value {
                        Cell::Text(text) => keys.push(text),
                        _ => {
                            return Err(metadata_error(
                                &origin,
                                "the mapping keys array holds a non-string entry",
                            ));
                        }
                    }
                }
                return unique_entries(&origin, keys, Some("item")).map(Some);
            }
        }
    }
    let Some(names) = children(root, path)? else {
        return Ok(None);
    };
    Ok(Some(
        names
            .into_iter()
            .map(|name| MappingEntry {
                key: name.clone(),
                child: name,
            })
            .collect(),
    ))
}

pub(crate) fn optional_notices(
    root: &Root,
    group: &str,
    table: &str,
) -> Result<Vec<String>, Error> {
    let mut notices = Vec::new();
    if present(root, &hcs::join(group, "X"))? {
        let encoding = encoding_of(root, group, "X")?;
        if !matches!(encoding.as_str(), "array" | "csr_matrix" | "csc_matrix") {
            notices.push(format!(
                "table `{table}` skipped X: the matrix `X` is encoded as `{encoding}`"
            ));
        }
    }
    for (slot, allowed) in [
        ("layers", &["array", "csr_matrix", "csc_matrix"][..]),
        (
            "obsm",
            &["array", "csr_matrix", "csc_matrix", "dataframe"][..],
        ),
        (
            "varm",
            &["array", "csr_matrix", "csc_matrix", "dataframe"][..],
        ),
        ("varp", &["array", "csr_matrix", "csc_matrix"][..]),
        ("obsp", &["array", "csr_matrix", "csc_matrix"][..]),
    ] {
        let path = hcs::join(group, slot);
        if !present(root, &path)? {
            continue;
        }
        let Some(entries) = mapping_entries_at(root, &path)? else {
            continue;
        };
        for entry in entries {
            let encoding = encoding_of(root, &path, entry.child())?;
            if !allowed.contains(&encoding.as_str()) {
                notices.push(format!(
                    "table `{table}` skipped {slot}/{}: the entry is encoded as `{encoding}`",
                    entry.key
                ));
            }
        }
    }
    let uns_path = hcs::join(group, "uns");
    if present(root, &uns_path)?
        && let Some(entries) = mapping_entries_at(root, &uns_path)?
    {
        for entry in entries {
            let child = hcs::join(&uns_path, entry.child());
            let encoding = match open_array(root, &child) {
                Ok(_) => "array".to_string(),
                Err(_) => {
                    let attributes = attributes(root, &child)?;
                    encoding(&root.tag(&child), &attributes)?
                }
            };
            if encoding != "array" && encoding != "dict" {
                notices.push(format!(
                    "table `{table}` skipped uns/{}: the entry is encoded as `{encoding}`",
                    entry.key
                ));
            }
        }
    }
    let raw_path = hcs::join(group, "raw");
    if present(root, &raw_path)? {
        let attributes = attributes(root, &raw_path)?;
        let encoding = attributes
            .get("encoding-type")
            .and_then(Value::as_str)
            .unwrap_or("");
        if encoding != "raw" {
            notices.push(format!(
                "table `{table}` skipped raw: encoded as `{encoding}`"
            ));
        }
    }
    Ok(notices)
}

pub(crate) fn mapping_keys(root: &Root, path: &str) -> Result<Option<Vec<String>>, Error> {
    Ok(mapping_entries_at(root, path)?
        .map(|entries| entries.into_iter().map(|entry| entry.key).collect()))
}

pub(super) fn mapping_entries(
    root: &Root,
    group: &str,
    slot: &str,
) -> Result<Vec<MappingEntry>, Error> {
    let path = hcs::join(group, slot);
    if !present(root, &path)? {
        return Ok(Vec::new());
    }
    let origin = root.tag(&path);
    mapping_entries_at(root, &path)?.ok_or_else(|| {
        metadata_error(
            &origin,
            format!(
                "the remote `{slot}` mapping cannot be enumerated without consolidated metadata, a grana manifest, a server listing or mapping keys metadata; write consolidated metadata or a grana manifest beside the dataset, or open an s3:// location that supports listing, or select explicit entries with {}",
                root.selection_hint(&path)
            ),
        )
    })
}

pub(super) fn text_attributes(
    root: &Root,
    group: &str,
    slot: &str,
) -> Result<Vec<(String, String)>, Error> {
    let path = hcs::join(group, slot);
    if !present(root, &path)? {
        return Ok(Vec::new());
    }
    let mut held: Vec<(String, String)> = attributes(root, &path)?
        .iter()
        .filter_map(|(key, value)| value.as_str().map(|text| (key.clone(), text.to_string())))
        .collect();
    for name in ["instance_key", "region", "region_key"] {
        if held.iter().any(|(key, _)| key == name) {
            continue;
        }
        if let Some(text) = scalar_text(root, &path, name)? {
            held.push((name.to_string(), text));
            continue;
        }
        if let Ok(values) = column(root, &path, name)
            && let Some(Cell::Text(text)) = values.first()
        {
            held.push((name.to_string(), text.clone()));
        }
    }
    held.sort();
    Ok(held)
}

pub(super) fn copy_attributes(
    root: &Root,
    group: &str,
    slot: &str,
) -> Result<Option<Map<String, Value>>, Error> {
    let path = hcs::join(group, slot);
    if !present(root, &path)? {
        return Ok(None);
    }
    let attributes = attributes(root, &path)?;
    let mut held = Map::new();
    for key in ["region", "region_key", "instance_key"] {
        if let Some(value) = attributes.get(key) {
            held.insert(key.to_string(), value.clone());
            continue;
        }
        let child = hcs::join(&path, key);
        if !present(root, &child)? {
            continue;
        }
        if let Some(text) = scalar_text(root, &path, key)? {
            held.insert(key.to_string(), Value::String(text));
            continue;
        }
        let values = column(root, &path, key)?;
        let value = match key {
            "region" => {
                let texts = values
                    .iter()
                    .map(|cell| match cell {
                        Cell::Text(text) => Ok(Value::String(text.clone())),
                        _ => Err(metadata_error(
                            &root.tag(&child),
                            "the spatialdata_attrs region copy is not text",
                        )),
                    })
                    .collect::<Result<Vec<_>, Error>>()?;
                Value::Array(texts)
            }
            _ => match values.first() {
                Some(Cell::Text(text)) => Value::String(text.clone()),
                Some(Cell::Missing) | None => Value::Null,
                Some(Cell::Number(_)) => {
                    return Err(metadata_error(
                        &root.tag(&child),
                        format!("the spatialdata_attrs `{key}` copy is not text"),
                    ));
                }
            },
        };
        held.insert(key.to_string(), value);
    }
    Ok(Some(held))
}

fn scalar_text(root: &Root, group: &str, name: &str) -> Result<Option<String>, Error> {
    let path = hcs::join(group, name);
    let origin = root.tag(&path);
    let Ok(array) = open_array(root, &path) else {
        return Ok(None);
    };
    if !array.shape().is_empty() {
        return Ok(None);
    }
    if array.data_type() != &string() {
        return Err(metadata_error(
            &origin,
            "the spatialdata_attrs scalar is not a string",
        ));
    }
    let values = array
        .retrieve_array_subset::<Vec<String>>(&ArraySubset::new_with_shape(vec![]))
        .map_err(|error| Error::Read {
            array: origin.clone(),
            detail: error.to_string(),
        })?;
    values
        .into_iter()
        .next()
        .map(Some)
        .ok_or_else(|| metadata_error(&origin, "the spatialdata_attrs scalar is empty"))
}

fn encoding(origin: &str, attributes: &Map<String, Value>) -> Result<String, Error> {
    attributes
        .get("encoding-type")
        .and_then(Value::as_str)
        .filter(|held| !held.is_empty())
        .map(str::to_string)
        .ok_or_else(|| metadata_error(origin, "the node names no encoding type"))
}

fn open_array(root: &Root, path: &str) -> Result<Array<dyn ReadableStorageTraits>, Error> {
    Array::open(root.readable(), path).map_err(|error| Error::Open {
        path: path.to_string(),
        detail: error.to_string(),
    })
}

fn whole(array: &Array<dyn ReadableStorageTraits>) -> ArraySubset {
    ArraySubset::new_with_ranges(
        &array
            .shape()
            .iter()
            .map(|extent| 0..*extent)
            .collect::<Vec<_>>(),
    )
}

fn cells(origin: &str, array: &Array<dyn ReadableStorageTraits>) -> Result<Vec<Cell>, Error> {
    if array.shape().len() != 1 {
        return Err(metadata_error(
            origin,
            "a table column is not one dimensional",
        ));
    }
    let elements = array.shape()[0];
    if elements > ELEMENT_LIMIT {
        return Err(unsupported(
            origin,
            format!("the column holds {elements} values, more than can be held"),
        ));
    }
    if array.data_type() == &string() {
        let values = array
            .retrieve_array_subset::<Vec<String>>(&whole(array))
            .map_err(|error| Error::Read {
                array: origin.to_string(),
                detail: error.to_string(),
            })?;
        return Ok(values.into_iter().map(Cell::Text).collect());
    }
    let element = element::of(origin, array)?;
    if element.components() != 1 {
        return Err(unsupported(origin, "a table column holds complex values"));
    }
    let data = element::retrieve(array, &whole(array), origin)?;
    Ok(numbers(&data).into_iter().map(Cell::Number).collect())
}

fn numbers(data: &grana_volume::VoxelData) -> Vec<f64> {
    use grana_volume::VoxelData;
    match data {
        VoxelData::U8(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::U16(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::U32(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::U64(values) => values.iter().map(|value| *value as f64).collect(),
        VoxelData::I8(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::I16(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::I32(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::I64(values) => values.iter().map(|value| *value as f64).collect(),
        VoxelData::F32(values) => values.iter().map(|value| f64::from(*value)).collect(),
        VoxelData::F64(values) => values.clone(),
    }
}
