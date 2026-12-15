use burn::prelude::*;

use crate::Result;
use crate::error::Error;
use crate::model::checkpoint::{Checkpoint, Conv2d};
use crate::model::encoder::{SIDE, TOKENS};

const PATCH: usize = 8;
const READOUT: usize = 3 * PATCH * PATCH;

pub(crate) struct Head {
    readout: Conv2d,
}

impl Head {
    pub(crate) fn load(checkpoint: &Checkpoint, device: &Device) -> Result<Self> {
        checkpoint.expect("W2", &[READOUT, 3, PATCH, PATCH])?;
        let values = checkpoint.values("W2")?;
        for output in 0..READOUT {
            for input in 0..3 {
                for row in 0..PATCH {
                    for column in 0..PATCH {
                        let held = values[((output * 3 + input) * PATCH + row) * PATCH + column];
                        let expected = if output == input * PATCH * PATCH + row * PATCH + column {
                            1.0
                        } else {
                            0.0
                        };
                        if held != expected {
                            return Err(Error::model(
                                "the weights `W2` must reshuffle readout tokens into pixels unchanged",
                            ));
                        }
                    }
                }
            }
        }
        Ok(Self {
            readout: Conv2d::load(
                checkpoint,
                "out.weight",
                "out.bias",
                [READOUT, 256, 1, 1],
                device,
            )?,
        })
    }

    pub(crate) fn forward(&self, features: Tensor<4>) -> Tensor<4> {
        let [batch, _, _, _] = features.dims();
        let layout = self.readout.forward(features, [0, 0], [1, 1]);
        layout
            .reshape([batch, 3, PATCH, PATCH, TOKENS, TOKENS])
            .permute([0, 1, 4, 2, 5, 3])
            .reshape([batch, 3, SIDE, SIDE])
    }
}
