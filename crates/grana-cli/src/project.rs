use std::path::{Path, PathBuf};

use grana_display::{Camera, OutputSize};
use grana_event::{Control as Input, Event, Stage, Stream};
use grana_project::ViewState;
use grana_workspace::Workspace;

use crate::command::ProjectArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: ProjectArgs) -> Result<String, Error> {
    let events = arguments.execution.events;
    let control = arguments.execution.control;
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
            let streaming = stream.streaming();
            let output = stream.finish();
            Err(error.streamed(detail, output, streaming))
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

fn checkpoint_directory(output: &Path) -> PathBuf {
    let stem = output
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("project");
    output.with_file_name(format!(".{stem}.checkpoint"))
}

fn execute(
    arguments: ProjectArgs,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<String, Error> {
    stream.start("project", &arguments.input);
    let output = arguments.output;
    if !grana_project::is_project(&output) {
        return Err(Error::invalid_hint(
            "the project output ends in .grana",
            "choose an output path such as project.grana",
        ));
    }
    grana_plan::validate_target("project", &output, grana_plan::Shape::File).map_err(|error| {
        Error::hinted(error.to_string(), "choose an output path ending in .grana")
            .coded(Code::Output)
    })?;
    if !grana_image::is_remote(&arguments.input) && !Path::new(&arguments.input).exists() {
        return Err(Error::hinted(
            format!("dataset {} does not exist", arguments.input),
            "pass an existing dataset path or a reachable remote url",
        )
        .coded(Code::Input));
    }
    let text = std::fs::read_to_string(&arguments.script).map_err(|error| {
        Error::hinted(
            format!(
                "failed to read recipe {}: {error}",
                arguments.script.display()
            ),
            "pass an existing recipe toml file",
        )
        .coded(Code::Input)
    })?;
    let recipe = grana_recipe::Recipe::parse(&text, &arguments.script.display().to_string())
        .map_err(|error| {
            Error::hinted(
                error.to_string(),
                "fix the recipe toml step named in the error",
            )
            .coded(Code::Input)
        })?;
    let series = arguments.series.unwrap_or(0);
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
            Ok(None) => return Err(Error::failed("cancelled").coded(crate::Code::Cancelled)),
            Err(error) => {
                return Err(Error::hinted(
                    format!("failed to fingerprint {}: {error}", arguments.input),
                    "run grana inspect on the dataset to check its readable files",
                )
                .coded(crate::Code::Input));
            }
        }
    };
    let fingerprint = grana_plan::Fingerprint::new("project")
        .field("input", input_fingerprint)
        .field("series", series.to_string())
        .field("recipe", recipe_digest)
        .field("steps", total.to_string())
        .finish();
    let directory = checkpoint_directory(&output);
    let resume_steps = if arguments.resume {
        match grana_checkpoint::peek(&directory, &directory, &fingerprint) {
            Some(report)
                if !report.stale()
                    && report.saved() > 0
                    && report.last_index().is_some_and(|steps| steps <= total) =>
            {
                report.last_index()
            }
            _ => {
                return Err(Error::hinted(
                    format!(
                        "no checkpoint for {} matches this input and recipe",
                        output.display()
                    ),
                    "run grana project without --resume to start from step 1",
                )
                .coded(Code::Conflict));
            }
        }
    } else {
        None
    };
    let state = match grana_plan::State::of("project", &output, &fingerprint) {
        grana_plan::State::UpToDate => grana_plan::State::UpToDate,
        _ if resume_steps.is_some() => grana_plan::State::Resume,
        other => other,
    };
    let start = resume_steps.unwrap_or(0);
    let mut preview = grana_plan::Plan::new("project", &output, fingerprint.clone(), state)
        .step("open", format!("{} (series {series})", arguments.input));
    if start > 0 {
        preview = preview.step("resume", format!("step {start}/{total}"));
    }
    for position in start..total {
        let label = recipe.step_label(position).expect("a recipe step exists");
        preview = preview.step("recipe", format!("{} {label}", position + 1));
    }
    preview = preview.step("save", format!("project {}", output.display()));
    stream.emit(crate::plan::event(&preview));
    if arguments.execution.dry_run {
        return Ok(crate::plan::dry_run(&preview));
    }
    if state == grana_plan::State::UpToDate {
        return Ok(crate::plan::up_to_date(&preview));
    }
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| {
            Error::hinted(
                format!("failed to create {}: {error}", parent.display()),
                "choose a writable output path ending in .grana",
            )
            .coded(Code::Output)
        })?;
    }
    let cancel = input.cancel().clone();
    let mut checkpoint =
        grana_checkpoint::Checkpoint::open(&directory, &directory, &fingerprint, arguments.resume)
            .map_err(|error| Error::failed(error.to_string()).coded(Code::Conflict))?;
    let resume_file = checkpoint.blocks().last().and_then(|block| {
        block
            .files()
            .first()
            .map(|file| (block.index(), directory.join(file.path())))
    });
    if arguments.resume && resume_file.is_none() {
        return Err(Error::hinted(
            format!(
                "no checkpoint for {} matches this input and recipe",
                output.display()
            ),
            "run grana project without --resume to start from step 1",
        )
        .coded(Code::Conflict));
    }
    let start = resume_file.as_ref().map_or(start, |(steps, _)| *steps);
    let mut workspace =
        if let Some((steps, path)) = resume_file {
            stream.emit(Event::new("resumed").field("count", steps));
            stream.stage(Stage::Open);
            let loaded = crate::open::open_cancelled(&path.to_string_lossy(), 0, &cancel).map_err(
                |fault| {
                    let code = crate::recovery::fault_code(&fault);
                    Error::failed(fault.to_string()).coded(code).with_hint(
                        crate::recovery::fault_hint(crate::recovery::Command::Project, &fault),
                    )
                },
            )?;
            input.poll_cancel(stream);
            if cancel.cancelled() {
                return Err(Error::failed("cancelled").coded(crate::Code::Cancelled));
            }
            loaded
        } else {
            stream.stage(Stage::Open);
            let (group, selection) = crate::selection::resolve(arguments.selection)?;
            let loaded =
                crate::open::open_cancelled_selected(
                    &arguments.input,
                    series,
                    group.as_deref(),
                    &selection,
                    &cancel,
                )
                .map_err(|fault| {
                    let code = crate::recovery::fault_code(&fault);
                    Error::failed(fault.to_string()).coded(code).with_hint(
                        crate::recovery::fault_hint(crate::recovery::Command::Project, &fault),
                    )
                })?;
            input.poll_cancel(stream);
            if cancel.cancelled() {
                return Err(Error::failed("cancelled").coded(crate::Code::Cancelled));
            }
            loaded
        };
    crate::open::await_identity_cancelled(&mut workspace, &arguments.input, &cancel).map_err(
        |fault| {
            let code = crate::recovery::fault_code(&fault);
            Error::failed(fault.to_string())
                .coded(code)
                .with_hint(crate::recovery::fault_hint(
                    crate::recovery::Command::Project,
                    &fault,
                ))
        },
    )?;
    for position in start..total {
        let index = position + 1;
        let label = recipe.step_label(position).expect("a recipe step exists");
        input.poll_cancel(stream);
        if cancel.cancelled() {
            return Err(Error::failed("cancelled").coded(crate::Code::Cancelled));
        }
        stream.stage_detail(Stage::Recipe, format!("{index} {label}"));
        stream.progress("recipe", position, total);
        recipe
            .apply_step(&mut workspace, position, &cancel)
            .map_err(|error| {
                if cancel.cancelled() {
                    Error::failed("cancelled").coded(crate::Code::Cancelled)
                } else {
                    let detail = error.to_string();
                    let code = crate::recovery::text_code(&detail);
                    Error::hinted(
                        detail,
                        "fix the recipe step named in the error and rerun with --resume",
                    )
                    .coded(code)
                }
            })?;
        input.poll_cancel(stream);
        if cancel.cancelled() {
            return Err(Error::failed("cancelled").coded(crate::Code::Cancelled));
        }
        let snapshot = directory.join(format!("step-{index:04}.grana"));
        let view = default_view(&workspace);
        crate::open::save_project_cancelled(&mut workspace, &snapshot, view, &cancel).map_err(
            |fault| {
                let code = crate::recovery::fault_code(&fault);
                Error::failed(fault.to_string()).coded(code)
            },
        )?;
        checkpoint
            .record(index, None, &[snapshot])
            .map_err(|error| Error::failed(error.to_string()).coded(Code::Output))?;
        checkpoint
            .retain_last()
            .map_err(|error| Error::failed(error.to_string()).coded(Code::Output))?;
    }
    stream.progress("recipe", total, total);
    input.poll_cancel(stream);
    if cancel.cancelled() {
        return Err(Error::failed("cancelled").coded(crate::Code::Cancelled));
    }
    stream.stage(Stage::Save);
    crate::open::await_identity_cancelled(&mut workspace, &arguments.input, &cancel).map_err(
        |fault| {
            let code = crate::recovery::fault_code(&fault);
            Error::failed(fault.to_string())
                .coded(code)
                .with_hint(crate::recovery::fault_hint(
                    crate::recovery::Command::Project,
                    &fault,
                ))
        },
    )?;
    let view = match workspace.take_view() {
        Some(view) => view,
        None => default_view(&workspace),
    };
    crate::open::save_project_cancelled(&mut workspace, &output, view, &cancel).map_err(
        |fault| {
            let code = crate::recovery::fault_code(&fault);
            Error::failed(fault.to_string())
                .coded(code)
                .with_hint(Some("choose a writable output path ending in .grana"))
        },
    )?;
    input.poll_cancel(stream);
    if cancel.cancelled() {
        return Err(Error::failed("cancelled").coded(crate::Code::Cancelled));
    }
    checkpoint
        .complete()
        .map_err(|error| Error::failed(error.to_string()).coded(Code::Output))?;
    grana_artifact::record_path_with("project", &output, Some(&fingerprint)).map_err(|error| {
        Error::hinted(
            format!("project saved but {error}"),
            "check the output folder permissions",
        )
        .coded(Code::Output)
    })?;
    Ok(format!("{}\n", output.display()))
}

fn default_view(workspace: &Workspace) -> ViewState {
    let scene = workspace
        .scene()
        .expect("a saved project reads an open scene");
    let mut camera = Camera::new(35.0);
    let aspect = OutputSize::ASPECT[0] as f32 / OutputSize::ASPECT[1] as f32;
    camera.fit(scene.dataset.world_size(), aspect);
    ViewState {
        camera: camera.state(),
        timeline: workspace.timeline().clone(),
        export: workspace.export(),
    }
}
