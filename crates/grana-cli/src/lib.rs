mod bricks;
mod capture;
mod capture_plan;
mod command;
mod config;
mod deconvolve;
mod driver;
mod render;
mod stitch;
mod surfaces;
mod synthesize;

use clap::Parser;

use crate::command::{Arguments, CacheCommand, Command, ProjectionArg, ProtocolCommand};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{detail}")]
    Command { detail: String, output: String },
    #[error(transparent)]
    Update(#[from] grana_update::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Protocol(#[from] grana_protocol::ProtocolError),
}

impl Error {
    pub fn command(detail: impl Into<String>) -> Self {
        Self::Command {
            detail: detail.into(),
            output: String::new(),
        }
    }

    pub fn with_output(self, output: String) -> Self {
        match self {
            Self::Command { detail, .. } => Self::Command { detail, output },
            other => other,
        }
    }

    fn split_output(self) -> (Self, String) {
        match self {
            Self::Command { detail, output } => (
                Self::Command {
                    detail,
                    output: String::new(),
                },
                output,
            ),
            other => (other, String::new()),
        }
    }

    pub const fn exit_code(&self) -> i32 {
        1
    }
}

impl From<String> for Error {
    fn from(detail: String) -> Self {
        Self::command(detail)
    }
}

impl From<&str> for Error {
    fn from(detail: &str) -> Self {
        Self::command(detail)
    }
}

pub fn run() -> Result<(), Error> {
    let arguments = match Arguments::try_parse() {
        Ok(arguments) => arguments,
        Err(error) => {
            let code = error.exit_code();
            let _ = error.print();
            if matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp
                    | clap::error::ErrorKind::DisplayVersion
                    | clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            ) {
                print_update_notification();
            }
            std::process::exit(code);
        }
    };
    let _log = grana_log::start();
    grana_plugin_host::Registry::install_runtime();
    let notify = !matches!(&arguments.command, Command::Update { .. });
    let outcome = execute(arguments.command);
    grana_gpu::persist();
    let (result, output) = match outcome {
        Ok(output) => (Ok(()), output),
        Err(error) => {
            let (error, output) = error.split_output();
            (Err(error), output)
        }
    };
    if !output.is_empty() {
        print!("{output}");
    }
    match result {
        Ok(()) => {
            if notify {
                print_update_notification();
            }
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn print_update_notification() {
    if let Some(notice) = grana_update::notification() {
        eprintln!("w {notice}");
    }
}

fn execute(command: Command) -> Result<String, Error> {
    match command {
        Command::Info {
            input,
            series,
            json,
        } => config::info(&input, series, json),
        Command::Render(arguments) => render_command(arguments),
        Command::Session { input, script } => driver::run(&input, &script)
            .map(|path| format!("{}\n", path.display()))
            .map_err(Error::command),
        Command::Batch(arguments) => batch(arguments),
        Command::Stitch(arguments) => stitch::run(arguments),
        Command::Deconvolve(arguments) => deconvolve::run(arguments),
        Command::Synthesize { spec, output } => synthesize::run(&spec, &output),
        Command::Cache { command } => match command {
            CacheCommand::Clear => config::clear_cache(),
        },
        Command::Config { command } => config::config_command(command),
        Command::Plugin { command } => config::plugin_command(command),
        Command::Protocol { command } => match command {
            ProtocolCommand::Check { protocol } => protocol_check(&protocol),
        },
        Command::Update { check } => update(check),
    }
}

fn update(check: bool) -> Result<String, Error> {
    if check {
        let current = grana_update::current();
        return Ok(match grana_update::check()? {
            Some(latest) => format!("update available {current} -> {latest}\n"),
            None => format!("grana {current} is up to date\n"),
        });
    }
    grana_update::run().map_err(Error::Update)
}

fn protocol_check(path: &std::path::Path) -> Result<String, Error> {
    let protocol = grana_protocol::Protocol::read(path)?;
    Ok(format!(
        "ok {}\n{}\n",
        protocol.digest(),
        protocol.summary()
    ))
}

pub(crate) fn projection(value: ProjectionArg) -> grana_volume::Projection {
    match value {
        ProjectionArg::Maximum => grana_volume::Projection::Maximum,
        ProjectionArg::Blend => grana_volume::Projection::Blend,
        ProjectionArg::Shading => grana_volume::Projection::Shading,
    }
}

pub(crate) fn parse_projection(value: &str) -> Option<grana_volume::Projection> {
    match value {
        "maximum" | "mip" => Some(grana_volume::Projection::Maximum),
        "blend" => Some(grana_volume::Projection::Blend),
        "shading" => Some(grana_volume::Projection::Shading),
        _ => None,
    }
}

fn render_command(arguments: command::RenderArgs) -> Result<String, Error> {
    let request = render::Request {
        input: arguments.input,
        output: arguments.output,
        width: arguments.width,
        height: arguments.height,
        time: arguments.time,
        view: arguments.view,
        lineage: arguments.lineage,
        transparent: arguments.transparent,
        projection: arguments.projection.map(projection),
    };
    match render::run(&request) {
        Ok(path) => {
            grana_log::info!(target: "grana::render", output = %path.display(), "the render finished");
            Ok(format!("{}\n", path.display()))
        }
        Err(fault) => {
            grana_log::error!(target: "grana::render", detail = %fault, "the render failed");
            Err(Error::command(fault.to_string()))
        }
    }
}

fn batch(arguments: command::BatchArgs) -> Result<String, Error> {
    use std::sync::Arc;

    use grana_pipeline::{Batch, BatchEvent, Outcome, Plan, discover};
    use grana_protocol::Protocol;

    if arguments.jobs == Some(0) {
        return Err(Error::command("--jobs must be a positive whole number"));
    }
    let protocol = Protocol::read(&arguments.protocol)?;
    let datasets = discover(&arguments.datasets, protocol.stitch()).map_err(|error| {
        Error::command(format!(
            "failed to read the datasets in {}: {error}",
            arguments.datasets.display()
        ))
    })?;
    if datasets.is_empty() {
        return Err(Error::command(format!(
            "{} holds no dataset",
            arguments.datasets.display()
        )));
    }
    let running = Batch::start(Plan {
        protocol,
        datasets,
        output: arguments.output,
        jobs: arguments.jobs.unwrap_or_else(grana_pipeline::default_jobs),
        project: arguments.project,
        channels: arguments.channels,
        capture: Some(Arc::new(capture::OfflineCapture::new())),
        clock: grana_pipeline::Clock::default(),
    });
    let language = grana_i18n::Language::English;
    let mut names = Vec::new();
    let mut output = String::new();
    let mut failures = 0usize;
    loop {
        match running.poll() {
            grana_pipeline::BatchPoll::Event(event) => match event {
                BatchEvent::Started { index, name } => {
                    if names.len() <= index {
                        names.resize(index + 1, String::new());
                    }
                    names[index] = name;
                }
                BatchEvent::Step { .. } | BatchEvent::Progress { .. } => {}
                BatchEvent::Dataset { index, outcome } => {
                    let name = names
                        .get(index)
                        .filter(|name| !name.is_empty())
                        .cloned()
                        .unwrap_or_else(|| (index + 1).to_string());
                    match outcome {
                        Outcome::Complete {
                            objects,
                            detail,
                            resumed,
                        } => {
                            let suffix = match resumed {
                                true => " (resumed)",
                                false => "",
                            };
                            output.push_str(&format!(
                                "ok {name} {objects} objects {}{suffix}\n",
                                detail.trim()
                            ));
                        }
                        Outcome::Failed { detail } => {
                            output.push_str(&format!(
                                "failed {name} {}\n",
                                detail.text(language).trim()
                            ));
                            failures += 1;
                        }
                    }
                }
                BatchEvent::Comparison(report) => {
                    for row in &report.groups {
                        let kind = grana_i18n::measure::column(language, &row.kind);
                        let group = match row.group.is_empty() {
                            true => String::new(),
                            false => format!("{} ", row.group),
                        };
                        output.push_str(&format!(
                            "comparison {group}{} ({kind}) {} objects {} images\n",
                            row.name, row.objects, row.images
                        ));
                    }
                    for test in report.tests.iter().filter(|test| test.significant()) {
                        output.push_str(&format!(
                            "{}\n",
                            grana_session::significance_test(language, &test.group_a, test)
                        ));
                    }
                }
                BatchEvent::Failed(detail) => {
                    output.push_str(&format!("failed {}\n", detail.text(language).trim()));
                    failures += 1;
                }
                BatchEvent::Done { cancelled } => {
                    if cancelled {
                        failures += 1;
                    }
                    break;
                }
            },
            grana_pipeline::BatchPoll::Empty => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            grana_pipeline::BatchPoll::Closed => {
                return Err(
                    Error::command("the batch stopped before it finished").with_output(output)
                );
            }
        }
    }
    if failures > 0 {
        return Err(Error::command(format!("{failures} batch item(s) failed")).with_output(output));
    }
    Ok(output)
}
