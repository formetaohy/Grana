#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Algorithm {
    Detection,
    Tracing,
    Segmentation,
    Import,
    Interop,
    Attachment,
    Filter,
    Copy,
    Edit,
    Mask,
    Merge,
    Boolean,
    Tracking,
    Colocalization,
    Plugin,
}

const DETECTION: u32 = 1;
const TRACING: u32 = 1;
const SEGMENTATION: u32 = 1;
const IMPORT: u32 = 1;
const INTEROP: u32 = 1;
const ATTACHMENT: u32 = 1;
const FILTER: u32 = 1;
const COPY: u32 = 1;
const EDIT: u32 = 1;
const MASK: u32 = 1;
const MERGE: u32 = 1;
const BOOLEAN: u32 = 1;
const TRACKING: u32 = 1;
const COLOCALIZATION: u32 = 1;
const PLUGIN: u32 = 1;

impl Algorithm {
    pub const ALL: [Self; 15] = [
        Self::Detection,
        Self::Tracing,
        Self::Segmentation,
        Self::Import,
        Self::Interop,
        Self::Attachment,
        Self::Filter,
        Self::Copy,
        Self::Edit,
        Self::Mask,
        Self::Merge,
        Self::Boolean,
        Self::Tracking,
        Self::Colocalization,
        Self::Plugin,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Detection => "detection",
            Self::Tracing => "tracing",
            Self::Segmentation => "segmentation",
            Self::Import => "import",
            Self::Interop => "interop",
            Self::Attachment => "attachment",
            Self::Filter => "filter",
            Self::Copy => "copy",
            Self::Edit => "edit",
            Self::Mask => "mask",
            Self::Merge => "merge",
            Self::Boolean => "boolean",
            Self::Tracking => "tracking",
            Self::Colocalization => "colocalization",
            Self::Plugin => "plugin",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Detection => "Detection",
            Self::Tracing => "Label tracing",
            Self::Segmentation => "Segmentation",
            Self::Import => "Label import",
            Self::Interop => "Interop import",
            Self::Attachment => "Intensity attachment",
            Self::Filter => "Filter",
            Self::Copy => "Copy",
            Self::Edit => "Surface edit",
            Self::Mask => "Mask paint",
            Self::Merge => "Merge",
            Self::Boolean => "Boolean",
            Self::Tracking => "Tracking",
            Self::Colocalization => "Colocalization",
            Self::Plugin => "Plugin",
        }
    }

    pub fn version(self) -> u32 {
        match self {
            Self::Detection => DETECTION,
            Self::Tracing => TRACING,
            Self::Segmentation => SEGMENTATION,
            Self::Import => IMPORT,
            Self::Interop => INTEROP,
            Self::Attachment => ATTACHMENT,
            Self::Filter => FILTER,
            Self::Copy => COPY,
            Self::Edit => EDIT,
            Self::Mask => MASK,
            Self::Merge => MERGE,
            Self::Boolean => BOOLEAN,
            Self::Tracking => TRACKING,
            Self::Colocalization => COLOCALIZATION,
            Self::Plugin => PLUGIN,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}
