use grana_volume::{Appearance, Intensity, Projection, TransferFunction};

#[derive(Clone)]
pub struct Channel {
    pub enabled: bool,
    pub opacity: f32,
    pub window: Intensity,
    pub projection: Projection,
    pub gamma: f32,
    pub equalized: bool,
    tint: [f32; 3],
    transfer: TransferFunction,
    transfer_digest: u64,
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
            projection: Projection::default(),
            gamma: 1.0,
            equalized: false,
            tint,
            transfer_digest: transfer.digest(),
            transfer,
        }
    }

    pub fn tint(&self) -> [f32; 3] {
        self.tint
    }

    pub(crate) fn set_tint(&mut self, tint: [f32; 3]) {
        assert!(
            tint.iter().all(|component| (0.0..=1.0).contains(component)),
            "a channel tint is an srgb triple"
        );
        self.tint = tint;
    }

    pub(crate) fn retint(&mut self, tint: [f32; 3]) {
        if let Some(transfer) = self.transfer.retinted(self.tint, tint) {
            self.set_tint(tint);
            self.set_transfer(transfer);
        }
    }

    pub fn transfer(&self) -> &TransferFunction {
        &self.transfer
    }

    pub fn transfer_digest(&self) -> u64 {
        self.transfer_digest
    }

    pub fn set_transfer(&mut self, transfer: TransferFunction) {
        self.transfer_digest = transfer.digest();
        self.transfer = transfer;
    }

    pub fn projection(&self) -> Projection {
        self.projection
    }

    pub fn set_projection(&mut self, projection: Projection) {
        self.projection = projection;
    }

    pub fn set_gamma(&mut self, gamma: f32) {
        assert!(
            gamma.is_finite() && gamma > 0.0,
            "a channel gamma is a positive finite value"
        );
        self.gamma = gamma;
    }

    pub fn appearance(&self) -> Appearance {
        Appearance::new(Some(self.transfer.clone()), self.opacity, self.enabled)
    }
}
