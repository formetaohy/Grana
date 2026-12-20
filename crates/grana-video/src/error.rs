use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the movie needs an even frame size, not {size:?}")]
    Size { size: [u32; 2] },
    #[error("a movie is saved as `.mp4` or `.mov`, not `{name}`")]
    Extension { name: String },
    #[error("a transparent movie is saved as `.mov`, not `{name}`")]
    Transparent { name: String },
    #[error("a movie is saved as `.mp4`, not `{name}`")]
    Opaque { name: String },
    #[error("the movie encoder failed: {0}")]
    Encode(String),
    #[error("the movie decoder failed: {0}")]
    Decode(String),
    #[error("failed to write {}: {detail}", path.display())]
    Write { path: PathBuf, detail: String },
    #[error("the movie encoder stopped before the movie was complete")]
    Stopped,
    #[error("the frame sequence already exists at {}", path.display())]
    Exists { path: PathBuf },
    #[error("the frame sequence holds {index} of {frames} frames")]
    Incomplete { index: u32, frames: u32 },
    #[error("the frame sequence at {} cannot be resumed: {detail}", path.display())]
    Resume { path: PathBuf, detail: String },
    #[error("the movie checkpoint at {} cannot be resumed: {detail}", path.display())]
    Checkpoint { path: PathBuf, detail: String },
    #[error("the movie checkpoint at {} failed its integrity check: {detail}; rerun the render with --resume to rebuild damaged frames", path.display())]
    Integrity { path: PathBuf, detail: String },
}
