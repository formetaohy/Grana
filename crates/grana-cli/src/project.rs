use std::path::{Path, PathBuf};

use grana_display::{Camera, OutputSize};
use grana_event::{Control as Input, Stage, Stream};
use grana_project::ViewState;
use grana_session::Session;

use crate::Error;
use crate::command::{ProjectBuildArgs, ProjectCommand};

pub(crate) fn run(command: ProjectCommand) -> Result<String, Error> {
    match command {
        ProjectCommand::Build(arguments) => build(arguments),
    }
}

fn build(arguments: ProjectBuildArgs) -> Result<String, Error> {
    let events = arguments.events;
    let control = arguments.control;
    let mut stream = Stream::new(events, control);
    let mut input = Input::new(control, grana_sync::Cancel::new());
    match execute(arguments, &mut stream, &mut input) {
        Ok(output) => {
            stream.done(false);
            stream.line(output);
            Ok(stream.finish())
        }
        Err(error) => {
            input.poll_cancel(&mut stream);
            if input.cancelled() {
                stream.done(true);
            } else {
                stream.failed(&error);
            }
            let detail = error.to_string();
            Err(match stream.streaming() {
                true => Error::failed(detail),
                false => Error::failed_with(detail, stream.finish()),
            })
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn key(text: &str) -> String {
    let digest = grana_file::sha256_bytes(text.as_bytes());
    hex(&digest[..4])
}

fn checkpoint_prefix(output: &Path) -> String {
    let stem = output
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("project");
    format!(".{stem}.checkpoint-")
}

fn checkpoint_path(output: &Path, input_key: &str, recipe_key: &str, steps: usize) -> PathBuf {
    output.with_file_name(format!(
        "{}{input_key}-{recipe_key}-{steps:04}.grana",
        checkpoint_prefix(output)
    ))
}

fn find_checkpoint(
    output: &Path,
    input_key: &str,
    recipe_key: &str,
    limit: usize,
) -> Result<Option<(usize, PathBuf)>, Error> {
    let folder = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let prefix = format!("{}{input_key}-{recipe_key}-", checkpoint_prefix(output));
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Error::failed(format!(
                "failed to read the checkpoint folder {}: {error}",
                folder.display()
            )));
        }
    };
    let mut best: Option<(usize, PathBuf)> = None;
    for entry in entries {
        let entry = entry.map_err(|error| {
            Error::failed(format!(
                "failed to read the checkpoint folder {}: {error}",
                folder.display()
            ))
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        let Some(steps) = rest.strip_suffix(".grana") else {
            continue;
        };
        let Ok(steps) = steps.parse::<usize>() else {
            continue;
        };
        if steps <= limit && best.as_ref().is_none_or(|(held, _)| steps > *held) {
            best = Some((steps, entry.path()));
        }
    }
    Ok(best)
}

fn clear_checkpoints(output: &Path) {
    let folder = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let prefix = checkpoint_prefix(output);
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(&prefix) && name.ends_with(".grana") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn execute(
    arguments: ProjectBuildArgs,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<String, Error> {
    stream.start(format!("project build {}", arguments.input));
    let output = arguments.output;
    if !grana_project::is_project(&output) {
        return Err(Error::invalid_hint(
            "the project output ends in .grana",
            "choose an output path such as project.grana",
        ));
    }
    grana_plan::validate_target("project build", &output, grana_plan::Shape::File)
        .map_err(|error| Error::failed(error.to_string()))?;
    if !grana_image::is_remote(&arguments.input) && !Path::new(&arguments.input).exists() {
        return Err(Error::hinted(
            format!("the dataset {} does not exist", arguments.input),
            "pass an existing dataset path or a reachable remote url",
        ));
    }
    let text = std::fs::read_to_string(&arguments.script).map_err(|error| {
        Error::hinted(
            format!(
                "failed to read the recipe {}: {error}",
                arguments.script.display()
            ),
            "pass an existing recipe toml file",
        )
    })?;
    let recipe_key = key(&text);
    let recipe = grana_recipe::Recipe::parse(&text, &arguments.script.display().to_string())
        .map_err(|error| Error::failed(error.to_string()))?;
    let series = arguments.series.unwrap_or(0);
    let input_key = key(&format!("{}|{series}", arguments.input));
    let total = recipe.step_count();
    let recipe_digest = hex(&grana_file::sha256_bytes(text.as_bytes()));
    let input_fingerprint = if grana_image::is_remote(&arguments.input) {
        match grana_image::remote_digest(&arguments.input) {
            Ok(Some((content, bytes))) => {
                format!("remote:{bytes}:{}", content.hex())
            }
            _ => format!("remote:{}", arguments.input),
        }
    } else {
        let cancel = grana_sync::Cancel::new();
        match grana_file::digested(Path::new(&arguments.input), &cancel, &|_| false) {
            Ok(Some(held)) => format!("local:{}:{}", held.bytes, held.content.hex()),
            Ok(None) => return Err(Error::failed("cancelled")),
            Err(error) => {
                return Err(Error::failed(format!(
                    "failed to fingerprint {}: {error}",
                    arguments.input
                )));
            }
        }
    };
    let fingerprint = grana_plan::Fingerprint::new("project build")
        .field("input", input_fingerprint)
        .field("series", series.to_string())
        .field("recipe", recipe_digest)
        .field("steps", total.to_string())
        .finish();
    let resume_checkpoint = if arguments.resume {
        match find_checkpoint(&output, &input_key, &recipe_key, total)? {
            Some(checkpoint) => Some(checkpoint),
            None => {
                return Err(Error::hinted(
                    format!(
                        "no checkpoint for {} matches this input and recipe",
                        output.display()
                    ),
                    "run `grana project build` without --resume to start from the first step",
                ));
            }
        }
    } else {
        None
    };
    let state = match grana_plan::State::of("project", &output, &fingerprint) {
        grana_plan::State::UpToDate => grana_plan::State::UpToDate,
        _ if resume_checkpoint.is_some() => grana_plan::State::Resume,
        other => other,
    };
    let start = resume_checkpoint
        .as_ref()
        .map_or(0usize, |(steps, _)| *steps);
    let mut preview = grana_plan::Plan::new("project build", &output, fingerprint.clone(), state)
        .step("open", format!("{} series {series}", arguments.input));
    if start > 0 {
        preview = preview.step("resume", format!("from step {start} of {total}"));
    }
    for position in start..total {
        let label = recipe.step_label(position).expect("a recipe step exists");
        preview = preview.step("recipe", format!("{} {label}", position + 1));
    }
    preview = preview.step("save", format!("write project to {}", output.display()));
    stream.emit("plan", preview.event());
    if arguments.dry_run {
        return Ok(preview.dry_run());
    }
    if state == grana_plan::State::UpToDate {
        return Ok(preview.up_to_date());
    }
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| {
            Error::failed(format!("failed to create {}: {error}", parent.display()))
        })?;
    }
    let cancel = input.cancel().clone();
    let mut previous: Option<PathBuf> = None;
    let mut session = if let Some((steps, path)) = resume_checkpoint {
        stream.emit("resumed", steps);
        stream.stage(Stage::Open);
        let loaded = crate::open::session_cancelled(&path.to_string_lossy(), 0, &cancel)
            .map_err(|fault| Error::failed(fault.to_string()))?;
        input.poll_cancel(stream);
        if cancel.cancelled() {
            return Err(Error::failed("cancelled"));
        }
        previous = Some(path);
        loaded
    } else {
        clear_checkpoints(&output);
        stream.stage(Stage::Open);
        let (group, selection) = crate::selection::resolve(arguments.selection)?;
        let loaded = crate::open::session_cancelled_selected(
            &arguments.input,
            series,
            group.as_deref(),
            &selection,
            &cancel,
        )
        .map_err(|fault| Error::failed(fault.to_string()))?;
        input.poll_cancel(stream);
        if cancel.cancelled() {
            return Err(Error::failed("cancelled"));
        }
        loaded
    };
    crate::open::await_identity_cancelled(&mut session, &arguments.input, &cancel)
        .map_err(|fault| Error::failed(fault.to_string()))?;
    for position in start..total {
        let index = position + 1;
        let label = recipe.step_label(position).expect("a recipe step exists");
        input.poll_cancel(stream);
        if cancel.cancelled() {
            return Err(Error::failed("cancelled"));
        }
        stream.stage_detail(Stage::Recipe, format!("{index} {label}"));
        stream.progress("recipe", position, total);
        recipe
            .apply_step(&mut session, position, &cancel)
            .map_err(|error| {
                if cancel.cancelled() {
                    Error::failed("cancelled")
                } else {
                    Error::failed(error.to_string())
                }
            })?;
        input.poll_cancel(stream);
        if cancel.cancelled() {
            return Err(Error::failed("cancelled"));
        }
        let checkpoint = checkpoint_path(&output, &input_key, &recipe_key, index);
        let view = default_view(&session);
        crate::open::save_project_cancelled(&mut session, &checkpoint, view, &cancel)
            .map_err(|fault| Error::failed(fault.to_string()))?;
        if let Some(old) = previous.replace(checkpoint) {
            let _ = std::fs::remove_file(old);
        }
    }
    stream.progress("recipe", total, total);
    input.poll_cancel(stream);
    if cancel.cancelled() {
        return Err(Error::failed("cancelled"));
    }
    stream.stage(Stage::Save);
    crate::open::await_identity_cancelled(&mut session, &arguments.input, &cancel)
        .map_err(|fault| Error::failed(fault.to_string()))?;
    let view = match session.take_view() {
        Some(view) => view,
        None => default_view(&session),
    };
    crate::open::save_project_cancelled(&mut session, &output, view, &cancel)
        .map_err(|fault| Error::failed(fault.to_string()))?;
    input.poll_cancel(stream);
    if cancel.cancelled() {
        return Err(Error::failed("cancelled"));
    }
    if let Some(previous) = previous {
        let _ = std::fs::remove_file(previous);
    }
    clear_checkpoints(&output);
    grana_artifact::record_path_with("project", &output, Some(&fingerprint))
        .map_err(|error| Error::failed(format!("the project was saved but {error}")))?;
    Ok(format!("{}\n", output.display()))
}

fn default_view(session: &Session) -> ViewState {
    let scene = session
        .scene()
        .expect("a saved project reads an open scene");
    let mut camera = Camera::new(35.0);
    let aspect = OutputSize::ASPECT[0] as f32 / OutputSize::ASPECT[1] as f32;
    camera.fit(scene.dataset.world_size(), aspect);
    ViewState {
        camera: camera.state(),
        timeline: session.timeline().clone(),
        export: session.export(),
    }
}
