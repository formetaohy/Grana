mod error;
mod family;
mod image;
pub mod localization;
mod number;
mod open;
mod plane;
mod probe;
mod reader;
mod scene;

pub(crate) fn registry() -> crate::core::Registry {
    open::registry()
}

pub use error::Error;
pub use family::Family;
pub use image::Image;
pub use scene::{
    Scene, dataset_name, extensions, has_extension, is_supported, scene_count, scenes,
};
