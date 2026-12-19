use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "grana",
    version,
    about = "Microscopy visualization and analysis for AI agents",
    arg_required_else_help = true
)]
pub(crate) struct Arguments {
    #[arg(
        long,
        global = true,
        help = "Emit one machine readable json document on stdout"
    )]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    #[command(about = "Inspect the metadata and channels of a dataset")]
    Inspect(InspectArgs),
    #[command(about = "Render a dataset or project to an image, figure, movie or frame sequence")]
    Render(RenderArgs),
    #[command(about = "Run a rendering session script and write its report")]
    Session(SessionArgs),
    #[command(about = "Run an analysis protocol across datasets")]
    Analyze(AnalyzeArgs),
    #[command(about = "Validate a protocol file")]
    Validate(ValidateArgs),
    #[command(about = "Stitch tiled images into an ome-zarr dataset")]
    Stitch(StitchArgs),
    #[command(about = "Deconvolve a multi-view bdv dataset")]
    Deconvolve(DeconvolveArgs),
    #[command(about = "Write a synthetic ome-zarr dataset from a toml spec")]
    Synthesize(SynthesizeArgs),
    #[command(about = "Clear derived caches")]
    Cache {
        #[command(subcommand)]
        command: CacheCommand,
    },
    #[command(about = "Inspect configuration and manage s3 credentials")]
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    #[command(about = "Install, list and remove analysis plugins")]
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
    #[command(about = "Update grana to the latest release")]
    Update {
        #[arg(long, help = "Only report whether a newer release exists")]
        check: bool,
    },
    #[command(about = "Print the machine readable command schema")]
    Schema {
        #[arg(help = "Command to describe; omit for every command")]
        command: Option<String>,
    },
}

#[derive(Args)]
pub(crate) struct InspectArgs {
    #[arg(help = "Dataset path or remote url")]
    pub input: String,
    #[arg(long, help = "Zero-based series index")]
    pub series: Option<usize>,
}

#[derive(Args)]
pub(crate) struct RenderArgs {
    #[arg(help = "Dataset or project to render")]
    pub input: PathBuf,
    #[arg(help = "Destination: .png, .tif, .svg, .pdf, .mp4, .mov or a folder for frames")]
    pub output: PathBuf,
    #[arg(long, help = "Output width in pixels")]
    pub width: Option<u32>,
    #[arg(long, help = "Output height in pixels")]
    pub height: Option<u32>,
    #[arg(long, help = "Zero-based frame to render")]
    pub frame: Option<u32>,
    #[arg(long, help = "Named view saved in the project")]
    pub view: Option<String>,
    #[arg(long, help = "Render the lineage page of this object set")]
    pub lineage: Option<String>,
    #[arg(long, help = "Render with a transparent background")]
    pub transparent: bool,
    #[arg(long, value_enum, help = "Channel projection")]
    pub projection: Option<ProjectionArg>,
}

#[derive(Args)]
pub(crate) struct SessionArgs {
    #[arg(help = "Dataset or project to render")]
    pub input: PathBuf,
    #[arg(help = "Session script in toml")]
    pub script: PathBuf,
}

#[derive(Args)]
pub(crate) struct AnalyzeArgs {
    #[arg(help = "Protocol file in toml")]
    pub protocol: PathBuf,
    #[arg(help = "Folder of datasets or a single dataset")]
    pub datasets: PathBuf,
    #[arg(help = "Output folder")]
    pub output: PathBuf,
    #[arg(long, help = "Number of concurrent dataset workers")]
    pub jobs: Option<usize>,
    #[arg(long, help = "Also write a grana project per dataset")]
    pub project: bool,
    #[arg(long, help = "Also export derived channels")]
    pub channels: bool,
}

#[derive(Args)]
pub(crate) struct ValidateArgs {
    #[arg(help = "Protocol file in toml")]
    pub protocol: PathBuf,
}

#[derive(Args)]
pub(crate) struct StitchArgs {
    #[arg(help = "Folder holding the tile files")]
    pub folder: PathBuf,
    #[arg(help = "Destination ome-zarr folder")]
    pub output: PathBuf,
    #[arg(help = "Grid size as rowsxcols")]
    pub grid: String,
    #[arg(long, default_value_t = 0, help = "Channel index to stitch")]
    pub channel: usize,
    #[arg(long, default_value_t = 0, help = "Series index to stitch")]
    pub series: usize,
}

#[derive(Args)]
pub(crate) struct DeconvolveArgs {
    #[arg(help = "bdv xml dataset descriptor")]
    pub xml: PathBuf,
    #[arg(help = "Destination ome-zarr folder")]
    pub output: PathBuf,
    #[arg(long, help = "Point spread function file in toml")]
    pub psf: Option<PathBuf>,
    #[arg(long, help = "Numerical aperture of the objective")]
    pub na: Option<f32>,
    #[arg(long, help = "Emission wavelength in micrometres")]
    pub wavelength: Option<f32>,
    #[arg(long, default_value_t = 0, help = "Zero-based timepoint")]
    pub timepoint: usize,
    #[arg(long, default_value_t = 10, help = "Richardson-Lucy iterations")]
    pub iterations: u32,
    #[arg(long, default_value_t = 0.0, help = "Tikhonov damping")]
    pub tikhonov: f32,
    #[arg(long, default_value_t = 1.33, help = "Immersion refractive index")]
    pub immersion: f32,
    #[arg(long, default_value_t = 1.33, help = "Sample refractive index")]
    pub sample: f32,
    #[arg(long, default_value_t = 0.0, help = "Imaging depth in micrometres")]
    pub depth: f32,
}

#[derive(Args)]
pub(crate) struct SynthesizeArgs {
    #[arg(help = "Synthesis spec in toml")]
    pub spec: PathBuf,
    #[arg(help = "Destination ome-zarr folder")]
    pub output: PathBuf,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum ProjectionArg {
    #[value(alias = "mip")]
    Maximum,
    Blend,
    Shading,
}

impl ProjectionArg {
    pub(crate) fn projection(self) -> grana_volume::Projection {
        match self {
            Self::Maximum => grana_volume::Projection::Maximum,
            Self::Blend => grana_volume::Projection::Blend,
            Self::Shading => grana_volume::Projection::Shading,
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum CacheCommand {
    #[command(about = "Delete derived pyramid and surface caches")]
    Clear,
}

#[derive(Subcommand)]
pub(crate) enum ConfigCommand {
    #[command(about = "Show paths and remote storage configuration with secrets hidden")]
    Show,
    #[command(about = "Manage s3 credentials")]
    S3 {
        #[command(subcommand)]
        command: S3Command,
    },
}

#[derive(Subcommand)]
pub(crate) enum S3Command {
    #[command(about = "Store s3 credentials")]
    Set {
        #[arg(long, help = "S3 endpoint url")]
        endpoint: String,
        #[arg(long, help = "S3 region")]
        region: String,
        #[arg(long, help = "S3 access key")]
        access_key: String,
        #[arg(long, help = "S3 secret key")]
        secret_key: String,
        #[arg(long, help = "Optional S3 session token")]
        session_token: Option<String>,
    },
    #[command(about = "Remove stored s3 credentials")]
    Clear,
}

#[derive(Subcommand)]
pub(crate) enum PluginCommand {
    #[command(about = "List installed plugins")]
    List,
    #[command(about = "Install or replace a plugin package")]
    Install {
        #[arg(help = "Plugin manifest, folder or package")]
        source: PathBuf,
    },
    #[command(about = "Remove an installed plugin")]
    Remove {
        #[arg(help = "Plugin name")]
        name: String,
    },
}
