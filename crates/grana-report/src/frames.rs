use std::fmt::Write as _;

use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

use crate::quality::{FrameValue, QualityFrame};

pub(crate) fn serialize<S>(frames: &[QualityFrame], serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    let mut text = String::new();
    for (index, frame) in frames.iter().enumerate() {
        if index > 0 {
            text.push('|');
        }
        let _ = write!(text, "{}", frame.time);
        for value in &frame.values {
            text.push(';');
            if let Some(value) = value {
                let _ = write!(text, "{},", value.count);
                encode_number(value.mean, &mut text);
                if let Some(deviation) = value.deviation {
                    text.push(',');
                    encode_number(deviation, &mut text);
                }
            }
        }
    }
    serializer.serialize_str(&text)
}

pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<Vec<QualityFrame>, D::Error>
where
    D: Deserializer<'de>,
{
    let text = String::deserialize(deserializer)?;
    if text.is_empty() {
        return Ok(Vec::new());
    }
    text.split('|')
        .map(|record| {
            let mut fields = record.split(';');
            let time = fields
                .next()
                .ok_or_else(|| D::Error::custom("a frame record names its time"))?
                .parse::<u32>()
                .map_err(D::Error::custom)?;
            let values = fields
                .map(|field| {
                    if field.is_empty() {
                        return Ok(None);
                    }
                    let mut parts = field.split(',');
                    let count = parts
                        .next()
                        .ok_or_else(|| D::Error::custom("a frame value names its count"))?
                        .parse::<u64>()
                        .map_err(D::Error::custom)?;
                    let mean = decode_number(
                        parts
                            .next()
                            .ok_or_else(|| D::Error::custom("a frame value names its mean"))?,
                    )
                    .map_err(D::Error::custom)?;
                    let deviation = parts
                        .next()
                        .map(decode_number)
                        .transpose()
                        .map_err(D::Error::custom)?;
                    if parts.next().is_some() {
                        return Err(D::Error::custom("a frame value carries extra fields"));
                    }
                    Ok(Some(FrameValue {
                        count,
                        mean,
                        deviation,
                    }))
                })
                .collect::<Result<Vec<_>, D::Error>>()?;
            Ok(QualityFrame { time, values })
        })
        .collect()
}

fn encode_number(value: f64, text: &mut String) {
    if value.is_nan() {
        text.push('N');
    } else if value == f64::INFINITY {
        text.push('P');
    } else if value == f64::NEG_INFINITY {
        text.push('M');
    } else {
        let short = value as f32;
        if f64::from(short) == value {
            text.push('f');
            let _ = write!(text, "{short}");
        } else {
            text.push('d');
            let _ = write!(text, "{value}");
        }
    }
}

fn decode_number(text: &str) -> Result<f64, String> {
    let mut characters = text.chars();
    let tag = characters.next().ok_or("a frame number carries a value")?;
    let body = characters.as_str();
    match tag {
        'f' => body
            .parse::<f32>()
            .map(f64::from)
            .map_err(|error| error.to_string()),
        'd' => body.parse::<f64>().map_err(|error| error.to_string()),
        'N' => Ok(f64::NAN),
        'P' => Ok(f64::INFINITY),
        'M' => Ok(f64::NEG_INFINITY),
        _ => Err(format!("a frame number carries the unknown tag {tag}")),
    }
}
