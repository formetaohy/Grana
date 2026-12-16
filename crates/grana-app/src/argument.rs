use std::num::{NonZeroU32, NonZeroUsize};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use grana_session::Access;
use grana_volume::Projection;

use crate::app::Snapshot;
use crate::cli;

#[derive(Parser)]
#[command(
    name = "grana",
    version,
    about = "Explore and analyze microscopy images",
    args_conflicts_with_subcommands = true
)]
struct Launch {
    #[command(subcommand)]
    task: Option<Task>,
    #[arg(value_name = "PROJECT_OR_DATASET")]
    source: Option<String>,
}

#[derive(Subcommand)]
enum Task {
    #[command(long_flag = "view", about = "Open an image or project read-only")]
    View { source: String },
    #[command(long_flag = "capture", about = "Capture the workspace as a PNG")]
    Capture {
        output: PathBuf,
        source: Option<String>,
        #[arg(long)]
        view: bool,
        #[arg(long, requires = "source")]
        gallery: bool,
        #[arg(long, requires = "source")]
        samples: Option<NonZeroU32>,
        #[arg(long, value_parser = projection, requires = "source")]
        projection: Option<Projection>,
    },
    #[command(
        long_flag = "render",
        about = "Render a figure, image sequence or movie"
    )]
    Render(crate::render::Request),
    #[command(long_flag = "session", about = "Run a TOML session script")]
    Session { input: PathBuf, script: PathBuf },
    #[command(
        long_flag = "batch",
        about = "Apply a protocol to a directory of datasets"
    )]
    Batch {
        protocol: PathBuf,
        datasets: PathBuf,
        output: PathBuf,
        #[arg(long)]
        jobs: Option<NonZeroUsize>,
        #[arg(long)]
        project: bool,
        #[arg(long)]
        channels: bool,
    },
    #[command(long_flag = "stitch", about = "Assemble a tile grid into OME-Zarr")]
    Stitch(crate::stitch::Tiles),
    #[command(long_flag = "deconvolve", about = "Restore a BigDataViewer volume")]
    Deconvolve(crate::deconvolve::Restore),
    #[command(
        long_flag = "synthesize",
        about = "Generate a volume from a TOML specification"
    )]
    Synthesize { spec: PathBuf, output: PathBuf },
    #[command(
        long_flag = "clear-cache",
        about = "Clear derived image and surface data"
    )]
    ClearCache,
    #[command(long_flag = "apply-update", hide = true)]
    ApplyUpdate {
        setup: PathBuf,
        #[arg(long)]
        wait: NonZeroU32,
        #[arg(long)]
        launch: PathBuf,
    },
}

pub(crate) fn projection(value: &str) -> Result<Projection, &'static str> {
    match value {
        "maximum" => Ok(Projection::Maximum),
        "blend" => Ok(Projection::Blend),
        "shading" => Ok(Projection::Shading),
        _ => Err("expected maximum, blend or shading"),
    }
}

pub fn run() -> ExitCode {
    let Launch { task, source } = match Launch::try_parse() {
        Ok(launch) => launch,
        Err(error) => {
            let code = error.exit_code();
            error.print().expect("the command output is writable");
            return ExitCode::from(code as u8);
        }
    };
    if !matches!(
        task,
        Some(Task::ApplyUpdate { .. } | Task::ClearCache | Task::Synthesize { .. })
    ) && let Err(detail) = cli::configure_budget()
    {
        grana_log::error!(target: "grana::app", "{detail}");
        grana_log::alert!("{detail}");
        return ExitCode::FAILURE;
    }
    match task {
        None => cli::open(None, source, Access::Author),
        Some(Task::View { source }) => cli::open(None, Some(source), Access::Viewer),
        Some(Task::Capture {
            output,
            source,
            view,
            gallery,
            samples,
            projection,
        }) => {
            let snapshot = Snapshot::new(output, samples, projection).with_gallery(gallery);
            cli::open(
                Some(snapshot),
                source,
                if view { Access::Viewer } else { Access::Author },
            )
        }
        Some(Task::Render(request)) => cli::render(request),
        Some(Task::Session { input, script }) => cli::session(&input, &script),
        Some(Task::Batch {
            protocol,
            datasets,
            output,
            jobs,
            project,
            channels,
        }) => cli::batch(
            &protocol,
            &datasets,
            &output,
            jobs.map(NonZeroUsize::get),
            project,
            channels,
        ),
        Some(Task::Stitch(tiles)) => crate::stitch::run(tiles),
        Some(Task::Deconvolve(restore)) => crate::deconvolve::run(restore),
        Some(Task::ApplyUpdate {
            setup,
            wait,
            launch,
        }) => cli::update_assist(&setup, wait.get(), &launch),
        Some(Task::ClearCache) => cli::clear_cache(),
        Some(Task::Synthesize { spec, output }) => crate::synthesize::run(&spec, &output),
    }
}
