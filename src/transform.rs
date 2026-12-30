use std::path::PathBuf;

use grana_image::{Image, Source};

use crate::command::TransformArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: TransformArgs) -> Result<String, Error> {
    let scale = match arguments.scale.as_deref() {
        Some(text) => parse_scale(text)?,
        None => [1.0; 3],
    };
    if let Some(threshold) = arguments.invert_slices_above
        && !threshold.is_finite()
    {
        return Err(Error::invalid_hint(
            "--invert-slices-above must be a finite mean",
            "pass --invert-slices-above 128",
        ));
    }
    if arguments.scale.is_none() && arguments.invert_slices_above.is_none() {
        return Err(Error::invalid_hint(
            "transform needs --scale or --invert-slices-above",
            "pass --scale 1,1,5 or --invert-slices-above 128",
        ));
    }
    let time_pages = arguments.selection.time_pages;
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    let series = arguments.series.unwrap_or(0);
    let base = match grana_image::is_remote(&arguments.input) {
        true => Source::remote_series(arguments.input.clone(), series),
        false => Source::file_series(PathBuf::from(&arguments.input), series),
    };
    let source = base
        .with_group(group)
        .with_selection(selection)
        .with_time_pages(time_pages);
    let image = Image::open(&source).map_err(|error| {
        Error::hinted(
            format!("failed to open {}: {error}", arguments.input),
            "check the dataset path; run grana inspect on the dataset",
        )
        .coded(Code::Input)
    })?;
    grana_artifact::plan::validate_target(
        "transform",
        &arguments.output,
        grana_artifact::plan::Shape::Directory,
    )
    .map_err(|error| {
        Error::hinted(
            error.to_string(),
            "choose a new output folder path ending in .zarr",
        )
        .coded(Code::Output)
    })?;
    let cancel = grana_base::sync::Cancel::new();
    let mut progress = crate::progress::Progress::new();
    let mut update = |done: usize, total: usize| {
        progress.update("transforming", done, total);
    };
    let request = grana_transform::Request {
        output: &arguments.output,
        scale,
        invert_slices_above: arguments.invert_slices_above,
        array: arguments.array,
    };
    let summary =
        grana_transform::transform(&image, &request, &cancel, &mut update).map_err(|error| {
            Error::hinted(
                format!("transform failed: {error}"),
                "check the input dataset, scale and writable output path",
            )
            .coded(crate::recovery::text_code(&error.to_string()))
        })?;
    drop(update);
    progress.finish();
    grana_artifact::record_path_with("transform", &arguments.output, None).map_err(|error| {
        Error::hinted(
            format!("the transform finished but {error}"),
            "check the output folder permissions",
        )
        .coded(Code::Output)
    })?;
    let extent = summary.extent();
    Ok(format!(
        "{}\n  volume {}x{}x{} voxels, {}, {}, {}\n",
        arguments.output.display(),
        extent.x(),
        extent.y(),
        extent.z(),
        crate::format::noun(summary.channels(), "channel"),
        crate::format::noun(summary.frames() as usize, "frame"),
        crate::format::noun(summary.levels(), "level"),
    ))
}

fn parse_scale(text: &str) -> Result<[f64; 3], Error> {
    let values = text
        .split(',')
        .map(|part| part.trim().parse::<f64>())
        .collect::<Result<Vec<_>, _>>();
    let Ok(values) = values else {
        return Err(Error::invalid_hint(
            "--scale must hold three numbers, for example 1,1,5",
            "pass a comma separated --scale X,Y,Z",
        ));
    };
    if values.len() != 3
        || values
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return Err(Error::invalid_hint(
            "--scale must hold three positive finite numbers",
            "pass --scale 1,1,5",
        ));
    }
    Ok([values[0], values[1], values[2]])
}
