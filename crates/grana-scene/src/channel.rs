use grana_volume::{Appearance, Intensity, TransferFunction, VolumeStyle};

#[derive(Clone)]
pub struct Channel {
    pub enabled: bool,
    pub opacity: f32,
    pub window: Intensity,
    tint: [f32; 3],
    transfer: TransferFunction,
    volume: VolumeStyle,
}

impl Channel {
    pub fn new(window: Intensity, tint: [f32; 3], transfer: TransferFunction) -> Self {
        assert!(
            tint.iter().all(|component| (0.0..=1.0).contains(component)),
            "a channel tint is an srgb triple"
        );
        Self {
            enabled: true,
            opacity: 1.0,
            window,
            tint,
            transfer,
            volume: VolumeStyle::default(),
        }
    }

    pub fn tint(&self) -> [f32; 3] {
        self.tint
    }

    pub fn set_tint(&mut self, tint: [f32; 3]) {
        assert!(
            tint.iter().all(|component| (0.0..=1.0).contains(component)),
            "a channel tint is an srgb triple"
        );
        self.tint = tint;
    }

    pub fn retint(&mut self, tint: [f32; 3]) {
        let transfer = self.transfer.retinted(self.tint, tint);
        self.set_tint(tint);
        self.transfer = transfer;
    }

    pub fn transfer(&self) -> &TransferFunction {
        &self.transfer
    }

    pub fn transfer_mut(&mut self) -> &mut TransferFunction {
        &mut self.transfer
    }

    pub fn set_transfer(&mut self, transfer: TransferFunction) {
        self.transfer = transfer;
    }

    pub fn volume(&self) -> VolumeStyle {
        self.volume
    }

    pub fn appearance(&self) -> Appearance {
        Appearance::new(
            Some(self.transfer.clone()),
            self.opacity,
            self.enabled,
            self.volume,
        )
    }

    pub fn set_volume(&mut self, volume: VolumeStyle) {
        self.volume = volume;
    }
}
