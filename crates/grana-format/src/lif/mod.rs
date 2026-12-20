mod check;
mod codec;
mod container;
mod error;
mod geometry;
mod image;
mod mosaic;
mod still;
mod store;
mod xml;

use std::path::Path;

pub(crate) use check::check;
pub use error::Error;
pub use image::{Image, Scene, dataset_name, scene_count, scenes};

pub(crate) const FORMAT_ID: &str = "lif";

pub fn is_lif(path: &Path) -> bool {
    container::looks_like(path)
}
