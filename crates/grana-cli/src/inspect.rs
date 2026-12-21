mod dataset;
mod plate;
mod project;
mod results;
mod spatial;

use std::path::Path;

use crate::command::InspectArgs;
use crate::{Code, Error};

const INSPECT_HINT: &str =
    "input must be a dataset, plate, project, batch output, result folder or csv table";

pub(crate) fn run(arguments: InspectArgs) -> Result<String, Error> {
    if arguments.tables {
        let names = grana_query::tables(&arguments.input)
            .map_err(|detail| Error::hinted(detail, INSPECT_HINT).coded(Code::Input))?;
        let mut output = String::new();
        for name in names {
            output.push_str(&name);
            output.push('\n');
        }
        return Ok(output);
    }
    let querying = arguments.table.is_some()
        || !arguments.filters.is_empty()
        || arguments.columns.is_some()
        || arguments.group_by.is_some()
        || !arguments.aggregates.is_empty()
        || arguments.sort.is_some()
        || arguments.limit.is_some()
        || arguments.csv.is_some();
    if querying {
        let columns = arguments.columns.map(|text| {
            text.split(',')
                .map(|column| column.trim().to_string())
                .filter(|column| !column.is_empty())
                .collect::<Vec<_>>()
        });
        let query = grana_query::Query {
            table: arguments.table,
            filters: arguments.filters,
            columns,
            group_by: arguments.group_by,
            aggregates: arguments.aggregates,
            sort: arguments.sort,
            limit: arguments.limit,
            output: arguments.csv,
        };
        return grana_query::run_query(&arguments.input, &query).map_err(|detail| {
            Error::hinted(
                detail,
                "run grana inspect on a table csv to list its columns, or --tables for table names",
            )
            .coded(Code::Input)
        });
    }
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    describe(
        &arguments.input,
        arguments.series,
        group.as_deref(),
        &selection,
    )
    .map_err(|detail| Error::hinted(detail, INSPECT_HINT).coded(Code::Input))
}

fn describe(
    input: &str,
    series: Option<usize>,
    group: Option<&str>,
    selection: &grana_image::Selection,
) -> Result<String, String> {
    let path = Path::new(input);
    if grana_project::is_project(path) {
        return project::summary(path);
    }
    if path.is_file() {
        match path.file_name().and_then(|name| name.to_str()) {
            Some("run.toml") => {
                return results::batch(path.parent().unwrap_or_else(|| Path::new(".")));
            }
            Some("result.toml") => {
                return results::result(path.parent().unwrap_or_else(|| Path::new(".")));
            }
            _ => {}
        }
    }
    if path.is_dir() && path.join("run.toml").is_file() {
        return results::batch(path);
    }
    if path.is_dir() && path.join("result.toml").is_file() {
        return results::result(path);
    }
    if let Some(project) = grana_project::package_project(path) {
        return project::summary(&project);
    }
    if path.is_file()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"))
    {
        return csv_summary(path);
    }
    if series.is_none() && group.is_none() && selection.is_empty() {
        let source = dataset::source(input, 0, None, selection);
        if let Some(plate) = grana_image::plate(&source).map_err(|error| error.to_string())? {
            return plate::summary(&plate);
        }
    }
    dataset::summary(input, series.unwrap_or(0), group, selection)
}

fn csv_summary(path: &Path) -> Result<String, String> {
    let table = grana_query::TableData::load(path)?;
    Ok(format!(
        "csv {}\n  rows {}, columns {}\n  columns {}\n",
        path.display(),
        table.rows().len(),
        table.columns().len(),
        table.columns().join(", ")
    ))
}
