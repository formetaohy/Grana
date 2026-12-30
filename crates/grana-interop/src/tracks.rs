use std::path::Path;

use crate::error::Error;
use crate::graph::{Kind, Objects};
use crate::lineage::Lineage;

pub use crate::geff::Axes;

pub fn kind(path: &Path) -> Result<Kind, Error> {
    if path.is_dir() {
        crate::geff::kind(path)
    } else {
        crate::trackmate::kind(path)
    }
}

pub fn related_paths(path: &Path) -> Result<Vec<String>, Error> {
    if path.is_dir() {
        crate::geff::related_paths(path)
    } else {
        crate::trackmate::related_paths(path)
    }
}

pub fn read_objects(
    path: &Path,
    fallback: [f32; 3],
    extent: Option<[u32; 3]>,
) -> Result<(Lineage, Objects), Error> {
    if path.is_dir() {
        crate::geff::read_objects(path, fallback)
    } else {
        crate::trackmate::read_objects(path, fallback, extent)
    }
}
