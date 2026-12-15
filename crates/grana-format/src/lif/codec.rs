use std::path::Path;

use grana_volume::VoxelFormat;

use crate::lif::Error;
use crate::lif::xml::ChannelDesc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Lif,
                path,
                format!("channel resolution {bits} bits with data type {data_type}"),
            ));
        }
    })
}

pub(crate) fn sample_bytes(stored: &[u8], half: bool, out: &mut [u8]) {
    if half {
        let value: [u8; 2] = stored.try_into().expect("a half sample holds two bytes");
        out.copy_from_slice(&half::f16::from_le_bytes(value).to_f32().to_le_bytes());
    } else {
        out.copy_from_slice(stored);
    }
}

pub(crate) fn widen_half(data: &[u8]) -> Vec<u8> {
    data.as_chunks::<2>()
        .0
        .iter()
        .flat_map(|pair| half::f16::from_le_bytes(*pair).to_f32().to_le_bytes())
        .collect()
}
