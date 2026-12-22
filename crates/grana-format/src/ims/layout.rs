const MESSAGE_TYPE_LAYOUT: [u8; 2] = [0x08, 0x00];
const RESERVED_BYTES: usize = 5;
const MESSAGE_HEADER_BYTES: usize = 8;

struct LegacyLayout {
    body: usize,
    size: usize,
    dims: usize,
    class: u8,
    offset_size: usize,
    length_size: usize,
}

pub(crate) fn upgrade_legacy(bytes: &mut [u8]) -> usize {
    let Some(header) = superblock(bytes) else {
        return 0;
    };
    if header.version > 1 {
        return 0;
    }
    let mut upgraded = 0;
    let mut at = 0;
    while at + MESSAGE_HEADER_BYTES < bytes.len() {
        if bytes[at..at + 2] != MESSAGE_TYPE_LAYOUT {
            at += 1;
            continue;
        }
        let Some(layout) = legacy(bytes, at, header.offset_size, header.length_size) else {
            at += 1;
            continue;
        };
        if upgrade(bytes, &layout) {
            upgraded += 1;
            at += MESSAGE_HEADER_BYTES + layout.size;
        } else {
            at += 1;
        }
    }
    upgraded
}

struct Superblock {
    version: u8,
    offset_size: usize,
    length_size: usize,
}

fn superblock(bytes: &[u8]) -> Option<Superblock> {
    const SIGNATURE: [u8; 8] = [0x89, b'H', b'D', b'F', b'\r', b'\n', 0x1a, b'\n'];
    if bytes.len() < 16 || bytes[..8] != SIGNATURE {
        return None;
    }
    let version = bytes[8];
    if version > 1 {
        return Some(Superblock {
            version,
            offset_size: 0,
            length_size: 0,
        });
    }
    let offset_size = bytes[13] as usize;
    let length_size = bytes[14] as usize;
    match (offset_size, length_size) {
        (2 | 4 | 8, 2 | 4 | 8) => Some(Superblock {
            version,
            offset_size,
            length_size,
        }),
        _ => None,
    }
}

fn legacy(bytes: &[u8], at: usize, offset_size: usize, length_size: usize) -> Option<LegacyLayout> {
    let header = at.checked_add(MESSAGE_HEADER_BYTES)?;
    let size = u16::from_le_bytes([*bytes.get(at + 2)?, *bytes.get(at + 3)?]) as usize;
    let flags = *bytes.get(at + 4)?;
    if flags & 0xf0 != 0 || flags & 0x02 != 0 {
        return None;
    }
    if bytes.get(at + 5..header)?.iter().any(|byte| *byte != 0) {
        return None;
    }
    let end = header.checked_add(size)?;
    if end > bytes.len() {
        return None;
    }
    let body = &bytes[header..end];
    let version = *body.first()?;
    if !matches!(version, 1 | 2) {
        return None;
    }
    let dims = *body.get(1)? as usize;
    if !(1..=8).contains(&dims) {
        return None;
    }
    let class = *body.get(2)?;
    if class > 2 {
        return None;
    }
    if body
        .get(3..3 + RESERVED_BYTES)?
        .iter()
        .any(|byte| *byte != 0)
    {
        return None;
    }
    let address = if class == 0 { 0 } else { offset_size };
    let dims_at = 3 + RESERVED_BYTES + address;
    let after_dims = dims_at.checked_add(dims.checked_mul(4)?)?;
    if after_dims > body.len() {
        return None;
    }
    let required = match class {
        1 | 2 => after_dims,
        0 => {
            let compact = after_dims.checked_add(4)?;
            if compact > body.len() {
                return None;
            }
            let compact_size = u32::from_le_bytes([
                body[after_dims],
                body[after_dims + 1],
                body[after_dims + 2],
                body[after_dims + 3],
            ]) as usize;
            compact.checked_add(compact_size)?
        }
        _ => unreachable!(),
    };
    if size < required || size - required > 7 {
        return None;
    }
    if body[required..].iter().any(|byte| *byte != 0) {
        return None;
    }
    if class == 2 {
        for index in 0..dims {
            let value = u32::from_le_bytes(
                body[dims_at + index * 4..dims_at + index * 4 + 4]
                    .try_into()
                    .expect("four dimension bytes"),
            );
            if value == 0 {
                return None;
            }
        }
    }
    if class == 1 {
        let mut total: u64 = 1;
        for index in 0..dims {
            let value = u64::from(u32::from_le_bytes(
                body[dims_at + index * 4..dims_at + index * 4 + 4]
                    .try_into()
                    .expect("four dimension bytes"),
            ));
            total = total.checked_mul(value)?;
        }
        if (length_size < 8 && total >= 1u64 << (length_size * 8)) || total >= 1u64 << 63 {
            return None;
        }
    }
    Some(LegacyLayout {
        body: header,
        size,
        dims,
        class,
        offset_size,
        length_size,
    })
}

fn upgrade(bytes: &mut [u8], layout: &LegacyLayout) -> bool {
    let body = layout.body;
    let body_slice = &bytes[body..body + layout.size];
    let dims_at = 3
        + RESERVED_BYTES
        + if layout.class == 0 {
            0
        } else {
            layout.offset_size
        };
    let after_dims = dims_at + layout.dims * 4;
    let mut replacement = Vec::with_capacity(layout.size);
    match layout.class {
        2 => {
            replacement.extend_from_slice(&[3, 2, layout.dims as u8]);
            let address = body_slice[dims_at - layout.offset_size..dims_at].to_vec();
            replacement.extend_from_slice(&address);
            replacement.extend_from_slice(&body_slice[dims_at..after_dims]);
        }
        1 => {
            replacement.extend_from_slice(&[3, 1]);
            let address = &body_slice[dims_at - layout.offset_size..dims_at];
            replacement.extend_from_slice(address);
            let mut size: u64 = 1;
            for index in 0..layout.dims {
                let value = u32::from_le_bytes(
                    body_slice[dims_at + index * 4..dims_at + index * 4 + 4]
                        .try_into()
                        .expect("four dimension bytes"),
                );
                let Some(next) = size.checked_mul(u64::from(value)) else {
                    return false;
                };
                size = next;
            }
            let encoded = size.to_le_bytes();
            let start = 8 - layout.length_size;
            replacement.extend_from_slice(&encoded[start..]);
        }
        0 => {
            let compact_size = u32::from_le_bytes(
                body_slice[after_dims..after_dims + 4]
                    .try_into()
                    .expect("four compact size bytes"),
            );
            if compact_size > u32::from(u16::MAX) {
                return false;
            }
            let data = &body_slice[after_dims + 4..after_dims + 4 + compact_size as usize];
            replacement.extend_from_slice(&[3, 0]);
            replacement.extend_from_slice(&(compact_size as u16).to_le_bytes());
            replacement.extend_from_slice(data);
        }
        _ => return false,
    }
    if replacement.len() > layout.size {
        return false;
    }
    let replacement_len = replacement.len();
    bytes[body..body + replacement_len].copy_from_slice(&replacement);
    bytes[body + replacement_len..body + layout.size].fill(0);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(version: u8, offset_size: usize, length_size: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; 32];
        bytes[..8].copy_from_slice(&[0x89, b'H', b'D', b'F', b'\r', b'\n', 0x1a, b'\n']);
        bytes[8] = version;
        bytes[13] = offset_size as u8;
        bytes[14] = length_size as u8;
        bytes
    }

    fn message(message_type: u16, body: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; 8 + body.len()];
        bytes[..2].copy_from_slice(&message_type.to_le_bytes());
        bytes[2..4].copy_from_slice(&(body.len() as u16).to_le_bytes());
        bytes[4] = 1;
        bytes[8..].copy_from_slice(body);
        bytes
    }

    #[test]
    fn upgrades_chunked_and_contiguous_layouts() {
        let mut chunked = vec![1, 4, 2, 0, 0, 0, 0, 0];
        chunked.extend_from_slice(&0x1234u64.to_le_bytes());
        for value in [16u32, 256, 256, 1] {
            chunked.extend_from_slice(&value.to_le_bytes());
        }
        let mut contiguous = vec![2, 2, 1, 0, 0, 0, 0, 0];
        contiguous.extend_from_slice(&0x5678u64.to_le_bytes());
        for value in [256u32, 8] {
            contiguous.extend_from_slice(&value.to_le_bytes());
        }
        let mut bytes = header(0, 8, 8);
        let chunked_at = bytes.len();
        bytes.extend_from_slice(&message(0x0008, &chunked));
        let contiguous_at = bytes.len();
        bytes.extend_from_slice(&message(0x0008, &contiguous));
        assert_eq!(upgrade_legacy(&mut bytes), 2);
        let upgraded = &bytes[chunked_at + 8..chunked_at + 8 + chunked.len()];
        assert_eq!(upgraded[..3], [3, 2, 4]);
        assert_eq!(&upgraded[3..11], &0x1234u64.to_le_bytes());
        assert_eq!(&upgraded[11..15], &16u32.to_le_bytes());
        let upgraded = &bytes[contiguous_at + 8..contiguous_at + 8 + contiguous.len()];
        assert_eq!(upgraded[..2], [3, 1]);
        assert_eq!(&upgraded[2..10], &0x5678u64.to_le_bytes());
        assert_eq!(
            u64::from_le_bytes(upgraded[10..18].try_into().unwrap()),
            2048
        );
    }

    #[test]
    fn leaves_other_bytes_untouched() {
        let mut bytes = header(0, 8, 8);
        bytes.extend_from_slice(&[0x08, 0x00, 0x10, 0x00, 0x01, 0, 0, 0, 0x03, 0x02]);
        let original = bytes.clone();
        assert_eq!(upgrade_legacy(&mut bytes), 0);
        assert_eq!(bytes, original);
    }
}
