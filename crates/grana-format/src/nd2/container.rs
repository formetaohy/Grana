use crate::nd2::Error;
use crate::nd2::binary::{u32_at, u64_at};
use crate::nd2::store::Store;

pub(crate) const CHUNK_MAGIC: u32 = 0x0ABE_CEDA;
pub(crate) const CHUNK_MAGIC_BYTES: [u8; 4] = [0xDA, 0xCE, 0xBE, 0x0A];
const FILE_SIGNATURE: &str = "ND2 FILE SIGNATURE CHUNK NAME01!";
const FILE_MAP_NAME: &str = "ND2 FILEMAP SIGNATURE NAME 0001!";
const CHUNK_MAP_SIGNATURE: &str = "ND2 CHUNK MAP SIGNATURE 0000001!";
const LEGACY_SIGNATURE: [u8; 12] = [
    0, 0, 0, 0x0C, b'j', b'P', b' ', b' ', 0x0D, 0x0A, 0x87, 0x0A,
];
const METADATA_LIMIT: u64 = 64 << 20;
const NAME_LIMIT: u32 = 65_536;

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) chunk_offset: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct Header {
    pub(crate) name: String,
    pub(crate) data_len: u64,
    pub(crate) payload_offset: u64,
}

pub(crate) struct Container {
    pub(crate) entries: Vec<Entry>,
}

impl Container {
    pub(crate) fn open(store: &Store) -> Result<Self, Error> {
        let path = store.path();
        let file_len = store.length();
        if file_len < 64 {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                "the file is too small to be an ND2",
            ));
        }
        let head = store.read(0, 12)?;
        if head == LEGACY_SIGNATURE {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Nd2,
                path,
                "legacy JPEG 2000-based ND2 files are not supported",
            ));
        }
        let first = header(store, 0)?;
        if first.name != FILE_SIGNATURE {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                format!("the first chunk is '{}' not the file signature", first.name),
            ));
        }
        let version_len = usize::try_from(first.data_len.min(64)).unwrap_or(usize::MAX);
        let version_bytes = store.read(first.payload_offset, version_len)?;
        let version = String::from_utf8_lossy(&version_bytes)
            .trim_end_matches('\0')
            .to_string();
        if !version.starts_with("Ver2") && !version.starts_with("Ver3") {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Nd2,
                path,
                format!(
                    "ND2 version '{version}' is not supported; only Ver2 and Ver3 files are read"
                ),
            ));
        }
        let mut entries = Vec::new();
        let tail = store.read(file_len - 8, 8)?;
        let map_offset = u64_at(&tail, 0).unwrap_or(0);
        if map_offset != 0
            && map_offset.saturating_add(16) < file_len
            && let Ok(map_header) = header(store, map_offset)
            && map_header.name == FILE_MAP_NAME
            && map_header
                .payload_offset
                .saturating_add(map_header.data_len)
                <= file_len
            && map_header.data_len <= METADATA_LIMIT
            && let Ok(length) = usize::try_from(map_header.data_len)
            && let Ok(payload) = store.read(map_header.payload_offset, length)
        {
            entries = parse_map(&payload);
        }
        let has_attributes = |entries: &[Entry]| {
            entries
                .iter()
                .any(|entry| entry.name == "ImageAttributesLV!" || entry.name == "ImageAttributes!")
        };
        if entries.is_empty() || !has_attributes(&entries) {
            let scanned = rescue_scan(store)?;
            if has_attributes(&scanned) {
                entries = scanned;
            } else {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Nd2,
                    path,
                    "no chunk map and no recoverable ImageAttributes chunk",
                ));
            }
        }
        Ok(Self { entries })
    }

    pub(crate) fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    pub(crate) fn payload(&self, store: &Store, entry: &Entry) -> Result<Vec<u8>, Error> {
        let path = store.path();
        let found = header(store, entry.chunk_offset)?;
        if found.name != entry.name {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                format!(
                    "the chunk map says '{}' but the chunk is '{}'",
                    entry.name, found.name
                ),
            ));
        }
        if found.data_len > METADATA_LIMIT {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                format!(
                    "the chunk '{}' is too large for a metadata chunk",
                    entry.name
                ),
            ));
        }
        if found.payload_offset.saturating_add(found.data_len) > store.length() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                format!(
                    "the chunk '{}' extends past the end of the file",
                    entry.name
                ),
            ));
        }
        let length = usize::try_from(found.data_len).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                format!("the chunk '{}' is too large", entry.name),
            )
        })?;
        store.read(found.payload_offset, length)
    }
}

pub(crate) fn header(store: &Store, offset: u64) -> Result<Header, Error> {
    let path = store.path();
    let bytes = store.read(offset, 16)?;
    if u32_at(&bytes, 0) != Some(CHUNK_MAGIC) {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Nd2,
            path,
            format!("no chunk header at offset {offset}"),
        ));
    }
    let name_len = u32_at(&bytes, 4).unwrap_or(0);
    let data_len = u64_at(&bytes, 8).unwrap_or(0);
    let payload_offset = offset
        .checked_add(16)
        .and_then(|start| start.checked_add(u64::from(name_len)))
        .ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Nd2,
                path,
                "the chunk header overruns the file",
            )
        })?;
    if name_len > NAME_LIMIT || payload_offset > store.length() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Nd2,
            path,
            format!("implausible chunk name length {name_len} at offset {offset}"),
        ));
    }
    let name_bytes = store.read(offset + 16, name_len as usize)?;
    let name = String::from_utf8_lossy(&name_bytes)
        .trim_end_matches('\0')
        .to_string();
    Ok(Header {
        name,
        data_len,
        payload_offset,
    })
}

fn parse_map(payload: &[u8]) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut at = 0usize;
    while at < payload.len() {
        let Some(bang) = payload[at..].iter().position(|byte| *byte == b'!') else {
            break;
        };
        let end = at + bang + 1;
        if end + 16 > payload.len() {
            break;
        }
        let name = String::from_utf8_lossy(&payload[at..end]).to_string();
        let chunk_offset = u64_at(payload, end).unwrap_or(0);
        at = end + 16;
        if name == CHUNK_MAP_SIGNATURE {
            break;
        }
        entries.push(Entry { name, chunk_offset });
    }
    entries
}

fn rescue_scan(store: &Store) -> Result<Vec<Entry>, Error> {
    let file_len = store.length();
    let mut entries = Vec::new();
    let mut offset = 0u64;
    let mut carry: Vec<u8> = Vec::new();
    while offset < file_len {
        let want = usize::try_from((file_len - offset).min(1 << 20)).unwrap_or(0);
        if want == 0 {
            break;
        }
        let buffer = store.read(offset, want)?;
        let read = buffer.len() as u64;
        let base = offset - carry.len() as u64;
        let mut window = std::mem::take(&mut carry);
        window.extend_from_slice(&buffer);
        let mut at = 0usize;
        while at + 16 <= window.len() {
            if window[at..at + 4] == CHUNK_MAGIC_BYTES {
                let name_len = u32_at(&window, at + 4).unwrap_or(0) as usize;
                let data_len = u64_at(&window, at + 8).unwrap_or(0);
                if name_len > 0 && name_len <= 4096 && at + 16 + name_len <= window.len() {
                    let name = String::from_utf8_lossy(&window[at + 16..at + 16 + name_len])
                        .trim_end_matches('\0')
                        .to_string();
                    if name.ends_with('!') && name.is_ascii() && data_len < file_len {
                        entries.push(Entry {
                            name,
                            chunk_offset: base + at as u64,
                        });
                        at += 16 + name_len;
                        continue;
                    }
                }
            }
            at += 1;
        }
        let keep = window.len().min(8192);
        carry = window[window.len() - keep..].to_vec();
        offset += read;
    }
    Ok(entries)
}
