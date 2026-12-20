mod analyze;
mod bench;
mod bricks;
mod cache;
mod capture;
mod capture_plan;
mod command;
mod config;
mod deconvolve;
mod doctor;
mod driver;
mod inspect;
mod open;
mod plugin;
mod project;
mod protocol;
mod render;
mod resources;
mod selection;
mod session;
mod stitch;
mod surfaces;
mod synthesize;
mod update;
mod validate;
mod verify;

use clap::Parser;

use crate::command::{Arguments, Command};

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("{detail}")]
    Failed {
        detail: String,
        output: String,
        hint: Option<&'static str>,
        notes: Vec<String>,
    },
    #[error("{detail}")]
    Invalid {
        detail: String,
        hint: Option<&'static str>,
    },
    #[error(transparent)]
    Update(#[from] grana_update::Error),
    #[error(transparent)]
    Protocol(#[from] grana_protocol::ProtocolError),
}

impl Error {
    pub(crate) fn failed(detail: impl Into<String>) -> Self {
        Self::Failed {
            detail: detail.into(),
            output: String::new(),
            hint: None,
            notes: Vec::new(),
        }
    }

    pub(crate) fn failed_with(detail: impl Into<String>, output: String) -> Self {
        Self::Failed {
            detail: detail.into(),
            output,
            hint: None,
            notes: Vec::new(),
        }
    }

    pub(crate) fn hinted(detail: impl Into<String>, hint: &'static str) -> Self {
        Self::Failed {
            detail: detail.into(),
            output: String::new(),
            hint: Some(hint),
            notes: Vec::new(),
        }
    }

    pub(crate) fn with_notes(mut self, notes: Vec<String>) -> Self {
        if let Self::Failed { notes: held, .. } = &mut self {
            held.extend(notes);
        }
        self
    }

    pub(crate) fn with_hint(mut self, hint: Option<&'static str>) -> Self {
        match &mut self {
            Self::Failed { hint: held, .. } | Self::Invalid { hint: held, .. } => {
                if held.is_none() {
                    *held = hint;
                }
            }
            Self::Update(_) | Self::Protocol(_) => {}
        }
        self
    }

    pub(crate) fn streamed(self, detail: String, output: String, streaming: bool) -> Self {
        match self {
            Self::Failed { hint, notes, .. } => Self::Failed {
                detail,
                output: if streaming { String::new() } else { output },
                hint,
                notes,
            },
            Self::Invalid { hint, .. } => Self::Invalid { detail, hint },
            other => other,
        }
    }

    fn notes(&self) -> &[String] {
        match self {
            Self::Failed { notes, .. } => notes,
            Self::Invalid { .. } | Self::Update(_) | Self::Protocol(_) => &[],
        }
    }

    pub(crate) fn invalid(detail: impl Into<String>) -> Self {
        Self::Invalid {
            detail: detail.into(),
            hint: None,
        }
    }

    pub(crate) fn invalid_hint(detail: impl Into<String>, hint: &'static str) -> Self {
        Self::Invalid {
            detail: detail.into(),
            hint: Some(hint),
        }
    }

    fn output(&self) -> &str {
        match self {
            Self::Failed { output, .. } => output,
            _ => "",
        }
    }

    fn hint(&self) -> Option<&'static str> {
        match self {
            Self::Failed { hint, .. } | Self::Invalid { hint, .. } => *hint,
            Self::Update(_) => Some(
                "check network access and write permission for the executable directory, then retry `grana update`",
            ),
            Self::Protocol(_) => Some(
                "pass a valid protocol toml; create one with `grana protocol init <dataset> --preset spots --output <file>` and check it with `grana validate <file>`",
            ),
        }
    }
}

pub fn run() -> i32 {
    grana_metric::start();
    let arguments = match Arguments::try_parse() {
        Ok(arguments) => arguments,
        Err(error) => return parse_failure(error),
    };
    let _log = grana_log::start();
    grana_plugin_host::Registry::install_runtime();
    let notify = !matches!(&arguments.command, Command::Update { .. });
    let outcome = execute(arguments.command);
    grana_gpu::persist();
    match outcome {
        Ok(output) => {
            print!("{output}");
            if notify {
                print_update_notification();
            }
            0
        }
        Err(error) => {
            if !error.output().is_empty() {
                print!("{}", error.output());
            }
            eprintln!("error {error}");
            for note in error.notes() {
                eprintln!("{note}");
            }
            if let Some(hint) = error.hint() {
                eprintln!("hint {hint}");
            }
            1
        }
    }
}

fn parse_failure(error: clap::Error) -> i32 {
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
    code
}

fn print_update_notification() {
    if let Some(notice) = grana_update::notification() {
        eprintln!("w {notice}");
    }
}

fn execute(command: Command) -> Result<String, Error> {
    match command {
        Command::Inspect(arguments) => inspect::run(arguments),
        Command::Render(arguments) => render::command(arguments),
        Command::Session(arguments) => session::run(arguments),
        Command::Project { command } => project::run(command),
        Command::Analyze(arguments) => analyze::run(arguments),
        Command::Validate(arguments) => validate::run(arguments),
        Command::Protocol { command } => protocol::run(command),
        Command::Stitch(arguments) => stitch::run(arguments),
        Command::Deconvolve(arguments) => deconvolve::run(arguments),
        Command::Synthesize(arguments) => synthesize::run(arguments),
        Command::Verify(arguments) => verify::run(arguments),
        Command::Doctor => doctor::run(),
        Command::Cache { command } => cache::run(command),
        Command::Config { command } => config::run(command),
        Command::Plugin { command } => plugin::run(command),
        Command::Bench { command } => bench::run(command),
        Command::Update { check } => update::run(check),
    }
}
