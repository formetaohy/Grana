use std::collections::HashSet;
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

pub(super) fn frame(root: &Root, group: &str, slot: &str) -> Result<DataFrame, Error> {
    let path = hcs::join(group, slot);
    let origin = root.tag(&path);
    let attributes = attributes(root, &path)?;
    let encoding = encoding(&origin, &attributes)?;
    if encoding != "dataframe" {
        return Err(metadata_error(
            &origin,
            format!("the `{slot}` slot is encoded as `{encoding}`, not a dataframe"),
        ));
    }
    if attributes.get("encoding-version").and_then(Value::as_str) == Some("0.3.0") {
        return frame_v03(root, &path, &origin, &attributes);
    }
    let index_name = attributes
        .get("_index")
        .and_then(Value::as_str)
        .filter(|held| !held.is_empty())
        .ok_or_else(|| metadata_error(&origin, format!("the `{slot}` frame names no index")))
        .map(str::to_string)?;
    let index = column(root, &path, &index_name)?;
    let rows = index.len();
    let columns = match attributes.get("column-order") {
        Some(Value::Array(order)) => order
            .iter()
            .map(|name| {
                let name = name.as_str().ok_or_else(|| {
                    metadata_error(&origin, format!("the `{slot}` column order is not strings"))
                })?;
                if name == index_name {
                    return Err(metadata_error(
                        &origin,
                        format!("the `{slot}` frame lists its index `{name}` as a column"),
                    ));
                }
                Ok((name.to_string(), column(root, &path, name)?))
            })
            .collect::<Result<Vec<_>, Error>>()?,
        Some(_) => {
            return Err(metadata_error(
                &origin,
                format!("the `{slot}` column order is not a list"),
            ));
        }
        None => {
            let Some(names) = children(root, &path)? else {
                return Err(metadata_error(
                    &origin,
                    format!(
                        "the remote `{slot}` frame cannot be enumerated without consolidated metadata, a grana manifest or a server listing; write consolidated metadata or a grana manifest beside the dataset, or open an s3:// location that supports listing, or select explicit columns with {}",
                        root.selection_hint(&path)
                    ),
                ));
            };
            let mut held = Vec::new();
            for name in names {
                if name != index_name {
                    held.push((name.clone(), column(root, &path, &name)?));
                }
            }
            held
        }
    };
    for (name, values) in &columns {
        if values.len() != rows {
            return Err(metadata_error(
                &origin,
                format!(
                    "the column `{name}` of `{slot}` holds {} values for {rows} rows",
                    values.len()
                ),
            ));
        }
    }
    Ok(DataFrame {
        index_name,
        index,
        columns,
    })
}

fn frame_v03(
    root: &Root,
    path: &str,
    origin: &str,
    attributes: &Map<String, Value>,
) -> Result<DataFrame, Error> {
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
    let mut index = vec![Cell::Missing; rows];
    let mut columns = Vec::with_capacity(total.saturating_sub(1));
    for (position, name) in names.iter().enumerate() {
        let child = format!("column_{position}");
        let display = match name.is_empty() {
            true => format!("column_{position}"),
            false => name.clone(),
        };
        let values = column_at(root, path, &child, &display)?;
        if values.len() != rows {
            return Err(metadata_error(
                origin,
                format!(
                    "the column `{display}` of the dataframe 0.3 holds {} values for {rows} rows",
                    values.len()
                ),
            ));
        }
        if index_position == Some(position) {
            index_name = name.clone();
            index = values;
        } else {
            columns.push((name.clone(), values));
        }
    }
    Ok(DataFrame {
        index_name,
        index,
        columns,
    })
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

pub(super) fn matrix(root: &Root, group: &str, name: &str) -> Result<Matrix, Error> {
    let path = hcs::join(group, name);
    let origin = root.tag(&path);
    match open_array(root, &path) {
        Ok(array) => dense(&origin, &array),
        Err(_) => {
            let attributes = attributes(root, &path)?;
            let encoding = encoding(&origin, &attributes)?;
            match encoding.as_str() {
                "csr_matrix" => sparse(root, &path, &origin, true),
                "csc_matrix" => sparse(root, &path, &origin, false),
                other => Err(unsupported(
                    &origin,
                    format!("the matrix `{name}` is encoded as `{other}`"),
                )),
            }
        }
    }
}

pub(super) fn embed(root: &Root, group: &str, name: &str) -> Result<Embed, Error> {
    let path = hcs::join(group, name);
    let origin = root.tag(&path);
    match open_array(root, &path) {
        Ok(array) => Ok(Embed::Matrix(dense(&origin, &array)?)),
        Err(_) => {
            let attributes = attributes(root, &path)?;
            let encoding = encoding(&origin, &attributes)?;
            match encoding.as_str() {
                "dataframe" => frame(root, group, name).map(Embed::Frame),
                "csr_matrix" => sparse(root, &path, &origin, true).map(Embed::Matrix),
                "csc_matrix" => sparse(root, &path, &origin, false).map(Embed::Matrix),
                other => Err(unsupported(
                    &origin,
                    format!("the embedding `{name}` is encoded as `{other}`"),
                )),
            }
        }
    }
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

fn dense(origin: &str, array: &Array<dyn ReadableStorageTraits>) -> Result<Matrix, Error> {
    let shape = array.shape();
    if shape.len() != 2 {
        return Err(metadata_error(
            origin,
            "a table matrix is not two dimensional",
        ));
    }
    let (rows, columns) = (shape[0], shape[1]);
    if rows
        .checked_mul(columns)
        .is_none_or(|count| count > ELEMENT_LIMIT)
    {
        return Err(unsupported(
            origin,
            format!("the matrix holds {rows} by {columns} values, more than can be held"),
        ));
    }
    if array.data_type() == &string() {
        return Err(unsupported(origin, "a table matrix holds strings"));
    }
    let element = element::of(origin, array)?;
    if element.components() != 1 {
        return Err(unsupported(origin, "a table matrix holds complex values"));
    }
    let data = element::retrieve(array, &whole(array), origin)?;
    let values = numbers(&data);
    let rows = usize::try_from(rows).map_err(|_| unsupported(origin, "the matrix is too large"))?;
    let cols =
        usize::try_from(columns).map_err(|_| unsupported(origin, "the matrix is too large"))?;
    Ok(Matrix::Dense { rows, cols, values })
}

fn sparse(root: &Root, group: &str, origin: &str, csr: bool) -> Result<Matrix, Error> {
    let attributes = attributes(root, group)?;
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
    let data = numeric_column(root, group, origin, "data")?;
    let indices = index_column(root, group, origin, "indices")?;
    let indptr = index_column(root, group, origin, "indptr")?;
    let major = if csr { rows } else { cols };
    let minor = if csr { cols } else { rows };
    if indptr.len() != major + 1 {
        return Err(metadata_error(
            origin,
            format!(
                "a sparse matrix indptr holds {} entries for {major} major entries",
                indptr.len()
            ),
        ));
    }
    if indptr.first() != Some(&0) || indptr.windows(2).any(|pair| pair[0] > pair[1]) {
        return Err(metadata_error(
            origin,
            "a sparse matrix indptr is not a rising range from zero",
        ));
    }
    if indptr.last() != Some(&data.len()) {
        return Err(metadata_error(
            origin,
            "a sparse matrix indptr ends outside its data",
        ));
    }
    if indices.iter().any(|index| *index >= minor) {
        return Err(metadata_error(
            origin,
            "a sparse matrix index lies outside its minor dimension",
        ));
    }
    if data.len() as u64 > ELEMENT_LIMIT {
        return Err(unsupported(
            origin,
            "the sparse matrix holds more values than can be held",
        ));
    }
    Ok(if csr {
        Matrix::Csr {
            rows,
            cols,
            data,
            indices,
            indptr,
        }
    } else {
        Matrix::Csc {
            rows,
            cols,
            data,
            indices,
            indptr,
        }
    })
}

fn numeric_column(root: &Root, group: &str, origin: &str, name: &str) -> Result<Vec<f64>, Error> {
    column(root, group, name).and_then(|values| {
        values
            .into_iter()
            .map(|value| match value {
                Cell::Number(number) => Ok(number),
                _ => Err(metadata_error(
                    origin,
                    format!("the sparse matrix `{name}` is not numeric"),
                )),
            })
            .collect()
    })
}

fn index_column(root: &Root, group: &str, origin: &str, name: &str) -> Result<Vec<usize>, Error> {
    numeric_column(root, group, origin, name).and_then(|values| {
        values
            .iter()
            .map(|value| {
                if *value < 0.0 || value.fract() != 0.0 {
                    return Err(metadata_error(
                        origin,
                        format!("the sparse matrix `{name}` is not a list of indices"),
                    ));
                }
                usize::try_from(*value as u64).map_err(|_| {
                    metadata_error(origin, format!("the sparse matrix `{name}` is too large"))
                })
            })
            .collect()
    })
}
