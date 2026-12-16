use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use grana_volume::Projection;

#[derive(Clone, Debug)]
pub struct Snapshot {
    path: PathBuf,
    samples: Option<NonZeroU32>,
    projection: Option<Projection>,
    gallery: bool,
}

impl Snapshot {
    pub fn new(path: PathBuf, samples: Option<NonZeroU32>, projection: Option<Projection>) -> Self {
        Self {
            path,
            samples,
            projection,
            gallery: false,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn samples(&self) -> Option<NonZeroU32> {
        self.samples
    }

    pub fn projection(&self) -> Option<Projection> {
        self.projection
    }

    pub fn gallery(&self) -> bool {
        self.gallery
    }

    pub fn with_gallery(mut self, gallery: bool) -> Self {
        self.gallery = gallery;
        self
    }
}
