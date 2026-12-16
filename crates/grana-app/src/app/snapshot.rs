use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use grana_volume::Projection;

#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    path: PathBuf,
    samples: Option<NonZeroU32>,
    projection: Option<Projection>,
    gallery: bool,
}

impl Snapshot {
    pub(crate) fn new(
        path: PathBuf,
        samples: Option<NonZeroU32>,
        projection: Option<Projection>,
    ) -> Self {
        Self {
            path,
            samples,
            projection,
            gallery: false,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn samples(&self) -> Option<NonZeroU32> {
        self.samples
    }

    pub(crate) fn projection(&self) -> Option<Projection> {
        self.projection
    }

    pub(crate) fn gallery(&self) -> bool {
        self.gallery
    }

    pub(crate) fn with_gallery(mut self, gallery: bool) -> Self {
        self.gallery = gallery;
        self
    }
}
