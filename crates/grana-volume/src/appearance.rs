use crate::style::VolumeStyle;
use crate::transfer::TransferFunction;

#[derive(Clone, Debug, PartialEq)]
pub struct Appearance {
    transfer: Option<TransferFunction>,
    opacity: f32,
    enabled: bool,
    volume: VolumeStyle,
}

impl Appearance {
    pub fn new(
        transfer: Option<TransferFunction>,
        opacity: f32,
        enabled: bool,
        volume: VolumeStyle,
    ) -> Self {
        assert!(
            (0.0..=1.0).contains(&opacity),
            "a channel opacity lies in the unit interval"
        );
        Self {
            transfer,
            opacity,
            enabled,
            volume,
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

    pub fn volume(&self) -> VolumeStyle {
        self.volume
    }
}
