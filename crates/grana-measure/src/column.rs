use std::sync::Arc;

use grana_core::{Space, Stretch};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dimension {
    Count,
    Ratio,
    Length,
    Area,
    Volume,
    Speed,
    Acceleration,
    Diffusion,
    Density,
}

impl Dimension {
    pub fn migrate(self, stretch: Stretch) -> Option<f64> {
        let factor = f64::from(stretch.x());
        match self {
            Self::Count | Self::Ratio => Some(1.0),
            Self::Volume => Some(f64::from(stretch.volume())),
            Self::Length | Self::Speed | Self::Acceleration => {
                stretch.is_uniform().then_some(factor)
            }
            Self::Area | Self::Diffusion => stretch.is_uniform().then_some(factor * factor),
            Self::Density => stretch.is_uniform().then_some(1.0 / factor),
        }
    }

    pub fn suffix(self, space: Space) -> String {
        match self {
            Self::Count => String::new(),
            Self::Ratio => "×".to_string(),
            Self::Length => format!(" {}", Unit::length(space).suffix()),
            Self::Area => format!(" {}", Unit::area(space).suffix()),
            Self::Volume => format!(" {}", Unit::volume(space).suffix()),
            Self::Speed => format!(" {}", Unit::speed(space).suffix()),
            Self::Acceleration => format!(" {}", Unit::acceleration(space).suffix()),
            Self::Diffusion => format!(" {}", Unit::diffusion(space).suffix()),
            Self::Density => format!(" {}", Unit::density(space).suffix()),
        }
    }
}

pub const OBJECT_KEY: &str = "object";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Count,
    Percent,
    Second,
    Micrometer,
    SquareMicrometer,
    CubicMicrometer,
    MicrometerPerSecond,
    MicrometerPerSecondSquared,
    SquareMicrometerPerSecond,
    Voxel,
    SquareVoxel,
    CubicVoxel,
    VoxelPerSecond,
    VoxelPerSecondSquared,
    SquareVoxelPerSecond,
    MicrometerInverse,
    VoxelInverse,
}

impl Unit {
    pub fn length(space: Space) -> Self {
        Self::Micrometer.in_space(space)
    }

    pub fn area(space: Space) -> Self {
        Self::SquareMicrometer.in_space(space)
    }

    pub fn volume(space: Space) -> Self {
        Self::CubicMicrometer.in_space(space)
    }

    pub fn speed(space: Space) -> Self {
        Self::MicrometerPerSecond.in_space(space)
    }

    pub fn acceleration(space: Space) -> Self {
        Self::MicrometerPerSecondSquared.in_space(space)
    }

    pub fn diffusion(space: Space) -> Self {
        Self::SquareMicrometerPerSecond.in_space(space)
    }

    pub fn density(space: Space) -> Self {
        Self::MicrometerInverse.in_space(space)
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Micrometer => "um",
            Self::SquareMicrometer => "um2",
            Self::CubicMicrometer => "um3",
            Self::MicrometerPerSecond => "um_s",
            Self::MicrometerPerSecondSquared => "um_s2",
            Self::SquareMicrometerPerSecond => "um2_s",
            Self::Voxel => "vx",
            Self::SquareVoxel => "vx2",
            Self::CubicVoxel => "vx3",
            Self::VoxelPerSecond => "vx_s",
            Self::VoxelPerSecondSquared => "vx_s2",
            Self::SquareVoxelPerSecond => "vx2_s",
            Self::MicrometerInverse => "um_inv",
            Self::VoxelInverse => "vx_inv",
            Self::Count | Self::Percent | Self::Second => {
                panic!("only a spatial unit names a column key")
            }
        }
    }

    pub fn in_space(self, space: Space) -> Self {
        match (space, self) {
            (Space::Voxel, Self::Micrometer) => Self::Voxel,
            (Space::Voxel, Self::SquareMicrometer) => Self::SquareVoxel,
            (Space::Voxel, Self::CubicMicrometer) => Self::CubicVoxel,
            (Space::Voxel, Self::MicrometerPerSecond) => Self::VoxelPerSecond,
            (Space::Voxel, Self::MicrometerPerSecondSquared) => Self::VoxelPerSecondSquared,
            (Space::Voxel, Self::SquareMicrometerPerSecond) => Self::SquareVoxelPerSecond,
            (Space::Voxel, Self::MicrometerInverse) => Self::VoxelInverse,
            (Space::Physical | Space::Voxel, unit) => unit,
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Count => "",
            Self::Percent => "%",
            Self::Second => "s",
            Self::Micrometer => "µm",
            Self::SquareMicrometer => "µm²",
            Self::CubicMicrometer => "µm³",
            Self::MicrometerPerSecond => "µm/s",
            Self::MicrometerPerSecondSquared => "µm/s²",
            Self::SquareMicrometerPerSecond => "µm²/s",
            Self::Voxel => "vx",
            Self::SquareVoxel => "vx²",
            Self::CubicVoxel => "vx³",
            Self::VoxelPerSecond => "vx/s",
            Self::VoxelPerSecondSquared => "vx/s²",
            Self::SquareVoxelPerSecond => "vx²/s",
            Self::MicrometerInverse => "µm⁻¹",
            Self::VoxelInverse => "vx⁻¹",
        }
    }

    pub fn spatial(self) -> bool {
        matches!(
            self,
            Self::Micrometer
                | Self::SquareMicrometer
                | Self::CubicMicrometer
                | Self::MicrometerPerSecond
                | Self::MicrometerPerSecondSquared
                | Self::SquareMicrometerPerSecond
                | Self::Voxel
                | Self::SquareVoxel
                | Self::CubicVoxel
                | Self::VoxelPerSecond
                | Self::VoxelPerSecondSquared
                | Self::SquareVoxelPerSecond
                | Self::MicrometerInverse
                | Self::VoxelInverse
        )
    }

    pub fn dimension(self) -> Dimension {
        match self {
            Self::Count | Self::Second => Dimension::Count,
            Self::Percent => Dimension::Ratio,
            Self::Micrometer | Self::Voxel => Dimension::Length,
            Self::SquareMicrometer | Self::SquareVoxel => Dimension::Area,
            Self::CubicMicrometer | Self::CubicVoxel => Dimension::Volume,
            Self::MicrometerPerSecond | Self::VoxelPerSecond => Dimension::Speed,
            Self::MicrometerPerSecondSquared | Self::VoxelPerSecondSquared => {
                Dimension::Acceleration
            }
            Self::SquareMicrometerPerSecond | Self::SquareVoxelPerSecond => Dimension::Diffusion,
            Self::MicrometerInverse | Self::VoxelInverse => Dimension::Density,
        }
    }
}

pub fn length_key(name: &str) -> String {
    format!("{name}_um")
}

pub fn area_key(name: &str) -> String {
    format!("{name}_um2")
}

pub fn volume_key(name: &str) -> String {
    format!("{name}_um3")
}

pub fn speed_key(name: &str) -> String {
    format!("{name}_um_s")
}

pub fn acceleration_key(name: &str) -> String {
    format!("{name}_um_s2")
}

pub fn diffusion_key(name: &str) -> String {
    format!("{name}_um2_s")
}

pub fn dimension_of(key: &str) -> Dimension {
    if key.ends_with("_um3") || key.ends_with("_vx3") {
        Dimension::Volume
    } else if key.ends_with("_um2_s") || key.ends_with("_vx2_s") {
        Dimension::Diffusion
    } else if key.ends_with("_um_s2") || key.ends_with("_vx_s2") {
        Dimension::Acceleration
    } else if key.ends_with("_um_s") || key.ends_with("_vx_s") {
        Dimension::Speed
    } else if key.ends_with("_um_inv") || key.ends_with("_vx_inv") {
        Dimension::Density
    } else if key.ends_with("_um2") || key.ends_with("_vx2") {
        Dimension::Area
    } else if key.ends_with("_um") || key.ends_with("_vx") {
        Dimension::Length
    } else {
        Dimension::Count
    }
}

pub fn header_of(key: &str, unit: Unit) -> String {
    let physical = match unit {
        Unit::Voxel => "_um",
        Unit::SquareVoxel => "_um2",
        Unit::CubicVoxel => "_um3",
        Unit::VoxelPerSecond => "_um_s",
        Unit::VoxelPerSecondSquared => "_um_s2",
        Unit::SquareVoxelPerSecond => "_um2_s",
        Unit::VoxelInverse => "_um_inv",
        _ => return key.to_string(),
    };
    match key.strip_suffix(physical) {
        Some(base) => format!("{base}_{}", unit.key()),
        None => key.to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Completeness {
    Always,
    Possibly,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    label: String,
    key: String,
    unit: Unit,
    decimals: u8,
    completeness: Completeness,
    categories: Option<Arc<[String]>>,
    prominent: bool,
}

impl Column {
    pub fn new(label: impl Into<String>, key: impl Into<String>, unit: Unit, decimals: u8) -> Self {
        assert!(decimals <= 6, "a column keeps a bounded number of decimals");
        Self {
            label: label.into(),
            key: key.into(),
            unit,
            decimals,
            completeness: Completeness::Always,
            categories: None,
            prominent: false,
        }
    }

    pub fn prominent(mut self) -> Self {
        self.prominent = true;
        self
    }

    pub fn is_prominent(&self) -> bool {
        self.prominent
    }

    pub fn categorical(
        label: impl Into<String>,
        key: impl Into<String>,
        categories: Vec<String>,
    ) -> Self {
        assert!(
            !categories.is_empty(),
            "a categorical column names at least one category"
        );
        Self {
            label: label.into(),
            key: key.into(),
            unit: Unit::Count,
            decimals: 0,
            completeness: Completeness::Always,
            categories: Some(categories.into()),
            prominent: false,
        }
    }

    pub fn categories(&self) -> Option<&[String]> {
        self.categories.as_deref()
    }

    pub fn is_categorical(&self) -> bool {
        self.categories.is_some()
    }

    pub fn possibly_absent(mut self) -> Self {
        self.completeness = Completeness::Possibly;
        self
    }

    pub fn with_unit(mut self, space: Space) -> Self {
        self.unit = self.unit.in_space(space);
        self
    }

    pub fn complete(&self) -> bool {
        self.completeness == Completeness::Always
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn header(&self) -> String {
        header_of(&self.key, self.unit)
    }

    pub fn unit(&self) -> Unit {
        self.unit
    }

    pub fn decimals(&self) -> u8 {
        self.decimals
    }

    pub fn label_of(&self, value: f64) -> Option<&str> {
        let categories = self.categories.as_deref()?;
        let slot = value.round();
        if !value.is_finite() || (value - slot).abs() > 1.0e-6 || slot < 0.0 {
            return None;
        }
        let slot = usize::try_from(slot as u64).ok()?;
        categories.get(slot).map(String::as_str)
    }

    pub fn format(&self, value: f64) -> String {
        if let Some(label) = self.label_of(value) {
            return label.to_string();
        }
        format!("{:.*}", self.decimals as usize, value)
    }
}
