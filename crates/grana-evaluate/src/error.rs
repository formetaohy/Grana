#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Mask(#[from] grana_image::mask::Error),
    #[error("failed to read {path}: {detail}")]
    Read { path: String, detail: String },
    #[error("failed to decode {path}: {detail}")]
    Decode { path: String, detail: String },
    #[error("unsupported {path}: {detail}")]
    Unsupported { path: String, detail: String },
    #[error("{detail}")]
    Invalid { detail: String },
}
