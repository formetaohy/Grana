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
    #[command(about = "Build a grana project from a dataset and a recipe script")]
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    #[command(about = "Run an analysis protocol across datasets")]
    Analyze(AnalyzeArgs),
    #[command(about = "Validate a protocol file")]
    Validate(ValidateArgs),
    #[command(about = "Create, capture, inspect and compare analysis protocols")]
    Protocol {
        #[command(subcommand)]
        command: ProtocolCommand,
    },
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
    #[command(about = "Run reproducible benchmarks and compare reports")]
    Bench {
        #[command(subcommand)]
        command: BenchCommand,
    },
    #[command(about = "Update grana to the latest release")]
    Update {
        #[arg(long, help = "Only report whether a newer release exists")]
        check: bool,
    },
}

#[derive(Args)]
pub(crate) struct InspectArgs {
    #[arg(help = "Dataset, project, batch output, result folder or csv table")]
    pub input: String,
    #[arg(long, help = "Zero-based series index")]
    pub series: Option<usize>,
    #[arg(long, help = "Csv table to query in a batch output or result folder")]
    pub table: Option<String>,
    #[arg(
        long = "where",
        value_name = "EXPR",
        help = "Row filter such as diameter_um>2"
    )]
    pub filters: Vec<String>,
    #[arg(long, help = "Comma separated columns to keep")]
    pub columns: Option<String>,
    #[arg(long = "group-by", help = "Column to group rows by")]
    pub group_by: Option<String>,
    #[arg(
        long = "agg",
        value_name = "FUNC[:COLUMN]",
        help = "Aggregate such as count, mean:diameter_um"
    )]
    pub aggregates: Vec<String>,
    #[arg(long, help = "Sort rows by COLUMN or COLUMN:desc")]
    pub sort: Option<String>,
    #[arg(long, help = "Keep at most this many rows")]
    pub limit: Option<usize>,
    #[arg(long = "csv", help = "Write the queried rows to a csv file")]
    pub csv: Option<PathBuf>,
    #[arg(long, help = "List the csv tables in a batch output or result folder")]
    pub tables: bool,
}

#[derive(Args)]
pub(crate) struct RenderArgs {
    #[arg(help = "Dataset path, remote url or project to render")]
    pub input: String,
    #[arg(help = "Destination: .png, .tif, .svg, .pdf, .mp4, .mov or a folder for frames")]
    pub output: PathBuf,
    #[arg(long, help = "Zero-based series index")]
    pub series: Option<usize>,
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
    #[arg(
        long,
        help = "Toml file overriding channels, clip, slice, camera, exposure and shading"
    )]
    pub params: Option<PathBuf>,
    #[arg(
        long = "write-params",
        help = "Write the effective render parameters to a toml file"
    )]
    pub write_params: Option<PathBuf>,
    #[arg(
        long = "save-view",
        help = "Save the effective view as a named view in the project input"
    )]
    pub save_view: Option<String>,
    #[arg(long, help = "Texture budget in MiB")]
    pub budget: Option<u64>,
    #[arg(long, help = "Resume a frame sequence folder from its verified frames")]
    pub resume: bool,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
}

#[derive(Args)]
pub(crate) struct SessionArgs {
    #[arg(help = "Dataset path, remote url or project to render")]
    pub input: String,
    #[arg(help = "Session script in toml")]
    pub script: PathBuf,
    #[arg(long, help = "Zero-based series index")]
    pub series: Option<usize>,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
}

#[derive(Subcommand)]
pub(crate) enum ProjectCommand {
    #[command(about = "Open a dataset, apply a recipe script and save a grana project")]
    Build(ProjectBuildArgs),
}

#[derive(Args)]
pub(crate) struct ProjectBuildArgs {
    #[arg(help = "Dataset path or remote url")]
    pub input: String,
    #[arg(help = "Recipe script in toml")]
    pub script: PathBuf,
    #[arg(help = "Destination grana project file")]
    pub output: PathBuf,
    #[arg(long, help = "Zero-based series index")]
    pub series: Option<usize>,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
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
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(
        long,
        help = "Read pause, resume, cancel, adopt and correct commands from stdin"
    )]
    pub control: bool,
}

#[derive(Args)]
pub(crate) struct ValidateArgs {
    #[arg(help = "Protocol file in toml")]
    pub protocol: PathBuf,
    #[arg(long, help = "Earlier protocol to diff against")]
    pub base: Option<PathBuf>,
}

#[derive(Subcommand)]
pub(crate) enum ProtocolCommand {
    #[command(about = "Write a starter protocol from a dataset and a preset")]
    Init(ProtocolInitArgs),
    #[command(about = "Capture a protocol from a project or open document state")]
    Capture(ProtocolCaptureArgs),
    #[command(about = "Print the protocol json schema or one named definition")]
    Schema(ProtocolSchemaArgs),
    #[command(about = "Preview the differences between two protocols")]
    Diff(ProtocolDiffArgs),
    #[command(about = "Write validated protocol variants that sweep one parameter")]
    Sweep(ProtocolSweepArgs),
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum PresetArg {
    Spots,
    Surfaces,
    Filaments,
    Tracking,
    Colocalization,
}

impl PresetArg {
    pub(crate) fn preset(self) -> grana_protocol::ProtocolPreset {
        match self {
            Self::Spots => grana_protocol::ProtocolPreset::Spots,
            Self::Surfaces => grana_protocol::ProtocolPreset::Surfaces,
            Self::Filaments => grana_protocol::ProtocolPreset::Filaments,
            Self::Tracking => grana_protocol::ProtocolPreset::Tracking,
            Self::Colocalization => grana_protocol::ProtocolPreset::Colocalization,
        }
    }
}

#[derive(Args)]
pub(crate) struct ProtocolInitArgs {
    #[arg(help = "Dataset path or remote url")]
    pub input: String,
    #[arg(long, help = "Zero-based series index")]
    pub series: Option<usize>,
    #[arg(long, value_enum, default_value_t = PresetArg::Spots, help = "Analysis preset")]
    pub preset: PresetArg,
    #[arg(long, help = "Channel the preset detects on")]
    pub channel: Option<String>,
    #[arg(long, help = "Second channel of a colocalization pair")]
    pub secondary: Option<String>,
    #[arg(
        long,
        help = "Destination protocol file; prints to stdout when omitted"
    )]
    pub output: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct ProtocolCaptureArgs {
    #[arg(help = "Project file, dataset path or remote url")]
    pub input: String,
    #[arg(
        long,
        help = "Destination protocol file; prints to stdout when omitted"
    )]
    pub output: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct ProtocolSchemaArgs {
    #[arg(long = "type", help = "Named schema definition to print")]
    pub kind: Option<String>,
    #[arg(long, help = "Destination json file; prints to stdout when omitted")]
    pub output: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct ProtocolDiffArgs {
    #[arg(help = "Earlier protocol file")]
    pub base: PathBuf,
    #[arg(help = "Candidate protocol file")]
    pub candidate: PathBuf,
}

#[derive(Args)]
pub(crate) struct ProtocolSweepArgs {
    #[arg(help = "Protocol file in toml")]
    pub protocol: PathBuf,
    #[arg(
        long,
        help = "Workflow step id, for example set:spots or derived:smooth"
    )]
    pub step: String,
    #[arg(long, help = "Workflow parameter name")]
    pub parameter: String,
    #[arg(long, value_delimiter = ',', help = "Comma separated values to sweep")]
    pub values: Vec<f64>,
    #[arg(long, help = "Destination folder for variant protocols")]
    pub output: PathBuf,
}

#[derive(Args)]
pub(crate) struct StitchArgs {
    #[arg(help = "Folder or remote url holding the tile files")]
    pub folder: String,
    #[arg(help = "Destination ome-zarr folder")]
    pub output: PathBuf,
    #[arg(help = "Grid size as rowsxcols")]
    pub grid: String,
    #[arg(long, default_value_t = 0, help = "Channel index to stitch")]
    pub channel: usize,
    #[arg(long, default_value_t = 0, help = "Series index to stitch")]
    pub series: usize,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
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
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
}

#[derive(Args)]
pub(crate) struct SynthesizeArgs {
    #[arg(help = "Synthesis spec in toml")]
    pub spec: PathBuf,
    #[arg(help = "Destination ome-zarr folder")]
    pub output: PathBuf,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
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
pub(crate) enum BenchCommand {
    #[command(about = "Benchmark a headless render and report decode, GPU and cache metrics")]
    Render(BenchRenderArgs),
    #[command(about = "Benchmark a batch analysis and report cold and resumed cache metrics")]
    Analyze(BenchAnalyzeArgs),
    #[command(about = "Benchmark stitching a tile folder and report decode and cache metrics")]
    Stitch(BenchStitchArgs),
    #[command(about = "Compare a benchmark report against a baseline with a tolerance")]
    Compare(BenchCompareArgs),
    #[command(about = "Check a benchmark report against threshold bounds")]
    Check(BenchCheckArgs),
    #[command(about = "Archive and list local baselines for this machine class")]
    Baseline {
        #[command(subcommand)]
        command: BenchBaselineCommand,
    },
}

#[derive(Subcommand)]
pub(crate) enum BenchBaselineCommand {
    #[command(about = "Archive a benchmark report as the baseline of its machine class")]
    Save {
        #[arg(help = "Benchmark report to archive")]
        report: PathBuf,
    },
    #[command(about = "List the baselines stored for this machine class")]
    List,
}

#[derive(Args)]
pub(crate) struct BenchRenderArgs {
    #[arg(help = "Dataset path or project to render")]
    pub input: String,
    #[arg(long, default_value_t = 512, help = "Output width in pixels")]
    pub width: u32,
    #[arg(long, default_value_t = 512, help = "Output height in pixels")]
    pub height: u32,
    #[arg(long, help = "Zero-based series index")]
    pub series: Option<usize>,
    #[arg(long, help = "Zero-based frame to render")]
    pub frame: Option<u32>,
    #[arg(long, help = "Render with a transparent background")]
    pub transparent: bool,
    #[arg(long, value_enum, help = "Channel projection")]
    pub projection: Option<ProjectionArg>,
    #[arg(long, help = "Toml file overriding render parameters")]
    pub params: Option<PathBuf>,
    #[arg(long, default_value_t = 1, help = "Number of timed repetitions")]
    pub repeats: usize,
    #[arg(long, help = "Texture budget in MiB")]
    pub budget: Option<u64>,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
    #[arg(
        long,
        help = "Destination report toml file; prints to stdout when omitted"
    )]
    pub output: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct BenchAnalyzeArgs {
    #[arg(help = "Protocol file in toml")]
    pub protocol: PathBuf,
    #[arg(help = "Folder of datasets or a single dataset")]
    pub datasets: PathBuf,
    #[arg(long, help = "Number of concurrent dataset workers")]
    pub jobs: Option<usize>,
    #[arg(
        long,
        default_value_t = 2,
        help = "Number of timed repetitions; later ones resume"
    )]
    pub repeats: usize,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
    #[arg(
        long,
        help = "Destination report toml file; prints to stdout when omitted"
    )]
    pub output: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct BenchStitchArgs {
    #[arg(help = "Folder or remote url holding the tile files")]
    pub folder: String,
    #[arg(help = "Grid size as rowsxcols")]
    pub grid: String,
    #[arg(long, default_value_t = 0, help = "Channel index to stitch")]
    pub channel: usize,
    #[arg(long, default_value_t = 0, help = "Series index to stitch")]
    pub series: usize,
    #[arg(long, default_value_t = 1, help = "Number of timed repetitions")]
    pub repeats: usize,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
    #[arg(
        long,
        help = "Destination report toml file; prints to stdout when omitted"
    )]
    pub output: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct BenchCompareArgs {
    #[arg(help = "Baseline report, or the candidate report when no stored baseline is used")]
    pub baseline: Option<PathBuf>,
    #[arg(help = "Candidate benchmark report when a baseline report is given first")]
    pub candidate: Option<PathBuf>,
    #[arg(
        long,
        default_value_t = 0.1,
        help = "Allowed relative regression as a fraction such as 0.1 for 10 percent"
    )]
    pub tolerance: f64,
    #[arg(long, help = "Update the stored baseline when the comparison passes")]
    pub update: bool,
}

#[derive(Args)]
pub(crate) struct BenchCheckArgs {
    #[arg(help = "Benchmark report to check")]
    pub report: PathBuf,
    #[arg(long, help = "Threshold file in toml")]
    pub thresholds: PathBuf,
}

#[derive(Subcommand)]
pub(crate) enum PluginCommand {
    #[command(about = "List installed plugins and broken plugin diagnostics")]
    List,
    #[command(about = "Create a minimal plugin guest project with manifest and WIT bindings")]
    Init(PluginInitArgs),
    #[command(about = "Print the plugin manifest json schema or one named definition")]
    Schema(PluginSchemaArgs),
    #[command(about = "Validate a plugin manifest and module without installing")]
    Validate {
        #[arg(help = "Plugin manifest or folder")]
        source: PathBuf,
    },
    #[command(about = "Build a guest project, link a plugin and refresh linked plugins")]
    Dev {
        #[arg(help = "Plugin manifest, folder or guest project; omit to refresh linked plugins")]
        source: Option<PathBuf>,
    },
    #[command(about = "Install or replace a plugin from a path, url, archive or git repository")]
    Install {
        #[arg(help = "Plugin manifest, folder, tar.gz package, url or git+repository")]
        source: String,
        #[arg(long, help = "Expected sha256 digest of the plugin module")]
        digest: Option<String>,
    },
    #[command(about = "Roll back an installed plugin to an archived version")]
    Rollback {
        #[arg(help = "Plugin name")]
        name: String,
        #[arg(
            long,
            help = "Archived version to restore; defaults to the previous version"
        )]
        version: Option<u32>,
    },
    #[command(about = "Remove an installed plugin")]
    Remove {
        #[arg(help = "Plugin name")]
        name: String,
    },
}

#[derive(Args)]
pub(crate) struct PluginInitArgs {
    #[arg(help = "Destination folder for the plugin guest project")]
    pub directory: PathBuf,
    #[arg(long, help = "Plugin name; defaults to the folder name")]
    pub name: Option<String>,
}

#[derive(Args)]
pub(crate) struct PluginSchemaArgs {
    #[arg(long = "type", help = "Named schema definition to print")]
    pub kind: Option<String>,
    #[arg(long, help = "Destination json file; prints to stdout when omitted")]
    pub output: Option<PathBuf>,
}
