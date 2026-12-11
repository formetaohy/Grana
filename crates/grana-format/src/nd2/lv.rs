use crate::nd2::binary::{f64_at, i32_at, i64_at, u32_at, u64_at};
use crate::nd2::codec;

const MAX_DEPTH: usize = 64;
const INFLATE_LIMIT: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    Level(Vec<(String, Value)>),
}

impl Value {
    pub(crate) fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Level(items) => items
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    pub(crate) fn as_u64(&self) -> Option<u64> {
        match self {
            Value::UInt(value) => Some(*value),
            Value::Int(value) => u64::try_from(*value).ok(),
            _ => None,
        }
    }

    pub(crate) fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(value) => Some(*value),
            Value::UInt(value) => i64::try_from(*value).ok(),
            _ => None,
        }
    }

    pub(crate) fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Float(value) => Some(*value),
            Value::Int(value) => Some(*value as f64),
            Value::UInt(value) => Some(*value as f64),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(value) => Some(*value),
            _ => None,
        }
    }
}

pub(crate) fn unwrap_root(value: &Value) -> &Value {
    let mut held = value;
    loop {
        match held {
            Value::Level(items) if items.len() == 1 => match &items[0].1 {
                inner @ Value::Level(_) => held = inner,
                _ => return held,
            },
            _ => return held,
        }
    }
}

pub(crate) fn list_items(value: &Value) -> Vec<&Value> {
    match value {
        Value::Level(items) => {
            let unnamed: Vec<&Value> = items
                .iter()
                .filter(|(name, _)| name.is_empty())
                .map(|(_, item)| item)
                .collect();
            if unnamed.is_empty() {
                items.iter().map(|(_, item)| item).collect()
            } else {
                unnamed
            }
        }
        _ => Vec::new(),
    }
}

pub(crate) fn bool_list(value: Option<&Value>) -> Vec<bool> {
    let one = |item: &Value| {
        item.as_bool()
            .unwrap_or_else(|| item.as_u64().unwrap_or(1) != 0)
    };
    match value {
        Some(Value::Bytes(bytes)) => bytes.iter().map(|byte| *byte != 0).collect(),
        Some(level @ Value::Level(_)) => list_items(level).into_iter().map(one).collect(),
        Some(other) => vec![one(other)],
        None => Vec::new(),
    }
}

pub(crate) fn decode(buffer: &[u8]) -> Result<Value, String> {
    Ok(Value::Level(decode_items(buffer, 0)?))
}

fn decode_items(buffer: &[u8], depth: usize) -> Result<Vec<(String, Value)>, String> {
    let mut items = Vec::new();
    let mut pos = 0usize;
    while pos < buffer.len() {
        match item(buffer, pos, depth)? {
            Item::Named(name, value, next) => {
                items.push((name, value));
                if next <= pos {
                    break;
                }
                pos = next;
            }
            Item::Compressed(inner) => {
                items.extend(decode_items(&inner, depth + 1)?);
                break;
            }
        }
    }
    Ok(items)
}

enum Item {
    Named(String, Value, usize),
    Compressed(Vec<u8>),
}

fn need(buffer: &[u8], pos: usize, count: usize) -> Result<(), String> {
    match pos.checked_add(count) {
        Some(end) if end <= buffer.len() => Ok(()),
        _ => Err(format!("the LV value is truncated at {pos}")),
    }
}

fn field<T>(value: Option<T>, pos: usize) -> Result<T, String> {
    value.ok_or_else(|| format!("the LV value is truncated at {pos}"))
}

fn text_at(buffer: &[u8], pos: usize, units: usize) -> Result<String, String> {
    let end = pos
        .checked_add(units.saturating_mul(2))
        .ok_or_else(|| format!("the LV name length overflows at {pos}"))?;
    if end > buffer.len() {
        return Err(format!("the LV name runs past the buffer at {pos}"));
    }
    let units = buffer[pos..end]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect::<Vec<u16>>();
    Ok(String::from_utf16_lossy(&units)
        .trim_end_matches('\0')
        .to_string())
}

fn byte_array(bytes: &[u8], depth: usize) -> Value {
    let plausible =
        bytes.len() >= 4 && (bytes[0] == 76 || ((1..=11).contains(&bytes[0]) && bytes[1] >= 2));
    if plausible
        && depth < MAX_DEPTH
        && let Ok(items) = decode_items(bytes, depth + 1)
        && !items.is_empty()
    {
        return Value::Level(items);
    }
    Value::Bytes(bytes.to_vec())
}

fn item(buffer: &[u8], pos: usize, depth: usize) -> Result<Item, String> {
    need(buffer, pos, 2)?;
    let kind = buffer[pos];
    let name_units = buffer[pos + 1] as usize;
    if kind == 76 {
        if depth >= MAX_DEPTH {
            return Err(format!("the LV nesting is too deep at {pos}"));
        }
        let packed = buffer.get(pos + 10..).unwrap_or_default();
        let raw = codec::inflate_bounded(packed, INFLATE_LIMIT)
            .map_err(|detail| format!("the compressed LV block at {pos}: {detail}"))?;
        return Ok(Item::Compressed(raw));
    }
    let name = text_at(buffer, pos + 2, name_units)?;
    let mut at = pos + 2 + 2 * name_units;
    let value = match kind {
        1 => {
            need(buffer, at, 1)?;
            let held = Value::Bool(buffer[at] != 0);
            at += 1;
            held
        }
        2 => {
            let held = Value::Int(i64::from(field(i32_at(buffer, at), at)?));
            at += 4;
            held
        }
        3 => {
            let held = Value::UInt(u64::from(field(u32_at(buffer, at), at)?));
            at += 4;
            held
        }
        4 => {
            let held = Value::Int(field(i64_at(buffer, at), at)?);
            at += 8;
            held
        }
        5 | 7 => {
            let held = Value::UInt(field(u64_at(buffer, at), at)?);
            at += 8;
            held
        }
        6 => {
            let held = Value::Float(field(f64_at(buffer, at), at)?);
            at += 8;
            held
        }
        8 => {
            let mut scan = at;
            while scan + 1 < buffer.len() && !(buffer[scan] == 0 && buffer[scan + 1] == 0) {
                scan += 2;
            }
            if scan + 1 >= buffer.len() {
                return Err(format!("the LV text at {pos} runs past the buffer"));
            }
            let units = (scan - at) / 2;
            let held = Value::Text(text_at(buffer, at, units)?);
            at = scan + 2;
            held
        }
        9 => {
            let length = usize::try_from(field(u64_at(buffer, at), at)?)
                .map_err(|_| format!("the LV byte array length overflows at {pos}"))?;
            at += 8;
            need(buffer, at, length)?;
            let held = byte_array(&buffer[at..at + length], depth);
            at += length;
            held
        }
        11 => {
            need(buffer, at, 12)?;
            if depth >= MAX_DEPTH {
                return Err(format!("the LV nesting is too deep at {pos}"));
            }
            let children = field(u32_at(buffer, at), at)? as usize;
            at += 12;
            let mut level = Vec::new();
            let mut compressed = false;
            for _ in 0..children {
                if at >= buffer.len() {
                    return Err(format!("the LV level at {pos} is truncated"));
                }
                match item(buffer, at, depth + 1)? {
                    Item::Named(child_name, child_value, next) => {
                        level.push((child_name, child_value));
                        at = next;
                    }
                    Item::Compressed(inner) => {
                        level.extend(decode_items(&inner, depth + 1)?);
                        compressed = true;
                        at = buffer.len();
                        break;
                    }
                }
            }
            if compressed {
                return Ok(Item::Named(name, Value::Level(level), at));
            }
            let offsets = children
                .checked_mul(8)
                .ok_or_else(|| format!("the LV offset table overflows at {pos}"))?;
            if at < buffer.len() {
                need(buffer, at, offsets)?;
            }
            at = at.saturating_add(offsets).min(buffer.len());
            Value::Level(level)
        }
        other => {
            return Err(format!(
                "unknown LV item type {other} at {pos} (name {name:?})"
            ));
        }
    };
    Ok(Item::Named(name, value, at.min(buffer.len())))
}
