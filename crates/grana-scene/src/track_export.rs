use crate::ObjectKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrackExport {
    Geff,
    TrackMate,
    Ctc,
}

impl TrackExport {
    pub const ALL: [Self; 3] = [Self::Geff, Self::TrackMate, Self::Ctc];

    pub fn supports(self, kind: ObjectKind) -> bool {
        match self {
            Self::Geff | Self::Ctc => true,
            Self::TrackMate => kind == ObjectKind::Spots,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Geff => "geff",
            Self::TrackMate => "trackmate",
            Self::Ctc => "ctc",
        }
    }

    pub fn index(self) -> u8 {
        match self {
            Self::Geff => 0,
            Self::TrackMate => 1,
            Self::Ctc => 2,
        }
    }

    pub fn from_index(index: u8) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }
}
