use grana_fault::Fault;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Render,
    Deconvolve,
    Stitch,
    Project,
    Analyze,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    InputMissing,
    InputUnreadable,
    Parameter,
    OutputFormat,
    OutputTarget,
    SizeLimit,
    Budget,
    Conflict,
    Plate,
}

fn hint(command: Command, category: Category) -> &'static str {
    match (command, category) {
        (Command::Render, Category::InputMissing) => {
            "check the input path; run grana inspect <input>"
        }
        (Command::Render, Category::InputUnreadable) => {
            "run grana inspect or grana validate on the input to locate the unreadable part"
        }
        (Command::Render, Category::Parameter) => {
            "pass arguments inside the listed ranges; grana render --help lists them"
        }
        (Command::Render, Category::OutputFormat) => {
            "choose .png, .tif, .svg, .pdf, .mp4 or .mov, or a folder for frames; plate overviews use .png, .svg or .pdf"
        }
        (Command::Render, Category::OutputTarget) => {
            "choose a writable output path; pass a file for stills or a new folder for frames"
        }
        (Command::Render, Category::SizeLimit) => {
            "keep --width and --height between 64 and 16384 pixels"
        }
        (Command::Render, Category::Budget) => {
            "lower --width/--height or --jobs, or raise --gpu-budget/--memory-budget"
        }
        (Command::Render, Category::Conflict) => {
            "choose a new output folder or rerun with --resume"
        }
        (Command::Render, Category::Plate) => {
            "pass an HCS measurement folder or an OME-Zarr plate root, or --series N to render one field"
        }
        (Command::Deconvolve, Category::InputMissing) => {
            "check the BDV xml path and the dataset files it references"
        }
        (Command::Deconvolve, Category::InputUnreadable) => {
            "check the BDV files, --timepoint, --channel and --psf"
        }
        (Command::Deconvolve, Category::Parameter) => {
            "pass --iterations 1..1000, finite non-negative --tikhonov and listed --channel/--psf values"
        }
        (Command::Deconvolve, Category::OutputFormat | Category::OutputTarget) => {
            "choose an output folder path ending in .zarr or an .ozx archive"
        }
        (Command::Deconvolve, Category::SizeLimit) => {
            "shrink the timepoint or lower the output extent"
        }
        (Command::Deconvolve, Category::Budget) => {
            "raise --gpu-budget/--memory-budget or lower --jobs, then rerun with --resume"
        }
        (Command::Deconvolve, Category::Conflict) => {
            "remove the conflicting output or choose another destination"
        }
        (Command::Deconvolve, Category::Plate) => {
            "pass a BDV xml dataset; plates are rendered with grana render"
        }
        (Command::Stitch, Category::InputMissing) => {
            "pass a folder of tile images or a reachable remote url"
        }
        (Command::Stitch, Category::InputUnreadable) => {
            "run grana inspect on one tile to check its readable series and channels"
        }
        (Command::Stitch, Category::Parameter) => {
            "pass --grid <rows>x<cols> matching the tile count and a listed --channel and --series"
        }
        (Command::Stitch, Category::OutputFormat | Category::OutputTarget) => {
            "choose a new output folder ending in .zarr or .ozx"
        }
        (Command::Stitch, Category::SizeLimit) => "reduce the grid extent or raise --memory-budget",
        (Command::Stitch, Category::Budget) => {
            "raise --memory-budget or shrink the extent, then rerun with --resume"
        }
        (Command::Stitch, Category::Conflict) => {
            "choose another output folder or rerun with --resume"
        }
        (Command::Stitch, Category::Plate) => "pass a folder of tile images, not a plate root",
        (Command::Project, Category::InputMissing) => {
            "pass an existing dataset path, recipe toml or reachable remote url"
        }
        (Command::Project, Category::InputUnreadable) => {
            "fix the recipe step named in the error and rerun with --resume"
        }
        (Command::Project, Category::Parameter) => {
            "fix the recipe toml steps and options named in the error"
        }
        (Command::Project, Category::OutputFormat | Category::OutputTarget) => {
            "choose an output path ending in .grana"
        }
        (Command::Project, Category::SizeLimit | Category::Budget) => {
            "reduce the recipe scope or raise the memory budget"
        }
        (Command::Project, Category::Conflict) => {
            "run grana project without --resume to start from step 1"
        }
        (Command::Project, Category::Plate) => "open a single dataset series to build a project",
        (Command::Analyze, Category::InputMissing) => {
            "check the protocol toml and dataset path; run grana inspect on the datasets"
        }
        (Command::Analyze, Category::InputUnreadable) => {
            "run grana validate or grana inspect on the failing input"
        }
        (Command::Analyze, Category::Parameter) => {
            "fix the protocol steps, --jobs, --memory-budget or --well/--field; run grana validate protocol.toml"
        }
        (Command::Analyze, Category::OutputFormat | Category::OutputTarget) => {
            "pass an output directory path that is absent or writable"
        }
        (Command::Analyze, Category::SizeLimit) => "lower --jobs or shrink the dataset selection",
        (Command::Analyze, Category::Budget) => {
            "raise --memory-budget or lower --jobs, then rerun with --resume"
        }
        (Command::Analyze, Category::Conflict) => {
            "rerun with --resume to continue from verified checkpoints"
        }
        (Command::Analyze, Category::Plate) => {
            "run grana inspect on the plate to list its wells, then filter with --well or --field"
        }
    }
}

fn category(fault: &Fault) -> Option<Category> {
    match fault {
        Fault::Cancelled => None,
        Fault::InputMissing { .. }
        | Fault::OpenTimeout { .. }
        | Fault::CouldNotOpen { .. }
        | Fault::NoViewNamed { .. }
        | Fault::NoObjectSetNamed { .. }
        | Fault::NoTrackedLineage { .. }
        | Fault::NoRunRecord { .. }
        | Fault::RunRecordDataset { .. } => Some(Category::InputMissing),
        Fault::Read { detail, .. } | Fault::Seek { detail, .. } => {
            let text = detail.to_ascii_lowercase();
            if text.contains("not found")
                || text.contains("no such file")
                || text.contains("does not exist")
                || text.contains("os error 2")
                || text.contains("os error 3")
            {
                Some(Category::InputMissing)
            } else {
                Some(Category::InputUnreadable)
            }
        }
        Fault::FrameOutside { .. }
        | Fault::ReferenceFrame { .. }
        | Fault::ReferenceChannel { .. }
        | Fault::ChannelRequested { .. }
        | Fault::ChannelMissing { .. }
        | Fault::LevelMissing { .. }
        | Fault::TileCount { .. }
        | Fault::TimeStillOnly
        | Fault::LineageNoCamera
        | Fault::LineageNoTransparency
        | Fault::LineageNoHeight
        | Fault::LineageSetMissing => Some(Category::Parameter),
        Fault::OutputSize { .. }
        | Fault::PixelLimit { .. }
        | Fault::ReadbackMemory { .. }
        | Fault::ExportResidency { .. } => Some(Category::SizeLimit),
        Fault::TextureMemory { .. }
        | Fault::TextureBudget { .. }
        | Fault::SegmentMemory { .. }
        | Fault::SurfaceMemory { .. }
        | Fault::SurfaceTileMemory { .. }
        | Fault::DistanceProfileMemory { .. } => Some(Category::Budget),
        Fault::RenderFormat { .. }
        | Fault::StillFormat { .. }
        | Fault::LineagePageFormat
        | Fault::VectorFormat { .. }
        | Fault::SvgPages { .. }
        | Fault::ArchiveExtension { .. }
        | Fault::SuperResolutionFormat { .. }
        | Fault::SuperResolutionExtension => Some(Category::OutputFormat),
        Fault::SequenceFolderExists { .. } => Some(Category::Conflict),
        Fault::Write { .. } | Fault::Create { .. } => Some(Category::OutputTarget),
        Fault::ProjectFormat { .. }
        | Fault::InvalidCorrection { .. }
        | Fault::InvalidRunRecord { .. }
        | Fault::RunRecordVersion { .. }
        | Fault::RunProtocolUnreadable { .. } => Some(Category::InputUnreadable),
        Fault::External { detail } => classify_text(detail),
        _ => None,
    }
}

fn classify_text(detail: &str) -> Option<Category> {
    let text = detail.to_ascii_lowercase();
    if text.contains("memory budget")
        || text.contains("gpu budget")
        || text.contains("graphics memory")
        || text.contains("exceeded budget")
    {
        return Some(Category::Budget);
    }
    if text.contains("not a plate") {
        return Some(Category::Plate);
    }
    if text.contains("is a file, but")
        || text.contains("is a directory, but")
        || text.contains("lies beneath the file")
        || text.contains("is read-only")
        || text.contains("writable output")
    {
        return Some(Category::OutputTarget);
    }
    if text.contains("must look like")
        || text.contains("out of range")
        || text.contains("must be positive")
        || text.contains("outside")
        || text.contains("requires --")
        || text.contains("cannot be combined")
        || text.contains("lies inside")
    {
        return Some(Category::Parameter);
    }
    if text.contains("does not exist")
        || text.contains("not found")
        || text.contains("no such file")
        || text.contains("failed to read ")
        || text.contains("no checkpoint")
    {
        return Some(Category::InputMissing);
    }
    if text.contains("ends in .grana")
        || text.contains("must be saved as")
        || text.contains("output ends in")
    {
        return Some(Category::OutputFormat);
    }
    if text.contains("unchanged") || text.contains("conflict") || text.contains("already exists") {
        return Some(Category::Conflict);
    }
    if text.contains("failed to parse")
        || text.contains("invalid recipe")
        || text.contains("invalid protocol")
    {
        return Some(Category::InputUnreadable);
    }
    None
}

pub(crate) fn fault_hint(command: Command, fault: &Fault) -> Option<&'static str> {
    let category = category(fault)?;
    Some(hint(command, category))
}

pub(crate) fn text_hint(command: Command, detail: &str) -> Option<&'static str> {
    let category = classify_text(detail)?;
    Some(hint(command, category))
}

fn code(category: Category) -> crate::Code {
    match category {
        Category::InputMissing | Category::InputUnreadable | Category::Plate => crate::Code::Input,
        Category::Parameter | Category::SizeLimit => crate::Code::Usage,
        Category::OutputFormat | Category::OutputTarget => crate::Code::Output,
        Category::Budget => crate::Code::Budget,
        Category::Conflict => crate::Code::Conflict,
    }
}

pub(crate) fn fault_code(fault: &Fault) -> crate::Code {
    match category(fault) {
        Some(category) => code(category),
        None => text_code(&fault.to_string()),
    }
}

pub(crate) fn text_code(detail: &str) -> crate::Code {
    if detail.contains("cancelled") || detail.contains("was cancelled") {
        return crate::Code::Cancelled;
    }
    match classify_text(detail) {
        Some(category) => code(category),
        None => crate::Code::Failed,
    }
}
