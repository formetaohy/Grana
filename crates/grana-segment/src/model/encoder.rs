use burn::prelude::*;
use burn::tensor::TensorData;
use burn::tensor::activation::{gelu, softmax};

use crate::Result;
use crate::error::Error;
use crate::model::checkpoint::{Checkpoint, Conv2d, Linear, Norm};

pub(crate) const SIDE: usize = 256;
pub(crate) const TOKENS: usize = 32;

const DIMENSION: usize = 1024;
const BLOCKS: usize = 24;
const HEADS: usize = 16;
const HEAD_DIM: usize = 64;
const MLP_DIM: usize = 4096;
const RELATIVE: usize = 2 * TOKENS - 1;
const EPSILON: f32 = 1.0e-6;

struct Attention {
    query_key_value: Linear,
    projection: Linear,
    relative_h: Tensor<3>,
    relative_w: Tensor<3>,
}

impl Attention {
    fn load(checkpoint: &Checkpoint, prefix: &str, device: &Device) -> Result<Self> {
        Ok(Self {
            query_key_value: Linear::load(
                checkpoint,
                &format!("{prefix}.qkv.weight"),
                &format!("{prefix}.qkv.bias"),
                device,
            )?,
            projection: Linear::load(
                checkpoint,
                &format!("{prefix}.proj.weight"),
                &format!("{prefix}.proj.bias"),
                device,
            )?,
            relative_h: relative(checkpoint, &format!("{prefix}.rel_pos_h"), device)?,
            relative_w: relative(checkpoint, &format!("{prefix}.rel_pos_w"), device)?,
        })
    }

    fn forward(&self, input: Tensor<4>) -> Tensor<4> {
        let [batch, height, width, _] = input.dims();
        let tokens = height * width;
        let folded = self
            .query_key_value
            .forward(input.reshape([batch, tokens, DIMENSION]))
            .reshape([batch, tokens, 3, HEADS, HEAD_DIM])
            .permute([2, 0, 3, 1, 4]);
        let part = |index: usize| {
            folded
                .clone()
                .narrow(0, index, 1)
                .reshape([batch * HEADS, tokens, HEAD_DIM])
        };
        let query = part(0);
        let key = part(1);
        let value = part(2);
        let scores = (query.clone() * (HEAD_DIM as f32).powf(-0.5)).matmul(key.permute([0, 2, 1]))
            + self.relative_height(&query, batch)
            + self.relative_width(&query, batch);
        let attended = softmax(scores, 2).matmul(value);
        let merged = attended
            .reshape([batch, HEADS, height, width, HEAD_DIM])
            .permute([0, 2, 3, 1, 4])
            .reshape([batch, tokens, DIMENSION]);
        self.projection
            .forward(merged)
            .reshape([batch, height, width, DIMENSION])
    }

    fn relative_height(&self, query: &Tensor<3>, batch: usize) -> Tensor<3> {
        let heads = batch * HEADS;
        let grid = query.clone().reshape([heads, TOKENS, TOKENS, HEAD_DIM]);
        let mut rows = Vec::with_capacity(TOKENS);
        for axis in 0..TOKENS {
            let plane = grid
                .clone()
                .narrow(1, axis, 1)
                .reshape([heads, TOKENS, HEAD_DIM]);
            let gathered = self
                .relative_h
                .clone()
                .narrow(0, axis, 1)
                .reshape([TOKENS, HEAD_DIM]);
            let product = plane.matmul(gathered.permute([1, 0]).expand([heads, HEAD_DIM, TOKENS]));
            rows.push(product.reshape([heads, 1, TOKENS, TOKENS]));
        }
        Tensor::cat(rows, 1)
            .reshape([heads, TOKENS, TOKENS, TOKENS, 1])
            .expand([heads, TOKENS, TOKENS, TOKENS, TOKENS])
            .reshape([heads, TOKENS * TOKENS, TOKENS * TOKENS])
    }

    fn relative_width(&self, query: &Tensor<3>, batch: usize) -> Tensor<3> {
        let heads = batch * HEADS;
        let grid = query
            .clone()
            .reshape([heads, TOKENS, TOKENS, HEAD_DIM])
            .permute([0, 2, 1, 3]);
        let mut rows = Vec::with_capacity(TOKENS);
        for axis in 0..TOKENS {
            let plane = grid
                .clone()
                .narrow(1, axis, 1)
                .reshape([heads, TOKENS, HEAD_DIM]);
            let gathered = self
                .relative_w
                .clone()
                .narrow(0, axis, 1)
                .reshape([TOKENS, HEAD_DIM]);
            let product = plane.matmul(gathered.permute([1, 0]).expand([heads, HEAD_DIM, TOKENS]));
            rows.push(product.reshape([heads, 1, TOKENS, TOKENS]));
        }
        Tensor::cat(rows, 1)
            .permute([0, 2, 1, 3])
            .reshape([heads, TOKENS, TOKENS, 1, TOKENS])
            .expand([heads, TOKENS, TOKENS, TOKENS, TOKENS])
            .reshape([heads, TOKENS * TOKENS, TOKENS * TOKENS])
    }
}

struct Block {
    norm_first: Norm,
    attention: Attention,
    norm_second: Norm,
    perceptron_first: Linear,
    perceptron_second: Linear,
}

impl Block {
    fn load(checkpoint: &Checkpoint, index: usize, device: &Device) -> Result<Self> {
        let prefix = format!("encoder.blocks.{index}");
        checkpoint.expect(&format!("{prefix}.mlp.lin1.weight"), &[MLP_DIM, DIMENSION])?;
        checkpoint.expect(&format!("{prefix}.mlp.lin2.weight"), &[DIMENSION, MLP_DIM])?;
        Ok(Self {
            norm_first: Norm::load(
                checkpoint,
                &format!("{prefix}.norm1.weight"),
                &format!("{prefix}.norm1.bias"),
                device,
                EPSILON,
            )?,
            attention: Attention::load(checkpoint, &format!("{prefix}.attn"), device)?,
            norm_second: Norm::load(
                checkpoint,
                &format!("{prefix}.norm2.weight"),
                &format!("{prefix}.norm2.bias"),
                device,
                EPSILON,
            )?,
            perceptron_first: Linear::load(
                checkpoint,
                &format!("{prefix}.mlp.lin1.weight"),
                &format!("{prefix}.mlp.lin1.bias"),
                device,
            )?,
            perceptron_second: Linear::load(
                checkpoint,
                &format!("{prefix}.mlp.lin2.weight"),
                &format!("{prefix}.mlp.lin2.bias"),
                device,
            )?,
        })
    }

    fn forward(&self, input: Tensor<4>) -> Tensor<4> {
        let [batch, height, width, _] = input.dims();
        let tokens = height * width;
        let attended = self
            .attention
            .forward(self.norm_first.forward(input.clone()));
        let united = input + attended;
        let normalised = self
            .norm_second
            .forward(united.clone())
            .reshape([batch, tokens, DIMENSION]);
        let hidden = gelu(self.perceptron_first.forward(normalised));
        let projected = self
            .perceptron_second
            .forward(hidden)
            .reshape([batch, height, width, DIMENSION]);
        united + projected
    }
}

struct Neck {
    first: Conv2d,
    norm_first: Norm,
    second: Conv2d,
    norm_second: Norm,
}

impl Neck {
    fn load(checkpoint: &Checkpoint, device: &Device) -> Result<Self> {
        Ok(Self {
            first: Conv2d::load_unbiased(
                checkpoint,
                "encoder.neck.0.weight",
                [256, DIMENSION, 1, 1],
                device,
            )?,
            norm_first: Norm::load(
                checkpoint,
                "encoder.neck.1.weight",
                "encoder.neck.1.bias",
                device,
                EPSILON,
            )?,
            second: Conv2d::load_unbiased(
                checkpoint,
                "encoder.neck.2.weight",
                [256, 256, 3, 3],
                device,
            )?,
            norm_second: Norm::load(
                checkpoint,
                "encoder.neck.3.weight",
                "encoder.neck.3.bias",
                device,
                EPSILON,
            )?,
        })
    }

    fn forward(&self, input: Tensor<4>) -> Tensor<4> {
        let convolved = self.first.forward(input, [0, 0], [1, 1]);
        let normalised = self.norm_first.forward(convolved.permute([0, 2, 3, 1]));
        let convolved = self
            .second
            .forward(normalised.permute([0, 3, 1, 2]), [1, 1], [1, 1]);
        self.norm_second
            .forward(convolved.permute([0, 2, 3, 1]))
            .permute([0, 3, 1, 2])
    }
}

pub(crate) struct Encoder {
    patch: Conv2d,
    positions: Tensor<4>,
    blocks: Vec<Block>,
    neck: Neck,
}

impl Encoder {
    pub(crate) fn load(checkpoint: &Checkpoint, device: &Device) -> Result<Self> {
        let patch_weight = checkpoint.tensor(
            "encoder.patch_embed.proj.weight",
            &[DIMENSION, 3, 8, 8],
            device,
        )?;
        let patch = Conv2d::loaded(
            patch_weight.narrow(1, 0, 1),
            Some(checkpoint.vector("encoder.patch_embed.proj.bias", DIMENSION, device)?),
        );
        let mut blocks = Vec::with_capacity(BLOCKS);
        for index in 0..BLOCKS {
            blocks.push(Block::load(checkpoint, index, device)?);
        }
        Ok(Self {
            patch,
            positions: checkpoint.tensor(
                "encoder.pos_embed",
                &[1, TOKENS, TOKENS, DIMENSION],
                device,
            )?,
            blocks,
            neck: Neck::load(checkpoint, device)?,
        })
    }

    pub(crate) fn forward(&self, input: Tensor<4>) -> Tensor<4> {
        let patched = self.patch.forward(input, [0, 0], [8, 8]);
        let mut tokens = patched.permute([0, 2, 3, 1]) + self.positions.clone();
        for block in &self.blocks {
            tokens = block.forward(tokens);
        }
        self.neck.forward(tokens.permute([0, 3, 1, 2]))
    }
}

fn relative(checkpoint: &Checkpoint, name: &str, device: &Device) -> Result<Tensor<3>> {
    let shape = checkpoint.shape(name)?;
    if shape.len() != 2 || shape[1] != HEAD_DIM {
        return Err(Error::model(format!(
            "the weights `{name}` must hold a relative position table, found {shape:?}"
        )));
    }
    let source = checkpoint.values(name)?;
    let length = shape[0];
    let stretched = stretch(&source, length);
    let mut gathered = vec![0f32; TOKENS * TOKENS * HEAD_DIM];
    for query in 0..TOKENS {
        for key in 0..TOKENS {
            let relative_index = (query as i64 - key as i64 + (TOKENS - 1) as i64) as usize;
            for component in 0..HEAD_DIM {
                gathered[(query * TOKENS + key) * HEAD_DIM + component] =
                    stretched[relative_index * HEAD_DIM + component];
            }
        }
    }
    let dtype = checkpoint.dtype();
    checkpoint.account((TOKENS * TOKENS * HEAD_DIM) as u64 * checkpoint.element_bytes());
    Ok(Tensor::<3>::from_data(
        TensorData::new(gathered, vec![TOKENS, TOKENS, HEAD_DIM]),
        (device, dtype),
    ))
}

fn stretch(values: &[f32], length: usize) -> Vec<f32> {
    if length == RELATIVE {
        return values.to_vec();
    }
    let scale = length as f32 / RELATIVE as f32;
    let mut stretched = vec![0f32; RELATIVE * HEAD_DIM];
    for index in 0..RELATIVE {
        let position = (scale * (index as f32 + 0.5) - 0.5).clamp(0.0, (length - 1) as f32);
        let lower = position.floor() as usize;
        let upper = (lower + 1).min(length - 1);
        let weight = position - lower as f32;
        for component in 0..HEAD_DIM {
            stretched[index * HEAD_DIM + component] = values[lower * HEAD_DIM + component]
                * (1.0 - weight)
                + values[upper * HEAD_DIM + component] * weight;
        }
    }
    stretched
}
