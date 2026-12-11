use std::path::Path;

use grana_volume::VoxelFormat;

use crate::lif::Error;
use crate::lif::xml::ChannelDesc;

#[derive(Clone, Copy, Debug)]
pub(crate) struct SampleFormat {
    pub(crate) format: VoxelFormat,
    pub(crate) stored_bytes: u64,
    pub(crate) half: bool,
}

pub(crate) fn sample_format(channel: &ChannelDesc, path: &Path) -> Result<SampleFormat, Error> {
    let made = |format: VoxelFormat, stored_bytes: u64, half: bool| SampleFormat {
        format,
        stored_bytes,
        half,
    };
    Ok(match (channel.resolution_bits, channel.data_type) {
        (1..=8, 0) => made(VoxelFormat::U8, 1, false),
        (9..=16, 0) => made(VoxelFormat::U16, 2, false),
        (17..=32, 0) => made(VoxelFormat::U32, 4, false),
        (16, 1) => made(VoxelFormat::F32, 2, true),
        (32, 1) => made(VoxelFormat::F32, 4, false),
        (64, 1) => made(VoxelFormat::F64, 8, false),
        (bits, data_type) => {
            return Err(Error::unsupported(
                path,
                format!("channel resolution {bits} bits with data type {data_type}"),
            ));
        }
    })
}

pub(crate) fn sample_bytes(stored: &[u8], half: bool, out: &mut [u8]) {
    if half {
        let value = u16::from_le_bytes(stored.try_into().expect("a half sample holds two bytes"));
        out.copy_from_slice(&half_to_f32(value).to_le_bytes());
    } else {
        out.copy_from_slice(stored);
    }
}

pub(crate) fn widen_half(data: &[u8]) -> Vec<u8> {
    data.as_chunks::<2>()
        .0
        .iter()
        .flat_map(|pair| half_to_f32(u16::from_le_bytes(*pair)).to_le_bytes())
        .collect()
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
