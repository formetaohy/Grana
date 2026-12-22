use std::path::PathBuf;

use thiserror::Error;

#[derive(Clone, Debug, Error)]
pub enum Error {
    #[error("failed to create the spill file `{path}`: {detail}")]
    Create { path: PathBuf, detail: String },
    #[error("the spill file `{path}` cannot hold the data: {detail}")]
    Space { path: PathBuf, detail: String },
    #[error("failed to read or write the spill file `{path}`: {detail}")]
    Spill { path: PathBuf, detail: String },
    #[error("the spill file `{path}` does not hold the payload it claims")]
    Format { path: PathBuf },
    #[error("the payload bytes do not match the format they claim")]
    Corrupt,
    #[error("the page handle is unknown to the store that issued it")]
    Unknown,
    #[error("failed to write the cache file `{path}`: {detail}")]
    Cache { path: PathBuf, detail: String },
    #[error("the store lock was poisoned by a panicked holder")]
    Poisoned,
}

impl From<grana_base::sync::Poisoned> for Error {
    fn from(_: grana_base::sync::Poisoned) -> Self {
        Self::Poisoned
    }
}
