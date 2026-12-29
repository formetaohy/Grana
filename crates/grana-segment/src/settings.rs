use crate::Result;
use crate::error::Error;

const MINIMUM_VOLUME_LIMIT: f32 = 1_000.0;
const ROUNDING_TOLERANCE: f64 = 1.0e-6;
const MAXIMUM_CELLS: f64 = usize::MAX as f64;
const DENSITY_LIMIT: f32 = 10_000.0;
const FLOW_THRESHOLD_DEFAULT: f32 = 0.4;
const SCALE_MINIMUM: f32 = 0.25;
const SCALE_MAXIMUM: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    foreground_threshold: f32,
    density_threshold: f32,
    minimum_volume: f32,
    flow_threshold: f32,
    scale: f32,
}

impl Settings {
    pub fn new(
        foreground_threshold: f32,
        density_threshold: f32,
        minimum_volume: f32,
    ) -> Result<Self> {
        if !foreground_threshold.is_finite() || !(0.0..=1.0).contains(&foreground_threshold) {
            return Err(Error::input(
                "the foreground threshold must be a finite value in the range 0..=1",
            ));
        }
        if !density_threshold.is_finite() || !(0.0..=DENSITY_LIMIT).contains(&density_threshold) {
            return Err(Error::input(
                "the density threshold must be a finite non-negative value",
            ));
        }
        if !minimum_volume.is_finite() || !(0.0..=MINIMUM_VOLUME_LIMIT).contains(&minimum_volume) {
            return Err(Error::input(
                "the minimum volume must be a finite value inside the object scale",
            ));
        }
        Ok(Self {
            foreground_threshold,
            density_threshold,
            minimum_volume,
            flow_threshold: FLOW_THRESHOLD_DEFAULT,
            scale: 1.0,
        })
    }

    pub fn foreground_threshold(self) -> f32 {
        self.foreground_threshold
    }

    pub fn density_threshold(self) -> f32 {
        self.density_threshold
    }

    pub fn minimum_volume(self) -> f32 {
        self.minimum_volume
    }

    pub fn flow_threshold(self) -> f32 {
        self.flow_threshold
    }

    pub fn with_flow_threshold(mut self, threshold: f32) -> Self {
        assert!(
            threshold.is_finite() && threshold >= 0.0,
            "a flow threshold is a finite non-negative number"
        );
        self.flow_threshold = threshold;
        self
    }

    pub fn scale(self) -> f32 {
        self.scale
    }

    pub fn with_scale(mut self, scale: f32) -> Result<Self> {
        if !scale.is_finite() || !(SCALE_MINIMUM..=SCALE_MAXIMUM).contains(&scale) {
            return Err(Error::input(
                "the segmentation scale must be a finite value between 0.25 and 4",
            ));
        }
        self.scale = scale;
        Ok(self)
    }

    pub(crate) fn minimum_voxel_count(self, cell_measure: f64) -> usize {
        assert!(
            cell_measure.is_finite() && cell_measure > 0.0,
            "a segmented cell spans a positive physical volume"
        );
        let ratio = f64::from(self.minimum_volume) / cell_measure;
        let rounded = (ratio - ROUNDING_TOLERANCE * ratio.max(1.0)).ceil();
        if rounded >= MAXIMUM_CELLS {
            return usize::MAX;
        }
        rounded.max(0.0) as usize
    }
}
