use std::path::PathBuf;

use thiserror::Error;

#[derive(Clone, Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Zarr(#[from] grana_format::zarr::Error),
    #[error(transparent)]
    Format(#[from] grana_format::Error),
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
            Self::Open { .. } | Self::Zarr(_) | Self::Format(_) | Self::Store(_) => true,
        }
    }
}
