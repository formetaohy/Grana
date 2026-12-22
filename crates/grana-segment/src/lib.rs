mod cache;
mod device;
mod error;
mod inference;
mod model;
mod normalize;
mod postprocess;
mod settings;
mod stitch;
mod volume;
pub mod weight;

pub use error::Error;
pub use inference::Segmenter;
pub use inference::VolumeInput;
pub use settings::Settings;
pub use volume::{Component, Volume};

pub type Result<T> = std::result::Result<T, Error>;
