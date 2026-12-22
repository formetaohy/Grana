mod checkpoint;
pub(crate) mod encoder;
mod head;

use std::path::Path;
use std::time::Instant;

use burn::prelude::*;
use burn::tensor::DType;

use crate::Result;
use crate::error::Error;
use encoder::SIDE;

pub(crate) struct Model {
    encoder: encoder::Encoder,
    head: head::Head,
    device: Device,
    resident: u64,
    dtype: DType,
}

impl Model {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let device = crate::device::open()?;
        let dtype = if device.supports_dtype(DType::F16) {
            DType::F16
        } else {
            DType::F32
        };
        Self::open_with(path, dtype)
    }

    pub(crate) fn open_with(path: &Path, dtype: DType) -> Result<Self> {
        let device = crate::device::open()?;
        Self::load(path, dtype, device)
    }

    fn load(path: &Path, dtype: DType, device: Device) -> Result<Self> {
        let path = path.to_path_buf();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            device.memory_persistent_allocations(
                (path, device.clone(), dtype),
                |(path, device, dtype)| -> Result<_> {
                    let started = Instant::now();
                    let checkpoint = checkpoint::Checkpoint::open(&path, dtype)?;
                    let archive_ms = millis(started);
                    let started = Instant::now();
                    let encoder = encoder::Encoder::load(&checkpoint, &device)?;
                    let head = head::Head::load(&checkpoint, &device)?;
                    let resident = checkpoint.uploaded();
                    let load_ms = millis(started);
                    Ok((encoder, head, resident, archive_ms, load_ms))
                },
            )
        }));
        let (encoder, head, resident, archive_ms, load_ms) = match caught {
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
        grana_base::info!(
            target: "grana::segment",
            archive_ms,
            load_ms,
            resident,
            ?dtype,
            "the segmentation model loaded"
        );
        Ok(Self {
            encoder,
            head,
            device,
            resident,
            dtype,
        })
    }

    pub(crate) fn device(&self) -> &Device {
        &self.device
    }

    pub(crate) fn dtype(&self) -> DType {
        self.dtype
    }

    pub(crate) fn resident_bytes(&self) -> u64 {
        self.resident
    }

    pub(crate) fn forward(&self, input: Tensor<4>) -> Result<Tensor<4>> {
        let dims = input.dims();
        if dims[1] != 1 || dims[2] != SIDE || dims[3] != SIDE {
            return Err(Error::inference(format!(
                "the segmentation model reads one channel of {SIDE}x{SIDE} tiles, found {dims:?}"
            )));
        }
        Ok(self.head.forward(self.encoder.forward(input)))
    }
}

fn millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
