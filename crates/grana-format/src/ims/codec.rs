use std::io::Read;

pub(crate) const FILTER_DEFLATE: u16 = 1;
pub(crate) const FILTER_SHUFFLE: u16 = 2;
pub(crate) const FILTER_FLETCHER32: u16 = 3;
pub(crate) const FILTER_LZ4: u16 = 32004;

pub(crate) fn supported(filter: u16) -> bool {
    matches!(
        filter,
        FILTER_DEFLATE | FILTER_SHUFFLE | FILTER_FLETCHER32 | FILTER_LZ4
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
            FILTER_LZ4 => hdf5_lz4_decode(&data, expected)?,
            FILTER_SHUFFLE => {
                let width = client_data
                    .first()
                    .map_or(element_size, |value| *value as usize);
                let width = width.max(1);
                unshuffle(&data, width)?
            }
            FILTER_FLETCHER32 => fletcher32_strip(&data)?,
            other => {
                return Err(format!(
                    "the chunk uses the unsupported HDF5 filter {other}"
                ));
            }
        };
    }
    Ok(data)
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
    while at < data.len() {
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
