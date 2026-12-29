use std::path::PathBuf;

use grana_protocol::{Protocol, ProtocolChange};

use crate::command::{
    ProtocolCaptureArgs, ProtocolCommand, ProtocolDiffArgs, ProtocolInitArgs, ProtocolSchemaArgs,
    ProtocolSweepArgs,
};
use crate::{Code, Error};

pub(crate) fn run(command: ProtocolCommand) -> Result<String, Error> {
    match command {
        ProtocolCommand::Init(arguments) => init(arguments),
        ProtocolCommand::Capture(arguments) => capture(arguments),
        ProtocolCommand::Schema(arguments) => schema(arguments),
        ProtocolCommand::Diff(arguments) => diff(arguments),
        ProtocolCommand::Sweep(arguments) => sweep(arguments),
    }
}

fn diff_lines(changes: &[ProtocolChange]) -> String {
    let mut text = String::new();
    for change in changes {
        match (change.before(), change.after()) {
            (None, Some(after)) => text.push_str(&format!("  + {} = {after}\n", change.path())),
            (Some(before), None) => text.push_str(&format!("  - {} = {before}\n", change.path())),
            (Some(before), Some(after)) => {
                text.push_str(&format!("  ~ {}: {before} -> {after}\n", change.path()))
            }
            (None, None) => {}
        }
    }
    text
}

fn emit(protocol: &Protocol, output: Option<PathBuf>) -> Result<String, Error> {
    match output {
        Some(path) => {
            protocol.write(&path)?;
            Ok(format!("{}\n", path.display()))
        }
        None => Ok(protocol.to_toml()?),
    }
}

fn init(arguments: ProtocolInitArgs) -> Result<String, Error> {
    let series = arguments.series.unwrap_or(0);
    let spacing = crate::resources::spacing(
        arguments.spacing.as_deref(),
        "--spacing",
        "pass --spacing 0.2,0.2,1.0",
    )?;
    let time_pages = arguments.selection.time_pages;
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    let source = if arguments.input.starts_with("s3://")
        || arguments.input.starts_with("http://")
        || arguments.input.starts_with("https://")
    {
        grana_image::Source::remote_series(arguments.input.clone(), series)
    } else {
        grana_image::Source::file_series(PathBuf::from(&arguments.input), series)
    }
    .with_group(group)
    .with_selection(selection)
    .with_spacing(spacing)
    .with_time_pages(time_pages);
    let image = grana_image::Image::open(&source).map_err(|error| {
        Error::hinted(
            format!("failed to open {}: {error}", arguments.input),
            "run grana inspect on the dataset to check its readable series and channels",
        )
        .coded(Code::Input)
    })?;
    let pyramid = image.pyramid();
    let level = pyramid.level(0);
    let scale = estimate_object_diameter(&image, arguments.channel.as_deref());
    let protocol = Protocol::starter(
        pyramid.channels(),
        level,
        pyramid.frame_count(),
        arguments.preset.preset(),
        arguments.channel.as_deref(),
        arguments.secondary.as_deref(),
        scale,
    )?
    .with_segment_scale(arguments.scale)?
    .with_time_pages(time_pages);
    emit(&protocol, arguments.output)
}

fn estimate_object_diameter(image: &grana_image::Image, channel: Option<&str>) -> Option<f32> {
    let pyramid = image.pyramid();
    if pyramid.level(0).extent().z() != 1 {
        return None;
    }
    let channels = pyramid.channels();
    let index = match channel {
        None => channels
            .iter()
            .position(|channel| channel.intensity().span() > 0.0)?,
        Some(name) => channels
            .iter()
            .position(|channel| channel.name() == name)
            .or_else(|| {
                name.parse::<usize>()
                    .ok()
                    .filter(|index| *index < channels.len())
            })?,
    };
    if index >= channels.len() {
        return None;
    }
    let mut level_index = pyramid.level_count() - 1;
    for candidate in 0..pyramid.level_count() {
        let extent = pyramid.level(candidate).extent();
        if extent.x().max(extent.y()) <= 1024 {
            level_index = candidate;
            break;
        }
    }
    let level = pyramid.level(level_index);
    let extent = level.extent();
    let ranges = [0..extent.x(), 0..extent.y(), 0..extent.z()];
    let spacing = level.spacing();
    let frames = pyramid.frame_count();
    let samples = frames.min(5);
    let mut diameters = Vec::new();
    for sample in 0..samples {
        let time = if samples == 1 {
            0
        } else {
            sample * (frames - 1) / (samples - 1)
        };
        let Ok(plane) = image.read_region(
            time,
            level_index,
            index,
            &ranges,
            &grana_warp::Warp::IDENTITY,
        ) else {
            continue;
        };
        if let Some(diameter) = grana_protocol::estimate_diameter(
            &plane,
            extent.x(),
            extent.y(),
            (spacing.x(), spacing.y()),
        ) {
            diameters.push(diameter);
        }
    }
    diameters.into_iter().max_by(f32::total_cmp)
}

fn capture(arguments: ProtocolCaptureArgs) -> Result<String, Error> {
    let time_pages = arguments.selection.time_pages;
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    let mut workspace = crate::open::open_selected(
        &arguments.input,
        0,
        group.as_deref(),
        &selection,
        time_pages,
    )
    .map_err(|fault| {
        Error::failed(fault.to_string())
            .coded(Code::Input)
            .with_hint(crate::recovery::fault_hint(
                crate::recovery::Command::Project,
                &fault,
            ))
    })?;
    if workspace.project().is_none() {
        return Err(Error::failed("protocol capture reads a grana project")
            .coded(Code::Input)
            .with_hint(Some(
                "pass a .grana project or run grana protocol init on a dataset",
            )));
    }
    let protocol = workspace
        .capture_current_protocol()
        .map_err(|fault| Error::failed(fault.to_string()).coded(Code::Input))?;
    let time_pages = time_pages || protocol.time_pages();
    let protocol = protocol.with_time_pages(time_pages);
    emit(&protocol, arguments.output)
}

fn schema(arguments: ProtocolSchemaArgs) -> Result<String, Error> {
    let text = Protocol::schema_text(arguments.kind.as_deref())?;
    match arguments.output {
        Some(path) => {
            grana_file::write(&path, format!("{text}\n").as_bytes()).map_err(|error| {
                Error::hinted(
                    format!("failed to write {}: {error}", path.display()),
                    "choose a writable json output path",
                )
                .coded(Code::Output)
            })?;
            Ok(format!("{}\n", path.display()))
        }
        None => Ok(format!("{text}\n")),
    }
}

fn diff(arguments: ProtocolDiffArgs) -> Result<String, Error> {
    let base = Protocol::read(&arguments.base)?;
    let candidate = Protocol::read(&arguments.candidate)?;
    let changes = base.changes(&candidate);
    if changes.is_empty() {
        return Ok(format!(
            "identical {} {}\n  digest {}\n",
            arguments.base.display(),
            arguments.candidate.display(),
            candidate.digest()
        ));
    }
    let mut output = format!(
        "diff {} {}\n  {}\n",
        arguments.base.display(),
        arguments.candidate.display(),
        crate::format::noun(changes.len(), "change")
    );
    output.push_str(&diff_lines(&changes));
    Ok(output)
}

fn sweep(arguments: ProtocolSweepArgs) -> Result<String, Error> {
    if arguments.values.is_empty() {
        return Err(Error::invalid_hint(
            "--values lists at least one number",
            "pass comma separated numbers such as --values 0.1,0.2,0.3",
        ));
    }
    if arguments.step.trim().is_empty() || arguments.parameter.trim().is_empty() {
        return Err(Error::invalid_hint(
            "--step and --parameter name a workflow step parameter",
            "pass a workflow step id and parameter name from the protocol toml",
        ));
    }
    let protocol = Protocol::read(&arguments.protocol)?;
    std::fs::create_dir_all(&arguments.output).map_err(|error| {
        Error::hinted(
            format!("failed to create {}: {error}", arguments.output.display()),
            "choose a writable output folder for the variant protocols",
        )
        .coded(Code::Output)
    })?;
    let step = sanitize(&arguments.step);
    let parameter = sanitize(&arguments.parameter);
    let mut table = crate::format::Table::new(&["#", "value", "path"]);
    for (index, value) in arguments.values.iter().enumerate() {
        if !value.is_finite() {
            return Err(Error::invalid_hint(
                "--values holds finite numbers",
                "remove nan and infinity from --values",
            ));
        }
        let variant =
            protocol
                .clone()
                .with_parameter(&arguments.step, &arguments.parameter, *value)?;
        let path = arguments
            .output
            .join(format!("{step}-{parameter}-{index}.toml"));
        variant.write(&path)?;
        table.push([
            index.to_string(),
            value.to_string(),
            path.display().to_string(),
        ]);
    }
    Ok(table.render())
}

fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}
