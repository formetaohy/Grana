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

use std::path::Path;

pub(crate) fn registry() -> crate::core::Registry {
    open::registry()
}

pub use error::Error;
pub use family::Family;
pub use image::Image;
pub use scene::{
    Scene, dataset_name, extensions, has_extension, is_supported, scene_count, scenes,
};

pub struct PlateDataset {
    format: String,
    summary: crate::core::plate::PlateSummary,
    info: crate::core::FileInfo,
    field_files: Vec<Vec<std::path::PathBuf>>,
}

impl PlateDataset {
    pub fn format(&self) -> &str {
        &self.format
    }

    pub fn summary(&self) -> &crate::core::plate::PlateSummary {
        &self.summary
    }

    pub fn info(&self) -> &crate::core::FileInfo {
        &self.info
    }

    pub fn field_files(&self, series: usize) -> &[std::path::PathBuf] {
        self.field_files.get(series).map_or(&[], Vec::as_slice)
    }
}

pub fn plate(path: &Path) -> Result<Option<PlateDataset>, Error> {
    let registry = registry();
    let (_, detection) = match registry.detect(path) {
        Ok(found) => found,
        Err(crate::core::Error::UnknownFormat { .. }) => return Ok(None),
        Err(error) => {
            return Err(crate::error::Error::open(
                crate::error::Format::Readout,
                path,
                error.to_string(),
            ));
        }
    };
    if Family::of(detection.format_id) != Some(Family::Plate) {
        return Ok(None);
    }
    let document = open::open(path)?;
    let summary = document.dataset.plate().ok_or_else(|| {
        crate::error::Error::open(
            crate::error::Format::Readout,
            path,
            "the plate reader reports no plate layout",
        )
    })?;
    let field_files = (0..document.info.images.len())
        .map(|index| {
            document
                .dataset
                .image_files(index as u32)
                .unwrap_or_default()
        })
        .collect();
    Ok(Some(PlateDataset {
        format: document.info.format.id.clone(),
        summary,
        info: document.info,
        field_files,
    }))
}
