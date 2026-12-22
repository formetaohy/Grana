#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub enum Projection {
    #[default]
    Maximum,
    Blend,
    Shading,
}

impl Projection {
    pub const ALL: [Self; 3] = [Self::Maximum, Self::Blend, Self::Shading];

    pub fn index(self) -> usize {
        match self {
            Self::Maximum => 0,
            Self::Blend => 1,
            Self::Shading => 2,
        }
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub fn code(self) -> f32 {
        self.index() as f32
    }
}
