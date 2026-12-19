use std::path::Path;

use openreadout_core::FileInfo;
use openreadout_core::reader::{Dataset, Registry};

use crate::readout::error::Error;
use crate::readout::family::Family;

pub(crate) struct Document {
    pub(crate) family: Family,
    pub(crate) info: FileInfo,
    pub(crate) dataset: Box<dyn Dataset>,
}

pub(crate) fn registry() -> Registry {
    Registry::new()
        .with(Box::new(openreadout_oir::OirReader))
        .with(Box::new(openreadout_oif::OifReader))
        .with(Box::new(openreadout_oif::OibReader))
        .with(Box::new(openreadout_tiff::TiffReader))
        .with(Box::new(openreadout_vsi::VsiReader))
        .with(Box::new(openreadout_zvi::ZviReader))
        .with(Box::new(openreadout_em::DmReader))
        .with(Box::new(openreadout_em::EmdReader))
        .with(Box::new(openreadout_em::MrcReader))
        .with(Box::new(openreadout_em::SerReader))
        .with(Box::new(openreadout_wsi::MiraxReader))
        .with(Box::new(openreadout_wsi::IsyntaxReader))
        .with(Box::new(openreadout_wsi::VmsReader))
        .with(Box::new(openreadout_hcs::HarmonyReader))
        .with(Box::new(openreadout_hcs::ImageXpressReader))
        .with(Box::new(openreadout_hcs::CellVoyagerReader))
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
