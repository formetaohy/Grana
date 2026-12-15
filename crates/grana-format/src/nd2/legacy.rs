use crate::nd2::Error;
use crate::nd2::binary::u64_at;
use crate::nd2::store::Store;
use crate::nd2::variant;

pub(crate) const SIGNATURE: [u8; 12] = [
    0, 0, 0, 0x0C, b'j', b'P', b' ', b' ', 0x0D, 0x0A, 0x87, 0x0A,
];
pub(crate) const BOX_MAP_SIGNATURE: &[u8; 32] = b"LABORATORY IMAGING ND BOX MAP 00";

#[derive(Clone, Debug)]
struct BoxRef {
    box_type: [u8; 4],
    offset: u64,
    payload_offset: u64,
    payload_len: u64,
}

pub(crate) struct LegacyParts {
    pub width: u32,
    pub height: u32,
    pub components: u32,
    pub bits: u8,
    pub codestreams: Vec<(u64, u64)>,
    pub xml: Vec<(String, Vec<u8>)>,
}

pub(crate) fn is_legacy(store: &Store) -> bool {
    store.length() >= 12 && store.read(0, 12).is_ok_and(|head| head == SIGNATURE)
}

fn be_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn be_u64(bytes: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(bytes[at..at + 8].try_into().expect("eight bytes"))
}

fn walk_boxes(store: &Store) -> Result<Vec<BoxRef>, Error> {
    let path = store.path();
    let file_len = store.length();
    let mut boxes = Vec::new();
    let mut offset = 0u64;
    while offset + 8 <= file_len {
        let head = store.read(offset, 16)?;
        let first = be_u32(&head, 0);
        let box_type: [u8; 4] = head[4..8].try_into().expect("four bytes");
        let (len, header) = match first {
            1 => {
                let extended = be_u64(&head, 8);
                (extended, 16u64)
            }
            0 => (file_len - offset, 8u64),
            other => (u64::from(other), 8u64),
        };
        if len < header || offset + len > file_len {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                format!("the JPEG 2000 box at {offset} extends past the end of the file"),
            ));
        }
        boxes.push(BoxRef {
            box_type,
            offset,
            payload_offset: offset + header,
            payload_len: len - header,
        });
        offset += len;
    }
    if offset != file_len {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Nd2,
            path,
            format!(
                "{bytes} trailing bytes follow the last JPEG 2000 box",
                bytes = file_len - offset
            ),
        ));
    }
    Ok(boxes)
}

type BoxMapEntry = ([u8; 4], [u8; 4], u64);

fn box_map(store: &Store) -> Option<Vec<BoxMapEntry>> {
    let file_len = store.length();
    if file_len < 40 {
        return None;
    }
    let tail = store.read(file_len - 40, 40).ok()?;
    if &tail[0..32] != BOX_MAP_SIGNATURE {
        return None;
    }
    let distance = u64_at(&tail, 32)?;
    if distance < 44 || distance > file_len - 40 {
        return None;
    }
    let map_start = file_len - distance;
    let head = store.read(map_start, 4).ok()?;
    let count = be_u32(&head, 0) as usize;
    let entries_len = count.checked_mul(16)?;
    if map_start + 4 + entries_len as u64 > file_len - 40 {
        return None;
    }
    let payload = store.read(map_start + 4, entries_len).ok()?;
    let mut entries = Vec::with_capacity(count);
    for at in (0..payload.len()).step_by(16) {
        let box_type: [u8; 4] = payload[at..at + 4].try_into().expect("four bytes");
        let tag: [u8; 4] = payload[at + 4..at + 8].try_into().expect("four bytes");
        let offset = u64_at(&payload, at + 8)?;
        entries.push((box_type, tag, offset));
    }
    Some(entries)
}

fn tag_of(root: &str) -> Option<&'static str> {
    match root {
        "AdvancedImageAttributes" => Some("ARTT"),
        "Calibration" => Some("ACAL"),
        "CalibrationSeq" => Some("VCAL"),
        "MetadataSeq" => Some("VIMD"),
        "Metadata_V1.2" => Some("AIM1"),
        "Metadata" => Some("AIMD"),
        "TextInfo" => Some("TINF"),
        "Events" => Some("IEVE"),
        "ReportObjects" => Some("SROB"),
        _ => None,
    }
}

pub(crate) fn open(store: &Store) -> Result<LegacyParts, Error> {
    let path = store.path();
    let boxes = walk_boxes(store)?;
    let jp2h = boxes
        .iter()
        .find(|held| &held.box_type == b"jp2h")
        .ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                "the legacy ND2 holds no jp2h box",
            )
        })?;
    let (width, height, components, bits) = image_header(store, jp2h, path)?;
    let mut codestreams = Vec::new();
    let mut xml = Vec::new();
    match box_map(store) {
        Some(entries) => {
            for (box_type, tag, offset) in &entries {
                let Some(found) = boxes.iter().find(|held| held.offset == *offset) else {
                    return Err(crate::error::Error::metadata(
                        crate::error::Format::Nd2,
                        path,
                        format!("the box map points to offset {offset} where no box begins"),
                    ));
                };
                if &found.box_type != box_type {
                    return Err(crate::error::Error::metadata(
                        crate::error::Format::Nd2,
                        path,
                        format!(
                            "the box map names '{}' at {offset} but the box is '{}'",
                            String::from_utf8_lossy(box_type),
                            String::from_utf8_lossy(&found.box_type)
                        ),
                    ));
                }
                match box_type {
                    b"jp2c" => codestreams.push((found.payload_offset, found.payload_len)),
                    b"xml " => {
                        let payload = store.read(
                            found.payload_offset,
                            usize::try_from(found.payload_len).map_err(|_| {
                                crate::error::Error::metadata(
                                    crate::error::Format::Nd2,
                                    path,
                                    "a metadata box is too large",
                                )
                            })?,
                        )?;
                        xml.push((String::from_utf8_lossy(tag).trim().to_string(), payload));
                    }
                    _ => {}
                }
            }
        }
        None => {
            for found in &boxes {
                match &found.box_type {
                    b"jp2c" => codestreams.push((found.payload_offset, found.payload_len)),
                    b"xml " => {
                        let payload = store.read(
                            found.payload_offset,
                            usize::try_from(found.payload_len).map_err(|_| {
                                crate::error::Error::metadata(
                                    crate::error::Format::Nd2,
                                    path,
                                    "a metadata box is too large",
                                )
                            })?,
                        )?;
                        let tag = variant::root_name(&payload)
                            .and_then(|root| tag_of(&root).map(str::to_string))
                            .unwrap_or_default();
                        xml.push((tag, payload));
                    }
                    _ => {}
                }
            }
        }
    }
    if codestreams.is_empty() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Nd2,
            path,
            "the legacy ND2 holds no jp2c codestreams",
        ));
    }
    Ok(LegacyParts {
        width,
        height,
        components,
        bits,
        codestreams,
        xml,
    })
}

fn image_header(
    store: &Store,
    jp2h: &BoxRef,
    path: &std::path::Path,
) -> Result<(u32, u32, u32, u8), Error> {
    let payload_len = usize::try_from(jp2h.payload_len).map_err(|_| {
        crate::error::Error::metadata(crate::error::Format::Nd2, path, "the jp2h box is too large")
    })?;
    let payload = store.read(jp2h.payload_offset, payload_len)?;
    let mut offset = 0usize;
    while offset + 8 <= payload.len() {
        let len = be_u32(&payload, offset) as usize;
        let box_type = &payload[offset + 4..offset + 8];
        if len < 8 || offset + len > payload.len() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                "the jp2h box holds a truncated sub-box",
            ));
        }
        if box_type == b"ihdr" {
            let body = &payload[offset + 8..offset + len];
            if body.len() < 11 {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "the ihdr box is truncated",
                ));
            }
            let height = be_u32(body, 0);
            let width = be_u32(body, 4);
            let components = u16::from_be_bytes(body[8..10].try_into().expect("two bytes"));
            let bits_byte = body[10];
            let bits = if bits_byte == 255 { 0 } else { bits_byte + 1 };
            return Ok((width, height, u32::from(components), bits));
        }
        offset += len;
    }
    Err(crate::error::Error::metadata(
        crate::error::Format::Nd2,
        path,
        "the jp2h box holds no ihdr",
    ))
}
