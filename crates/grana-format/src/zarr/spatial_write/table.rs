use std::collections::HashSet;
use std::path::Path;

use serde_json::json;

use crate::zarr::naming;

use super::{
    TableColumn, TableSpec, write_f64_array, write_group, write_i32_array, write_i64_array,
    write_scalar_string, write_string_array,
};

pub(crate) fn write(root: &Path, spec: &TableSpec) -> Result<(), String> {
    if !naming::valid(&spec.name) {
        return Err(format!(
            "the SpatialData table name `{}` is not valid",
            spec.name
        ));
    }
    if spec.rows == 0 {
        return Err("a SpatialData table holds at least one row".to_string());
    }
    let mut seen = HashSet::new();
    for column in &spec.columns {
        let name = column.name();
        if name == "_index" || !naming::valid(name) {
            return Err(format!(
                "the SpatialData table column `{name}` is not valid"
            ));
        }
        if !seen.insert(naming::fold(name)) {
            return Err(format!(
                "the SpatialData table names the column `{name}` twice"
            ));
        }
        let length = match column {
            TableColumn::Numeric { values, .. } => values.len(),
            TableColumn::Integer { values, .. } => values.len(),
            TableColumn::Categorical { codes, .. } => codes.len(),
        };
        if length != spec.rows {
            return Err(format!(
                "the SpatialData table column `{name}` holds {length} values for {} rows",
                spec.rows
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
    let Some(region_code) = categories.iter().position(|name| name == &spec.region) else {
        return Err(format!(
            "the SpatialData table region `{}` is not a category of `{}`",
            spec.region, spec.region_key
        ));
    };
    if codes.iter().any(|code| {
        *code < 0 || usize::try_from(*code).is_err() || *code as usize >= categories.len()
    }) || codes.iter().any(|code| *code != region_code as i32)
    {
        return Err(format!(
            "the SpatialData table `{}` column does not name only the region `{}`",
            spec.region_key, spec.region
        ));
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
    if values.iter().collect::<HashSet<_>>().len() != values.len() {
        return Err(format!(
            "the SpatialData table repeats an instance in `{}`",
            spec.instance_key
        ));
    }
    let base = Path::new("tables").join(&spec.name);
    write_group(
        root,
        &base,
        json!({
            "encoding-type": "anndata",
            "encoding-version": "0.1.0",
            "spatialdata-encoding-type": "ngff:regions_table",
            "version": "0.2",
            "region": spec.region,
            "region_key": spec.region_key,
            "instance_key": spec.instance_key,
        }),
    )?;
    let order = spec
        .columns
        .iter()
        .map(|column| json!(column.name()))
        .collect::<Vec<_>>();
    let obs = base.join("obs");
    write_group(
        root,
        &obs,
        json!({
            "encoding-type": "dataframe",
            "encoding-version": "0.2.0",
            "_index": "_index",
            "column-order": order,
        }),
    )?;
    let index = (0..spec.rows)
        .map(|row| i64::try_from(row).map_err(|_| "the table is too large".to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    write_i64_array(root, &obs.join("_index"), &index)?;
    for column in &spec.columns {
        match column {
            TableColumn::Numeric { name, values } => {
                write_f64_array(root, &obs.join(name), values)?;
            }
            TableColumn::Integer { name, values } => {
                write_i64_array(root, &obs.join(name), values)?;
            }
            TableColumn::Categorical {
                name,
                categories,
                codes,
            } => {
                let group = obs.join(name);
                write_group(
                    root,
                    &group,
                    json!({
                        "encoding-type": "categorical",
                        "encoding-version": "0.2.0",
                        "ordered": false,
                    }),
                )?;
                write_string_array(root, &group.join("categories"), categories)?;
                write_i32_array(root, &group.join("codes"), codes)?;
            }
        }
    }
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
    write_i64_array(root, &var.join("_index"), &[])?;
    let uns = base.join("uns");
    write_group(
        root,
        &uns,
        json!({
            "encoding-type": "dict",
            "encoding-version": "0.1.0",
        }),
    )?;
    let attrs = uns.join("spatialdata_attrs");
    write_group(
        root,
        &attrs,
        json!({
            "encoding-type": "dict",
            "encoding-version": "0.1.0",
        }),
    )?;
    write_scalar_string(root, &attrs.join("region"), &spec.region)?;
    write_scalar_string(root, &attrs.join("region_key"), &spec.region_key)?;
    write_scalar_string(root, &attrs.join("instance_key"), &spec.instance_key)?;
    Ok(())
}
