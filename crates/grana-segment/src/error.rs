use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("the segmentation model cannot be read: {detail}")]
    Model { detail: String },
    #[error("the segmentation model cannot run: {detail}")]
    Inference { detail: String },
    #[error("the segmentation input is invalid: {detail}")]
    Input { detail: String },
    #[error("the segmentation device is unusable: {detail}")]
    Device { detail: String },
    #[error("the segmentation was cancelled")]
    Cancelled,
    #[error("the segmentation model cache lock was poisoned")]
    Poisoned,
}

impl Error {
    pub(crate) fn model(detail: impl Into<String>) -> Self {
        Self::Model {
            detail: detail.into(),
        }
    }

    pub(crate) fn inference(detail: impl Into<String>) -> Self {
        Self::Inference {
            detail: detail.into(),
        }
    }

    pub(crate) fn input(detail: impl Into<String>) -> Self {
        Self::Input {
            detail: detail.into(),
        }
    }

    pub(crate) fn device(detail: impl Into<String>) -> Self {
        Self::Device {
            detail: detail.into(),
        }
    }

    pub(crate) fn device_lost(detail: impl Into<String>) -> Self {
        Self::device(detail.into())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn losing_the_segmentation_device_is_not_a_shared_device_loss() {
        let error = super::Error::device_lost("the segmentation device was lost");
        assert!(
            error
                .to_string()
                .contains("segmentation device is unusable")
        );
        assert!(grana_gpu::health().is_none());
    }
}
