use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Snapshot {
    path: PathBuf,
    samples: Option<NonZeroU32>,
}

impl Snapshot {
    pub fn new(path: PathBuf, samples: Option<NonZeroU32>) -> Self {
        Self { path, samples }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn samples(&self) -> Option<NonZeroU32> {
        self.samples
    }
}
