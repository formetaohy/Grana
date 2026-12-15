use std::path::PathBuf;

use thiserror::Error;

#[derive(Clone, Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Zarr(#[from] grana_format::zarr::Error),
    #[error(transparent)]
    Tiff(#[from] grana_format::tiff::Error),
    #[error(transparent)]
    Bdv(#[from] grana_format::bdv::Error),
    #[error(transparent)]
    Czi(#[from] grana_format::czi::Error),
    #[error(transparent)]
    Nd2(#[from] grana_format::nd2::Error),
    #[error(transparent)]
    Lif(#[from] grana_format::lif::Error),
    #[error(transparent)]
    Mrc(#[from] grana_format::mrc::Error),
    #[error(transparent)]
    Ims(#[from] grana_format::ims::Error),
    #[error(transparent)]
    Readout(#[from] grana_format::readout::Error),
    #[error(transparent)]
    Store(#[from] grana_store::Error),
    #[error("failed to open the image `{path}`: {detail}")]
    Open { path: PathBuf, detail: String },
    #[error("the image `{path}` is not supported: {detail}")]
    Unsupported { path: PathBuf, detail: String },
    #[error("the image cannot resolve the request: {detail}")]
    Resolved { detail: String },
}

impl From<Error> for String {
    fn from(error: Error) -> Self {
        error.to_string()
    }
}

impl Error {
    pub fn retryable(&self) -> bool {
        match self {
            Self::Unsupported { .. } | Self::Resolved { .. } => false,
            Self::Open { .. }
            | Self::Zarr(_)
            | Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Readout(_)
            | Self::Store(_) => true,
        }
    }
}
