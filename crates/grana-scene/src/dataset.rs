use glam::Vec3;
use grana_volume::{Calibration, ChannelInfo, Extent, Pyramid, Space, Spacing, VoxelFormat};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Synthetic,
    Zarr,
    Tiff,
    Bdv,
    Czi,
    Dicom,
    Nd2,
    Lif,
    Mrc,
    Ims,
    Readout,
    Remote,
}

#[derive(Clone, Debug)]
pub struct Dataset {
    name: String,
    pyramid: Pyramid,
    origin: Origin,
}

impl Dataset {
    pub fn synthetic(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Synthetic,
        }
    }

    pub fn zarr(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Zarr,
        }
    }

    pub fn tiff(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Tiff,
        }
    }

    pub fn bdv(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Bdv,
        }
    }

    pub fn czi(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Czi,
        }
    }

    pub fn dicom(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Dicom,
        }
    }

    pub fn nd2(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Nd2,
        }
    }

    pub fn lif(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Lif,
        }
    }

    pub fn mrc(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Mrc,
        }
    }

    pub fn ims(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Ims,
        }
    }

    pub fn readout(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Readout,
        }
    }

    pub fn remote(name: impl Into<String>, pyramid: Pyramid) -> Self {
        Self {
            name: name.into(),
            pyramid,
            origin: Origin::Remote,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }

    pub fn extent(&self) -> Extent {
        self.pyramid.level(0).extent()
    }

    pub fn spacing(&self) -> Spacing {
        self.pyramid.level(0).spacing()
    }

    pub fn space(&self) -> Space {
        self.pyramid.calibration().space()
    }

    pub fn world_size(&self) -> Vec3 {
        Vec3::from(self.pyramid.level(0).world_extent())
    }

    pub fn voxel_size(&self) -> Vec3 {
        let spacing = self.spacing();
        Vec3::new(spacing.x(), spacing.y(), spacing.z())
    }

    pub fn level_count(&self) -> usize {
        self.pyramid.level_count()
    }

    pub fn stored_levels(&self) -> usize {
        self.pyramid.stored()
    }

    pub fn frame_count(&self) -> u32 {
        self.pyramid.frame_count()
    }

    pub fn frame_interval(&self) -> f32 {
        self.pyramid.frame_interval()
    }

    pub fn channels(&self) -> &[ChannelInfo] {
        self.pyramid.channels()
    }

    pub fn format(&self) -> Option<VoxelFormat> {
        let first = self.pyramid.channels().first()?.format();
        self.pyramid
            .channels()
            .iter()
            .all(|channel| channel.format() == first)
            .then_some(first)
    }

    pub fn with_channels(&self, channels: Vec<ChannelInfo>) -> Dataset {
        Dataset {
            name: self.name.clone(),
            pyramid: self.pyramid.with_channels(channels),
            origin: self.origin,
        }
    }

    pub fn with_calibration(&self, spacing: Spacing, calibration: Calibration) -> Dataset {
        Dataset {
            name: self.name.clone(),
            pyramid: self.pyramid.rescaled(spacing, calibration),
            origin: self.origin,
        }
    }

    pub fn with_frame_interval(&self, frame_interval: f32) -> Dataset {
        Dataset {
            name: self.name.clone(),
            pyramid: self.pyramid.clone().with_frame_interval(frame_interval),
            origin: self.origin,
        }
    }

    pub fn with_pyramid(&self, pyramid: Pyramid) -> Dataset {
        Dataset {
            name: self.name.clone(),
            pyramid,
            origin: self.origin,
        }
    }
}
