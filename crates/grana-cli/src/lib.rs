mod analyze;
mod bricks;
mod cache;
mod capture;
mod capture_plan;
mod command;
mod config;
mod deconvolve;
mod driver;
mod inspect;
mod output;
mod plugin;
mod render;
mod schema;
mod session;
mod stitch;
mod surfaces;
mod synthesize;
mod update;
mod validate;

use clap::Parser;

use crate::command::{Arguments, Command};
use crate::output::{Format, Reply};

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("{detail}")]
    Failed {
        detail: String,
        report: Option<Box<Reply>>,
    },
    #[error("{detail}")]
    Invalid { detail: String },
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
    pub(crate) fn failed(detail: impl Into<String>) -> Self {
        Self::Failed {
            detail: detail.into(),
            report: None,
        }
    }

    pub(crate) fn failed_with(detail: impl Into<String>, report: Reply) -> Self {
        Self::Failed {
            detail: detail.into(),
            report: Some(Box::new(report)),
        }
    }

    pub(crate) fn invalid(detail: impl Into<String>) -> Self {
        Self::Invalid {
            detail: detail.into(),
        }
    }

    fn report(&self) -> Option<&Reply> {
        match self {
            Self::Failed { report, .. } => report.as_deref(),
            _ => None,
        }
    }

    fn code(&self) -> &'static str {
        match self {
            Self::Failed { .. } => "failed",
            Self::Invalid { .. } => "invalid",
            Self::Update(_) => "update",
            Self::Io(_) => "io",
            Self::Json(_) => "json",
            Self::Protocol(_) => "protocol",
        }
    }

    fn exit_code(&self) -> i32 {
        1
    }
}

pub fn run() -> i32 {
    let arguments = match Arguments::try_parse() {
        Ok(arguments) => arguments,
        Err(error) => return parse_failure(error),
    };
    let _log = grana_log::start();
    grana_plugin_host::Registry::install_runtime();
    let schema = matches!(arguments.command, Command::Schema { .. });
    let format = if arguments.json || schema {
        Format::Json
    } else {
        Format::Text
    };
    let notify = !matches!(&arguments.command, Command::Update { .. });
    let outcome = execute(arguments.command);
    grana_gpu::persist();
    match outcome {
        Ok(reply) => {
            output::emit(&reply, format);
            if notify && format == Format::Text {
                print_update_notification();
            }
            0
        }
        Err(error) => {
            output::emit_error(&error, format);
            error.exit_code()
        }
    }
}

fn parse_failure(error: clap::Error) -> i32 {
    let code = error.exit_code();
    let help = matches!(
        error.kind(),
        clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
    );
    let shown = help
        || matches!(
            error.kind(),
            clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        );
    let json = std::env::args_os()
        .skip(1)
        .any(|argument| argument.to_str() == Some("--json"));
    if shown && (help || !json) {
        let _ = error.print();
        print_update_notification();
        return code;
    }
    if !json {
        let _ = error.print();
        return code;
    }
    let message = error.to_string();
    let reply = serde_json::json!({
        "ok": false,
        "error": {
            "code": "usage",
            "message": message.trim(),
        },
    });
    println!("{reply}");
    code
}

fn print_update_notification() {
    if let Some(notice) = grana_update::notification() {
        eprintln!("w {notice}");
    }
}

fn execute(command: Command) -> Result<Reply, Error> {
    match command {
        Command::Inspect(arguments) => inspect::run(arguments),
        Command::Render(arguments) => render::command(arguments),
        Command::Session(arguments) => session::run(arguments),
        Command::Analyze(arguments) => analyze::run(arguments),
        Command::Validate(arguments) => validate::run(arguments),
        Command::Stitch(arguments) => stitch::run(arguments),
        Command::Deconvolve(arguments) => deconvolve::run(arguments),
        Command::Synthesize(arguments) => synthesize::run(arguments),
        Command::Cache { command } => cache::run(command),
        Command::Config { command } => config::run(command),
        Command::Plugin { command } => plugin::run(command),
        Command::Update { check } => update::run(check),
        Command::Schema { command } => schema::run(command.as_deref()),
    }
}
