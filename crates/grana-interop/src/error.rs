#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the track file cannot be read: {detail}")]
    Read { detail: String },
    #[error("the track file cannot be written: {detail}")]
    Write { detail: String },
    #[error("the track file does not describe a lineage: {detail}")]
    Format { detail: String },
    #[error("the lineage graph cannot be stored: {detail}")]
    Graph { detail: String },
    #[error("the track set cannot enter the Cell Tracking Challenge format: {detail}")]
    Unsupported { detail: String },
    #[error("the reconstruction cannot be read: {detail}")]
    ReconstructionRead { detail: String },
    #[error("the reconstruction is invalid: {detail}")]
    Reconstruction { detail: String },
}
