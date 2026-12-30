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
    let spacing = crate::resources::spacing(
        arguments.spacing.as_deref(),
        "--spacing",
        "pass --spacing 0.2,0.2,1.0",
    )?;
    let time_pages = arguments.selection.time_pages;
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    describe(
        &arguments.input,
        arguments.series,
        group.as_deref(),
        &selection,
        spacing,
        time_pages,
        arguments.stats,
    )
    .map_err(|detail| Error::hinted(detail, INSPECT_HINT).coded(Code::Input))
}

fn describe(
    input: &str,
    series: Option<usize>,
    group: Option<&str>,
    selection: &grana_image::Selection,
    spacing: Option<grana_core::Spacing>,
    time_pages: bool,
    stats: bool,
) -> Result<String, String> {
    let path = Path::new(input);
    if grana_project::is_project(path) {
        if spacing.is_some() {
            return Err("--spacing applies to a dataset, not a project".to_string());
        }
        if stats {
            return Err("--stats applies to a dataset, not a project".to_string());
        }
        return project::summary(path);
    }
    if path.is_file() {
        match path.file_name().and_then(|name| name.to_str()) {
            Some("run.toml") => {
                if stats {
                    return Err("--stats applies to a dataset, not a batch".to_string());
                }
                return results::batch(path.parent().unwrap_or_else(|| Path::new(".")));
            }
            Some("result.toml") => {
                if stats {
                    return Err("--stats applies to a dataset, not a result".to_string());
                }
                return results::result(path.parent().unwrap_or_else(|| Path::new(".")));
            }
            _ => {}
        }
    }
    if path.is_dir() && path.join("run.toml").is_file() {
        if stats {
            return Err("--stats applies to a dataset, not a batch".to_string());
        }
        return results::batch(path);
    }
    if path.is_dir() && path.join("result.toml").is_file() {
        if stats {
            return Err("--stats applies to a dataset, not a result".to_string());
        }
        return results::result(path);
    }
    if let Some(project) = grana_project::package_project(path) {
        if spacing.is_some() {
            return Err("--spacing applies to a dataset, not a project".to_string());
        }
        if stats {
            return Err("--stats applies to a dataset, not a project".to_string());
        }
        return project::summary(&project);
    }
    if path.is_file()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"))
    {
        if spacing.is_some() {
            return Err("--spacing applies to a dataset, not a csv table".to_string());
        }
        if stats {
            return Err("--stats applies to a dataset, not a csv table".to_string());
        }
        return csv_summary(path);
    }
    if series.is_none() && group.is_none() && selection.is_empty() {
        let source = dataset::source(input, 0, None, selection, spacing, time_pages);
        if let Some(plate) = grana_image::plate(&source).map_err(|error| error.to_string())? {
            if stats {
                return Err("--stats applies to a dataset, not a plate".to_string());
            }
            return plate::summary(&plate);
        }
    }
    dataset::summary(
        input,
        series.unwrap_or(0),
        group,
        selection,
        spacing,
        time_pages,
        stats,
    )
}

fn csv_summary(path: &Path) -> Result<String, String> {
    let table = crate::app::query::TableData::load(path)?;
    Ok(format!(
        "csv {}\n  rows {}\n  columns {}\n",
        path.display(),
        table.rows().len(),
        table.columns().join(", ")
    ))
}
