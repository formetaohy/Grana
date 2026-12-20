use std::path::Path;

use crate::core::FileInfo;
use crate::core::reader::{Dataset, Registry};

use crate::readout::error::Error;
use crate::readout::family::Family;

pub(crate) struct Document {
    pub(crate) family: Family,
    pub(crate) info: FileInfo,
    pub(crate) dataset: Box<dyn Dataset>,
}

pub(crate) fn registry() -> Registry {
    Registry::new()
        .with(Box::new(crate::oir::OirReader))
        .with(Box::new(crate::oif::OifReader))
        .with(Box::new(crate::oif::OibReader))
        .with(Box::new(crate::tiff::family::TiffReader))
        .with(Box::new(crate::vsi::VsiReader))
        .with(Box::new(crate::zvi::ZviReader))
        .with(Box::new(crate::em::DmReader))
        .with(Box::new(crate::em::EmdReader))
        .with(Box::new(crate::em::MrcReader))
        .with(Box::new(crate::em::SerReader))
        .with(Box::new(crate::wsi::MiraxReader))
        .with(Box::new(crate::wsi::IsyntaxReader))
        .with(Box::new(crate::wsi::VmsReader))
        .with(Box::new(crate::hcs::HarmonyReader))
        .with(Box::new(crate::hcs::ImageXpressReader))
        .with(Box::new(crate::hcs::CellVoyagerReader))
}

pub(crate) fn open(path: &Path) -> Result<Document, Error> {
    if path.is_dir() {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Readout,
            path,
            "the path is a directory and not a microscope file",
        ));
    }
    let (detection, dataset) = registry().open(path).map_err(|error| {
        crate::error::Error::open(crate::error::Format::Readout, path, error.to_string())
    })?;
    let family = Family::of(detection.format_id).ok_or_else(|| {
        crate::error::Error::unsupported(
            crate::error::Format::Readout,
            path,
            "the file holds no supported microscope format",
        )
    })?;
    let info = dataset.info().map_err(|error| {
        crate::error::Error::open(crate::error::Format::Readout, path, error.to_string())
    })?;
    Ok(Document {
        family,
        info,
        dataset,
    })
}
