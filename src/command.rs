use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

const GUIDE: &str = "\
Output:
  summaries: <kind> <name> with facts and tables.
  checks: ok|failed <kind> <subject> with indented facts and findings.
  writes: written path first, then optional indented facts.
  lists: aligned tables; empty lists print nothing.
  data: query prints csv, schema json, bench reports toml.
  stderr: error <code> <message>, hint, note, warn, progress.
  exit: 0 ok, 1 failed, 2 usage.
  dry-run: plan <op> <target> (<state>, <fingerprint>) and steps.
  budgets: --gpu-budget <MiB>, --memory-budget <MiB>, --jobs <1..16>.
  artifacts: outputs carry a manifest; grana verify checks it.

Examples:
  grana inspect data.ome.zarr
  grana query results/ --table summary --where objects>10 --columns dataset,objects
  grana render data.ome.zarr out.png --width 1024 --frame 0
  grana protocol init data.ome.zarr --preset spots --output protocol.toml
  grana analyze protocol.toml datasets/ results/ --jobs 4
  grana validate data.czi
  grana doctor";

#[derive(Parser)]
#[command(
    name = "grana",
    version,
    about = "Microscopy visualization and analysis for AI agents",
    arg_required_else_help = true,
    after_help = GUIDE
)]
pub(crate) struct Arguments {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    #[command(
        about = "Describe a dataset, plate, project, results or csv table",
        after_help = "Examples:\n  grana inspect data.ome.tif\n  grana inspect results/\n  grana inspect summary.csv"
    )]
    Inspect(InspectArgs),
    #[command(
        about = "Query rows or list tables in csv, results, batch or SpatialData",
        after_help = "Examples:\n  grana query results/ --tables\n  grana query results/ --table summary --where objects>10 --columns dataset,objects --limit 5\n  grana query store.zarr --table table --group-by annotation"
    )]
    Query(QueryArgs),
    #[command(
        about = "Render a dataset or project to an image, movie or frame sequence",
        after_help = "Examples:\n  grana render data.ome.zarr out.png --width 1024 --frame 0\n  grana render data.ome.zarr movie.mp4 --resume"
    )]
    Render(RenderArgs),
    #[command(
        about = "Build a grana project from a dataset and a recipe script",
        after_help = "Example:\n  grana project data.ome.zarr recipe.toml project.grana"
    )]
    Project(ProjectArgs),
    #[command(
        about = "Run an analysis protocol across datasets",
        after_help = "Examples:\n  grana analyze protocol.toml datasets/ results/ --jobs 4\n  grana analyze protocol.toml datasets/ results/ --resume"
    )]
    Analyze(AnalyzeArgs),
    #[command(
        about = "Evaluate label masks or CTC tracking against ground truth",
        after_help = "Examples:\n  grana evaluate pred.tif truth.tif --iou 0.5\n  grana evaluate cells-ctc/ 01_GT/ --csv ctc.csv"
    )]
    Evaluate(EvaluateArgs),
    #[command(
        about = "Estimate optical flow and kymograph",
        after_help = "Examples:\n  grana flow stack.tif flow-out --roi roi.tif\n  grana flow stack.ome.tif flow-out --roi roi.tif --smooth 5"
    )]
    Flow(FlowArgs),
    #[command(
        about = "Quantify neuron morphology from SWC reconstructions",
        after_help = "Examples:\n  grana morph neuron.swc\n  grana morph traces/ --csv morph.csv"
    )]
    Morph(MorphArgs),
    #[command(
        about = "Validate a protocol, store, project, raw microscopy file or artifact",
        after_help = "Examples:\n  grana validate protocol.toml\n  grana validate data.czi\n  grana validate results/"
    )]
    Validate(ValidateArgs),
    #[command(
        about = "Create, capture, inspect and compare analysis protocols",
        after_help = "Example:\n  grana protocol init data.ome.zarr --preset spots --output protocol.toml"
    )]
    Protocol {
        #[command(subcommand)]
        command: ProtocolCommand,
    },
    #[command(
        about = "Stitch tiled images into an ome-zarr dataset",
        after_help = "Examples:\n  grana stitch tiles/ stitched.ome.zarr 2x3 --channel 0\n  grana stitch tiles/ stitched.ome.zarr 2x3 --scene --resume"
    )]
    Stitch(StitchArgs),
    #[command(
        about = "Deconvolve a multi-view bdv dataset",
        after_help = "Examples:\n  grana deconvolve data.xml out.ome.zarr --na 1.4 --wavelength 0.52\n  grana deconvolve data.xml out.ome.zarr --channel all --psf 0=p0.toml --psf 1=p1.toml"
    )]
    Deconvolve(DeconvolveArgs),
    #[command(
        about = "Write a synthetic ome-zarr dataset from a toml spec",
        after_help = "Example:\n  grana synthesize spec.toml out.ome.zarr"
    )]
    Synthesize(SynthesizeArgs),
    #[command(
        about = "Verify output files against their artifact manifest",
        after_help = "Examples:\n  grana verify out.png\n  grana verify results/"
    )]
    Verify(VerifyArgs),
    #[command(
        about = "Check directories, gpu, plugin runtime and remote credentials",
        after_help = "Example:\n  grana doctor"
    )]
    Doctor,
    #[command(
        about = "Clear derived caches",
        after_help = "Example:\n  grana cache clear"
    )]
    Cache {
        #[command(subcommand)]
        command: CacheCommand,
    },
    #[command(
        about = "Show configuration and manage s3 credentials",
        after_help = "Example:\n  grana config show"
    )]
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    #[command(
        about = "Install, list and manage plugins",
        after_help = "Examples:\n  grana plugin list\n  grana plugin install ./my-plugin\n  grana plugin update my-plugin"
    )]
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
    #[command(
        about = "Run benchmarks and compare reports",
        after_help = "Examples:\n  grana bench render data.ome.zarr --output render.toml\n  grana bench check render.toml --thresholds thresholds.toml"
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
    #[command(
        about = "Remove grana, data, cache and PATH entry",
        after_help = "Examples:\n  grana uninstall --dry-run\n  grana uninstall"
    )]
    Uninstall {
        #[arg(long, help = "Print paths that would be removed without deleting")]
        dry_run: bool,
    },
}

#[derive(Args, Clone, Default)]
pub(crate) struct ExecutionArgs {
    #[arg(
        long,
        help = "Print the validated plan and fingerprint without writing"
    )]
    pub dry_run: bool,
}

#[derive(Args, Clone, Default)]
pub(crate) struct ResourceArgs {
    #[arg(
        long = "gpu-budget",
        value_name = "MIB",
        help = "Graphics memory budget in MiB"
    )]
    pub gpu_budget: Option<u64>,
    #[arg(
        long = "memory-budget",
        value_name = "MIB",
        help = "Host memory budget in MiB"
    )]
    pub memory_budget: Option<u64>,
    #[arg(long, value_name = "N", help = "Maximum concurrent workers (1 to 16)")]
    pub jobs: Option<usize>,
}

#[derive(Args, Clone, Default)]
pub(crate) struct MemoryArgs {
    #[arg(
        long = "memory-budget",
        value_name = "MIB",
        help = "Host memory budget in MiB"
    )]
    pub memory_budget: Option<u64>,
}

#[derive(Args, Clone, Default)]
pub(crate) struct JobArgs {
    #[arg(long, value_name = "N", help = "Maximum concurrent workers (1 to 16)")]
    pub jobs: Option<usize>,
}

#[derive(Args, Clone, Default)]
pub(crate) struct SelectionArgs {
    #[arg(long, help = "Explicit zarr group path such as images/dapi")]
    pub group: Option<String>,
    #[arg(
        long = "select",
        value_name = "PATH",
        help = "Explicit element, table key or column path for an unlistable store; repeatable"
    )]
    pub select: Vec<String>,
    #[arg(
        long = "time-pages",
        help = "Read TIFF pages or sequences as time frames"
    )]
    pub time_pages: bool,
}

#[derive(Args)]
pub(crate) struct VerifyArgs {
    #[arg(help = "Output file or folder carrying an artifact manifest")]
    pub path: String,
}

#[derive(Args)]
pub(crate) struct InspectArgs {
    #[arg(help = "Dataset, plate, project, batch output, result folder or csv table")]
    pub input: String,
    #[arg(long, help = "Zero-based series index")]
    pub series: Option<usize>,
    #[arg(long, value_name = "XYZ", help = "Voxel spacing in um")]
    pub spacing: Option<String>,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[derive(Args)]
pub(crate) struct QueryArgs {
    #[arg(help = "Csv table, result folder, batch output folder or SpatialData store")]
    pub input: String,
    #[arg(
        long,
        help = "Csv table in a batch output or result folder, or SpatialData table"
    )]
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
        help = "Aggregate such as mean:diameter_um"
    )]
    pub aggregates: Vec<String>,
    #[arg(long, help = "Sort rows by COLUMN or COLUMN:desc")]
    pub sort: Option<String>,
    #[arg(long, help = "Keep at most this many rows")]
    pub limit: Option<usize>,
    #[arg(long = "csv", help = "Write queried rows to a csv file")]
    pub csv: Option<PathBuf>,
    #[arg(long, help = "List csv tables or SpatialData tables")]
    pub tables: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum PlateLayoutArg {
    Well,
    Field,
}

impl PlateLayoutArg {
    pub(crate) fn layout(self) -> grana_figure::PlateLayout {
        match self {
            Self::Well => grana_figure::PlateLayout::Well,
            Self::Field => grana_figure::PlateLayout::Field,
        }
    }
}

#[derive(Args, Clone, Default)]
pub(crate) struct PlateFilterArgs {
    #[arg(
        long = "well",
        value_name = "WELL",
        help = "Wells such as C07; comma separated or repeatable"
    )]
    pub well: Vec<String>,
    #[arg(long, value_name = "N", help = "Zero-based field within each well")]
    pub field: Option<usize>,
}

#[derive(Args)]
pub(crate) struct RenderArgs {
    #[arg(help = "Dataset, plate, remote url or project to render")]
    pub input: String,
    #[arg(help = "Destination: .png, .tif, .svg, .pdf, .mp4, .mov or a folder for frames")]
    pub output: PathBuf,
    #[arg(long, value_enum, help = "Plate overview: per well or per field")]
    pub layout: Option<PlateLayoutArg>,
    #[command(flatten)]
    pub plate: PlateFilterArgs,
    #[arg(long, help = "Zero-based series index")]
    pub series: Option<usize>,
    #[arg(long, value_name = "XYZ", help = "Voxel spacing in um")]
    pub spacing: Option<String>,
    #[arg(long, help = "Output width; plate overviews fit the sheet")]
    pub width: Option<u32>,
    #[arg(long, help = "Output height; plate overviews fit the sheet")]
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
    #[arg(long, value_enum, help = "Anatomical display convention")]
    pub convention: Option<ConventionArg>,
    #[arg(long, help = "Toml file overriding render parameters")]
    pub params: Option<PathBuf>,
    #[arg(
        long = "write-params",
        help = "Write effective render parameters to a toml file"
    )]
    pub write_params: Option<PathBuf>,
    #[arg(
        long = "save-view",
        help = "Save the effective view in the project input"
    )]
    pub save_view: Option<String>,
    #[command(flatten)]
    pub resources: ResourceArgs,
    #[arg(
        long,
        help = "Resume a frame sequence or movie from verified frame checkpoints"
    )]
    pub resume: bool,
    #[command(flatten)]
    pub execution: ExecutionArgs,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[derive(Args)]
pub(crate) struct ProjectArgs {
    #[arg(help = "Dataset path or remote url")]
    pub input: String,
    #[arg(help = "Recipe script in toml")]
    pub script: PathBuf,
    #[arg(help = "Destination grana project file")]
    pub output: PathBuf,
    #[arg(long, help = "Zero-based series index")]
    pub series: Option<usize>,
    #[arg(long, value_name = "XYZ", help = "Voxel spacing in um")]
    pub spacing: Option<String>,
    #[arg(long, help = "Resume from the verified project step checkpoint")]
    pub resume: bool,
    #[command(flatten)]
    pub execution: ExecutionArgs,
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
    #[command(flatten)]
    pub jobs: JobArgs,
    #[command(flatten)]
    pub memory: MemoryArgs,
    #[arg(long, help = "Also write a grana project per dataset")]
    pub project: bool,
    #[arg(long, help = "Also export derived channels")]
    pub channels: bool,
    #[arg(long, value_name = "XYZ", help = "Voxel spacing in um")]
    pub spacing: Option<String>,
    #[arg(
        long,
        help = "Resume from verified protocol step and stage checkpoints"
    )]
    pub resume: bool,
    #[command(flatten)]
    pub execution: ExecutionArgs,
    #[arg(
        long,
        value_enum,
        help = "Plate report layout: page per well or per field"
    )]
    pub layout: Option<PlateLayoutArg>,
    #[command(flatten)]
    pub plate: PlateFilterArgs,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[derive(Args)]
pub(crate) struct EvaluateArgs {
    #[arg(help = "Predicted label masks or CTC result folder")]
    pub prediction: String,
    #[arg(help = "Ground-truth label masks or CTC truth folder")]
    pub truth: String,
    #[arg(
        long,
        help = "Label image name inside an OME-Zarr or SpatialData store"
    )]
    pub label: Option<String>,
    #[arg(
        long,
        default_value_t = 0.5,
        help = "IoU threshold for object matching"
    )]
    pub iou: f32,
    #[arg(long, help = "Write metrics to a csv file")]
    pub csv: Option<PathBuf>,
    #[arg(
        long = "no-penalize-extra",
        help = "Ignore extra detections in DET (CTC)"
    )]
    pub no_penalize_extra: bool,
}

#[derive(Args)]
pub(crate) struct FlowArgs {
    #[arg(help = "Time-lapse dataset path or remote url")]
    pub input: String,
    #[arg(help = "Output folder for velocity fields and kymograph")]
    pub output: PathBuf,
    #[arg(long, help = "Binary ROI mask marking the cell region")]
    pub roi: PathBuf,
    #[arg(
        long,
        value_name = "PX",
        default_value_t = 25,
        help = "Optical flow window in pixels"
    )]
    pub window: usize,
    #[arg(
        long,
        value_name = "UM",
        default_value_t = 15.0,
        help = "Spatial bin width from the wound edge in um"
    )]
    pub patch: f32,
    #[arg(
        long,
        value_name = "PX",
        default_value_t = 300,
        help = "Maximum distance from the edge in pixels"
    )]
    pub distance: usize,
    #[arg(
        long,
        value_name = "FRAMES",
        default_value_t = 1,
        help = "Temporal moving average width of the kymograph in frames (odd)"
    )]
    pub smooth: usize,
    #[arg(
        long,
        value_name = "PX",
        default_value_t = 16,
        help = "Background box radius subtracted before flow estimation; 0 disables"
    )]
    pub background: usize,
    #[arg(long, value_name = "XYZ", help = "Voxel spacing in um")]
    pub spacing: Option<String>,
    #[arg(long, value_name = "SECONDS", help = "Frame interval in seconds")]
    pub interval: Option<f32>,
    #[arg(long, help = "Channel the flow tracks")]
    pub channel: Option<String>,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[derive(Args)]
pub(crate) struct MorphArgs {
    #[arg(help = "SWC file or folder of SWC reconstructions", num_args = 1..)]
    pub input: Vec<PathBuf>,
    #[arg(long, help = "Write per-neuron rows to a csv file")]
    pub csv: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct ValidateArgs {
    #[arg(
        help = "Protocol, OME-Zarr or SpatialData store, project, raw microscopy file or manifest"
    )]
    pub target: PathBuf,
    #[arg(
        long = "headers-only",
        help = "Validate headers and structure only, skipping pixel decoding"
    )]
    pub headers_only: bool,
    #[arg(long, value_name = "XYZ", help = "Voxel spacing in um")]
    pub spacing: Option<String>,
}

#[derive(Subcommand)]
pub(crate) enum ProtocolCommand {
    #[command(
        about = "Write a starter protocol from a dataset and a preset",
        after_help = "Examples:\n  grana protocol init data.ome.zarr --preset spots --output protocol.toml\n  grana protocol init data.ome.zarr --preset colocalization --channel 0 --secondary 1"
    )]
    Init(ProtocolInitArgs),
    #[command(
        about = "Capture a protocol from a grana project",
        after_help = "Example:\n  grana protocol capture project.grana --output protocol.toml"
    )]
    Capture(ProtocolCaptureArgs),
    #[command(
        about = "Print the protocol json schema or one named definition",
        after_help = "Examples:\n  grana protocol schema\n  grana protocol schema --type Protocol --output protocol.schema.json"
    )]
    Schema(ProtocolSchemaArgs),
    #[command(
        about = "Show the differences between two protocols",
        after_help = "Example:\n  grana protocol diff old.toml new.toml"
    )]
    Diff(ProtocolDiffArgs),
    #[command(
        about = "Write protocol variants sweeping one parameter",
        after_help = "Example:\n  grana protocol sweep protocol.toml --step set:surfaces --parameter threshold --values 0.1,0.2 --output variants/"
    )]
    Sweep(ProtocolSweepArgs),
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum PresetArg {
    Spots,
    Surfaces,
    Histology,
    Cells,
    Filaments,
    Neurons,
    Tracking,
    CellTracking,
    CellTrackingModel,
    Colocalization,
    Localizations,
}

impl PresetArg {
    pub(crate) fn preset(self) -> grana_protocol::ProtocolPreset {
        match self {
            Self::Spots => grana_protocol::ProtocolPreset::Spots,
            Self::Surfaces => grana_protocol::ProtocolPreset::Surfaces,
            Self::Histology => grana_protocol::ProtocolPreset::Histology,
            Self::Cells => grana_protocol::ProtocolPreset::Cells,
            Self::Filaments => grana_protocol::ProtocolPreset::Filaments,
            Self::Neurons => grana_protocol::ProtocolPreset::Neurons,
            Self::Tracking => grana_protocol::ProtocolPreset::Tracking,
            Self::CellTracking => grana_protocol::ProtocolPreset::CellTracking,
            Self::CellTrackingModel => grana_protocol::ProtocolPreset::CellTrackingModel,
            Self::Colocalization => grana_protocol::ProtocolPreset::Colocalization,
            Self::Localizations => grana_protocol::ProtocolPreset::Localizations,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum ConventionArg {
    Neurological,
    Radiological,
}

impl ConventionArg {
    pub(crate) fn convention(self) -> grana_core::Convention {
        match self {
            Self::Neurological => grana_core::Convention::Neurological,
            Self::Radiological => grana_core::Convention::Radiological,
        }
    }
}

#[derive(Args)]
pub(crate) struct ProtocolInitArgs {
    #[arg(help = "Dataset path or remote url")]
    pub input: String,
    #[arg(long, help = "Zero-based series index")]
    pub series: Option<usize>,
    #[arg(
        long,
        value_enum,
        default_value_t = PresetArg::Spots,
        help = "Analysis preset; cells and cell-tracking-model use Cellpose-SAM"
    )]
    pub preset: PresetArg,
    #[arg(long, help = "Channel the preset detects on")]
    pub channel: Option<String>,
    #[arg(long, help = "Second channel of a colocalization pair")]
    pub secondary: Option<String>,
    #[arg(long, value_name = "XYZ", help = "Voxel spacing in um")]
    pub spacing: Option<String>,
    #[arg(
        long,
        help = "Model scale for cells presets; raise it for small objects"
    )]
    pub scale: Option<f32>,
    #[arg(long, help = "Destination protocol file; stdout when omitted")]
    pub output: Option<PathBuf>,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[derive(Args)]
pub(crate) struct ProtocolCaptureArgs {
    #[arg(help = "Grana project file or .granashare package")]
    pub input: String,
    #[arg(long, help = "Destination protocol file; stdout when omitted")]
    pub output: Option<PathBuf>,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[derive(Args)]
pub(crate) struct ProtocolSchemaArgs {
    #[arg(long = "type", help = "Named schema definition to print")]
    pub kind: Option<String>,
    #[arg(long, help = "Destination json file; stdout when omitted")]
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
    #[arg(long, help = "Workflow step id such as set:spots")]
    pub step: String,
    #[arg(long, help = "Workflow parameter name")]
    pub parameter: String,
    #[arg(
        long,
        value_delimiter = ',',
        help = "Comma separated finite numbers to sweep"
    )]
    pub values: Vec<f64>,
    #[arg(long, help = "Destination folder for variant protocols")]
    pub output: PathBuf,
}

#[derive(Args)]
pub(crate) struct StitchArgs {
    #[arg(help = "Folder or remote url holding the tile files")]
    pub folder: String,
    #[arg(help = "Destination ome-zarr folder or .ozx archive")]
    pub output: PathBuf,
    #[arg(help = "Grid size as rowsxcols, for example 2x3")]
    pub grid: String,
    #[arg(long, default_value_t = 0, help = "Channel index to stitch")]
    pub channel: usize,
    #[arg(long, default_value_t = 0, help = "Series index to stitch")]
    pub series: usize,
    #[arg(
        long,
        help = "Write an OME-Zarr 0.6 scene with each tile as a placed member"
    )]
    pub scene: bool,
    #[command(flatten)]
    pub memory: MemoryArgs,
    #[arg(long, help = "Resume from verified chunk checkpoints")]
    pub resume: bool,
    #[command(flatten)]
    pub execution: ExecutionArgs,
}

#[derive(Args)]
pub(crate) struct DeconvolveArgs {
    #[arg(help = "bdv xml dataset descriptor")]
    pub xml: PathBuf,
    #[arg(help = "Destination ome-zarr folder or .ozx archive")]
    pub output: PathBuf,
    #[arg(
        long,
        value_name = "FILE|CHANNEL=FILE",
        help = "PSF .toml or image; repeat as CHANNEL=FILE for channels"
    )]
    pub psf: Vec<String>,
    #[arg(
        long,
        value_name = "VALUE",
        help = "Numerical aperture; repeat or CHANNEL=VALUE per channel"
    )]
    pub na: Vec<String>,
    #[arg(
        long,
        value_name = "VALUE",
        help = "Emission wavelength in micrometres; repeat or CHANNEL=VALUE per channel"
    )]
    pub wavelength: Vec<String>,
    #[arg(long, default_value_t = 0, help = "Zero-based timepoint")]
    pub timepoint: usize,
    #[arg(
        long,
        value_delimiter = ',',
        default_value = "0",
        help = "BDV channel id, comma separated; use all for every channel"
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
    #[arg(
        long,
        value_name = "VALUE|CHANNEL=VALUE",
        help = "Immersion refractive index; repeat or CHANNEL=VALUE per channel (default 1.33)"
    )]
    pub immersion: Vec<String>,
    #[arg(
        long,
        value_name = "VALUE|CHANNEL=VALUE",
        help = "Sample refractive index; repeat or CHANNEL=VALUE per channel (default 1.33)"
    )]
    pub sample: Vec<String>,
    #[arg(
        long,
        value_name = "VALUE|CHANNEL=VALUE",
        help = "Imaging depth in micrometres; repeat or CHANNEL=VALUE per channel (default 0)"
    )]
    pub depth: Vec<String>,
    #[command(flatten)]
    pub resources: ResourceArgs,
    #[arg(
        long,
        help = "Write an OME-Zarr 0.6 scene with views and restored members"
    )]
    pub scene: bool,
    #[arg(long, help = "Resume from verified chunk and iteration checkpoints")]
    pub resume: bool,
    #[command(flatten)]
    pub execution: ExecutionArgs,
}

#[derive(Args)]
pub(crate) struct SynthesizeArgs {
    #[arg(help = "Synthesis spec in toml")]
    pub spec: PathBuf,
    #[arg(help = "Destination ome-zarr folder or .ozx archive")]
    pub output: PathBuf,
    #[arg(long, help = "Resume from verified chunk checkpoints")]
    pub resume: bool,
    #[command(flatten)]
    pub execution: ExecutionArgs,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum ProjectionArg {
    #[value(alias = "mip")]
    Maximum,
    Blend,
    Shading,
    Additive,
}

impl ProjectionArg {
    pub(crate) fn projection(self) -> grana_core::Projection {
        match self {
            Self::Maximum => grana_core::Projection::Maximum,
            Self::Blend => grana_core::Projection::Blend,
            Self::Shading => grana_core::Projection::Shading,
            Self::Additive => grana_core::Projection::Additive,
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum CacheCommand {
    #[command(
        about = "Delete derived pyramid and surface caches",
        after_help = "Example:\n  grana cache clear"
    )]
    Clear,
}

#[derive(Subcommand)]
pub(crate) enum ConfigCommand {
    #[command(
        about = "Show paths and remote storage configuration with secrets hidden",
        after_help = "Example:\n  grana config show"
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
        after_help = "Example:\n  grana config s3 set --endpoint https://s3.example.com --region us-east-1 --access-key KEY --secret-key SECRET"
    )]
    Set {
        #[arg(long, help = "S3 endpoint url")]
        endpoint: String,
        #[arg(long, help = "S3 region")]
        region: String,
        #[arg(long, help = "S3 access key; omit for anonymous public buckets")]
        access_key: Option<String>,
        #[arg(long, help = "S3 secret key; omit for anonymous public buckets")]
        secret_key: Option<String>,
        #[arg(long, help = "Optional S3 session token")]
        session_token: Option<String>,
    },
    #[command(
        about = "Remove stored s3 credentials",
        after_help = "Example:\n  grana config s3 clear"
    )]
    Clear,
}

#[derive(Subcommand)]
pub(crate) enum BenchCommand {
    #[command(
        about = "Benchmark a headless render and report decode, GPU and cache metrics",
        after_help = "Examples:\n  grana bench render data.ome.zarr --width 128 --height 128 --output render.toml\n  grana bench render data.ome.zarr --gpu-budget 512 --repeats 3 --output render.toml"
    )]
    Render(BenchRenderArgs),
    #[command(
        about = "Benchmark a batch analysis and report cold and resumed metrics",
        after_help = "Example:\n  grana bench analyze protocol.toml data.ome.zarr --repeats 2 --output analyze.toml"
    )]
    Analyze(BenchAnalyzeArgs),
    #[command(
        about = "Benchmark stitching a tile folder",
        after_help = "Example:\n  grana bench stitch tiles/ 2x3 --output stitch.toml"
    )]
    Stitch(BenchStitchArgs),
    #[command(
        about = "Benchmark shuffled brick reads across worker counts",
        after_help = "Example:\n  grana bench bricks data.ome.zarr --repeats 1 --output bricks.toml"
    )]
    Bricks(BenchBricksArgs),
    #[command(
        about = "Run a scenario suite manifest and optionally check thresholds",
        after_help = "Examples:\n  grana bench suite scenarios.toml --output suite.toml\n  grana bench suite scenarios.toml --output suite.toml --thresholds thresholds.toml"
    )]
    Suite(BenchSuiteArgs),
    #[command(
        about = "Compare a benchmark report against a baseline with a tolerance",
        after_help = "Examples:\n  grana bench compare render.toml --baseline baseline.toml\n  grana bench compare render.toml --tolerance 0.1\n  grana bench compare render.toml --update"
    )]
    Compare(BenchCompareArgs),
    #[command(
        about = "Check a benchmark report against threshold bounds",
        after_help = "Example:\n  grana bench check render.toml --thresholds thresholds.toml"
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
        after_help = "Example:\n  grana bench baseline save render.toml"
    )]
    Save {
        #[arg(help = "Benchmark report to archive")]
        report: PathBuf,
    },
    #[command(
        about = "List the baselines stored for this machine class",
        after_help = "Example:\n  grana bench baseline list"
    )]
    List,
}

#[derive(Args)]
pub(crate) struct BenchRenderArgs {
    #[arg(help = "Dataset, plate or project to render")]
    pub input: String,
    #[arg(long, value_enum, help = "Plate overview: per well or per field")]
    pub layout: Option<PlateLayoutArg>,
    #[command(flatten)]
    pub plate: PlateFilterArgs,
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
    #[arg(long, value_enum, help = "Anatomical display convention")]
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
        long = "gpu-budget",
        value_delimiter = ',',
        value_name = "MIB",
        help = "Graphics memory budget in MiB; repeat or comma separate to sweep budgets"
    )]
    pub gpu_budget: Vec<u64>,
    #[arg(long, help = "Destination report toml file; stdout when omitted")]
    pub output: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct BenchAnalyzeArgs {
    #[arg(help = "Protocol file in toml")]
    pub protocol: PathBuf,
    #[arg(help = "Folder of datasets or a single dataset")]
    pub datasets: PathBuf,
    #[command(flatten)]
    pub jobs: JobArgs,
    #[arg(
        long,
        default_value_t = 2,
        help = "Timed repetitions; later ones resume (at least 1)"
    )]
    pub repeats: usize,
    #[arg(long, help = "Destination report toml file; stdout when omitted")]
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
    #[arg(long, help = "Destination report toml file; stdout when omitted")]
    pub output: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct BenchBricksArgs {
    #[arg(help = "Dataset to benchmark")]
    pub input: String,
    #[arg(long, help = "Zero-based resolution level to read")]
    pub level: Option<usize>,
    #[arg(long, default_value_t = 256, help = "Number of bricks per burst")]
    pub bricks: usize,
    #[arg(
        long,
        default_value_t = 3,
        help = "Number of timed repetitions (at least 1)"
    )]
    pub repeats: usize,
    #[arg(
        long,
        value_delimiter = ',',
        default_values_t = [1usize, 2, 4, 8, 16],
        help = "Comma separated worker counts"
    )]
    pub read: Vec<usize>,
    #[arg(
        long,
        default_value = "0x9e3779b97f4a7c15",
        value_parser = parse_seed,
        help = "Seed for the shuffled brick order"
    )]
    pub seed: u64,
    #[arg(long, help = "Destination report toml file; stdout when omitted")]
    pub output: Option<PathBuf>,
}

fn parse_seed(text: &str) -> Result<u64, String> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => text.parse(),
    }
    .map_err(|_| "the seed is an unsigned 64 bit integer".to_string())
}

#[derive(Args)]
pub(crate) struct BenchSuiteArgs {
    #[arg(help = "Scenario suite manifest in toml")]
    pub manifest: PathBuf,
    #[arg(long, help = "Aggregated suite report toml; stdout when omitted")]
    pub output: Option<PathBuf>,
    #[arg(
        long,
        requires = "output",
        help = "Threshold file to check every scenario report against"
    )]
    pub thresholds: Option<PathBuf>,
    #[arg(
        long = "update-golden",
        help = "Write golden baselines and reference images from actual results"
    )]
    pub update_golden: bool,
}

#[derive(Args)]
pub(crate) struct BenchCompareArgs {
    #[arg(help = "Candidate benchmark report")]
    pub candidate: PathBuf,
    #[arg(
        long,
        help = "Baseline report; the stored machine baseline when omitted"
    )]
    pub baseline: Option<PathBuf>,
    #[arg(
        long,
        default_value_t = 0.1,
        help = "Allowed relative regression such as 0.1 for 10 percent"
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
        about = "List installed plugins",
        after_help = "Example:\n  grana plugin list"
    )]
    List,
    #[command(
        about = "Create a minimal plugin guest project",
        after_help = "Example:\n  grana plugin init my-plugin"
    )]
    Init(PluginInitArgs),
    #[command(
        about = "Print the plugin manifest json schema or one named definition",
        after_help = "Example:\n  grana plugin schema --type Manifest --output plugin.schema.json"
    )]
    Schema(PluginSchemaArgs),
    #[command(
        about = "Validate a plugin manifest and module without installing",
        after_help = "Example:\n  grana plugin validate ./my-plugin"
    )]
    Validate {
        #[arg(help = "Plugin manifest or folder")]
        source: PathBuf,
    },
    #[command(
        about = "Build a guest project, link a plugin or refresh linked plugins",
        after_help = "Example:\n  grana plugin dev ./my-plugin"
    )]
    Dev {
        #[arg(help = "Plugin manifest, folder or guest project; omit to refresh linked plugins")]
        source: Option<PathBuf>,
    },
    #[command(
        about = "Install or replace a plugin from a path, url, archive or git repository",
        after_help = "Examples:\n  grana plugin install ./my-plugin\n  grana plugin install https://example.com/my-plugin.tar.gz --channel stable"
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
        about = "Update installed plugins from their channel or an offline package",
        after_help = "Examples:\n  grana plugin update my-plugin --dry-run\n  grana plugin update --channel stable\n  grana plugin update my-plugin --archive my-plugin.tar.gz"
    )]
    Update {
        #[arg(help = "Plugin to update; omit to update every installed plugin")]
        name: Option<String>,
        #[arg(long, help = "Release channel to resolve")]
        channel: Option<String>,
        #[arg(long, help = "Exact version to install and lock")]
        version: Option<u32>,
        #[arg(long, help = "Plugin source overriding the configured channel source")]
        source: Option<String>,
        #[arg(
            long,
            conflicts_with = "source",
            help = "Offline plugin tar.gz package to refresh from"
        )]
        archive: Option<PathBuf>,
        #[arg(
            long = "dry-run",
            help = "Print planned version and digest changes without applying"
        )]
        dry_run: bool,
    },
    #[command(
        about = "Configure plugin update channel sources",
        after_help = "Examples:\n  grana plugin channel add stable https://example.com/stable\n  grana plugin channel list"
    )]
    Channel {
        #[command(subcommand)]
        command: PluginChannelCommand,
    },
    #[command(
        about = "List, add and remove plugin version locks",
        after_help = "Examples:\n  grana plugin lock list\n  grana plugin lock add my-plugin --version 2"
    )]
    Lock {
        #[command(subcommand)]
        command: PluginLockCommand,
    },
    #[command(
        about = "Roll back an installed plugin to an archived version",
        after_help = "Example:\n  grana plugin rollback my-plugin --version 1"
    )]
    Rollback {
        #[arg(help = "Plugin name")]
        name: String,
        #[arg(long, help = "Archived version to restore; previous when omitted")]
        version: Option<u32>,
    },
    #[command(
        about = "Remove an installed plugin",
        after_help = "Example:\n  grana plugin remove my-plugin"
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
        after_help = "Example:\n  grana plugin keygen signing-key.toml"
    )]
    Keygen {
        #[arg(help = "Destination key file; keep the private key secret")]
        output: PathBuf,
    },
    #[command(
        about = "Sign a plugin package with an ed25519 key",
        after_help = "Example:\n  grana plugin sign ./my-plugin --key signing-key.toml --channel stable"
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
        after_help = "Example:\n  grana plugin sign-index plugins.index.toml --key signing-key.toml --channel stable"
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
        after_help = "Example:\n  grana plugin export my-plugin my-plugin.tar.gz"
    )]
    Export {
        #[arg(help = "Installed plugin name")]
        name: String,
        #[arg(help = "Destination tar.gz package")]
        output: PathBuf,
    },
    #[command(
        about = "Import an offline plugin package after trust verification",
        after_help = "Example:\n  grana plugin import my-plugin.tar.gz"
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
        about = "Show recent plugin install, update, rollback and removal records",
        after_help = "Example:\n  grana plugin audit --limit 50"
    )]
    Audit {
        #[arg(long, default_value_t = 20, help = "Number of recent records to show")]
        limit: usize,
    },
}

#[derive(Subcommand)]
pub(crate) enum PluginChannelCommand {
    #[command(
        about = "Add or replace the source of a plugin update channel",
        after_help = "Example:\n  grana plugin channel add stable https://example.com/stable"
    )]
    Add {
        #[arg(help = "Release channel name such as stable or beta")]
        name: String,
        #[arg(help = "Plugin folder, manifest, archive, url or git+repository")]
        source: String,
    },
    #[command(
        about = "Remove a plugin update channel",
        after_help = "Example:\n  grana plugin channel remove beta"
    )]
    Remove {
        #[arg(help = "Release channel name")]
        name: String,
    },
    #[command(
        about = "List configured plugin update channels",
        after_help = "Example:\n  grana plugin channel list"
    )]
    List,
}

#[derive(Subcommand)]
pub(crate) enum PluginLockCommand {
    #[command(
        about = "List locked plugin versions",
        after_help = "Example:\n  grana plugin lock list"
    )]
    List,
    #[command(
        about = "Lock a plugin to a version",
        after_help = "Examples:\n  grana plugin lock add my-plugin\n  grana plugin lock add my-plugin --version 2"
    )]
    Add {
        #[arg(help = "Plugin name")]
        name: String,
        #[arg(long, help = "Version to lock; installed version when omitted")]
        version: Option<u32>,
    },
    #[command(
        about = "Remove a plugin version lock",
        after_help = "Example:\n  grana plugin lock remove my-plugin"
    )]
    Remove {
        #[arg(help = "Plugin name")]
        name: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum PluginTrustCommand {
    #[command(
        about = "Trust an ed25519 public key and its release channels",
        after_help = "Example:\n  grana plugin trust add alice <public-key> --channels stable,beta"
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
        after_help = "Example:\n  grana plugin trust remove alice"
    )]
    Remove {
        #[arg(help = "Trusted key name")]
        name: String,
    },
    #[command(
        about = "List trusted ed25519 public keys",
        after_help = "Example:\n  grana plugin trust list"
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
    #[arg(long, help = "Destination json file; stdout when omitted")]
    pub output: Option<PathBuf>,
}
