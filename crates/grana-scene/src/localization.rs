use grana_object::{ClusterSpec, LocalizationSpec};

use grana_volume::Stretch;

use crate::alignment::LocalizationAlignment;

#[derive(Clone, Debug, PartialEq)]
pub struct LocalizationSource {
    pixel: f32,
    width: u32,
    height: u32,
    volume: bool,
    photons: bool,
    spec: LocalizationSpec,
    clusters: ClusterSpec,
    group_colored: bool,
    projected: bool,
    clustered: bool,
    applied: LocalizationAlignment,
}

impl LocalizationSource {
    pub fn new(
        pixel: f32,
        width: u32,
        height: u32,
        volume: bool,
        photons: bool,
        spec: LocalizationSpec,
        applied: LocalizationAlignment,
    ) -> Self {
        assert!(
            pixel.is_finite() && pixel > 0.0,
            "a localization table carries a positive camera pixel"
        );
        assert!(
            width > 0 && height > 0,
            "a localization table covers a positive camera field"
        );
        Self {
            pixel,
            width,
            height,
            volume,
            photons,
            spec,
            clusters: ClusterSpec::default(),
            group_colored: false,
            projected: false,
            clustered: false,
            applied,
        }
    }

    pub fn pixel(&self) -> f32 {
        self.pixel
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn volume(&self) -> bool {
        self.volume
    }

    pub fn photons(&self) -> bool {
        self.photons
    }

    pub fn spec(&self) -> LocalizationSpec {
        self.spec
    }

    pub fn clusters(&self) -> ClusterSpec {
        self.clusters
    }

    pub fn group_colored(&self) -> bool {
        self.group_colored
    }

    pub fn projected(&self) -> bool {
        self.projected
    }

    pub fn clustered(&self) -> bool {
        self.clustered
    }

    pub fn applied(&self) -> &LocalizationAlignment {
        &self.applied
    }

    pub fn projected_frames(&self, time: u32, frames: u32) -> [u32; 2] {
        if self.projected {
            self.spec.fitted(frames).frames()
        } else {
            [time, time]
        }
    }

    pub fn with_spec(&self, spec: LocalizationSpec) -> Self {
        Self {
            spec,
            ..self.clone()
        }
    }

    pub fn with_projected(&self, projected: bool) -> Self {
        Self {
            projected,
            ..self.clone()
        }
    }

    pub fn with_clusters(&self, clusters: ClusterSpec) -> Self {
        Self {
            clusters,
            ..self.clone()
        }
    }

    pub fn with_clustered(&self, clustered: bool) -> Self {
        Self {
            clustered,
            ..self.clone()
        }
    }

    pub fn with_group_colored(&self, group_colored: bool) -> Self {
        Self {
            group_colored,
            ..self.clone()
        }
    }

    pub(crate) fn set_applied(&mut self, applied: LocalizationAlignment) {
        self.applied = applied;
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        let length = stretch.scalar().expect(
            "a non-uniform voxel size cannot carry a localization precision or cluster radius",
        );
        let filter = self.spec.filter();
        let precision = if filter.precision() > 0.0 {
            (filter.precision() * length).min(grana_object::LocalizationFilter::PRECISION_MAXIMUM)
        } else {
            0.0
        };
        let radius = (self.clusters.radius() * length).clamp(
            grana_object::ClusterSpec::RADIUS_MINIMUM,
            grana_object::ClusterSpec::RADIUS_MAXIMUM,
        );
        Self {
            spec: self.spec.at_filter(grana_object::LocalizationFilter::new(
                filter.photons(),
                precision,
            )),
            clusters: self.clusters.at_radius(radius),
            applied: self.applied.scaled(stretch),
            ..self.clone()
        }
    }
}
