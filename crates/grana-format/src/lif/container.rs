use std::io::Read;
use std::path::Path;

use crate::lif::Error;
use crate::lif::store::Store;

const MARKER: u32 = 0x70;
const TEXT_MARKER: u8 = 0x2A;
const LOF_TEXT: &str = "LMS_Object_File";
const MAX_BLOCK_ID_UNITS: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Lif,
    Lifext,
    Lof,
}

#[derive(Clone, Debug)]
pub(crate) struct MemoryBlock {
    pub(crate) id: String,
    pub(crate) data_offset: u64,
    pub(crate) data_len: u64,
}

pub(crate) struct Container {
    pub(crate) kind: Kind,
    pub(crate) xml: String,
    pub(crate) blocks: Vec<MemoryBlock>,
}

pub(crate) fn starts_container(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 13];
    if file.read_exact(&mut head).is_err() {
        return false;
    }
    le_u32(&head, 0) == Some(MARKER) && head[8] == TEXT_MARKER
}

pub(crate) fn plain_xml(bytes: &[u8]) -> Option<String> {
    let (text, wide) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        (rest, false)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        (rest, true)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16be(rest);
    } else if bytes.starts_with(b"<\0") {
        (bytes, true)
    } else if bytes.starts_with(b"\0<") {
        return decode_utf16be(bytes);
    } else {
        (bytes, false)
    };
    if wide {
        decode_utf16le(text)
    } else {
        String::from_utf8(text.to_vec()).ok()
    }
}

fn decode_utf16le(bytes: &[u8]) -> Option<String> {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect::<Vec<u16>>();
    String::from_utf16(&units).ok()
}

fn decode_utf16be(bytes: &[u8]) -> Option<String> {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_be_bytes(*pair))
        .collect::<Vec<u16>>();
    String::from_utf16(&units).ok()
}

pub(crate) fn looks_like(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 4096];
    let mut filled = 0;
    while filled < head.len() {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(_) => return false,
        }
    }
    let head = &head[..filled];
    if let Some(text) = header_text(head) {
        return text.starts_with(&utf16_tag("<LMSDataContainerHeader"))
            || text.starts_with(&utf16_tag("<LMSDataContainerEnhancedHeader"))
            || text.starts_with(&utf16_tag(LOF_TEXT));
    }
    plain_xml(head).is_some_and(|text| text.contains("<LMSDataContainerHeader"))
}

fn header_text(head: &[u8]) -> Option<&[u8]> {
    if head.len() < 13 {
        return None;
    }
    if le_u32(head, 0) != Some(MARKER) || head[8] != TEXT_MARKER {
        return None;
    }
    let block_len = le_u32(head, 4)?;
    let xml_len = le_u32(head, 9)?;
    if u64::from(block_len) != 2 * u64::from(xml_len) + 5 {
        return None;
    }
    Some(&head[13..])
}

fn utf16_tag(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn le_u32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at + 4)
        .map(|part| u32::from_le_bytes(part.try_into().expect("four bytes read as u32")))
}

fn le_u64(bytes: &[u8], at: usize) -> Option<u64> {
    bytes
        .get(at..at + 8)
        .map(|part| u64::from_le_bytes(part.try_into().expect("eight bytes read as u64")))
}

fn utf16le(bytes: &[u8]) -> String {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect::<Vec<_>>();
    String::from_utf16_lossy(&units)
}

fn parse_version(xml: &str, path: &Path) -> Result<u32, Error> {
    let head: String = xml.chars().take(400).collect();
    let text = head
        .find("Version=\"")
        .and_then(|at| head[at + 9..].split('"').next())
        .ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                "the LIF container header holds no version",
            )
        })?;
    let version: u32 = text.parse().map_err(|error| {
        crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!("the LIF container version `{text}` is invalid: {error}"),
        )
    })?;
    match version {
        1 | 2 => Ok(version),
        other => Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!("the LIF container version {other} is not supported"),
        )),
    }
}

fn memory_block_id_of(xml: &str) -> Option<String> {
    let at = xml.find("MemoryBlockID=\"")?;
    xml[at + 15..].split('"').next().map(str::to_string)
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

impl Container {
    pub(crate) fn open(store: &Store) -> Result<Self, Error> {
        let file_len = store.length();
        let (xml_len, text) = read_text_block(store, 0, "the XML header")?;
        if text == LOF_TEXT {
            return Self::open_lof(store, file_len);
        }
        let kind = if text.starts_with("<LMSDataContainerEnhancedHeader") {
            Kind::Lifext
        } else {
            Kind::Lif
        };
        let wide = match kind {
            Kind::Lifext => true,
            _ => parse_version(&text, store.path())? >= 2,
        };
        let first = 13 + 2 * u64::from(xml_len);
        let blocks = walk_blocks(store, first, file_len, wide)?;
        Ok(Self {
            kind,
            xml: text,
            blocks,
        })
    }

    fn open_lof(store: &Store, file_len: u64) -> Result<Self, Error> {
        let path = store.path();
        let vo = 13 + 2 * LOF_TEXT.len() as u64;
        let vb = store.read(vo, 19)?;
        if vb[0] != TEXT_MARKER || vb[5] != TEXT_MARKER {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                "the LOF version markers are missing",
            ));
        }
        if vb[10] != TEXT_MARKER {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                "the LOF payload length marker is missing",
            ));
        }
        let data_len = le_u64(&vb, 11).expect("nineteen bytes hold the payload length");
        let data_offset = vo + 19;
        let xml_block = data_offset
            .checked_add(data_len)
            .filter(|end| *end <= file_len)
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Lif,
                    path,
                    "the LOF payload runs past the end of the file",
                )
            })?;
        let (xml_len, mut xml) = read_text_block(store, xml_block, "the LOF XML")?;
        if xml.trim_start().starts_with("<Data>") {
            let stem = path.file_stem().map_or_else(
                || "Unnamed".to_string(),
                |stem| stem.to_string_lossy().into_owned(),
            );
            xml = format!(
                "<LMSDataContainerHeader Version=\"2\"><Element Name=\"{}\">{xml}</Element></LMSDataContainerHeader>",
                xml_escape(&stem)
            );
        }
        let end = xml_block + 13 + 2 * u64::from(xml_len);
        if end != file_len {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!("{} bytes follow the LOF XML", file_len - end),
            ));
        }
        let id = memory_block_id_of(&xml).unwrap_or_else(|| "MemBlock_0".to_string());
        Ok(Self {
            kind: Kind::Lof,
            xml,
            blocks: vec![MemoryBlock {
                id,
                data_offset,
                data_len,
            }],
        })
    }

    pub(crate) fn block(&self, id: &str) -> Option<&MemoryBlock> {
        if self.kind == Kind::Lof {
            return self.blocks.first();
        }
        self.blocks.iter().find(|block| block.id == id)
    }
}

fn read_text_block(store: &Store, offset: u64, what: &str) -> Result<(u32, String), Error> {
    let path = store.path();
    let head = store.read(offset, 13).map_err(|_| {
        crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!("the file ends inside the {what} block header"),
        )
    })?;
    if le_u32(&head, 0) != Some(MARKER) {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!("the 0x70 block marker is missing before {what}"),
        ));
    }
    if head[8] != TEXT_MARKER {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!("the 0x2A text marker is missing before {what}"),
        ));
    }
    let block_len = le_u32(&head, 4).expect("thirteen bytes hold the block length");
    let text_len = le_u32(&head, 9).expect("thirteen bytes hold the text length");
    if u64::from(block_len) != 2 * u64::from(text_len) + 5 {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!("{what} block length {block_len} disagrees with text length {text_len}"),
        ));
    }
    let end = offset
        .checked_add(13)
        .and_then(|at| at.checked_add(2 * u64::from(text_len)))
        .filter(|end| *end <= store.length())
        .ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!("{what} extends past the end of the file"),
            )
        })?;
    let _ = end;
    let bytes = store.read(offset + 13, (2 * u64::from(text_len)) as usize)?;
    Ok((text_len, utf16le(&bytes)))
}

fn walk_blocks(
    store: &Store,
    start: u64,
    file_len: u64,
    wide: bool,
) -> Result<Vec<MemoryBlock>, Error> {
    let path = store.path();
    let fixed = if wide { 22 } else { 18 };
    let mut blocks = Vec::new();
    let mut offset = start;
    while offset < file_len {
        let head = store.read(offset, fixed).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                "the file ends inside a memory block header",
            )
        })?;
        if le_u32(&head, 0) != Some(MARKER) || head[8] != TEXT_MARKER {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!("the memory block header at {offset} is invalid"),
            ));
        }
        let block_len = u64::from(le_u32(&head, 4).expect("the header holds the block length"));
        let (data_len, id_at) = if wide {
            (
                le_u64(&head, 9).expect("the header holds the data length"),
                18usize,
            )
        } else {
            (
                u64::from(le_u32(&head, 9).expect("the header holds the data length")),
                14usize,
            )
        };
        let marker_at = id_at - 1;
        if head[marker_at] != TEXT_MARKER {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!("the memory block header at {offset} lacks the block id marker"),
            ));
        }
        let id_len = u64::from(le_u32(&head, id_at).expect("the header holds the id length"));
        let expect = 2 * id_len + if wide { 14 } else { 10 };
        if block_len != expect {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!(
                    "the memory block at {offset} declares length {block_len} instead of {expect}"
                ),
            ));
        }
        if id_len > MAX_BLOCK_ID_UNITS {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!("the memory block at {offset} declares an implausible id length"),
            ));
        }
        let id_offset = offset + fixed as u64;
        let id_bytes = store.read(id_offset, (2 * id_len) as usize)?;
        let data_offset = id_offset + 2 * id_len;
        let next = data_offset
            .checked_add(data_len)
            .filter(|end| *end <= file_len);
        let Some(next) = next else {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!("the memory block at {offset} runs past the end of the file"),
            ));
        };
        blocks.push(MemoryBlock {
            id: utf16le(&id_bytes),
            data_offset,
            data_len,
        });
        offset = next;
    }
    Ok(blocks)
}
