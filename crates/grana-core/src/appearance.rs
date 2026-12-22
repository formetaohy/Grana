use crate::transfer::TransferFunction;

#[derive(Clone, Debug, PartialEq)]
pub struct Appearance {
    transfer: Option<TransferFunction>,
    opacity: f32,
    enabled: bool,
}

impl Appearance {
    pub fn new(transfer: Option<TransferFunction>, opacity: f32, enabled: bool) -> Self {
        assert!(
            (0.0..=1.0).contains(&opacity),
            "a channel opacity lies in the unit interval"
        );
        Self {
            transfer,
            opacity,
            enabled,
        }
    }

    pub fn transfer(&self) -> Option<&TransferFunction> {
        self.transfer.as_ref()
    }

    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }
}
