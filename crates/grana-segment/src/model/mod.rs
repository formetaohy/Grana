mod checkpoint;
pub(crate) mod encoder;
mod head;

use std::path::Path;
use std::time::Instant;

use burn::prelude::*;

use crate::Result;
use crate::error::Error;
use encoder::SIDE;

pub(crate) struct Model {
    encoder: encoder::Encoder,
    head: head::Head,
    device: Device,
    resident: u64,
}

impl Model {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let device = crate::device::open()?;
        let path = path.to_path_buf();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            device.memory_persistent_allocations(
                (path, device.clone()),
                |(path, device)| -> Result<_> {
                    let started = Instant::now();
                    let checkpoint = checkpoint::Checkpoint::open(&path)?;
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
        grana_log::info!(target: "grana::segment", archive_ms, load_ms, resident, "the segmentation model loaded");
        Ok(Self {
            encoder,
            head,
            device,
            resident,
        })
    }

    pub(crate) fn device(&self) -> &Device {
        &self.device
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

#[cfg(test)]
mod tests {
    use super::*;

    fn read_f32(path: &str) -> Vec<f32> {
        let bytes = std::fs::read(path).expect("the reference input reads");
        assert_eq!(&bytes[0..6], b"\x93NUMPY");
        let (header, offset) = if bytes[6] >= 2 {
            let length = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
            (
                String::from_utf8_lossy(&bytes[12..12 + length]).into_owned(),
                12 + length,
            )
        } else {
            let length = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
            (
                String::from_utf8_lossy(&bytes[10..10 + length]).into_owned(),
                10 + length,
            )
        };
        assert!(
            header.contains("'<f4'") || header.contains("\"<f4\""),
            "{header}"
        );
        assert!(!header.contains("True"), "{header}");
        bytes[offset..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| f32::from_le_bytes(*word))
            .collect()
    }

    #[test]
    fn cpsam_forward_matches_the_upstream_output() {
        let (Some(weights), Some(input), Some(reference)) = (
            std::env::var_os("GRANA_CPSAM_WEIGHTS"),
            std::env::var_os("GRANA_CPSAM_INPUT"),
            std::env::var_os("GRANA_CPSAM_REFERENCE"),
        ) else {
            return;
        };
        let weights = Path::new(&weights);
        let values = read_f32(input.to_str().expect("a utf8 path"));
        assert_eq!(values.len(), SIDE * SIDE);
        let expected = read_f32(reference.to_str().expect("a utf8 path"));
        assert_eq!(expected.len(), 3 * SIDE * SIDE);
        let model = Model::open(weights).expect("the pinned weights open");
        let device = model.device().clone();
        let tensor = Tensor::<4>::from_data(
            burn::tensor::TensorData::new(values, vec![1, 1, SIDE, SIDE]),
            &device,
        );
        let output = model.forward(tensor).expect("the model runs");
        let produced = output
            .try_into_vec_as::<f32>()
            .expect("the model output reads back");
        assert_eq!(produced.len(), expected.len());
        let mut worst = 0f32;
        let (mut dot, mut left, mut right) = (0f64, 0f64, 0f64);
        for (held, want) in produced.iter().zip(&expected) {
            worst = worst.max((held - want).abs());
            dot += f64::from(*held) * f64::from(*want);
            left += f64::from(*held).powi(2);
            right += f64::from(*want).powi(2);
        }
        let cosine = dot / (left.sqrt() * right.sqrt());
        assert!(
            cosine > 0.9995,
            "the Burn forward tracks the upstream output: cosine {cosine}, worst {worst}"
        );
        assert!(
            worst < 0.1,
            "the Burn forward tracks the upstream output per value: cosine {cosine}, worst {worst}"
        );
    }
}
