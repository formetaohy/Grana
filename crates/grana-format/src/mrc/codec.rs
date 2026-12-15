use grana_volume::VoxelFormat;

use crate::mrc::Error;
use crate::mrc::header::{Header, Mode};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Direct,
    Swap,
    Half,
    Packed,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Spec {
    pub(crate) format: VoxelFormat,
    pub(crate) samples: u32,
    pub(crate) stored: u64,
    pub(crate) kind: Kind,
}

impl Spec {
    pub(crate) fn of(header: &Header, path: &Path) -> Result<Self, Error> {
        let made = |format, samples, stored, kind| Spec {
            format,
            samples,
            stored,
            kind,
        };
        Ok(match header.mode {
            Mode::Int8 if header.unsigned_bytes() => made(VoxelFormat::U8, 1, 1, Kind::Direct),
            Mode::Int8 => made(VoxelFormat::I8, 1, 1, Kind::Direct),
            Mode::Int16 => made(
                VoxelFormat::I16,
                1,
                2,
                if header.big_endian() {
                    Kind::Swap
                } else {
                    Kind::Direct
                },
            ),
            Mode::Float32 => made(
                VoxelFormat::F32,
                1,
                4,
                if header.big_endian() {
                    Kind::Swap
                } else {
                    Kind::Direct
                },
            ),
            Mode::Uint16 => made(
                VoxelFormat::U16,
                1,
                2,
                if header.big_endian() {
                    Kind::Swap
                } else {
                    Kind::Direct
                },
            ),
            Mode::Float16 => made(VoxelFormat::F32, 1, 2, Kind::Half),
            Mode::Rgb8 => made(VoxelFormat::U8, 3, 1, Kind::Direct),
            Mode::Packed4Bit => made(VoxelFormat::U8, 1, 0, Kind::Packed),
            Mode::ComplexInt16 | Mode::ComplexFloat32 => {
                return Err(crate::error::Error::unsupported(
                    crate::error::Format::Mrc,
                    path,
                    format!(
                        "MODE {} stores complex Fourier data, which grana cannot display",
                        header.mode_code
                    ),
                ));
            }
        })
    }

    pub(crate) fn row_bytes(&self, nx: u32) -> u64 {
        match self.kind {
            Kind::Packed => u64::from(nx.div_ceil(2)),
            _ => u64::from(nx) * self.stored * u64::from(self.samples),
        }
    }

    pub(crate) fn section_bytes(&self, header: &Header) -> Option<u64> {
        self.row_bytes(header.nx).checked_mul(u64::from(header.ny))
    }
}

pub(crate) fn convert_row(
    spec: Spec,
    big_endian: bool,
    sample: u32,
    stored: &[u8],
    out: &mut [u8],
) {
    match spec.kind {
        Kind::Direct if spec.samples > 1 => {
            let width = spec.stored as usize;
            let stride = width * spec.samples as usize;
            let offset = sample as usize * width;
            for (index, target) in out.chunks_exact_mut(width).enumerate() {
                target.copy_from_slice(
                    &stored[index * stride + offset..index * stride + offset + width],
                );
            }
        }
        Kind::Direct => out.copy_from_slice(stored),
        Kind::Swap => {
            let width = spec.stored as usize;
            for (chunk, target) in stored.chunks_exact(width).zip(out.chunks_exact_mut(width)) {
                for (position, byte) in chunk.iter().enumerate() {
                    target[width - 1 - position] = *byte;
                }
            }
        }
        Kind::Half => {
            let out_f32: &mut [u8] = out;
            for (index, pair) in stored.as_chunks::<2>().0.iter().enumerate() {
                let value = if big_endian {
                    u16::from_be_bytes(*pair)
                } else {
                    u16::from_le_bytes(*pair)
                };
                out_f32[index * 4..index * 4 + 4]
                    .copy_from_slice(&half_to_f32(value).to_le_bytes());
            }
        }
        Kind::Packed => unreachable!("packed rows are unpacked by the image reader"),
    }
}

fn half_to_f32(half: u16) -> f32 {
    let sign = u32::from(half >> 15) << 31;
    let exp = u32::from((half >> 10) & 0x1f);
    let man = u32::from(half & 0x3ff);
    let bits = match (exp, man) {
        (0, 0) => sign,
        (0, m) => {
            let mut k = 0u32;
            let mut m = m;
            while m & 0x400 == 0 {
                m <<= 1;
                k += 1;
            }
            sign | ((113 - k) << 23) | ((m & 0x3ff) << 13)
        }
        (0x1f, 0) => sign | 0x7f80_0000,
        (0x1f, m) => sign | 0x7fc0_0000 | (m << 13),
        (e, m) => sign | ((e + 127 - 15) << 23) | (m << 13),
    };
    f32::from_bits(bits)
}
