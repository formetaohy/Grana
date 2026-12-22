mod signal;
mod synthesize;

pub use signal::{Kind, Signal};
pub use synthesize::{
    Error, Spec, check_file, synthesize, synthesize_file, synthesize_file_resumable,
    synthesize_file_with, synthesize_with,
};
