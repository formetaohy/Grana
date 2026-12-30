#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Olympus,
    Vsi,
    Zeiss,
    Tiff,
    Electron,
    Slide,
    Plate,
    Sequence,
    Raster,
    Volume,
}

impl Family {
    pub(crate) fn regional(self) -> bool {
        matches!(self, Self::Vsi | Self::Slide | Self::Tiff | Self::Plate)
    }

    pub(crate) fn of(id: &str) -> Option<Self> {
        match id {
            crate::oir::FORMAT_ID | crate::oif::OIF_FORMAT_ID | crate::oif::OIB_FORMAT_ID => {
                Some(Self::Olympus)
            }
            crate::tiff::family::FORMAT_ID => Some(Self::Tiff),
            crate::vsi::FORMAT_ID => Some(Self::Vsi),
            crate::zvi::FORMAT_ID => Some(Self::Zeiss),
            crate::em::dm::FORMAT_ID
            | crate::em::emd::FORMAT_ID
            | crate::em::mrc::FORMAT_ID
            | crate::em::ser::FORMAT_ID => Some(Self::Electron),
            crate::wsi::mirax::FORMAT_ID
            | crate::wsi::isyntax::FORMAT_ID
            | crate::wsi::vms::FORMAT_ID => Some(Self::Slide),
            crate::hcs::HARMONY_FORMAT_ID
            | crate::hcs::IMAGEXPRESS_FORMAT_ID
            | crate::hcs::CELLVOYAGER_FORMAT_ID => Some(Self::Plate),
            crate::sequence::FORMAT_ID => Some(Self::Sequence),
            crate::raster::FORMAT_ID | crate::bmp::FORMAT_ID => Some(Self::Raster),
            crate::metaimage::FORMAT_ID | crate::nifti::FORMAT_ID => Some(Self::Volume),
            _ => None,
        }
    }
}
