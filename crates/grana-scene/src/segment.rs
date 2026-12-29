use grana_core::Stretch;
use grana_measure::Dimension;

use crate::object::{ParamAxis, ParamField, ParamScale};

const FOREGROUND_MINIMUM: f32 = 0.0;
const FOREGROUND_MAXIMUM: f32 = 1.0;
const DENSITY_MINIMUM: f32 = 0.0;
const DENSITY_MAXIMUM: f32 = 10_000.0;
const VOLUME_MINIMUM: f32 = 1.0e-9;
const VOLUME_MAXIMUM: f32 = 1_000.0;
const SCALE_MINIMUM: f32 = 0.25;
const SCALE_MAXIMUM: f32 = 4.0;
const FOREGROUND_DEFAULT: f32 = 0.5;
const DENSITY_DEFAULT: f32 = 10.0;
const SCALE_DEFAULT: f32 = 1.0;
const VOLUME_2D_DEFAULT: f32 = 0.0011;
const VOLUME_3D_DEFAULT: f32 = 0.01;

pub const SEGMENT_FIELDS: [ParamField; 4] = [
    ParamField {
        label: "foreground",
        unit: Dimension::Count,
        minimum: ParamScale::Absolute(FOREGROUND_MINIMUM),
        maximum: ParamScale::Absolute(FOREGROUND_MAXIMUM),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
    ParamField {
        label: "density",
        unit: Dimension::Count,
        minimum: ParamScale::Absolute(DENSITY_MINIMUM),
        maximum: ParamScale::Absolute(DENSITY_MAXIMUM),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
    ParamField {
        label: "minimum volume",
        unit: Dimension::Volume,
        minimum: ParamScale::Absolute(VOLUME_MINIMUM),
        maximum: ParamScale::Absolute(VOLUME_MAXIMUM),
        axis: ParamAxis::Scalar,
        logarithmic: true,
    },
    ParamField {
        label: "scale",
        unit: Dimension::Count,
        minimum: ParamScale::Absolute(SCALE_MINIMUM),
        maximum: ParamScale::Absolute(SCALE_MAXIMUM),
        axis: ParamAxis::Scalar,
        logarithmic: true,
    },
];

#[derive(Clone, Debug, PartialEq)]
pub struct SegmentParams {
    foreground_threshold: f32,
    density_threshold: f32,
    minimum_volume: f32,
    scale: f32,
}

impl SegmentParams {
    pub const FIELD_COUNT: usize = SEGMENT_FIELDS.len();

    pub fn new(depth: u32) -> Self {
        Self {
            foreground_threshold: FOREGROUND_DEFAULT,
            density_threshold: DENSITY_DEFAULT,
            minimum_volume: if depth > 1 {
                VOLUME_3D_DEFAULT
            } else {
                VOLUME_2D_DEFAULT
            },
            scale: SCALE_DEFAULT,
        }
    }

    pub fn allows(field: usize, value: f32) -> bool {
        let Some(field) = SEGMENT_FIELDS.get(field) else {
            return false;
        };
        let (ParamScale::Absolute(minimum), ParamScale::Absolute(maximum)) =
            (field.minimum, field.maximum)
        else {
            return false;
        };
        value.is_finite() && (minimum..=maximum).contains(&value)
    }

    pub fn checked(foreground: f32, density: f32, minimum_volume: f32, scale: f32) -> Option<Self> {
        (Self::allows(0, foreground)
            && Self::allows(1, density)
            && Self::allows(2, minimum_volume)
            && Self::allows(3, scale))
        .then_some(Self {
            foreground_threshold: foreground,
            density_threshold: density,
            minimum_volume,
            scale,
        })
    }

    pub fn foreground_threshold(&self) -> f32 {
        self.foreground_threshold
    }

    pub fn density_threshold(&self) -> f32 {
        self.density_threshold
    }

    pub fn minimum_volume(&self) -> f32 {
        self.minimum_volume
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn field(&self, index: usize) -> Option<f32> {
        match index {
            0 => Some(self.foreground_threshold),
            1 => Some(self.density_threshold),
            2 => Some(self.minimum_volume),
            3 => Some(self.scale),
            _ => None,
        }
    }

    pub fn set_field(&mut self, index: usize, value: f32) -> bool {
        match index {
            0 => self.set_foreground_threshold(value),
            1 => self.set_density_threshold(value),
            2 => self.set_minimum_volume(value),
            3 => self.set_scale(value),
            _ => false,
        }
    }

    pub(crate) fn set_foreground_threshold(&mut self, threshold: f32) -> bool {
        if !Self::allows(0, threshold) {
            return false;
        }
        self.foreground_threshold = threshold;
        true
    }

    pub(crate) fn set_density_threshold(&mut self, threshold: f32) -> bool {
        if !Self::allows(1, threshold) {
            return false;
        }
        self.density_threshold = threshold;
        true
    }

    pub(crate) fn set_minimum_volume(&mut self, volume: f32) -> bool {
        if !Self::allows(2, volume) {
            return false;
        }
        self.minimum_volume = volume;
        true
    }

    pub(crate) fn set_scale(&mut self, scale: f32) -> bool {
        if !Self::allows(3, scale) {
            return false;
        }
        self.scale = scale;
        true
    }

    pub fn scaled(&self, stretch: Stretch) -> Result<Self, grana_base::fault::Fault> {
        let values = [
            self.foreground_threshold,
            self.density_threshold,
            self.minimum_volume,
            self.scale,
        ];
        let mut raw = [0.0; 4];
        for (index, (field, value)) in SEGMENT_FIELDS.iter().zip(values).enumerate() {
            let factor = field.unit.migrate(stretch).unwrap_or(1.0);
            raw[index] = value * factor as f32;
        }
        Self::checked(raw[0], raw[1], raw[2], raw[3]).ok_or_else(|| {
            grana_base::fault::Fault::InternalFault {
                subject: "segment parameters".to_string(),
                detail: "a rescaled segmentation keeps its parameters in range".to_string(),
            }
        })
    }
}
