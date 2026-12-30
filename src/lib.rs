mod analyze;
pub mod app;
mod artifact;
mod bench;
mod bench_bricks;
mod bricks;
mod cache;
mod capture;
mod capture_plan;
mod command;
mod config;
mod deconvolve;
mod doctor;
mod evaluate;
mod flow;
mod format;
mod inspect;
mod morph;
mod open;
mod overview;
mod plan;
mod plate;
mod plugin;
mod progress;
mod project;
mod protocol;
mod query;
mod recovery;
mod render;
mod resources;
mod scene;
mod selection;
mod spatial_overlay;
mod stitch;
mod surfaces;
mod synthesize;
mod transform;
mod uninstall;
mod update;
mod validate;
mod verify;

use clap::Parser;

use crate::command::{Arguments, Command};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Code {
    Usage,
    Input,
    Output,
    Budget,
    Cancelled,
    Conflict,
    Check,
    Plugin,
    Update,
    Protocol,
    Failed,
}

impl Code {
    fn name(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Input => "input",
            Self::Output => "output",
            Self::Budget => "budget",
            Self::Cancelled => "cancelled",
            Self::Conflict => "conflict",
            Self::Check => "check",
            Self::Plugin => "plugin",
            Self::Update => "update",
            Self::Protocol => "protocol",
            Self::Failed => "failed",
        }
    }

    fn exit(self) -> i32 {
        match self {
            Self::Usage => 2,
            _ => 1,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("{detail}")]
    Failed {
        code: Code,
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
    Update(#[from] crate::app::update::Error),
    #[error(transparent)]
    Protocol(#[from] grana_protocol::ProtocolError),
}

impl Error {
    pub(crate) fn failed(detail: impl Into<String>) -> Self {
        Self::Failed {
            code: Code::Failed,
            detail: detail.into(),
            output: String::new(),
            hint: None,
            notes: Vec::new(),
        }
    }

    pub(crate) fn failed_with(detail: impl Into<String>, output: String) -> Self {
        Self::Failed {
            code: Code::Failed,
            detail: detail.into(),
            output,
            hint: None,
            notes: Vec::new(),
        }
    }

    pub(crate) fn hinted(detail: impl Into<String>, hint: &'static str) -> Self {
        Self::Failed {
            code: Code::Failed,
            detail: detail.into(),
            output: String::new(),
            hint: Some(hint),
            notes: Vec::new(),
        }
    }

    pub(crate) fn coded(mut self, code: Code) -> Self {
        if let Self::Failed { code: held, .. } = &mut self {
            *held = code;
        }
        self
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

    fn notes(&self) -> &[String] {
        match self {
            Self::Failed { notes, .. } => notes,
            Self::Invalid { .. } | Self::Update(_) | Self::Protocol(_) => &[],
        }
    }

    pub(crate) fn invalid_hint(detail: impl Into<String>, hint: &'static str) -> Self {
        Self::Invalid {
            detail: detail.into(),
            hint: Some(hint),
        }
    }

    fn code(&self) -> Code {
        match self {
            Self::Failed { code, .. } => *code,
            Self::Invalid { .. } => Code::Usage,
            Self::Update(_) => Code::Update,
            Self::Protocol(grana_protocol::ProtocolError::Write { .. }) => Code::Output,
            Self::Protocol(_) => Code::Protocol,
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
            Self::Update(_) => {
                Some("check network access and write permission, then retry grana update")
            }
            Self::Protocol(grana_protocol::ProtocolError::Write { .. }) => {
                Some("check the output path and write permission")
            }
            Self::Protocol(_) => Some("fix the protocol toml; run grana validate protocol.toml"),
        }
    }
}

pub fn run() -> i32 {
    if std::env::var_os("VK_LOADER_LAYERS_DISABLE").is_none() {
        unsafe { std::env::set_var("VK_LOADER_LAYERS_DISABLE", "~implicit~") };
    }
    if std::env::var_os("DISABLE_VULKAN_OBS_CAPTURE").is_none() {
        unsafe { std::env::set_var("DISABLE_VULKAN_OBS_CAPTURE", "1") };
    }
    grana_artifact::metric::start();
    let arguments = match Arguments::try_parse() {
        Ok(arguments) => arguments,
        Err(error) => return parse_failure(error),
    };
    let uninstall = matches!(&arguments.command, Command::Uninstall { .. });
    let _log = (!uninstall).then(grana_base::log::start);
    if !uninstall {
        grana_plugin_host::Registry::install_runtime();
    }
    let notify = !matches!(
        &arguments.command,
        Command::Update { .. } | Command::Uninstall { .. }
    );
    let outcome = execute(arguments.command);
    if !uninstall {
        grana_gpu::persist();
    }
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
            let detail = error.to_string().replace(['\r', '\n'], " ");
            let code = error.code();
            eprintln!("error {} {detail}", code.name());
            for note in error.notes() {
                eprintln!("note {note}");
            }
            if let Some(hint) = error.hint() {
                eprintln!("hint {hint}");
            }
            code.exit()
        }
    }
}

fn parse_failure(error: clap::Error) -> i32 {
    let code = error.exit_code();
    if matches!(
        error.kind(),
        clap::error::ErrorKind::DisplayHelp
            | clap::error::ErrorKind::DisplayVersion
            | clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    ) {
        let _ = error.print();
        return code;
    }
    let text = error.to_string();
    let message = text
        .split("\nUsage:")
        .next()
        .unwrap_or(&text)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let message = message.trim_start_matches("error: ");
    if message.is_empty() {
        let _ = error.print();
        return code;
    }
    eprintln!("error usage {message}");
    if let Some(hint) = help_hint() {
        eprintln!("hint {hint}");
    }
    code
}

fn help_hint() -> Option<String> {
    let mut words = Vec::new();
    for argument in std::env::args().skip(1) {
        if argument.starts_with('-') {
            break;
        }
        words.push(argument);
        if words.len() == 2 {
            break;
        }
    }
    if words.is_empty() {
        return None;
    }
    Some(format!("grana {} --help", words.join(" ")))
}

fn print_update_notification() {
    if let Some(notice) = crate::app::update::notification() {
        eprintln!("warn {notice}");
    }
}

fn execute(command: Command) -> Result<String, Error> {
    match command {
        Command::Inspect(arguments) => inspect::run(arguments),
        Command::Query(arguments) => query::run(arguments),
        Command::Render(arguments) => render::command(arguments),
        Command::Project(arguments) => project::run(arguments),
        Command::Analyze(arguments) => analyze::run(arguments),
        Command::Evaluate(arguments) => evaluate::run(arguments),
        Command::Flow(arguments) => flow::run(arguments),
        Command::Morph(arguments) => morph::run(arguments),
        Command::Validate(arguments) => validate::run(arguments),
        Command::Protocol { command } => protocol::run(command),
        Command::Stitch(arguments) => stitch::run(arguments),
        Command::Deconvolve(arguments) => deconvolve::run(arguments),
        Command::Synthesize(arguments) => synthesize::run(arguments),
        Command::Transform(arguments) => transform::run(arguments),
        Command::Verify(arguments) => verify::run(arguments),
        Command::Doctor => doctor::run(),
        Command::Cache { command } => cache::run(command),
        Command::Config { command } => config::run(command),
        Command::Plugin { command } => plugin::run(command),
        Command::Bench { command } => bench::run(command),
        Command::Update { check } => update::run(check),
        Command::Uninstall { dry_run } => uninstall::run(dry_run),
    }
}
