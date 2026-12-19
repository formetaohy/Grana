use super::depth::LocalizationDepth;
use super::preview::LocalizationPreview;
use super::report::{LocalizationGeometry, LocalizationImage};

#[derive(Clone, Debug, PartialEq)]
pub struct LocalizationStack {
    geometry: LocalizationGeometry,
    depth: LocalizationDepth,
    layers: Vec<LocalizationImage>,
}

impl LocalizationStack {
    pub const MAXIMUM_SIDE: u32 = 2048;
    pub const BYTE_LIMIT: u64 = 256 << 20;

    pub fn checked(
        geometry: LocalizationGeometry,
        depth: LocalizationDepth,
        layers: Vec<LocalizationImage>,
    ) -> Option<Self> {
        if layers.is_empty()
            || layers.len() != depth.layers() as usize
            || layers.iter().any(|layer| layer.size() != geometry.size())
            || geometry.size()[0] > Self::MAXIMUM_SIDE
            || geometry.size()[1] > Self::MAXIMUM_SIDE
        {
            return None;
        }
        let bytes = u64::from(geometry.size()[0])
            .checked_mul(u64::from(geometry.size()[1]))?
            .checked_mul(4)?
            .checked_mul(layers.len() as u64)?;
        if bytes > Self::BYTE_LIMIT {
            return None;
        }
        Some(Self {
            geometry,
            depth,
            layers,
        })
    }

    pub(super) fn new(
        geometry: LocalizationGeometry,
        depth: LocalizationDepth,
        layers: Vec<LocalizationImage>,
    ) -> Self {
        assert_eq!(
            layers.len(),
            depth.layers() as usize,
            "a localization stack paints every slice it names"
        );
        assert!(
            !layers.is_empty(),
            "a localization stack holds at least one slice"
        );
        assert!(
            layers.iter().all(|layer| layer.size() == geometry.size()),
            "every slice of a localization stack covers the raster it is placed on"
        );
        Self {
            geometry,
            depth,
            layers,
        }
    }

    pub fn geometry(&self) -> LocalizationGeometry {
        self.geometry
    }

    pub fn depth(&self) -> LocalizationDepth {
        self.depth
    }

    pub fn size(&self) -> [u32; 2] {
        self.geometry.size()
    }

    pub fn layers(&self) -> &[LocalizationImage] {
        &self.layers
    }

    pub fn layer(&self, index: usize) -> Option<&LocalizationImage> {
        self.layers.get(index)
    }

    pub fn count(&self) -> usize {
        self.layers.len()
    }

    pub fn preview(&self, layer: usize) -> Option<LocalizationPreview> {
        let image = self.layer(layer)?;
        let size = self.geometry.size();
        Some(LocalizationPreview::of_bitmap(
            self.geometry.origin(),
            [
                size[0] as f32 * self.geometry.pixel(),
                size[1] as f32 * self.geometry.pixel(),
            ],
            size,
            self.depth,
            u32::try_from(layer).expect("a localization stack holds fewer than 4G slices"),
            image.shared(),
        ))
    }
}
