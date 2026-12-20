use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "grana",
    version,
    about = "Microscopy visualization and analysis for AI agents",
    arg_required_else_help = true,
    after_help = "Output:\n  Results go to stdout; diagnostics, hints and warnings go to stderr. Exit code 0 means success.\n\nEvents:\n  Commands with --events print one `event <kind> <detail>` line per change: start, step, plan, progress, chunk, retry, resumed, dataset, memory, metrics, done, failed.\n  The metrics event reports elapsed_ms, peak_memory_bytes, peak_gpu_bytes, cache_hits, retries and evicted_bytes before done or failed.\n  render, deconvolve and analyze emit a memory event with peak_memory_bytes, budget_bytes, over_budget, peak_gpu_bytes, gpu_budget_bytes, over_gpu, jobs, retries, evicted_bytes and a hint when a peak exceeds its budget.\n  render and deconvolve emit budget events with action=evict or action=shrink when over-budget caches are evicted or tiles and chunks shrink, and abort with budget, concurrency and resume guidance when the smallest plan still does not fit.\n  Deconvolve emits chunk plan and retry events when a tiled restoration retries with a smaller graphics or host plan; render emits chunk and retry events for parallel frames.\n  Commands with --control read commands from stdin and answer with `control ok ...` or `control error ...` lines.\n\nResources:\n  render accepts --budget (alias --gpu-budget), --memory-budget and --jobs (1 to 8).\n  deconvolve accepts --gpu-budget (alias --budget), --memory-budget and --jobs; --channel takes a comma separated list or all, and --psf accepts CHANNEL=FILE mappings.\n  stitch accepts --memory-budget and picks smaller scene or image chunks to fit the remaining budget.\n\nArtifacts:\n  render, stitch, analyze, project build, deconvolve and synthesize write a manifest beside their output with file digests and task metrics.\n  grana verify <path> checks every recorded file size and sha256 digest and prints the recorded metrics.\n  grana validate <path> validates a protocol, OME-Zarr or SpatialData store (structure, orientation, calibration, RFC-5 coordinate systems and transformation chains, units, consolidated metadata, SpatialData storage format 0.4.1 and 0.5 draft, skipping unknown element versions with notice lines), a grana project (shape, calibration, summary) or a raw microscopy file (headers, members, truncation, channels and frames with repair hints), plus any recorded artifact digests.\n  inspect and validate report scene coordinate systems, transformation chains and member connectivity for OME-Zarr 0.6 scene stores.\n  stitch and deconvolve accept --scene to write OME-Zarr 0.6 scene stores with each registered tile or view and, for deconvolve, the restored volume as placed members.\n\nPlans:\n  render, stitch, analyze, project build, deconvolve and synthesize accept --dry-run to validate the target and print a plan with an idempotency fingerprint.\n  Repeating a finished command with the same fingerprint is a no-op reported as up to date; --events emits a plan event for every command.\n\nRecovery:\n  When a movie or frame sequence render fails, stderr reports saved and damaged frames plus a resume command; the hint suggests lowering budgets or jobs and resuming.\n  Project build keeps digest-verified step checkpoints, accept --resume and report resumed counts in events.\n  Analyze keeps verified detection, tracking, localization, edit, relation, colocalization and label step checkpoints with summary validation, plus segment, measure and export stage checkpoints; resumed events report stages and steps.\n  Stitch keeps registration frames and output chunks, deconvolve keeps restored iterations and output chunks, and synthesize keeps output chunks.\n  Scene writes from stitch and deconvolve keep verified member chunks in the same checkpoint, so --resume skips completed members and chunks.\n  These commands accept --resume, clean damaged or orphan artifacts, and emit a resumed event with the reused count.\n\nExamples:\n  grana inspect dataset.ome.zarr\n  grana render dataset.ome.zarr out.png --width 1024 --frame 0\n  grana validate dataset.ome.zarr\n  grana protocol init dataset.ome.zarr --preset spots --output protocol.toml\n  grana analyze protocol.toml datasets/ results/\n  grana doctor\n  grana verify results/"
)]
pub(crate) struct Arguments {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    #[command(
        about = "Inspect the metadata and channels of a dataset",
        after_help = "Examples:\n  grana inspect dataset.ome.tif\n  grana inspect results/ --tables\n  grana inspect results/ --table summary --where objects>10 --columns dataset,objects --sort objects:desc --limit 5"
    )]
    Inspect(InspectArgs),
    #[command(
        about = "Render a dataset or project to an image, figure, movie or frame sequence",
        after_help = "Examples:\n  grana render dataset.ome.zarr out.png --width 1024 --frame 0\n  grana render dataset.ome.zarr out.png --dry-run\n  grana render dataset.ome.zarr movie.mp4 --width 512 --params render.toml\n  grana render dataset.ome.zarr movie.mp4 --resume --events\n  grana render project.grana frames/ --resume --events\n  grana verify out.png"
    )]
    Render(RenderArgs),
    #[command(
        about = "Build a grana project from a dataset and a recipe script",
        after_help = "Examples:\n  grana project build dataset.ome.zarr recipe.toml project.grana\n  grana project build dataset.ome.zarr recipe.toml project.grana --dry-run\n  grana project build dataset.ome.zarr recipe.toml project.grana --events"
    )]
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    #[command(
        about = "Run an analysis protocol across datasets",
        after_help = "Examples:\n  grana analyze protocol.toml datasets/ results/ --jobs 4\n  grana analyze protocol.toml datasets/ results/ --dry-run\n  grana analyze protocol.toml dataset.ome.zarr results/ --events --control\n  grana analyze protocol.toml datasets/ results/ --resume --events\n  grana analyze protocol.toml datasets/ results/ --memory-budget 2048 --resume\n  grana verify results/"
    )]
    Analyze(AnalyzeArgs),
    #[command(
        about = "Validate a protocol, OME-Zarr, SpatialData store, grana project or raw microscopy file",
        after_help = "Examples:\n  grana validate protocol.toml\n  grana validate candidate.toml --base old.toml\n  grana validate dataset.ome.zarr\n  grana validate results/spatialdata.zarr\n  grana validate project.grana\n  grana validate dataset.czi\n  grana validate tiles.ome.tif"
    )]
    Validate(ValidateArgs),
    #[command(
        about = "Create, capture, inspect and compare analysis protocols",
        after_help = "Examples:\n  grana protocol init dataset.ome.zarr --preset spots --output protocol.toml\n  grana protocol schema --type Protocol"
    )]
    Protocol {
        #[command(subcommand)]
        command: ProtocolCommand,
    },
    #[command(
        about = "Stitch tiled images into an ome-zarr dataset",
        after_help = "Examples:\n  grana stitch tiles/ stitched.ome.zarr 2x3 --channel 0\n  grana stitch tiles/ stitched.ome.zarr 2x3 --scene --memory-budget 2048\n  grana stitch tiles/ stitched.ome.zarr 2x3 --dry-run\n  grana stitch tiles/ stitched.ome.zarr 2x3 --events --control\n  grana stitch tiles/ stitched.ome.zarr 2x3 --resume --events\n  grana verify stitched.ome.zarr"
    )]
    Stitch(StitchArgs),
    #[command(
        about = "Deconvolve a multi-view bdv dataset",
        after_help = "Examples:\n  grana deconvolve dataset.xml out.ome.zarr --na 1.4 --wavelength 0.52 --iterations 20\n  grana deconvolve dataset.xml out.ome.zarr --channel 1 --na 1.4 --wavelength 0.64 --iterations 20\n  grana deconvolve dataset.xml out.ome.zarr --channel 0,1 --psf 0=psf0.toml --psf 1=psf1.toml --iterations 20\n  grana deconvolve dataset.xml out.ome.zarr --channel all --psf psf.toml --gpu-budget 512 --memory-budget 4096 --jobs 2\n  grana deconvolve dataset.xml out.ome.zarr --psf psf.toml --scene\n  grana deconvolve dataset.xml out.ome.zarr --psf psf.toml --dry-run\n  grana deconvolve dataset.xml out.ome.zarr --psf psf.toml --events\n  grana deconvolve dataset.xml out.ome.zarr --psf psf.toml --resume --events"
    )]
    Deconvolve(DeconvolveArgs),
    #[command(
        about = "Write a synthetic ome-zarr dataset from a toml spec",
        after_help = "Examples:\n  grana synthesize spec.toml out.ome.zarr\n  grana synthesize spec.toml out.ome.zarr --dry-run\n  grana synthesize spec.toml out.ome.zarr --events --control\n  grana synthesize spec.toml out.ome.zarr --resume --events"
    )]
    Synthesize(SynthesizeArgs),
    #[command(
        about = "Verify output files against their artifact manifest",
        after_help = "Examples:\n  grana verify out.png\n  grana verify frames/\n  grana verify results/"
    )]
    Verify(VerifyArgs),
    #[command(
        about = "Check directories, graphics adapter, plugin runtime, trust policy and remote credentials",
        after_help = "Examples:\n  grana doctor\nDoctor is read-only; failed checks exit with code 1 and print fix commands."
    )]
    Doctor,
    #[command(
        about = "Clear derived caches",
        after_help = "Examples:\n  grana cache clear"
    )]
    Cache {
        #[command(subcommand)]
        command: CacheCommand,
    },
    #[command(
        about = "Inspect configuration and manage s3 credentials",
        after_help = "Examples:\n  grana config show\n  grana config s3 set --endpoint https://s3.example.com --region us-east-1 --access-key KEY --secret-key SECRET"
    )]
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    #[command(
        about = "Install, list and manage analysis plugins",
        after_help = "Examples:\n  grana plugin init my-plugin\n  grana plugin dev my-plugin\n  grana plugin install ./my-plugin\n  grana plugin channel set stable https://example.com/stable\n  grana plugin update my-plugin\n  grana plugin trust list"
    )]
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
    #[command(
        about = "Run reproducible benchmarks and compare reports",
        after_help = "Examples:\n  grana bench render dataset.ome.zarr --width 128 --height 128 --output render.toml\n  grana bench check render.toml --thresholds thresholds.toml\n  grana bench compare render.toml --tolerance 0.1"
    )]
    Bench {
        #[command(subcommand)]
        command: BenchCommand,
    },
    #[command(
        about = "Update grana to the latest release",
        after_help = "Examples:\n  grana update --check\n  grana update"
    )]
    Update {
        #[arg(long, help = "Only report whether a newer release exists")]
        check: bool,
    },
}

#[derive(Args, Clone, Default)]
pub(crate) struct SelectionArgs {
    #[arg(
        long,
        help = "Explicit zarr group path to open, such as images/dapi or a plate field"
    )]
    pub group: Option<String>,
    #[arg(
        long = "select",
        value_name = "PATH",
        help = "Explicit element, table mapping key or column path for a store that cannot be listed; repeat for several paths"
    )]
    pub select: Vec<String>,
}

#[derive(Args)]
pub(crate) struct VerifyArgs {
    #[arg(
        help = "Output file or folder written by render, stitch, analyze or another grana command; reads .grana-artifact.toml in a folder or <file>.artifact.toml beside a file"
    )]
    pub path: String,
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
    #[command(flatten)]
    pub selection: SelectionArgs,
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
        value_enum,
        help = "Anatomical display convention: neurological puts the anatomical right on screen right, radiological mirrors lateral slices"
    )]
    pub convention: Option<ConventionArg>,
    #[arg(
        long,
        help = "Toml file overriding channels, clip, slice, camera, exposure, convention and shading"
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
    #[arg(
        long,
        visible_alias = "gpu-budget",
        help = "Graphics texture budget in MiB (positive whole number)"
    )]
    pub budget: Option<u64>,
    #[arg(
        long = "memory-budget",
        value_name = "MIB",
        help = "Host memory budget in MiB for concurrent chunk workers (positive whole number)"
    )]
    pub memory_budget: Option<u64>,
    #[arg(
        long,
        value_name = "N",
        help = "Maximum concurrent chunk workers (1 to 8)"
    )]
    pub jobs: Option<usize>,
    #[arg(
        long,
        help = "Resume a frame sequence folder or movie file from its verified frame checkpoints"
    )]
    pub resume: bool,
    #[arg(
        long = "dry-run",
        help = "Print the validated plan and fingerprint without writing"
    )]
    pub dry_run: bool,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[derive(Subcommand)]
pub(crate) enum ProjectCommand {
    #[command(
        about = "Open a dataset, apply a recipe script and save a grana project",
        after_help = "Examples:\n  grana project build dataset.ome.zarr recipe.toml project.grana\n  grana project build dataset.ome.zarr recipe.toml project.grana --resume --events"
    )]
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
    #[arg(
        long,
        help = "Resume from the project checkpoint written after each recipe step"
    )]
    pub resume: bool,
    #[arg(
        long = "dry-run",
        help = "Print the validated plan and fingerprint without writing"
    )]
    pub dry_run: bool,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[derive(Args)]
pub(crate) struct AnalyzeArgs {
    #[arg(help = "Protocol file in toml")]
    pub protocol: PathBuf,
    #[arg(help = "Folder of datasets or a single dataset")]
    pub datasets: PathBuf,
    #[arg(help = "Output folder")]
    pub output: PathBuf,
    #[arg(long, help = "Number of concurrent dataset workers (1 to 16)")]
    pub jobs: Option<usize>,
    #[arg(
        long = "memory-budget",
        value_name = "MIB",
        help = "Total memory budget in MiB for concurrent datasets, object-set chunks and exports (positive whole number)"
    )]
    pub memory_budget: Option<u64>,
    #[arg(long, help = "Also write a grana project per dataset")]
    pub project: bool,
    #[arg(long, help = "Also export derived channels")]
    pub channels: bool,
    #[arg(
        long,
        help = "Resume incomplete datasets from their verified protocol step checkpoints and segment, measure and export stage checkpoints"
    )]
    pub resume: bool,
    #[arg(
        long = "dry-run",
        help = "Print the validated plan and fingerprint without writing"
    )]
    pub dry_run: bool,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(
        long,
        help = "Read pause, resume, cancel, adopt and correct commands from stdin"
    )]
    pub control: bool,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[derive(Args)]
pub(crate) struct ValidateArgs {
    #[arg(
        help = "Protocol file, OME-Zarr or SpatialData store, grana project or raw microscopy file"
    )]
    pub target: PathBuf,
    #[arg(long, help = "Earlier protocol to diff against")]
    pub base: Option<PathBuf>,
}

#[derive(Subcommand)]
pub(crate) enum ProtocolCommand {
    #[command(
        about = "Write a starter protocol from a dataset and a preset",
        after_help = "Examples:\n  grana protocol init dataset.ome.zarr --preset spots --output protocol.toml\n  grana protocol init dataset.ome.zarr --preset colocalization --channel 0 --secondary 1"
    )]
    Init(ProtocolInitArgs),
    #[command(
        about = "Capture a protocol from a project or open document state",
        after_help = "Examples:\n  grana protocol capture project.grana --output protocol.toml\n  grana protocol capture project.grana"
    )]
    Capture(ProtocolCaptureArgs),
    #[command(
        about = "Print the protocol json schema or one named definition",
        after_help = "Examples:\n  grana protocol schema\n  grana protocol schema --type Protocol --output protocol.schema.json"
    )]
    Schema(ProtocolSchemaArgs),
    #[command(
        about = "Preview the differences between two protocols",
        after_help = "Examples:\n  grana protocol diff old.toml new.toml"
    )]
    Diff(ProtocolDiffArgs),
    #[command(
        about = "Write validated protocol variants that sweep one parameter",
        after_help = "Examples:\n  grana protocol sweep protocol.toml --step set:spots --parameter threshold --values 0.1,0.2,0.3 --output variants/"
    )]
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

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum ConventionArg {
    Neurological,
    Radiological,
}

impl ConventionArg {
    pub(crate) fn convention(self) -> grana_volume::Convention {
        match self {
            Self::Neurological => grana_volume::Convention::Neurological,
            Self::Radiological => grana_volume::Convention::Radiological,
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
    #[command(flatten)]
    pub selection: SelectionArgs,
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
    #[command(flatten)]
    pub selection: SelectionArgs,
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
    #[arg(
        long,
        value_delimiter = ',',
        help = "Comma separated finite numbers to sweep (at least one)"
    )]
    pub values: Vec<f64>,
    #[arg(long, help = "Destination folder for variant protocols")]
    pub output: PathBuf,
}

#[derive(Args)]
pub(crate) struct StitchArgs {
    #[arg(help = "Folder or remote url holding the tile files")]
    pub folder: String,
    #[arg(help = "Destination ome-zarr folder or .ozx single-file archive")]
    pub output: PathBuf,
    #[arg(help = "Grid size as rowsxcols, for example 2x3")]
    pub grid: String,
    #[arg(long, default_value_t = 0, help = "Channel index to stitch")]
    pub channel: usize,
    #[arg(long, default_value_t = 0, help = "Series index to stitch")]
    pub series: usize,
    #[arg(
        long,
        help = "Write an OME-Zarr 0.6 scene with each registered tile as a placed member"
    )]
    pub scene: bool,
    #[arg(
        long = "memory-budget",
        value_name = "MIB",
        help = "Host memory budget in MiB for chunk workers and scene member writes (positive whole number)"
    )]
    pub memory_budget: Option<u64>,
    #[arg(long, help = "Resume a stitch from its verified chunk checkpoints")]
    pub resume: bool,
    #[arg(
        long = "dry-run",
        help = "Print the validated plan and fingerprint without writing"
    )]
    pub dry_run: bool,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
}

#[derive(Args)]
pub(crate) struct DeconvolveArgs {
    #[arg(help = "bdv xml dataset descriptor")]
    pub xml: PathBuf,
    #[arg(help = "Destination ome-zarr folder or .ozx single-file archive")]
    pub output: PathBuf,
    #[arg(
        long,
        value_name = "FILE|CHANNEL=FILE",
        help = "Point spread function file in toml; repeat as CHANNEL=FILE to map files to channels"
    )]
    pub psf: Vec<String>,
    #[arg(long, help = "Numerical aperture of the objective")]
    pub na: Option<f32>,
    #[arg(long, help = "Emission wavelength in micrometres")]
    pub wavelength: Option<f32>,
    #[arg(long, default_value_t = 0, help = "Zero-based timepoint")]
    pub timepoint: usize,
    #[arg(
        long,
        value_delimiter = ',',
        default_value = "0",
        help = "BDV channel id to deconvolve, comma separated or repeated; use all for every channel"
    )]
    pub channel: Vec<String>,
    #[arg(
        long,
        default_value_t = 10,
        help = "Richardson-Lucy iterations (1 to 1000)"
    )]
    pub iterations: u32,
    #[arg(
        long,
        default_value_t = 0.0,
        help = "Tikhonov damping (finite, non-negative)"
    )]
    pub tikhonov: f32,
    #[arg(long, default_value_t = 1.33, help = "Immersion refractive index")]
    pub immersion: f32,
    #[arg(long, default_value_t = 1.33, help = "Sample refractive index")]
    pub sample: f32,
    #[arg(long, default_value_t = 0.0, help = "Imaging depth in micrometres")]
    pub depth: f32,
    #[arg(
        long = "gpu-budget",
        visible_alias = "budget",
        value_name = "MIB",
        help = "Graphics memory budget in MiB for the tiled restoration workspace (positive whole number, default 1024)"
    )]
    pub gpu_budget: Option<u64>,
    #[arg(
        long = "memory-budget",
        value_name = "MIB",
        help = "Host memory budget in MiB for the restoration volume (positive whole number)"
    )]
    pub memory_budget: Option<u64>,
    #[arg(
        long,
        value_name = "N",
        help = "Maximum executor threads per lane (1 to 8)"
    )]
    pub jobs: Option<usize>,
    #[arg(
        long,
        help = "Write an OME-Zarr 0.6 scene with each registered view and the restored volume as placed members"
    )]
    pub scene: bool,
    #[arg(
        long,
        help = "Resume a deconvolution write from its verified chunk checkpoints"
    )]
    pub resume: bool,
    #[arg(
        long = "dry-run",
        help = "Print the validated plan and fingerprint without writing"
    )]
    pub dry_run: bool,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
}

#[derive(Args)]
pub(crate) struct SynthesizeArgs {
    #[arg(help = "Synthesis spec in toml")]
    pub spec: PathBuf,
    #[arg(help = "Destination ome-zarr folder or .ozx single-file archive")]
    pub output: PathBuf,
    #[arg(
        long,
        help = "Resume a synthesis write from its verified chunk checkpoints"
    )]
    pub resume: bool,
    #[arg(
        long = "dry-run",
        help = "Print the validated plan and fingerprint without writing"
    )]
    pub dry_run: bool,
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
    #[command(
        about = "Delete derived pyramid and surface caches",
        after_help = "Examples:\n  grana cache clear"
    )]
    Clear,
}

#[derive(Subcommand)]
pub(crate) enum ConfigCommand {
    #[command(
        about = "Show paths and remote storage configuration with secrets hidden",
        after_help = "Examples:\n  grana config show"
    )]
    Show,
    #[command(
        about = "Manage s3 credentials",
        after_help = "Examples:\n  grana config s3 set --endpoint https://s3.example.com --region us-east-1 --access-key KEY --secret-key SECRET\n  grana config s3 clear"
    )]
    S3 {
        #[command(subcommand)]
        command: S3Command,
    },
}

#[derive(Subcommand)]
pub(crate) enum S3Command {
    #[command(
        about = "Store s3 credentials",
        after_help = "Examples:\n  grana config s3 set --endpoint https://s3.example.com --region us-east-1 --access-key KEY --secret-key SECRET"
    )]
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
    #[command(
        about = "Remove stored s3 credentials",
        after_help = "Examples:\n  grana config s3 clear"
    )]
    Clear,
}

#[derive(Subcommand)]
pub(crate) enum BenchCommand {
    #[command(
        about = "Benchmark a headless render and report decode, GPU and cache metrics",
        after_help = "Examples:\n  grana bench render dataset.ome.zarr --width 128 --height 128 --frame 0 --output render.toml\n  grana bench render dataset.ome.zarr --budget 512 --repeats 3 --output render.toml\n  grana bench render https://example.com/data.ome.zarr --budgets 64,128,256 --output matrix.toml"
    )]
    Render(BenchRenderArgs),
    #[command(
        about = "Benchmark a batch analysis and report cold and resumed cache metrics",
        after_help = "Examples:\n  grana bench analyze protocol.toml dataset.ome.zarr --repeats 2 --output analyze.toml\n  grana bench analyze protocol.toml datasets/ --jobs 4 --output analyze.toml"
    )]
    Analyze(BenchAnalyzeArgs),
    #[command(
        about = "Benchmark stitching a tile folder and report decode and cache metrics",
        after_help = "Examples:\n  grana bench stitch tiles/ 2x3 --output stitch.toml\n  grana bench stitch tiles/ 2x3 --channel 0 --repeats 2 --output stitch.toml"
    )]
    Stitch(BenchStitchArgs),
    #[command(
        about = "Run a scenario suite manifest, aggregate its reports and optionally check thresholds",
        after_help = "Examples:\n  grana bench suite scenarios.toml --output suite.toml\n  grana bench suite scenarios.toml --output suite.toml --thresholds thresholds.toml\n  grana bench check suite.toml --thresholds thresholds.toml\nScenarios are render, analyze, stitch, cache, httpcache or s3. Render and analyze inputs may be local paths, http(s) urls or s3 urls; a render scenario with transport = \"http\" serves its local input over localhost. An httpcache scenario serves a local dataset and exercises concurrent conditional and range cache hits across client instances and processes. An s3 scenario serves a local dataset over a local s3 endpoint and checks signatures, paginated listings, ranges, missing credentials hints and rendering through s3://. Render scenarios accept convention = \"neurological\" or \"radiological\" and report orientation_ok."
    )]
    Suite(BenchSuiteArgs),
    #[command(
        about = "Compare a benchmark report against a baseline with a tolerance",
        after_help = "Examples:\n  grana bench compare render.toml --tolerance 0.1\n  grana bench compare baseline.toml candidate.toml --tolerance 0.1 --update"
    )]
    Compare(BenchCompareArgs),
    #[command(
        about = "Check a benchmark report against threshold bounds",
        after_help = "Examples:\n  grana bench check render.toml --thresholds thresholds.toml"
    )]
    Check(BenchCheckArgs),
    #[command(
        about = "Archive and list local baselines for this machine class",
        after_help = "Examples:\n  grana bench baseline save render.toml\n  grana bench baseline list"
    )]
    Baseline {
        #[command(subcommand)]
        command: BenchBaselineCommand,
    },
}

#[derive(Subcommand)]
pub(crate) enum BenchBaselineCommand {
    #[command(
        about = "Archive a benchmark report as the baseline of its machine class",
        after_help = "Examples:\n  grana bench baseline save render.toml"
    )]
    Save {
        #[arg(help = "Benchmark report to archive")]
        report: PathBuf,
    },
    #[command(
        about = "List the baselines stored for this machine class",
        after_help = "Examples:\n  grana bench baseline list"
    )]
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
    #[arg(
        long,
        value_enum,
        help = "Anatomical display convention: neurological or radiological"
    )]
    pub convention: Option<ConventionArg>,
    #[arg(long, help = "Toml file overriding render parameters")]
    pub params: Option<PathBuf>,
    #[arg(
        long,
        default_value_t = 1,
        help = "Number of timed repetitions (at least 1)"
    )]
    pub repeats: usize,
    #[arg(
        long = "budget",
        alias = "budgets",
        value_delimiter = ',',
        help = "Texture budget in MiB (positive whole number); repeat or comma separate for a low memory matrix"
    )]
    pub budgets: Vec<u64>,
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
    #[arg(long, help = "Number of concurrent dataset workers (1 to 16)")]
    pub jobs: Option<usize>,
    #[arg(
        long,
        default_value_t = 2,
        help = "Number of timed repetitions; later ones resume (at least 1)"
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
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[derive(Args)]
pub(crate) struct BenchStitchArgs {
    #[arg(help = "Folder or remote url holding the tile files")]
    pub folder: String,
    #[arg(help = "Grid size as rowsxcols, for example 2x3")]
    pub grid: String,
    #[arg(long, default_value_t = 0, help = "Channel index to stitch")]
    pub channel: usize,
    #[arg(long, default_value_t = 0, help = "Series index to stitch")]
    pub series: usize,
    #[arg(
        long,
        default_value_t = 1,
        help = "Number of timed repetitions (at least 1)"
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
pub(crate) struct BenchSuiteArgs {
    #[arg(help = "Scenario suite manifest in toml")]
    pub manifest: PathBuf,
    #[arg(
        long,
        help = "Destination aggregated suite report toml; prints to stdout when omitted"
    )]
    pub output: Option<PathBuf>,
    #[arg(
        long,
        help = "Threshold file to check every scenario report against; needs --output"
    )]
    pub thresholds: Option<PathBuf>,
    #[arg(long, help = "Stream progress as line oriented events")]
    pub events: bool,
    #[arg(long, help = "Read cancel commands from stdin")]
    pub control: bool,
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
        help = "Allowed relative regression as a non-negative fraction such as 0.1 for 10 percent"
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
    #[command(
        about = "List installed plugins and broken plugin diagnostics",
        after_help = "Examples:\n  grana plugin list"
    )]
    List,
    #[command(
        about = "Create a minimal plugin guest project with manifest and WIT bindings",
        after_help = "Examples:\n  grana plugin init my-plugin\n  grana plugin init ./plugins/my-plugin --name my-plugin"
    )]
    Init(PluginInitArgs),
    #[command(
        about = "Print the plugin manifest json schema or one named definition",
        after_help = "Examples:\n  grana plugin schema\n  grana plugin schema --type Manifest --output plugin.schema.json"
    )]
    Schema(PluginSchemaArgs),
    #[command(
        about = "Validate a plugin manifest and module without installing",
        after_help = "Examples:\n  grana plugin validate ./my-plugin"
    )]
    Validate {
        #[arg(help = "Plugin manifest or folder")]
        source: PathBuf,
    },
    #[command(
        about = "Build a guest project, link a plugin and refresh linked plugins",
        after_help = "Examples:\n  grana plugin dev ./my-plugin\n  grana plugin dev"
    )]
    Dev {
        #[arg(help = "Plugin manifest, folder or guest project; omit to refresh linked plugins")]
        source: Option<PathBuf>,
    },
    #[command(
        about = "Install or replace a plugin from a path, url, archive or git repository",
        after_help = "Examples:\n  grana plugin install ./my-plugin\n  grana plugin install ./my-plugin.tar.gz --digest <sha256>\n  grana plugin install https://example.com/my-plugin.tar.gz --channel stable\nRemote sources need a signature from a trusted key; local paths may be unsigned."
    )]
    Install {
        #[arg(help = "Plugin manifest, folder, tar.gz package, url or git+repository")]
        source: String,
        #[arg(long, help = "Expected sha256 digest of the plugin module")]
        digest: Option<String>,
        #[arg(long, help = "Release channel required by the package signature")]
        channel: Option<String>,
    },
    #[command(
        about = "Update installed plugins from their configured release channel or an offline package",
        after_help = "Examples:\n  grana plugin channel set stable https://example.com/stable\n  grana plugin channel set stable ./plugins.index.toml\n  grana plugin update my-plugin --dry-run\n  grana plugin update my-plugin --channel stable\n  grana plugin update my-plugin --archive my-plugin.tar.gz\n  grana plugin update my-plugin --version 2\nA channel source ending in .index.toml is a signed repository index listing plugins, versions, sources and sha256 digests; sign it with `grana plugin sign-index`, keep its revision increasing, and batch updates roll back every plugin if one fails."
    )]
    Update {
        #[arg(help = "Installed plugin to update; omit to update every installed plugin")]
        name: Option<String>,
        #[arg(
            long,
            help = "Update every installed plugin; cannot be combined with a plugin name"
        )]
        all: bool,
        #[arg(
            long,
            help = "Release channel to resolve; defaults to the installed channel or stable"
        )]
        channel: Option<String>,
        #[arg(
            long,
            help = "Exact version to install and lock; defaults to the channel source version"
        )]
        version: Option<u32>,
        #[arg(long, help = "Plugin source overriding the configured channel source")]
        source: Option<String>,
        #[arg(
            long,
            alias = "offline",
            help = "Offline plugin tar.gz package to refresh the installed plugin from"
        )]
        archive: Option<PathBuf>,
        #[arg(
            long = "dry-run",
            help = "Print the planned version and digest changes without applying them"
        )]
        dry_run: bool,
    },
    #[command(
        about = "Configure plugin update channel sources",
        after_help = "Examples:\n  grana plugin channel set stable https://example.com/stable\n  grana plugin channel set beta ./nightly-package\n  grana plugin channel list\n  grana plugin channel remove beta"
    )]
    Channel {
        #[command(subcommand)]
        command: PluginChannelCommand,
    },
    #[command(
        about = "Lock installed plugins to a version so updates stay on it",
        after_help = "Examples:\n  grana plugin lock my-plugin --version 2\n  grana plugin lock set my-plugin --version 2\n  grana plugin lock list\n  grana plugin lock remove my-plugin"
    )]
    Lock(PluginLockArgs),
    #[command(
        about = "Remove a plugin version lock",
        after_help = "Examples:\n  grana plugin unlock my-plugin"
    )]
    Unlock {
        #[arg(help = "Plugin name")]
        name: String,
    },
    #[command(
        about = "Roll back an installed plugin to an archived version",
        after_help = "Examples:\n  grana plugin rollback my-plugin\n  grana plugin rollback my-plugin --version 1"
    )]
    Rollback {
        #[arg(help = "Plugin name")]
        name: String,
        #[arg(
            long,
            help = "Archived version to restore; defaults to the previous version"
        )]
        version: Option<u32>,
    },
    #[command(
        about = "Remove an installed plugin",
        after_help = "Examples:\n  grana plugin remove my-plugin"
    )]
    Remove {
        #[arg(help = "Plugin name")]
        name: String,
    },
    #[command(
        about = "Manage trusted ed25519 plugin signing keys",
        after_help = "Examples:\n  grana plugin trust add alice <public-key> --channels stable,beta\n  grana plugin trust list"
    )]
    Trust {
        #[command(subcommand)]
        command: PluginTrustCommand,
    },
    #[command(
        about = "Generate an ed25519 plugin signing key pair file",
        after_help = "Examples:\n  grana plugin keygen signing-key.toml"
    )]
    Keygen {
        #[arg(help = "Destination key file; keep the private key secret")]
        output: PathBuf,
    },
    #[command(
        about = "Sign a plugin package with an ed25519 key",
        after_help = "Examples:\n  grana plugin sign ./my-plugin --key signing-key.toml --channel stable"
    )]
    Sign {
        #[arg(help = "Plugin manifest or folder")]
        source: PathBuf,
        #[arg(long, help = "Signing key file created by keygen")]
        key: PathBuf,
        #[arg(
            long,
            default_value = "stable",
            help = "Release channel recorded in the signature"
        )]
        channel: String,
    },
    #[command(
        about = "Sign a plugin repository index with an ed25519 key",
        after_help = "Examples:\n  grana plugin sign-index plugins.index.toml --key signing-key.toml --channel stable\nIndexes need a positive revision and a trusted signature from a key allowed for the update channel."
    )]
    SignIndex {
        #[arg(help = "Plugin repository index ending in .index.toml")]
        source: PathBuf,
        #[arg(long, help = "Signing key file created by keygen")]
        key: PathBuf,
        #[arg(
            long,
            default_value = "stable",
            help = "Release channel recorded in the signature"
        )]
        channel: String,
    },
    #[command(
        about = "Export an installed plugin to an offline tar.gz package",
        after_help = "Examples:\n  grana plugin export my-plugin my-plugin.tar.gz"
    )]
    Export {
        #[arg(help = "Installed plugin name")]
        name: String,
        #[arg(help = "Destination tar.gz package")]
        output: PathBuf,
    },
    #[command(
        about = "Import an offline plugin package after trust verification",
        after_help = "Examples:\n  grana plugin import my-plugin.tar.gz\n  grana plugin import my-plugin.tar.gz --channel stable --digest <sha256>"
    )]
    Import {
        #[arg(help = "Plugin tar.gz package")]
        archive: PathBuf,
        #[arg(long, help = "Expected sha256 digest of the plugin module")]
        digest: Option<String>,
        #[arg(long, help = "Release channel required by the package signature")]
        channel: Option<String>,
    },
    #[command(
        about = "Show recent plugin install, update, rollback, remove, export and import records",
        after_help = "Examples:\n  grana plugin audit\n  grana plugin audit --limit 50"
    )]
    Audit {
        #[arg(
            long,
            default_value_t = 20,
            help = "Number of recent records to show (positive whole number)"
        )]
        limit: usize,
    },
}

#[derive(Subcommand)]
pub(crate) enum PluginChannelCommand {
    #[command(
        alias = "add",
        about = "Set the source of a plugin update channel",
        after_help = "Examples:\n  grana plugin channel set stable https://example.com/stable\n  grana plugin channel set beta ./nightly-package"
    )]
    Set {
        #[arg(help = "Release channel name such as stable or beta")]
        name: String,
        #[arg(help = "Plugin folder, manifest, archive, url or git+repository")]
        source: String,
    },
    #[command(
        about = "Remove a plugin update channel",
        after_help = "Examples:\n  grana plugin channel remove beta"
    )]
    Remove {
        #[arg(help = "Release channel name")]
        name: String,
    },
    #[command(
        about = "List configured plugin update channels",
        after_help = "Examples:\n  grana plugin channel list"
    )]
    List,
}

#[derive(Args)]
pub(crate) struct PluginLockArgs {
    #[command(subcommand)]
    pub command: Option<PluginLockCommand>,
    #[arg(help = "Plugin name to lock without a subcommand")]
    pub name: Option<String>,
    #[arg(
        long,
        help = "Version to lock when no subcommand is given; defaults to the installed version"
    )]
    pub version: Option<u32>,
}

#[derive(Subcommand)]
pub(crate) enum PluginLockCommand {
    #[command(
        alias = "add",
        about = "Lock a plugin to a version",
        after_help = "Examples:\n  grana plugin lock set my-plugin --version 2\n  grana plugin lock set my-plugin"
    )]
    Set {
        #[arg(help = "Plugin name")]
        name: String,
        #[arg(
            long,
            help = "Version to lock; defaults to the currently installed version"
        )]
        version: Option<u32>,
    },
    #[command(
        alias = "clear",
        about = "Remove a plugin version lock",
        after_help = "Examples:\n  grana plugin lock remove my-plugin"
    )]
    Remove {
        #[arg(help = "Plugin name")]
        name: String,
    },
    #[command(
        about = "List locked plugins",
        after_help = "Examples:\n  grana plugin lock list"
    )]
    List,
}

#[derive(Subcommand)]
pub(crate) enum PluginTrustCommand {
    #[command(
        about = "Trust an ed25519 public key and its release channels",
        after_help = "Examples:\n  grana plugin trust add alice <public-key>\n  grana plugin trust add alice <public-key> --channels stable,beta"
    )]
    Add {
        #[arg(help = "Trusted key name")]
        name: String,
        #[arg(help = "Ed25519 public key as 64 hexadecimal digits")]
        public_key: String,
        #[arg(
            long,
            value_delimiter = ',',
            help = "Comma separated release channels trusted for this key"
        )]
        channels: Vec<String>,
    },
    #[command(
        about = "Remove a trusted ed25519 public key",
        after_help = "Examples:\n  grana plugin trust remove alice"
    )]
    Remove {
        #[arg(help = "Trusted key name")]
        name: String,
    },
    #[command(
        about = "List trusted ed25519 public keys",
        after_help = "Examples:\n  grana plugin trust list"
    )]
    List,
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
