mod check;
mod codec;
mod error;
mod image;
mod layout;
mod plane;
mod scene;
mod store;

use std::path::Path;

pub(crate) use check::check;
pub use error::Error;
pub use image::{Image, Scene, dataset_name, scene_count, scenes};

pub(crate) const FORMAT_ID: &str = "ims";
pub use scene::{
    Diagnostic as ImportedDiagnostic, Filament as ImportedFilament, Frame as ImportedFrame,
    Imported, Kind as ImportedKind, Object as ImportedObject, Sample as ImportedSample,
    Spot as ImportedSpot, Surface as ImportedSurface, imported,
};

pub(crate) const HDF5_SIGNATURE: [u8; 8] = [0x89, b'H', b'D', b'F', b'\r', b'\n', 0x1a, b'\n'];

pub fn is_ims(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ims"))
}
