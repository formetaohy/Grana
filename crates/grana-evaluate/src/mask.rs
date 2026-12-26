use std::path::Path;

pub use grana_image::mask::{Mask, MaskSource};

pub fn open(path: &Path, label: Option<&str>) -> Result<Vec<Mask>, crate::Error> {
    Ok(grana_image::mask::open(path, label)?)
}

pub fn open_at(
    path: &Path,
    label: Option<&str>,
    extent: Option<[u32; 3]>,
) -> Result<Vec<Mask>, crate::Error> {
    Ok(grana_image::mask::open_at(path, label, extent)?)
}

pub(crate) fn open_single(path: &Path) -> Result<Mask, crate::Error> {
    Ok(grana_image::mask::open_single(path)?)
}
