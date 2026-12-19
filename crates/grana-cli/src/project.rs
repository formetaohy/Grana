use grana_display::{Camera, OutputSize};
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
    let series = arguments.series.unwrap_or(0);
    let mut session = crate::open::session(&arguments.input, series)
        .map_err(|fault| Error::failed(fault.to_string()))?;
    recipe
        .run(&mut session)
        .map_err(|error| Error::failed(error.to_string()))?;
    crate::open::await_identity(&mut session, &arguments.input)
        .map_err(|fault| Error::failed(fault.to_string()))?;
    let view = match session.take_view() {
        Some(view) => view,
        None => default_view(&session),
    };
    crate::open::save_project(&mut session, &output, view)
        .map_err(|fault| Error::failed(fault.to_string()))?;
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
