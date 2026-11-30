#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Physical,
    Voxel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Calibration {
    Recorded,
    Inferred,
    Assumed,
    Declared,
    Uncalibrated,
}

impl Calibration {
    pub fn recorded(self) -> bool {
        self == Self::Recorded
    }

    pub fn measured(self) -> bool {
        matches!(
            self,
            Self::Recorded | Self::Inferred | Self::Assumed | Self::Declared
        )
    }

    pub fn asserted(self) -> bool {
        self == Self::Declared
    }

    pub fn space(self) -> Space {
        match self.measured() {
            true => Space::Physical,
            false => Space::Voxel,
        }
    }

    pub fn index(self) -> u8 {
        match self {
            Self::Recorded => 0,
            Self::Inferred => 1,
            Self::Assumed => 2,
            Self::Declared => 3,
            Self::Uncalibrated => 4,
        }
    }

    pub fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::Recorded),
            1 => Some(Self::Inferred),
            2 => Some(Self::Assumed),
            3 => Some(Self::Declared),
            4 => Some(Self::Uncalibrated),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CalibrationOrigin {
    #[default]
    Metadata,
    Project,
    User,
}

impl CalibrationOrigin {
    pub fn index(self) -> u8 {
        match self {
            Self::Metadata => 0,
            Self::Project => 1,
            Self::User => 2,
        }
    }

    pub fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::Metadata),
            1 => Some(Self::Project),
            2 => Some(Self::User),
            _ => None,
        }
    }
}
