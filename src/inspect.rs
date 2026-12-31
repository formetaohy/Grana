mod dataset;
mod nnunet;
mod plate;
mod project;
mod results;
mod spatial;

use std::path::Path;

use grana_core::Spacing;
use grana_image::Selection;

use crate::command::InspectArgs;
use crate::{Code, Error};

const INSPECT_HINT: &str =
    "input must be a dataset, plate, project, batch output, result folder or csv table";

struct Options<'a> {
    series: Option<usize>,
    group: Option<&'a str>,
    selection: &'a Selection,
    spacing: Option<Spacing>,
    time_pages: bool,
    stats: bool,
    slices: bool,
    csv: Option<&'a Path>,
}

pub(crate) fn run(arguments: InspectArgs) -> Result<String, Error> {
    let spacing = crate::resources::spacing(
        arguments.spacing.as_deref(),
        "--spacing",
        "pass --spacing 0.2,0.2,1.0",
    )?;
    let time_pages = arguments.selection.time_pages;
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    let options = Options {
        series: arguments.series,
        group: group.as_deref(),
        selection: &selection,
        spacing,
        time_pages,
        stats: arguments.stats,
        slices: arguments.slices,
        csv: arguments.csv.as_deref(),
    };
    describe(&arguments.input, &options)
        .map_err(|detail| Error::hinted(detail, INSPECT_HINT).coded(Code::Input))
}

fn describe(input: &str, options: &Options<'_>) -> Result<String, String> {
    let path = Path::new(input);
    let statistics = options.stats || options.slices;
    let unsupported = |kind: &str| format!("--stats and --slices apply to a dataset, not a {kind}");
    if grana_project::is_project(path) {
        if options.spacing.is_some() {
            return Err("--spacing applies to a dataset, not a project".to_string());
        }
        if statistics {
            return Err(unsupported("project"));
        }
        return project::summary(path);
    }
    if path.is_file() {
        match path.file_name().and_then(|name| name.to_str()) {
            Some("run.toml") => {
                if statistics {
                    return Err(unsupported("batch"));
                }
                return results::batch(path.parent().unwrap_or_else(|| Path::new(".")));
            }
            Some("result.toml") => {
                if statistics {
                    return Err(unsupported("result"));
                }
                return results::result(path.parent().unwrap_or_else(|| Path::new(".")));
            }
            _ => {}
        }
    }
    if path.is_dir() && path.join("run.toml").is_file() {
        if statistics {
            return Err(unsupported("batch"));
        }
        return results::batch(path);
    }
    if path.is_dir() && path.join("result.toml").is_file() {
        if statistics {
            return Err(unsupported("result"));
        }
        return results::result(path);
    }
    if let Some(project) = grana_project::package_project(path) {
        if options.spacing.is_some() {
            return Err("--spacing applies to a dataset, not a project".to_string());
        }
        if statistics {
            return Err(unsupported("project"));
        }
        return project::summary(&project);
    }
    if path.is_file()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"))
    {
        if options.spacing.is_some() {
            return Err("--spacing applies to a dataset, not a csv table".to_string());
        }
        if statistics {
            return Err(unsupported("csv table"));
        }
        return csv_summary(path);
    }
    if path.is_dir() && grana_format::nnunet::is_dataset(path) {
        if options.spacing.is_some()
            || options.series.is_some()
            || options.group.is_some()
            || !options.selection.is_empty()
            || options.time_pages
        {
            return Err(
                "the dataset options apply to a single image, not an nnU-Net folder".to_string(),
            );
        }
        if statistics {
            return Err(unsupported("nnU-Net folder"));
        }
        return nnunet::summary(path);
    }
    if options.series.is_none() && options.group.is_none() && options.selection.is_empty() {
        let source = dataset::source(
            input,
            0,
            None,
            options.selection,
            options.spacing,
            options.time_pages,
        );
        if let Some(plate) = grana_image::plate(&source).map_err(|error| error.to_string())? {
            if statistics {
                return Err(unsupported("plate"));
            }
            return plate::summary(&plate);
        }
    }
    dataset::summary(input, options)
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
