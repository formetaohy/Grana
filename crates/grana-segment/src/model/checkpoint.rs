use std::cell::Cell;
use std::path::Path;

use burn::prelude::*;
use burn::store::pytorch::PytorchReader;
use burn::store::pytorch_reader::DType;
use burn::tensor::TensorData;

use crate::Result;
use crate::error::Error;

pub(crate) struct Checkpoint {
    reader: PytorchReader,
    uploaded: Cell<u64>,
}

impl Checkpoint {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let reader = PytorchReader::new(path).map_err(|error| {
            Error::model(format!(
                "the weights `{}` cannot be read: {error}",
                path.display()
            ))
        })?;
        Ok(Self {
            reader,
            uploaded: Cell::new(0),
        })
    }

    pub(crate) fn uploaded(&self) -> u64 {
        self.uploaded.get()
    }

    pub(crate) fn account(&self, bytes: u64) {
        self.uploaded.set(self.uploaded.get() + bytes);
    }

    fn read(&self, name: &str) -> Result<(Vec<u8>, DType)> {
        let tensor = self.reader.get(name).ok_or_else(|| missing(name))?;
        let bytes = tensor.read().map_err(|error| {
            Error::model(format!("the weights `{name}` cannot be read: {error}"))
        })?;
        let count = tensor.num_elements();
        if bytes.len() != tensor.byte_len() {
            return Err(Error::model(format!(
                "the weights `{name}` hold {} bytes for {count} values",
                bytes.len()
            )));
        }
        Ok((bytes, tensor.dtype()))
    }

    fn data(&self, name: &str, shape: &[usize]) -> Result<TensorData> {
        self.expect(name, shape)?;
        let (bytes, dtype) = self.read(name)?;
        let data = match dtype {
            DType::F32 => {
                TensorData::from_bytes_vec(bytes, shape.to_vec(), burn::tensor::DType::F32)
            }
            DType::F16 | DType::BF16 => {
                TensorData::new(decode(&bytes, dtype, name)?, shape.to_vec())
            }
            dtype => {
                return Err(unsupported(name, dtype));
            }
        };
        self.account(shape.iter().product::<usize>() as u64 * 4);
        Ok(data)
    }

    pub(crate) fn shape(&self, name: &str) -> Result<Vec<usize>> {
        let tensor = self.reader.get(name).ok_or_else(|| missing(name))?;
        Ok(tensor.shape().to_vec())
    }

    pub(crate) fn values(&self, name: &str) -> Result<Vec<f32>> {
        let (bytes, dtype) = self.read(name)?;
        decode(&bytes, dtype, name)
    }

    pub(crate) fn expect(&self, name: &str, expected: &[usize]) -> Result<()> {
        let shape = self.shape(name)?;
        if shape != expected {
            return Err(Error::model(format!(
                "the weights `{name}` must have the shape {expected:?}, found {shape:?}"
            )));
        }
        Ok(())
    }

    pub(crate) fn tensor<const D: usize>(
        &self,
        name: &str,
        shape: &[usize; D],
        device: &Device,
    ) -> Result<Tensor<D>> {
        Ok(Tensor::<D>::from_data(self.data(name, shape)?, device))
    }

    pub(crate) fn vector(&self, name: &str, length: usize, device: &Device) -> Result<Tensor<1>> {
        self.tensor(name, &[length], device)
    }
}

pub(crate) struct Linear {
    weight: Tensor<2>,
    bias: Tensor<1>,
}

impl Linear {
    pub(crate) fn load(
        checkpoint: &Checkpoint,
        weight: &str,
        bias: &str,
        device: &Device,
    ) -> Result<Self> {
        let [rows, columns] = matrix_shape(checkpoint, weight)?;
        Ok(Self {
            weight: checkpoint
                .tensor(weight, &[rows, columns], device)?
                .permute([1, 0]),
            bias: checkpoint.vector(bias, rows, device)?,
        })
    }

    pub(crate) fn forward(&self, input: Tensor<3>) -> Tensor<3> {
        let [batch, tokens, dimension] = input.dims();
        let width = self.bias.dims()[0];
        (input
            .reshape([batch * tokens, dimension])
            .matmul(self.weight.clone())
            + self.bias.clone().reshape([1, width]))
        .reshape([batch, tokens, width])
    }
}

pub(crate) struct Norm {
    weight: Tensor<1>,
    bias: Tensor<1>,
    epsilon: f32,
}

impl Norm {
    pub(crate) fn load(
        checkpoint: &Checkpoint,
        weight: &str,
        bias: &str,
        device: &Device,
        epsilon: f32,
    ) -> Result<Self> {
        let length = checkpoint.shape(weight)?[0];
        Ok(Self {
            weight: checkpoint.vector(weight, length, device)?,
            bias: checkpoint.vector(bias, length, device)?,
            epsilon,
        })
    }

    pub(crate) fn forward<const D: usize>(&self, input: Tensor<D>) -> Tensor<D> {
        burn::tensor::module::layer_norm(
            input,
            self.weight.clone(),
            Some(self.bias.clone()),
            f64::from(self.epsilon),
        )
    }
}

pub(crate) struct Conv2d {
    weight: Tensor<4>,
    bias: Option<Tensor<1>>,
}

impl Conv2d {
    pub(crate) fn load(
        checkpoint: &Checkpoint,
        weight: &str,
        bias: &str,
        shape: [usize; 4],
        device: &Device,
    ) -> Result<Self> {
        Ok(Self {
            weight: checkpoint.tensor(weight, &shape, device)?,
            bias: Some(checkpoint.vector(bias, shape[0], device)?),
        })
    }

    pub(crate) fn load_unbiased(
        checkpoint: &Checkpoint,
        weight: &str,
        shape: [usize; 4],
        device: &Device,
    ) -> Result<Self> {
        Ok(Self {
            weight: checkpoint.tensor(weight, &shape, device)?,
            bias: None,
        })
    }

    pub(crate) fn loaded(weight: Tensor<4>, bias: Option<Tensor<1>>) -> Self {
        Self { weight, bias }
    }

    pub(crate) fn forward(
        &self,
        input: Tensor<4>,
        padding: [usize; 2],
        stride: [usize; 2],
    ) -> Tensor<4> {
        burn::tensor::module::conv2d(
            input,
            self.weight.clone(),
            self.bias.clone(),
            burn::tensor::ops::ConvOptions::new(stride, padding, [1, 1], 1),
        )
    }
}

fn matrix_shape(checkpoint: &Checkpoint, name: &str) -> Result<[usize; 2]> {
    let shape = checkpoint.shape(name)?;
    match shape.as_slice() {
        [rows, columns] => Ok([*rows, *columns]),
        _ => Err(Error::model(format!(
            "the weights `{name}` must hold a matrix, found {shape:?}"
        ))),
    }
}

fn decode(bytes: &[u8], dtype: DType, name: &str) -> Result<Vec<f32>> {
    match dtype {
        DType::F32 => Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| f32::from_le_bytes(*word))
            .collect()),
        DType::F16 => Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|word| half::f16::from_bits(u16::from_le_bytes(*word)).to_f32())
            .collect()),
        DType::BF16 => Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|word| half::bf16::from_bits(u16::from_le_bytes(*word)).to_f32())
            .collect()),
        dtype => Err(unsupported(name, dtype)),
    }
}

fn unsupported(name: &str, dtype: DType) -> Error {
    Error::model(format!(
        "the weights `{name}` hold {dtype:?} values, but a model reads float32, float16 or bfloat16 weights"
    ))
}

fn missing(name: &str) -> Error {
    Error::model(format!("the weights hold no tensor named `{name}`"))
}
