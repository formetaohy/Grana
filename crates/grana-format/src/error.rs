use std::fmt::{Display, Formatter};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Bdv,
    Czi,
    Dicom,
    Ims,
    Lif,
    Mrc,
    Nd2,
    Readout,
    Tiff,
}

impl Format {
    fn image(self) -> &'static str {
        match self {
            Self::Bdv => "BDV dataset",
            Self::Czi => "CZI image",
            Self::Dicom => "DICOM image",
            Self::Ims => "IMS image",
            Self::Lif => "LIF image",
            Self::Mrc => "MRC image",
            Self::Nd2 => "ND2 image",
            Self::Readout => "microscope image",
            Self::Tiff => "OME-TIFF image",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Bdv => "BDV",
            Self::Czi => "CZI",
            Self::Dicom => "DICOM",
            Self::Ims => "IMS",
            Self::Lif => "LIF",
            Self::Mrc => "MRC",
            Self::Nd2 => "ND2",
            Self::Readout => "microscope image",
            Self::Tiff => "OME-TIFF",
        }
    }

    fn data(self) -> &'static str {
        match self {
            Self::Bdv => "BDV data",
            Self::Czi => "CZI data",
            Self::Dicom => "DICOM data",
            Self::Ims => "IMS data",
            Self::Lif => "LIF data",
            Self::Mrc => "MRC data",
            Self::Nd2 => "ND2 data",
            Self::Readout => "microscope image",
            Self::Tiff => "OME-TIFF data",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Error {
    Open {
        format: Format,
        path: PathBuf,
        detail: String,
    },
    Metadata {
        format: Format,
        path: PathBuf,
        detail: String,
    },
    Unsupported {
        format: Format,
        path: PathBuf,
        detail: String,
    },
    Region {
        format: Format,
        path: PathBuf,
        detail: String,
    },
    Read {
        format: Format,
        path: PathBuf,
        detail: String,
    },
    Table {
        format: Format,
        path: PathBuf,
        detail: String,
    },
    Write {
        format: Format,
        path: PathBuf,
        detail: String,
    },
    Poisoned {
        format: Format,
    },
}

impl Display for Error {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open {
                format,
                path,
                detail,
            } => write!(
                f,
                "failed to open the {} `{}`: {detail}",
                format.image(),
                path.display()
            ),
            Self::Metadata {
                format,
                path,
                detail,
            } => write!(
                f,
                "the {} metadata of `{}` is invalid: {detail}",
                format.name(),
                path.display()
            ),
            Self::Unsupported {
                format,
                path,
                detail,
            } => write!(
                f,
                "the {} `{}` is not supported: {detail}",
                format.image(),
                path.display()
            ),
            Self::Region {
                format,
                path,
                detail,
            } => match format {
                Format::Readout => {
                    write!(f, "the region of `{}` is invalid: {detail}", path.display())
                }
                _ => write!(
                    f,
                    "the {} region of `{}` is invalid: {detail}",
                    format.name(),
                    path.display()
                ),
            },
            Self::Read {
                format,
                path,
                detail,
            } => match format {
                Format::Readout => write!(
                    f,
                    "failed to read the microscope image `{}`: {detail}",
                    path.display()
                ),
                _ => write!(
                    f,
                    "failed to read the {} of `{}`: {detail}",
                    format.data(),
                    path.display()
                ),
            },
            Self::Table { path, detail, .. } => write!(
                f,
                "failed to read the localization table `{}`: {detail}",
                path.display()
            ),
            Self::Write {
                format,
                path,
                detail,
            } => match format {
                Format::Readout => write!(
                    f,
                    "failed to write the localization table `{}`: {detail}",
                    path.display()
                ),
                _ => write!(
                    f,
                    "failed to write the OME-TIFF image `{}`: {detail}",
                    path.display()
                ),
            },
            Self::Poisoned { format } => match format {
                Format::Readout => write!(f, "the reader budget lock was poisoned"),
                _ => write!(f, "the {format:?} lock was poisoned"),
            },
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    pub(crate) fn open(format: Format, path: &Path, detail: impl Into<String>) -> Self {
        Self::Open {
            format,
            path: path.to_path_buf(),
            detail: detail.into(),
        }
    }

    pub(crate) fn metadata(format: Format, path: &Path, detail: impl Into<String>) -> Self {
        Self::Metadata {
            format,
            path: path.to_path_buf(),
            detail: detail.into(),
        }
    }

    pub(crate) fn unsupported(format: Format, path: &Path, detail: impl Into<String>) -> Self {
        Self::Unsupported {
            format,
            path: path.to_path_buf(),
            detail: detail.into(),
        }
    }

    pub(crate) fn region(format: Format, path: &Path, detail: impl Into<String>) -> Self {
        Self::Region {
            format,
            path: path.to_path_buf(),
            detail: detail.into(),
        }
    }

    pub(crate) fn read(format: Format, path: &Path, detail: impl Into<String>) -> Self {
        Self::Read {
            format,
            path: path.to_path_buf(),
            detail: detail.into(),
        }
    }

    pub(crate) fn table(format: Format, path: &Path, detail: impl Into<String>) -> Self {
        Self::Table {
            format,
            path: path.to_path_buf(),
            detail: detail.into(),
        }
    }

    pub(crate) fn write(format: Format, path: &Path, detail: impl Into<String>) -> Self {
        Self::Write {
            format,
            path: path.to_path_buf(),
            detail: detail.into(),
        }
    }

    pub(crate) fn poisoned(format: Format) -> Self {
        Self::Poisoned { format }
    }
}
