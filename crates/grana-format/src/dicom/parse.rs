use crate::dicom::source::Source;
use crate::error::Error;

const UNDEFINED: u32 = 0xFFFF_FFFF;
const MAX_VALUE_BYTES: u64 = 64 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Syntax {
    ImplicitLe,
    ExplicitLe,
    ExplicitBe,
}

impl Syntax {
    fn explicit(self) -> bool {
        !matches!(self, Self::ImplicitLe)
    }

    pub(crate) fn big(self) -> bool {
        matches!(self, Self::ExplicitBe)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Fragment {
    pub(crate) offset: u64,
    pub(crate) length: u32,
    pub(crate) relative: u64,
}

#[derive(Clone, Debug)]
pub(crate) enum Value {
    Bytes(Vec<u8>),
    Sequence(Vec<Vec<Element>>),
    Pixel {
        offset: u64,
        length: u32,
    },
    Encapsulated {
        offsets: Vec<u32>,
        fragments: Vec<Fragment>,
    },
    Opaque,
}

#[derive(Clone, Debug)]
pub(crate) struct Element {
    pub(crate) group: u16,
    pub(crate) element: u16,
    pub(crate) vr: [u8; 2],
    pub(crate) value: Value,
}

impl Element {
    pub(crate) fn tag(&self) -> (u16, u16) {
        (self.group, self.element)
    }
}

pub(crate) struct Parsed {
    pub(crate) elements: Vec<Element>,
    pub(crate) syntax: Syntax,
    pub(crate) transfer_syntax: String,
    pub(crate) deflated: Option<Vec<u8>>,
}

pub(crate) fn parse(source: &Source) -> Result<Parsed, Error> {
    let length = source.len();
    if length < 8 {
        return Err(source.fault("the file is too short to hold a DICOM dataset"));
    }
    let head = source.read(0, (length.min(132)) as usize)?;
    let has_magic = head.len() >= 132 && &head[128..132] == b"DICM";
    let mut offset = if has_magic { 132 } else { 0 };
    let mut meta = Vec::new();
    if offset + 4 <= length {
        let peek = source.read(offset, 4)?;
        let group = u16::from_le_bytes([peek[0], peek[1]]);
        if group == 0x0002 {
            let mut reader = Reader::new(source, offset, length, Syntax::ExplicitLe);
            while reader.offset + 4 <= reader.end {
                let (group, _) = reader.peek_tag()?;
                if group != 0x0002 {
                    break;
                }
                meta.push(reader.element(0)?);
            }
            offset = reader.offset;
        }
    }
    let transfer_syntax =
        meta_string(&meta, 0x0002, 0x0010).unwrap_or_else(|| "1.2.840.10008.1.2.1".to_string());
    let deflated = transfer_syntax == "1.2.840.10008.1.2.1.99";
    let syntax = syntax_of(&transfer_syntax, source, offset, length)?;
    if deflated {
        let compressed = source.read(offset, (length - offset) as usize)?;
        let bytes = inflate(&compressed).map_err(|detail| source.fault(&detail))?;
        let memory = Source::memory(source.path(), bytes);
        let mut reader = Reader::new(&memory, 0, memory.len(), Syntax::ExplicitLe);
        let elements = reader.dataset()?;
        return Ok(Parsed {
            elements,
            syntax: Syntax::ExplicitLe,
            transfer_syntax,
            deflated: Some(memory.into_bytes()),
        });
    }
    let mut reader = Reader::new(source, offset, length, syntax);
    let elements = reader.dataset()?;
    Ok(Parsed {
        elements,
        syntax,
        transfer_syntax,
        deflated: None,
    })
}

fn syntax_of(uid: &str, source: &Source, offset: u64, length: u64) -> Result<Syntax, Error> {
    match uid {
        "1.2.840.10008.1.2" => Ok(Syntax::ImplicitLe),
        "1.2.840.10008.1.2.1" | "1.2.840.10008.1.2.1.99" => Ok(Syntax::ExplicitLe),
        "1.2.840.10008.1.2.2" => Ok(Syntax::ExplicitBe),
        uid if uid.starts_with("1.2.840.10008.1.2.4.") || uid == "1.2.840.10008.1.2.5" => {
            Ok(Syntax::ExplicitLe)
        }
        other => {
            if offset + 4 <= length {
                let peek = source.read(offset, 6).unwrap_or_default();
                if peek.len() >= 6 && peek[4..6].iter().all(u8::is_ascii_uppercase) {
                    return Ok(Syntax::ExplicitLe);
                }
            }
            Err(source.fault(&format!(
                "the DICOM transfer syntax {other} is not supported"
            )))
        }
    }
}

fn inflate(input: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut output = Vec::new();
    let mut decoder = flate2::read::ZlibDecoder::new(input);
    if decoder.read_to_end(&mut output).is_ok() {
        return Ok(output);
    }
    output.clear();
    let mut decoder = flate2::read::DeflateDecoder::new(input);
    decoder
        .read_to_end(&mut output)
        .map_err(|error| format!("the deflated DICOM dataset cannot be expanded: {error}"))?;
    Ok(output)
}

pub(crate) fn meta_string(elements: &[Element], group: u16, element: u16) -> Option<String> {
    let found = elements
        .iter()
        .find(|entry| entry.group == group && entry.element == element)?;
    let Value::Bytes(bytes) = &found.value else {
        return None;
    };
    let text = String::from_utf8_lossy(bytes);
    let trimmed =
        text.trim_matches(|character: char| character.is_whitespace() || character == '\0');
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub(crate) fn find(elements: &[Element], group: u16, element: u16) -> Option<&Element> {
    for entry in elements {
        if entry.group == group && entry.element == element {
            return Some(entry);
        }
        if let Value::Sequence(items) = &entry.value {
            for item in items {
                if let Some(found) = find(item, group, element) {
                    return Some(found);
                }
            }
        }
    }
    None
}

pub(crate) fn collect<'a>(
    elements: &'a [Element],
    group: u16,
    element: u16,
    out: &mut Vec<&'a Element>,
) {
    for entry in elements {
        if entry.group == group && entry.element == element {
            out.push(entry);
        }
        if let Value::Sequence(items) = &entry.value {
            for item in items {
                collect(item, group, element, out);
            }
        }
    }
}

pub(crate) fn text(element: &Element) -> Option<String> {
    let Value::Bytes(bytes) = &element.value else {
        return None;
    };
    let text = String::from_utf8_lossy(bytes);
    let trimmed =
        text.trim_matches(|character: char| character.is_whitespace() || character == '\0');
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub(crate) fn texts(element: &Element) -> Vec<String> {
    text(element)
        .map(|value| value.split('\\').map(str::to_string).collect())
        .unwrap_or_default()
}

pub(crate) fn number(element: &Element, big_endian: bool) -> Option<u32> {
    let Value::Bytes(bytes) = &element.value else {
        return None;
    };
    let vr = &element.vr;
    if vr == b"US" && bytes.len() >= 2 {
        return Some(if big_endian {
            u32::from(u16::from_be_bytes([bytes[0], bytes[1]]))
        } else {
            u32::from(u16::from_le_bytes([bytes[0], bytes[1]]))
        });
    }
    if vr == b"UL" && bytes.len() >= 4 {
        return Some(if big_endian {
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        } else {
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        });
    }
    if vr == b"SS" && bytes.len() >= 2 {
        let value = if big_endian {
            i16::from_be_bytes([bytes[0], bytes[1]])
        } else {
            i16::from_le_bytes([bytes[0], bytes[1]])
        };
        return u32::try_from(value).ok();
    }
    if vr == b"SL" && bytes.len() >= 4 {
        let value = if big_endian {
            i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        } else {
            i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        };
        return u32::try_from(value).ok();
    }
    text(element).and_then(|value| value.parse::<u32>().ok())
}

pub(crate) fn float(element: &Element) -> Option<f64> {
    text(element).and_then(|value| value.trim().parse::<f64>().ok())
}

pub(crate) fn floats(element: &Element) -> Vec<f64> {
    texts(element)
        .into_iter()
        .filter_map(|value| value.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .collect()
}

struct Reader<'a> {
    source: &'a Source,
    offset: u64,
    end: u64,
    syntax: Syntax,
    depth: usize,
}

impl<'a> Reader<'a> {
    fn new(source: &'a Source, offset: u64, end: u64, syntax: Syntax) -> Self {
        Self {
            source,
            offset,
            end,
            syntax,
            depth: 0,
        }
    }

    fn fault(&self, detail: impl Into<String>) -> Error {
        self.source.fault(&detail.into())
    }

    fn remaining(&self) -> u64 {
        self.end.saturating_sub(self.offset)
    }

    fn bytes(&mut self, length: usize) -> Result<Vec<u8>, Error> {
        if (length as u64) > self.remaining() {
            return Err(self.fault("an element ends past its containing dataset"));
        }
        let bytes = self.source.read(self.offset, length)?;
        self.offset += length as u64;
        Ok(bytes)
    }

    fn skip(&mut self, length: u64) -> Result<(), Error> {
        if length > self.remaining() {
            return Err(self.fault("an element ends past its containing dataset"));
        }
        self.offset += length;
        Ok(())
    }

    fn u16(&mut self) -> Result<u16, Error> {
        let bytes = self.bytes(2)?;
        Ok(if self.syntax.big() {
            u16::from_be_bytes([bytes[0], bytes[1]])
        } else {
            u16::from_le_bytes([bytes[0], bytes[1]])
        })
    }

    fn u32(&mut self) -> Result<u32, Error> {
        let bytes = self.bytes(4)?;
        Ok(if self.syntax.big() {
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        } else {
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        })
    }

    fn peek_tag(&self) -> Result<(u16, u16), Error> {
        if self.remaining() < 4 {
            return Err(self.fault("the dataset ends inside an element tag"));
        }
        let bytes = self.source.read(self.offset, 4)?;
        let (group, element) = if self.syntax.big() {
            (
                u16::from_be_bytes([bytes[0], bytes[1]]),
                u16::from_be_bytes([bytes[2], bytes[3]]),
            )
        } else {
            (
                u16::from_le_bytes([bytes[0], bytes[1]]),
                u16::from_le_bytes([bytes[2], bytes[3]]),
            )
        };
        Ok((group, element))
    }

    fn dataset(&mut self) -> Result<Vec<Element>, Error> {
        let mut elements = Vec::new();
        while self.remaining() >= 4 {
            if self.depth > 32 {
                return Err(self.fault("the DICOM sequence nesting is too deep"));
            }
            let (group, element) = self.peek_tag()?;
            if group == 0 && element == 0 {
                let remaining = self.remaining();
                let padding = self.bytes(remaining.min(4) as usize)?;
                if padding.iter().any(|byte| *byte != 0) {
                    return Err(self.fault("the DICOM dataset holds stray zero bytes"));
                }
                if self.remaining() == 0 {
                    break;
                }
                continue;
            }
            if group == 0xFFFE {
                return Err(self.fault("an item delimiter appears outside a sequence"));
            }
            elements.push(self.element(0)?);
        }
        if self.remaining() > 0 {
            let trailing = self.bytes(self.remaining() as usize)?;
            if trailing.iter().any(|byte| *byte != 0) {
                return Err(self.fault("the DICOM dataset ends with a partial element"));
            }
        }
        Ok(elements)
    }

    fn element(&mut self, _stride: usize) -> Result<Element, Error> {
        let group = self.u16()?;
        let element = self.u16()?;
        let explicit = self.syntax.explicit();
        let mut vr = if explicit {
            *b"UN"
        } else {
            implicit_vr(group, element)
        };
        let length = if explicit {
            let bytes = self.bytes(2)?;
            vr = [bytes[0], bytes[1]];
            if long_vr(vr) {
                self.skip(2)?;
                self.u32()?
            } else {
                u32::from(self.u16()?)
            }
        } else {
            self.u32()?
        };
        if group == 0x7FE0 && element == 0x0010 {
            if length == UNDEFINED {
                return self.encapsulated(group, element, vr);
            }
            let offset = self.offset;
            self.skip(u64::from(length))?;
            return Ok(Element {
                group,
                element,
                vr,
                value: Value::Pixel { offset, length },
            });
        }
        let is_sequence = (explicit && (vr == *b"SQ" || (vr == *b"UN" && length == UNDEFINED)))
            || (!explicit && (length == UNDEFINED || known_sequence(group, element)));
        if is_sequence {
            let items = self.sequence(length)?;
            return Ok(Element {
                group,
                element,
                vr: *b"SQ",
                value: Value::Sequence(items),
            });
        }
        if length == UNDEFINED {
            return Err(self.fault("an undefined-length value is not a sequence"));
        }
        let value = if u64::from(length) > MAX_VALUE_BYTES {
            self.skip(u64::from(length))?;
            Value::Opaque
        } else {
            Value::Bytes(self.bytes(length as usize)?)
        };
        Ok(Element {
            group,
            element,
            vr,
            value,
        })
    }

    fn sequence(&mut self, length: u32) -> Result<Vec<Vec<Element>>, Error> {
        let bound = if length == UNDEFINED {
            None
        } else {
            let end = self
                .offset
                .checked_add(u64::from(length))
                .ok_or_else(|| self.fault("a sequence length overflows"))?;
            if end > self.end {
                return Err(self.fault("a sequence ends past its containing dataset"));
            }
            Some(end)
        };
        let mut items = Vec::new();
        loop {
            if let Some(bound) = bound
                && self.offset == bound
            {
                break;
            }
            if bound.is_none() && self.remaining() < 8 {
                return Err(self.fault("an undefined-length sequence ends unexpectedly"));
            }
            if self.remaining() < 8 {
                return Err(self.fault("a sequence item header is incomplete"));
            }
            let tag_offset = self.offset;
            let group = self.u16()?;
            let element = self.u16()?;
            let item_length = self.u32()?;
            if (group, element) == (0xFFFE, 0xE0DD) {
                if item_length != 0 {
                    return Err(self.fault("a sequence delimiter carries bytes"));
                }
                break;
            }
            if (group, element) != (0xFFFE, 0xE000) {
                return Err(self.fault("a sequence holds a tag that is not an item"));
            }
            let mut nested = Reader {
                source: self.source,
                offset: self.offset,
                end: self.end,
                syntax: self.syntax,
                depth: self.depth + 1,
            };
            if item_length == UNDEFINED {
                let mut items_elements = Vec::new();
                loop {
                    if nested.remaining() < 8 {
                        return Err(self.fault("an undefined-length item ends unexpectedly"));
                    }
                    let item_group = nested.u16()?;
                    let item_element = nested.u16()?;
                    let item_bytes = nested.u32()?;
                    if (item_group, item_element) == (0xFFFE, 0xE00D) {
                        if item_bytes != 0 {
                            return Err(self.fault("an item delimiter carries bytes"));
                        }
                        break;
                    }
                    nested.offset -= 8;
                    items_elements.push(nested.element(0)?);
                }
                self.offset = nested.offset;
                items.push(items_elements);
            } else {
                let item_end = nested
                    .offset
                    .checked_add(u64::from(item_length))
                    .ok_or_else(|| self.fault("a sequence item length overflows"))?;
                let limit = bound.map_or(self.end, |bound| bound.min(self.end));
                if item_end > limit {
                    return Err(self.fault("a sequence item ends past its containing sequence"));
                }
                nested.end = item_end;
                let items_elements = nested.dataset()?;
                if nested.offset != item_end {
                    return Err(self.fault("a sequence item holds trailing bytes"));
                }
                self.offset = item_end;
                items.push(items_elements);
            }
            if bound.is_none() && self.offset > tag_offset && self.remaining() == 0 {
                return Err(self.fault("an undefined-length sequence is unterminated"));
            }
        }
        if let Some(bound) = bound
            && self.offset != bound
        {
            return Err(self.fault("a sequence holds bytes after its items"));
        }
        Ok(items)
    }

    fn encapsulated(&mut self, group: u16, element: u16, vr: [u8; 2]) -> Result<Element, Error> {
        let mut offsets = Vec::new();
        let mut fragments = Vec::new();
        let mut first_item: Option<u64> = None;
        let mut base: Option<u64> = None;
        loop {
            if self.remaining() < 8 {
                return Err(self.fault("an encapsulated pixel stream ends unexpectedly"));
            }
            let item_offset = self.offset;
            let item_group = self.u16()?;
            let item_element = self.u16()?;
            let item_length = self.u32()?;
            if (item_group, item_element) == (0xFFFE, 0xE0DD) {
                break;
            }
            if (item_group, item_element) != (0xFFFE, 0xE000) || item_length == UNDEFINED {
                return Err(self.fault("an encapsulated pixel stream holds a malformed item"));
            }
            let data_offset = self.offset;
            self.skip(u64::from(item_length))?;
            if first_item.is_none() {
                first_item = Some(item_offset);
                if item_length > 0 {
                    if item_length % 4 != 0 {
                        return Err(self.fault("the pixel offset table is not a list of u32"));
                    }
                    let bytes = self.source.read(data_offset, item_length as usize)?;
                    for chunk in bytes.as_chunks::<4>().0 {
                        offsets.push(u32::from_le_bytes(*chunk));
                    }
                }
                continue;
            }
            let base = *base.get_or_insert(item_offset);
            fragments.push(Fragment {
                offset: data_offset,
                length: item_length,
                relative: item_offset - base,
            });
        }
        if fragments.is_empty() {
            return Err(self.fault("the encapsulated pixel data holds no fragment"));
        }
        Ok(Element {
            group,
            element,
            vr,
            value: Value::Encapsulated { offsets, fragments },
        })
    }
}

fn long_vr(vr: [u8; 2]) -> bool {
    matches!(
        &vr,
        b"OB"
            | b"OD"
            | b"OF"
            | b"OL"
            | b"OV"
            | b"OW"
            | b"SQ"
            | b"SV"
            | b"UC"
            | b"UN"
            | b"UR"
            | b"UT"
            | b"UV"
    )
}

fn implicit_vr(group: u16, element: u16) -> [u8; 2] {
    match (group, element) {
        (0x0008, 0x0008) | (0x0008, 0x0060) | (0x0028, 0x0004) => *b"CS",
        (0x0008, 0x103E) => *b"LO",
        (0x0028, 0x0008) | (0x0020, 0x0105) => *b"IS",
        (0x0028, 0x0002)
        | (0x0028, 0x0006)
        | (0x0028, 0x0010)
        | (0x0028, 0x0011)
        | (0x0028, 0x0100)
        | (0x0028, 0x0101)
        | (0x0028, 0x0102)
        | (0x0028, 0x0103) => *b"US",
        (0x0018, 0x0050)
        | (0x0018, 0x0088)
        | (0x0018, 0x1063)
        | (0x0018, 0x1065)
        | (0x0020, 0x0032)
        | (0x0020, 0x0037)
        | (0x0028, 0x0030) => *b"DS",
        (0x7FE0, 0x0010) => *b"OW",
        (group, element) if known_sequence(group, element) => *b"SQ",
        _ => *b"UN",
    }
}

fn known_sequence(group: u16, element: u16) -> bool {
    matches!(
        (group, element),
        (0x0004, 0x1220)
            | (0x0008, 0x1110)
            | (0x0008, 0x1115)
            | (0x0008, 0x1140)
            | (0x0020, 0x9111)
            | (0x0020, 0x9113)
            | (0x0020, 0x9116)
            | (0x0028, 0x9110)
            | (0x5200, 0x9229)
            | (0x5200, 0x9230)
    )
}
