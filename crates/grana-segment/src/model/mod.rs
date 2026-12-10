mod checkpoint;
mod conv;
pub(crate) mod decoder;
mod encoder;

use std::path::Path;

use burn::prelude::*;

use crate::Result;
use crate::error::Error;

pub(crate) struct Model {
    encoder: encoder::Encoder,
    decoder: decoder::Decoder,
    device: Device,
    weights: u64,
}

impl Model {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let device = crate::device::open()?;
        let path = path.to_path_buf();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            device.memory_persistent_allocations(
                (path, device.clone()),
                |(path, device)| -> Result<_> {
                    let checkpoint = checkpoint::Checkpoint::open(&path)?;
                    let weights = checkpoint.bytes();
                    let encoder = encoder::Encoder::load(&checkpoint, &device)?;
                    let decoder = decoder::Decoder::load(&checkpoint, &device)?;
                    Ok((encoder, decoder, weights))
                },
            )
        }));
        let (encoder, decoder, weights) = match caught {
            Ok(loaded) => loaded?,
            Err(payload) => {
                if crate::device::dead(&device) {
                    return Err(Error::device_lost(format!(
                        "the segmentation device was lost: {}",
                        crate::device::describe(payload.as_ref())
                    )));
                }
                std::panic::resume_unwind(payload);
            }
        };
        if crate::device::dead(&device) {
            return Err(Error::device_lost(
                "the segmentation device was lost while the model was loading",
            ));
        }
        Ok(Self {
            encoder,
            decoder,
            device,
            weights,
        })
    }

    pub(crate) fn device(&self) -> &Device {
        &self.device
    }

    pub(crate) fn weights(&self) -> u64 {
        self.weights
    }

    pub(crate) fn encode(&self, input: Tensor<4>, queries: usize) -> Result<Tensor<4>> {
        self.encoder.forward(input, queries)
    }

    pub(crate) fn decode(
        &self,
        features: &dyn Fn(std::ops::Range<usize>) -> Result<Tensor<5>>,
        depth: usize,
        splits: usize,
        emit: &mut dyn FnMut(usize, Tensor<5>) -> Result<()>,
    ) -> Result<()> {
        self.decoder.decode(features, depth, splits, emit)
    }
}
