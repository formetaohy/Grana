mod bdv;
mod compute;
mod fusion;
mod manifest;
mod mosaic;
mod multiview;
mod run;
mod tile;

pub use bdv::{load, load_bdv};
pub use compute::{saved_iterations, saved_registration};
pub use manifest::{current, fingerprint};
pub use mosaic::{Edge, Offset, Plane, Side, estimate, solve};
pub use multiview::{
    Dataset, DeconvolveRequest, DeconvolveUpdate, Reconstruction, Settings, View, deconvolve,
    deconvolve_to,
};
pub use run::{Request, Stage, Summary, stitch, stitch_resumable};
pub use tile::{Folder, folder, folder_remote};

#[derive(Debug, thiserror::Error)]
#[error("{detail}")]
pub struct Error {
    detail: String,
}

impl Error {
    pub fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
        }
    }
}
