mod bdv;
mod compute;
mod fusion;
mod manifest;
mod mosaic;
mod multiview;
mod run;
mod tile;

#[cfg(test)]
#[global_allocator]
static ALLOCATOR: grana_base::log::memory::Track = grana_base::log::memory::Track;

pub use bdv::{load, load_bdv};
pub use compute::{saved_iterations, saved_registration};
pub use manifest::{current, fingerprint};
pub use mosaic::{Offset, Overlap, Plane, Side, solve};
pub use multiview::{
    Channel, Dataset, DeconvolveRequest, DeconvolveUpdate, Reconstruction, Settings, View,
    deconvolve, deconvolve_to,
};
pub use run::{Request, Stage, Summary, stitch, stitch_resumable, stitch_resumable_budgeted};
pub use tile::{Folder, folder, folder_remote, folder_remote_series, folder_series};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub rows: usize,
    pub columns: usize,
    pub channel: usize,
    pub series: usize,
    pub scene: bool,
}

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
