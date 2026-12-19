use grana_display::{Camera, OutputSize};
use grana_event::{Control as Input, Stream};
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
            stream.emit("done", "cancelled=false");
            stream.line(format!("{}\n", output.display()));
            Ok(stream.finish())
        }
        Err(error) => {
            if input.cancelled() {
                stream.emit("done", "cancelled=true");
            } else {
                stream.emit("failed", error.to_string());
            }
            let detail = error.to_string();
            Err(match stream.streaming() {
                true => Error::failed(detail),
                false => Error::failed_with(detail, stream.finish()),
            })
        }
    }
}

fn execute(
    arguments: ProjectBuildArgs,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<std::path::PathBuf, Error> {
    stream.emit("start", format!("project build {}", arguments.input));
    let output = arguments.output;
    if !grana_project::is_project(&output) {
        return Err(Error::invalid("the project output ends in .grana"));
    }
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| {
            Error::failed(format!("failed to create {}: {error}", parent.display()))
        })?;
    }
    let recipe = grana_recipe::Recipe::read(&arguments.script)
        .map_err(|error| Error::failed(error.to_string()))?;
    let cancel = input.cancel().clone();
    stream.emit("step", "open");
    let series = arguments.series.unwrap_or(0);
    let mut session = crate::open::session_cancelled(&arguments.input, series, &cancel)
        .map_err(|fault| Error::failed(fault.to_string()))?;
    input.poll_cancel(stream);
    if cancel.cancelled() {
        return Err(Error::failed("cancelled"));
    }
    stream.emit("step", "recipe");
    recipe
        .run(&mut session, &cancel, &mut |index, total, label| {
            input.poll_cancel(stream);
            stream.emit("step", format!("recipe {index} {label}"));
            stream.emit("progress", format!("{} {total}", index.saturating_sub(1)));
        })
        .map_err(|error| {
            if cancel.cancelled() {
                Error::failed("cancelled")
            } else {
                Error::failed(error.to_string())
            }
        })?;
    stream.emit(
        "progress",
        format!("{} {}", recipe.step_count(), recipe.step_count()),
    );
    input.poll_cancel(stream);
    if cancel.cancelled() {
        return Err(Error::failed("cancelled"));
    }
    stream.emit("step", "save");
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
    Ok(output)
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
