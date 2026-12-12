use std::io::{Cursor, Read};

pub(crate) const FILTER_DEFLATE: u16 = 1;
pub(crate) const FILTER_SHUFFLE: u16 = 2;
pub(crate) const FILTER_FLETCHER32: u16 = 3;
pub(crate) const FILTER_BLOSC: u16 = 32001;
pub(crate) const FILTER_LZ4: u16 = 32004;
pub(crate) const FILTER_BITSHUFFLE: u16 = 32008;
pub(crate) const FILTER_ZSTD: u16 = 32015;

pub(crate) fn supported(filter: u16) -> bool {
    matches!(
        filter,
        FILTER_DEFLATE
            | FILTER_SHUFFLE
            | FILTER_FLETCHER32
            | FILTER_BLOSC
            | FILTER_LZ4
            | FILTER_BITSHUFFLE
            | FILTER_ZSTD
    )
}

pub(crate) fn unfilter(
    mut data: Vec<u8>,
    filters: &[(u16, Vec<u32>)],
    mask: u32,
    element_size: usize,
    expected: usize,
) -> Result<Vec<u8>, String> {
    for (index, (id, client_data)) in filters.iter().enumerate().rev() {
        if index < 32 && mask & (1 << index) != 0 {
            continue;
        }
        data = match *id {
            FILTER_DEFLATE => inflate(&data, expected)?,
            FILTER_BLOSC => blosc_decompress(&data, expected)?,
            FILTER_LZ4 => hdf5_lz4_decode(&data, expected)?,
            FILTER_ZSTD => zstd_frame_decode(&data, expected)?,
            FILTER_SHUFFLE => {
                let width = client_data
                    .first()
                    .map_or(element_size, |value| *value as usize);
                let width = width.max(1);
                unshuffle(&data, width)?
            }
            FILTER_FLETCHER32 => fletcher32_strip(&data)?,
            FILTER_BITSHUFFLE => bitunshuffle_filter(&data, client_data, element_size, expected)?,
            other => {
                return Err(format!(
                    "the chunk uses the unsupported HDF5 filter {other}"
                ));
            }
        };
    }
    Ok(data)
}

fn blosc_decompress(data: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut declared = 0usize;
    let valid = unsafe {
        blosc_src::blosc_cbuffer_validate(
            data.as_ptr().cast::<std::ffi::c_void>(),
            data.len(),
            &raw mut declared,
        )
    } == 0;
    if !valid {
        return Err("the blosc chunk is invalid".to_string());
    }
    if declared != expected {
        return Err(format!(
            "the blosc chunk declares {declared} decoded bytes for a {expected} byte chunk"
        ));
    }
    let mut out = vec![0u8; expected];
    let written = unsafe {
        blosc_src::blosc_decompress_ctx(
            data.as_ptr().cast::<std::ffi::c_void>(),
            out.as_mut_ptr().cast::<std::ffi::c_void>(),
            expected,
            1,
        )
    };
    let written =
        usize::try_from(written).map_err(|_| "the blosc chunk cannot be decoded".to_string())?;
    if written != expected {
        return Err(format!(
            "the blosc chunk decodes to {written} bytes instead of {expected}"
        ));
    }
    Ok(out)
}

fn inflate(data: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let cap = (expected as u64).saturating_add(8);
    let decoder = flate2::read::ZlibDecoder::new(data);
    let mut out = Vec::new();
    decoder
        .take(cap + 1)
        .read_to_end(&mut out)
        .map_err(|error| format!("the deflate chunk cannot be decoded: {error}"))?;
    if out.len() as u64 > cap {
        return Err("the deflate chunk decodes past its declared size".to_string());
    }
    Ok(out)
}

fn unshuffle(data: &[u8], width: usize) -> Result<Vec<u8>, String> {
    if width == 0 || !data.len().is_multiple_of(width) {
        return Err("the shuffled chunk does not divide into elements".to_string());
    }
    let elements = data.len() / width;
    let mut out = vec![0u8; data.len()];
    for byte in 0..width {
        for element in 0..elements {
            out[element * width + byte] = data[byte * elements + element];
        }
    }
    Ok(out)
}

fn fletcher32_strip(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 4 {
        return Err("the fletcher32 chunk is too short for its checksum".to_string());
    }
    let (payload, checksum) = data.split_at(data.len() - 4);
    let stored = u32::from_le_bytes(checksum.try_into().expect("four checksum bytes"));
    if fletcher32(payload) != stored {
        return Err("the fletcher32 chunk checksum does not match its data".to_string());
    }
    Ok(payload.to_vec())
}

fn fletcher32(data: &[u8]) -> u32 {
    let mut sum1: u64 = 0;
    let mut sum2: u64 = 0;
    for pair in data.chunks(2) {
        let word = match pair {
            [hi, lo] => u64::from(u16::from_be_bytes([*hi, *lo])),
            [hi] => u64::from(*hi) << 8,
            _ => unreachable!("a two byte chunk holds one or two bytes"),
        };
        sum1 = (sum1 + word) % 65535;
        sum2 = (sum2 + sum1) % 65535;
    }
    ((sum2 as u32) << 16) | sum1 as u32
}

fn hdf5_lz4_decode(data: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    if data.len() < 12 {
        return Err("the LZ4 chunk is too short for its header".to_string());
    }
    let decoded = u64::from_be_bytes(data[0..8].try_into().expect("eight size bytes"));
    if decoded != expected as u64 {
        return Err(format!(
            "the LZ4 chunk declares {decoded} decoded bytes for a {expected} byte chunk"
        ));
    }
    let block_size = u32::from_be_bytes(data[8..12].try_into().expect("four block bytes")) as usize;
    if block_size == 0 {
        return Err("the LZ4 chunk declares a zero block size".to_string());
    }
    let total =
        usize::try_from(decoded).map_err(|_| "the LZ4 chunk decoded size overflows".to_string())?;
    let mut out = Vec::with_capacity(total);
    let mut at = 12usize;
    while out.len() < total {
        if at + 4 > data.len() {
            return Err("the LZ4 chunk ends inside a block header".to_string());
        }
        let compressed =
            u32::from_be_bytes(data[at..at + 4].try_into().expect("four size bytes")) as usize;
        at += 4;
        if compressed == 0 || at + compressed > data.len() {
            return Err("the LZ4 chunk ends inside a block".to_string());
        }
        let block = &data[at..at + compressed];
        at += compressed;
        let remaining = total - out.len();
        if compressed == block_size {
            let take = remaining.min(block_size);
            out.extend_from_slice(&block[..take]);
        } else {
            let want = remaining.min(block_size);
            let decoded_block = lz4_flex::block::decompress(block, want)
                .map_err(|error| format!("the LZ4 block cannot be decoded: {error}"))?;
            if decoded_block.len() != want {
                return Err("the LZ4 block decodes to an unexpected size".to_string());
            }
            out.extend_from_slice(&decoded_block);
        }
    }
    if out.len() != total {
        return Err("the LZ4 chunk decodes to an unexpected size".to_string());
    }
    Ok(out)
}

fn zstd_frame_decode(data: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let frame_len = zstd::zstd_safe::find_frame_compressed_size(data)
        .map_err(|error| format!("the zstd chunk cannot be decoded: {error}"))?
        as usize;
    if frame_len == 0 || frame_len > data.len() {
        return Err("the zstd chunk cannot be decoded: no complete frame".to_string());
    }
    let decoded = decode_zstd_bounded(&data[..frame_len], expected)
        .map_err(|error| format!("the zstd chunk cannot be decoded: {error}"))?;
    if decoded.len() != expected {
        return Err(format!(
            "the zstd chunk decodes to {} bytes instead of {expected}",
            decoded.len()
        ));
    }
    Ok(decoded)
}

fn decode_zstd_bounded(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut decoder =
        zstd::stream::Decoder::new(Cursor::new(data)).map_err(|error| error.to_string())?;
    let mut out = Vec::new();
    decoder
        .by_ref()
        .take(limit.saturating_add(1) as u64)
        .read_to_end(&mut out)
        .map_err(|error| error.to_string())?;
    Ok(out)
}

fn blocked_decompress(
    data: &[u8],
    elem_size: usize,
    expected: usize,
    zstd: bool,
) -> Result<(Vec<u8>, usize), String> {
    let kind = if zstd { "ZSTD" } else { "LZ4" };
    if !expected.is_multiple_of(elem_size) {
        return Err("the bitshuffle chunk does not divide into elements".to_string());
    }
    if data.len() < 12 {
        return Err(format!(
            "the bitshuffle {kind} chunk is too short for its header"
        ));
    }
    let decoded = u64::from_be_bytes(data[0..8].try_into().expect("eight size bytes"));
    if decoded != expected as u64 {
        return Err(format!(
            "the bitshuffle {kind} chunk declares {decoded} decoded bytes for a {expected} byte chunk"
        ));
    }
    let block_bytes =
        u32::from_be_bytes(data[8..12].try_into().expect("four block bytes")) as usize;
    if block_bytes == 0 || !block_bytes.is_multiple_of(elem_size) {
        return Err(format!(
            "the bitshuffle {kind} chunk block size does not divide into elements"
        ));
    }
    let block_elems = block_bytes / elem_size;
    if !block_elems.is_multiple_of(8) {
        return Err(format!(
            "the bitshuffle chunk declares the invalid block size {block_elems}"
        ));
    }
    let mut out = Vec::with_capacity(expected);
    let mut at = 12usize;
    let mut left = expected / elem_size;
    while left >= block_elems {
        at = decode_block(data, at, &mut out, block_elems * elem_size, zstd, kind)?;
        left -= block_elems;
    }
    let partial = left - left % 8;
    if partial > 0 {
        at = decode_block(data, at, &mut out, partial * elem_size, zstd, kind)?;
        left -= partial;
    }
    if left > 0 {
        let tail = left * elem_size;
        if at + tail > data.len() {
            return Err(format!(
                "the bitshuffle {kind} chunk ends inside its raw tail"
            ));
        }
        out.extend_from_slice(&data[at..at + tail]);
    }
    Ok((out, block_elems))
}

fn decode_block(
    data: &[u8],
    at: usize,
    out: &mut Vec<u8>,
    want: usize,
    zstd: bool,
    kind: &str,
) -> Result<usize, String> {
    if at + 4 > data.len() {
        return Err(format!(
            "the bitshuffle {kind} chunk ends inside a block header"
        ));
    }
    let packed = u32::from_be_bytes(data[at..at + 4].try_into().expect("four size bytes")) as usize;
    let at = at + 4;
    if packed == 0 || at + packed > data.len() {
        return Err(format!("the bitshuffle {kind} chunk ends inside a block"));
    }
    let payload = &data[at..at + packed];
    let decoded = if zstd {
        decode_zstd_bounded(payload, want)
            .map_err(|error| format!("the bitshuffle ZSTD block cannot be decoded: {error}"))?
    } else {
        lz4_flex::block::decompress(payload, want)
            .map_err(|error| format!("the bitshuffle LZ4 block cannot be decoded: {error}"))?
    };
    if decoded.len() != want {
        return Err(format!(
            "the bitshuffle {kind} block decodes to {} bytes instead of {want}",
            decoded.len()
        ));
    }
    out.extend_from_slice(&decoded);
    Ok(at + packed)
}

fn default_block(elem_size: usize) -> usize {
    ((8192 / elem_size) / 8 * 8).max(128)
}

fn bitunshuffle_filter(
    data: &[u8],
    client_data: &[u32],
    element_size: usize,
    expected: usize,
) -> Result<Vec<u8>, String> {
    let elem_size = client_data
        .get(2)
        .copied()
        .filter(|value| *value > 0)
        .map_or(element_size, |value| value as usize);
    if elem_size == 0 {
        return Err("the bitshuffle chunk declares a zero element size".to_string());
    }
    let requested = client_data.get(3).copied().unwrap_or(0) as usize;
    let block = if requested == 0 {
        default_block(elem_size)
    } else {
        requested
    };
    let compression = client_data.get(4).copied().unwrap_or(0);
    let (raw, blocks) = match compression {
        0 => {
            if !expected.is_multiple_of(elem_size) {
                return Err("the bitshuffle chunk does not divide into elements".to_string());
            }
            (data[..expected.min(data.len())].to_vec(), block)
        }
        2 => blocked_decompress(data, elem_size, expected, false)?,
        3 => blocked_decompress(data, elem_size, expected, true)?,
        other => {
            return Err(format!(
                "the bitshuffle chunk uses the unsupported compression {other}"
            ));
        }
    };
    if raw.len() != expected {
        return Err(format!(
            "the bitshuffle chunk decodes to {} bytes instead of {expected}",
            raw.len()
        ));
    }
    bitunshuffle_blocked(&raw, elem_size, blocks)
}

fn bitunshuffle_blocked(data: &[u8], elem_size: usize, block: usize) -> Result<Vec<u8>, String> {
    if block == 0 || !block.is_multiple_of(8) {
        return Err(format!(
            "the bitshuffle chunk declares the invalid block size {block}"
        ));
    }
    let elements = data.len() / elem_size;
    let mut out = vec![0u8; data.len()];
    let full = elements / block;
    for index in 0..full {
        let start = index * block * elem_size;
        bitunshuffle_block(
            &data[start..start + block * elem_size],
            &mut out[start..start + block * elem_size],
            block,
            elem_size,
        );
    }
    let rest = elements - full * block;
    let last = rest - rest % 8;
    if last > 0 {
        let start = full * block * elem_size;
        bitunshuffle_block(
            &data[start..start + last * elem_size],
            &mut out[start..start + last * elem_size],
            last,
            elem_size,
        );
    }
    let done = full * block + last;
    out[done * elem_size..].copy_from_slice(&data[done * elem_size..]);
    Ok(out)
}

fn bitunshuffle_block(input: &[u8], out: &mut [u8], elements: usize, elem_size: usize) {
    debug_assert!(elements.is_multiple_of(8) && input.len() == elements * elem_size);
    let bitrows = elements / 8;
    let mut tmp = vec![0u8; input.len()];
    for byte_plane in 0..elem_size {
        for row in 0..bitrows {
            for bit in 0..8 {
                tmp[row * 8 * elem_size + byte_plane * 8 + bit] =
                    input[(byte_plane * 8 + bit) * bitrows + row];
            }
        }
    }
    let mut planes = 0usize;
    while planes < 8 * elem_size {
        let mut at = 0usize;
        while at + 8 * elem_size <= tmp.len() {
            let mut word = u64::from_le_bytes(
                tmp[at + planes..at + planes + 8]
                    .try_into()
                    .expect("eight bytes"),
            );
            word = trans_bit_8x8(word);
            for bit in 0..8 {
                out[at + planes / 8 + bit * elem_size] = (word & 0xFF) as u8;
                word >>= 8;
            }
            at += 8 * elem_size;
        }
        planes += 8;
    }
}

fn trans_bit_8x8(mut word: u64) -> u64 {
    let mut t = (word ^ (word >> 7)) & 0x00AA_00AA_00AA_00AA;
    word ^= t ^ (t << 7);
    t = (word ^ (word >> 14)) & 0x0000_CCCC_0000_CCCC;
    word ^= t ^ (t << 14);
    t = (word ^ (word >> 28)) & 0x0000_0000_F0F0_F0F0;
    word ^= t ^ (t << 28);
    word
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blosc_frame(payload: &[u8], typesize: usize) -> Vec<u8> {
        let overhead =
            usize::try_from(blosc_src::BLOSC_MAX_OVERHEAD).expect("the blosc overhead fits");
        let mut frame = vec![0u8; payload.len() + overhead];
        let written = unsafe {
            blosc_src::blosc_compress_ctx(
                5,
                std::ffi::c_int::try_from(blosc_src::BLOSC_SHUFFLE).expect("the shuffle fits"),
                typesize,
                payload.len(),
                payload.as_ptr().cast::<std::ffi::c_void>(),
                frame.as_mut_ptr().cast::<std::ffi::c_void>(),
                frame.len(),
                blosc_src::BLOSC_BLOSCLZ_COMPNAME
                    .as_ptr()
                    .cast::<std::ffi::c_char>(),
                0,
                1,
            )
        };
        let written = usize::try_from(written).expect("the blosc frame compresses");
        frame.truncate(written);
        frame
    }

    #[test]
    fn blosc_filter_roundtrips_the_payload() {
        let payload: Vec<u8> = (0..2048u16).flat_map(u16::to_le_bytes).collect();
        let frame = blosc_frame(&payload, 2);
        let decoded = unfilter(frame, &[(FILTER_BLOSC, vec![5, 1, 2])], 0, 2, payload.len())
            .expect("the blosc chunk decodes");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn blosc_filter_rejects_a_truncated_frame() {
        let payload: Vec<u8> = (0..2048u16).flat_map(u16::to_le_bytes).collect();
        let frame = blosc_frame(&payload, 2);
        let truncated = &frame[..frame.len() - 1];
        let rejected = unfilter(
            truncated.to_vec(),
            &[(FILTER_BLOSC, vec![5, 1, 2])],
            0,
            2,
            payload.len(),
        );
        assert!(rejected.is_err(), "a truncated blosc frame is rejected");
    }
}
