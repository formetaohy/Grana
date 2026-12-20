use std::collections::HashSet;
use std::path::Path;

use serde_json::json;

use crate::zarr::naming;

use super::{
    SpatialFormat, TableColumn, TableEmbed, TableMatrix, TableSpec, TableUns, write_f64_array,
    write_f64_matrix, write_group, write_i32_array, write_i64_array, write_scalar_bool,
    write_scalar_f64, write_scalar_string, write_string_array,
};

pub(crate) fn write(root: &Path, spec: &TableSpec, format: SpatialFormat) -> Result<(), String> {
    validate(spec)?;
    let base = Path::new("tables").join(&spec.name);
    let region = match spec.regions.as_slice() {
        [only] => json!(only),
        regions => json!(regions),
    };
    let attributes = match format {
        SpatialFormat::Storage04 => json!({
            "encoding-type": "anndata",
            "encoding-version": "0.1.0",
            "spatialdata-encoding-type": "ngff:regions_table",
            "version": "0.2",
            "region": region,
            "region_key": spec.region_key,
            "instance_key": spec.instance_key,
        }),
        SpatialFormat::Storage05Draft => json!({
            "encoding-type": "anndata",
            "encoding-version": "0.1.0",
            "spatialdata-encoding-type": "ngff:regions_table",
            "spatialdata_attrs": { "version": "0.3" },
            "region": region,
            "region_key": spec.region_key,
            "instance_key": spec.instance_key,
        }),
    };
    write_group(root, &base, attributes)?;
    let obs = base.join("obs");
    write_frame(root, &obs, &spec.columns, spec.rows)?;
    let var = base.join("var");
    write_group(
        root,
        &var,
        json!({
            "encoding-type": "dataframe",
            "encoding-version": "0.2.0",
            "_index": "_index",
            "column-order": [],
        }),
    )?;
    write_string_array(root, &var.join("_index"), &spec.variables)?;
    if !spec.layers.is_empty() {
        let layers = base.join("layers");
        let mut keys = spec
            .layers
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        keys.sort();
        write_group(
            root,
            &layers,
            json!({
                "encoding-type": "dict",
                "encoding-version": "0.1.0",
                "keys": keys,
            }),
        )?;
        for (name, matrix) in &spec.layers {
            write_f64_matrix(root, &layers.join(name), matrix)?;
        }
    }
    if !spec.obsm.is_empty() {
        let obsm = base.join("obsm");
        let mut keys = spec
            .obsm
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        keys.sort();
        write_group(
            root,
            &obsm,
            json!({
                "encoding-type": "dict",
                "encoding-version": "0.1.0",
                "keys": keys,
            }),
        )?;
        for (name, embed) in &spec.obsm {
            match embed {
                TableEmbed::Matrix(matrix) => write_f64_matrix(root, &obsm.join(name), matrix)?,
                TableEmbed::Frame(columns) => {
                    write_frame(root, &obsm.join(name), columns, spec.rows)?
                }
            }
        }
    }
    let uns = base.join("uns");
    let mut keys = spec
        .uns
        .iter()
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    keys.push("spatialdata_attrs".to_string());
    keys.sort();
    write_group(
        root,
        &uns,
        json!({
            "encoding-type": "dict",
            "encoding-version": "0.1.0",
            "keys": keys,
        }),
    )?;
    for (name, value) in &spec.uns {
        let path = uns.join(name);
        match value {
            TableUns::Text(text) => write_scalar_string(root, &path, text)?,
            TableUns::Number(number) => write_scalar_f64(root, &path, *number)?,
            TableUns::Boolean(flag) => write_scalar_bool(root, &path, *flag)?,
            TableUns::Texts(values) => write_string_array(root, &path, values)?,
            TableUns::Numbers(values) => write_f64_array(root, &path, values)?,
        }
    }
    let attrs = uns.join("spatialdata_attrs");
    write_group(
        root,
        &attrs,
        json!({
            "encoding-type": "dict",
            "encoding-version": "0.1.0",
        }),
    )?;
    match spec.regions.as_slice() {
        [only] => write_scalar_string(root, &attrs.join("region"), only)?,
        regions => write_string_array(root, &attrs.join("region"), regions)?,
    }
    write_scalar_string(root, &attrs.join("region_key"), &spec.region_key)?;
    write_scalar_string(root, &attrs.join("instance_key"), &spec.instance_key)?;
    Ok(())
}

fn validate(spec: &TableSpec) -> Result<(), String> {
    if !naming::valid(&spec.name) {
        return Err(format!(
            "the SpatialData table name `{}` is not valid",
            spec.name
        ));
    }
    if spec.rows == 0 {
        return Err("a SpatialData table holds at least one row".to_string());
    }
    if spec.regions.is_empty() {
        return Err("a SpatialData table names at least one region".to_string());
    }
    let mut region_set = HashSet::new();
    for region in &spec.regions {
        if !naming::valid(region) {
            return Err(format!(
                "the SpatialData table region `{region}` is not valid"
            ));
        }
        if !region_set.insert(region.as_str()) {
            return Err(format!(
                "the SpatialData table names the region `{region}` twice"
            ));
        }
    }
    validate_columns("obs", &spec.columns, spec.rows)?;
    let mut variable_set = HashSet::new();
    for variable in &spec.variables {
        if variable == "_index" || !naming::valid(variable) {
            return Err(format!(
                "the SpatialData table variable `{variable}` is not valid"
            ));
        }
        if !variable_set.insert(naming::fold(variable)) {
            return Err(format!(
                "the SpatialData table names the variable `{variable}` twice"
            ));
        }
    }
    let region_column = spec.columns.iter().find(|column| {
        column.name() == spec.region_key && matches!(column, TableColumn::Categorical { .. })
    });
    let Some(TableColumn::Categorical {
        categories, codes, ..
    }) = region_column
    else {
        return Err(format!(
            "the SpatialData table lacks a categorical `{}` column",
            spec.region_key
        ));
    };
    let mut category_set = HashSet::new();
    for category in categories {
        if !category_set.insert(category.as_str()) {
            return Err(format!(
                "the SpatialData table names the category `{category}` twice"
            ));
        }
    }
    let instance_column = spec.columns.iter().find(|column| {
        column.name() == spec.instance_key && matches!(column, TableColumn::Integer { .. })
    });
    let Some(TableColumn::Integer { values, .. }) = instance_column else {
        return Err(format!(
            "the SpatialData table lacks an integer `{}` column",
            spec.instance_key
        ));
    };
    let mut observed = HashSet::new();
    let mut pairs = HashSet::new();
    for (row, code) in codes.iter().enumerate() {
        if *code < 0 || usize::try_from(*code).is_err() || *code as usize >= categories.len() {
            return Err(format!(
                "the SpatialData table `{}` column holds an invalid code at row {row}",
                spec.region_key
            ));
        }
        let region = &categories[*code as usize];
        if !region_set.contains(region.as_str()) {
            return Err(format!(
                "the SpatialData table region `{region}` is not declared"
            ));
        }
        observed.insert(region.as_str());
        if !pairs.insert((region.as_str(), values[row])) {
            return Err(format!(
                "the SpatialData table repeats an instance in `{}`",
                spec.instance_key
            ));
        }
    }
    if observed != region_set {
        return Err(
            "the SpatialData table region column does not name every declared region".to_string(),
        );
    }
    let mut layer_names = HashSet::new();
    for (name, matrix) in &spec.layers {
        if !naming::valid(name) || !layer_names.insert(naming::fold(name)) {
            return Err(format!("the SpatialData layer name `{name}` is not valid"));
        }
        validate_matrix(&format!("layers/{name}"), matrix, spec.rows)?;
        if matrix.columns != spec.variables.len() {
            return Err(format!(
                "the SpatialData layer `{name}` holds {} columns for {} variables",
                matrix.columns,
                spec.variables.len()
            ));
        }
    }
    let mut embed_names = HashSet::new();
    for (name, embed) in &spec.obsm {
        if !naming::valid(name) || !embed_names.insert(naming::fold(name)) {
            return Err(format!("the SpatialData obsm name `{name}` is not valid"));
        }
        match embed {
            TableEmbed::Matrix(matrix) => {
                validate_matrix(&format!("obsm/{name}"), matrix, spec.rows)?
            }
            TableEmbed::Frame(columns) => {
                validate_columns(&format!("obsm/{name}"), columns, spec.rows)?
            }
        }
    }
    let mut uns_names = HashSet::new();
    for (name, _) in &spec.uns {
        if name == "spatialdata_attrs"
            || !naming::valid(name)
            || !uns_names.insert(naming::fold(name))
        {
            return Err(format!("the SpatialData uns name `{name}` is not valid"));
        }
    }
    Ok(())
}

fn validate_matrix(slot: &str, matrix: &TableMatrix, rows: usize) -> Result<(), String> {
    if matrix.rows != rows {
        return Err(format!(
            "the SpatialData {slot} holds {} rows for {rows} observations",
            matrix.rows
        ));
    }
    let expected = matrix
        .rows
        .checked_mul(matrix.columns)
        .ok_or_else(|| format!("the SpatialData {slot} matrix overflows"))?;
    if matrix.values.len() != expected {
        return Err(format!(
            "the SpatialData {slot} holds {} values for {} rows and {} columns",
            matrix.values.len(),
            matrix.rows,
            matrix.columns
        ));
    }
    Ok(())
}

fn validate_columns(slot: &str, columns: &[TableColumn], rows: usize) -> Result<(), String> {
    let mut seen = HashSet::new();
    for column in columns {
        let name = column.name();
        if name == "_index" || !naming::valid(name) {
            return Err(format!(
                "the SpatialData {slot} column `{name}` is not valid"
            ));
        }
        if !seen.insert(naming::fold(name)) {
            return Err(format!(
                "the SpatialData {slot} names the column `{name}` twice"
            ));
        }
        let length = match column {
            TableColumn::Numeric { values, .. } => values.len(),
            TableColumn::Integer { values, .. } => values.len(),
            TableColumn::Categorical { codes, .. } => codes.len(),
        };
        if length != rows {
            return Err(format!(
                "the SpatialData {slot} column `{name}` holds {length} values for {rows} rows"
            ));
        }
    }
    Ok(())
}

fn write_frame(
    root: &Path,
    group: &Path,
    columns: &[TableColumn],
    rows: usize,
) -> Result<(), String> {
    let order = columns
        .iter()
        .map(|column| json!(column.name()))
        .collect::<Vec<_>>();
    write_group(
        root,
        group,
        json!({
            "encoding-type": "dataframe",
            "encoding-version": "0.2.0",
            "_index": "_index",
            "column-order": order,
        }),
    )?;
    let index = (0..rows)
        .map(|row| i64::try_from(row).map_err(|_| "the table is too large".to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    write_i64_array(root, &group.join("_index"), &index)?;
    for column in columns {
        match column {
            TableColumn::Numeric { name, values } => {
                write_f64_array(root, &group.join(name), values)?;
            }
            TableColumn::Integer { name, values } => {
                write_i64_array(root, &group.join(name), values)?;
            }
            TableColumn::Categorical {
                name,
                categories,
                codes,
            } => {
                let categorical = group.join(name);
                write_group(
                    root,
                    &categorical,
                    json!({
                        "encoding-type": "categorical",
                        "encoding-version": "0.2.0",
                        "ordered": false,
                    }),
                )?;
                write_string_array(root, &categorical.join("categories"), categories)?;
                write_i32_array(root, &categorical.join("codes"), codes)?;
            }
        }
    }
    Ok(())
}
