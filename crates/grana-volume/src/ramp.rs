#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ramp {
    Ascending,
    Descending,
}

impl Ramp {
    pub fn of(background: f32) -> Self {
        assert!(
            (0.0..=1.0).contains(&background),
            "a background position lies in the unit interval"
        );
        if background > 0.5 {
            Self::Descending
        } else {
            Self::Ascending
        }
    }
}
