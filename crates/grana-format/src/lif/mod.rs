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

pub use error::Error;
pub use image::{Image, Scene, dataset_name, scene_count, scenes};

pub fn is_lif(path: &Path) -> bool {
    container::looks_like(path)
}
