mod signal;
mod synthesize;

pub use signal::{Kind, Signal};
pub use synthesize::{Error, Spec, synthesize, synthesize_file};
