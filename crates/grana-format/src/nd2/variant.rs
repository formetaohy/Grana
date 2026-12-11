use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::nd2::lv::Value;

const MAX_DEPTH: usize = 128;

pub(crate) fn root_name(payload: &[u8]) -> Option<String> {
    let text = text(payload);
    let mut reader = Reader::from_str(text.trim());
    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) | Ok(Event::Empty(start)) => {
                return Some(
                    String::from_utf8_lossy(start.name().local_name().as_ref()).into_owned(),
                );
            }
            Ok(Event::Eof) => return None,
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

pub(crate) fn is_xml(payload: &[u8]) -> bool {
    match payload {
        [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..] | [b'<', 0, ..] => true,
        _ => payload
            .iter()
            .find(|byte| !byte.is_ascii_whitespace())
            .is_some_and(|byte| *byte == b'<'),
    }
}

pub(crate) fn decode(payload: &[u8]) -> Result<Value, String> {
    let text = text(payload);
    let text = text.trim_end_matches('\0');
    let mut reader = Reader::from_str(text);
    let mut stack: Vec<Frame> = Vec::new();
    let mut root: Option<Value> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                stack.push(Frame::of(&start)?);
                if stack.len() > MAX_DEPTH {
                    return Err("the variant XML nests too deeply".to_string());
                }
            }
            Ok(Event::Empty(start)) => {
                let frame = Frame::of(&start)?;
                attach(&mut stack, &mut root, frame.finish());
            }
            Ok(Event::End(_)) => {
                let frame = stack
                    .pop()
                    .ok_or_else(|| "the variant XML closes an element never opened".to_string())?;
                attach(&mut stack, &mut root, frame.finish());
            }
            Ok(Event::Text(text)) => {
                if let Some(frame) = stack.last_mut() {
                    frame
                        .text
                        .push_str(&text.decode().map_err(|error| error.to_string())?);
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    if !stack.is_empty() {
        return Err("the variant XML ends inside an open element".to_string());
    }
    root.ok_or_else(|| "the variant XML holds no root element".to_string())
}

fn attach(stack: &mut [Frame], root: &mut Option<Value>, (name, value): (String, Value)) {
    match stack.last_mut() {
        Some(parent) => parent.items.push((name, value)),
        None => {
            *root = Some(match value {
                level @ Value::Level(_) => level,
                scalar => Value::Level(vec![(name, scalar)]),
            })
        }
    }
}

struct Frame {
    name: String,
    items: Vec<(String, Value)>,
    scalar: Option<Value>,
    text: String,
}

impl Frame {
    fn of(start: &BytesStart<'_>) -> Result<Self, String> {
        let name = start.name().local_name().as_ref().to_vec();
        let name = String::from_utf8_lossy(&name).into_owned();
        let mut items = Vec::new();
        let mut scalar = None;
        let mut runtype = String::new();
        let mut raw_value: Option<String> = None;
        for attribute in start.attributes() {
            let attribute = attribute.map_err(|error| error.to_string())?;
            let key = attribute.key.local_name().as_ref().to_vec();
            let value = attribute
                .normalized_value(Default::default())
                .map_err(|error| error.to_string())?
                .into_owned();
            match key.as_slice() {
                b"runtype" => runtype = value,
                b"value" => raw_value = Some(value),
                b"version" => {}
                _ => items.push((
                    String::from_utf8_lossy(&key).into_owned(),
                    Value::Text(value),
                )),
            }
        }
        if let Some(raw) = raw_value {
            scalar = Some(scalar_value(&runtype, &raw)?);
        }
        Ok(Self {
            name,
            items,
            scalar,
            text: String::new(),
        })
    }

    fn finish(mut self) -> (String, Value) {
        let value = match self.scalar.take() {
            Some(scalar) => scalar,
            None if self.items.is_empty() && !self.text.trim().is_empty() => {
                Value::Text(self.text.trim().to_string())
            }
            None => Value::Level(std::mem::take(&mut self.items)),
        };
        (self.name, value)
    }
}

fn scalar_value(runtype: &str, raw: &str) -> Result<Value, String> {
    Ok(match runtype {
        "lx_uint32" | "lx_uint64" => Value::UInt(raw.parse::<u64>().map_err(|error| {
            format!("the ND2 variant value `{raw}` is not an unsigned integer: {error}")
        })?),
        "lx_int32" | "lx_int64" => Value::Int(raw.parse::<i64>().map_err(|error| {
            format!("the ND2 variant value `{raw}` is not an integer: {error}")
        })?),
        "double" | "float" => Value::Float(parse_float(raw)?),
        "bool" => Value::Bool(match raw {
            "true" | "1" => true,
            "false" | "0" => false,
            other => {
                return Err(format!("the ND2 variant value `{other}` is not a boolean"));
            }
        }),
        "CLxByteArray" => Value::Bytes(base64(raw)?),
        _ => Value::Text(raw.to_string()),
    })
}

fn parse_float(raw: &str) -> Result<f64, String> {
    if let Ok(value) = raw.parse::<f64>() {
        return Ok(value);
    }
    let upper = raw.trim().to_ascii_uppercase();
    let negative = upper.starts_with('-');
    let body = upper.trim_start_matches(['-', '+']);
    let special = body
        .strip_prefix("1.#")
        .or_else(|| body.strip_prefix(".#"))
        .or_else(|| body.strip_prefix('#'));
    if let Some(token) = special {
        let token = token.trim_end_matches('0');
        return match token {
            "INF" => Ok(if negative {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            }),
            "IND" | "QNAN" | "SNAN" | "NAN" => Ok(if negative { -f64::NAN } else { f64::NAN }),
            _ => Err(format!(
                "the ND2 variant value `{raw}` is not a number: invalid float literal"
            )),
        };
    }
    Err(format!(
        "the ND2 variant value `{raw}` is not a number: invalid float literal"
    ))
}

fn base64(raw: &str) -> Result<Vec<u8>, String> {
    fn sextet(byte: u8) -> Result<u8, String> {
        match byte {
            b'A'..=b'Z' => Ok(byte - b'A'),
            b'a'..=b'z' => Ok(byte - b'a' + 26),
            b'0'..=b'9' => Ok(byte - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 byte {byte:#x}")),
        }
    }
    let bytes: Vec<u8> = raw
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let mut index = 0usize;
    while index < bytes.len() {
        let remaining = &bytes[index..];
        if remaining.len() < 4 {
            return Err("the base64 data ends inside a four-byte group".to_string());
        }
        let mut values = [0u8; 4];
        let mut padding = 0usize;
        for (slot, byte) in values.iter_mut().zip(remaining.iter()) {
            if *byte == b'=' {
                padding += 1;
                *slot = 0;
            } else {
                if padding > 0 {
                    return Err("base64 data continues past its padding".to_string());
                }
                *slot = sextet(*byte)?;
            }
        }
        if padding > 2 {
            return Err("base64 data carries excess padding".to_string());
        }
        out.push((values[0] << 2) | (values[1] >> 4));
        if padding < 2 {
            out.push((values[1] << 4) | (values[2] >> 2));
        }
        if padding < 1 {
            out.push((values[2] << 6) | values[3]);
        }
        index += 4;
        if padding > 0 {
            break;
        }
    }
    Ok(out)
}

fn text(payload: &[u8]) -> String {
    match payload {
        [0xFF, 0xFE, rest @ ..] => utf16(rest),
        [0xFE, 0xFF, rest @ ..] => utf16_be(rest),
        [b'<', 0, ..] => utf16(payload),
        _ => String::from_utf8_lossy(payload).into_owned(),
    }
}

fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
}

fn utf16_be(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_be_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
}
