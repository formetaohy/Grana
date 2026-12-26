use crate::ome::length_unit;

const HEADER: &str = "ImageJ=";

const VERSION: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MicroManager {
    pub(crate) slices: Option<u32>,
    pub(crate) channels: Option<u32>,
    pub(crate) z_step_um: Option<f32>,
}

const INFO_TAG: u32 = 0x696e_666f;
const LABL_TAG: u32 = 0x6c61_626c;

pub(crate) fn mm_from_binary<F>(
    counts: &[u64],
    header: &[u8],
    big_endian: bool,
    mut read_chunk: F,
) -> Option<MicroManager>
where
    F: FnMut(u64, usize) -> Option<Vec<u8>>,
{
    use crate::core::bytes::{Endian, be_u32, le_u32, utf16};
    let header_len = usize::try_from(*counts.first()?).ok()?;
    if !(12..=(16 << 20)).contains(&header_len)
        || header.len() < header_len
        || header.get(..4)? != b"IJIJ"
    {
        return None;
    }
    let endian = if big_endian {
        Endian::Big
    } else {
        Endian::Little
    };
    let u32_at = |at: usize| -> Option<u32> {
        let slice = header.get(at..at + 4)?;
        if big_endian {
            be_u32(slice, 0)
        } else {
            le_u32(slice, 0)
        }
    };
    let mut chunks = Vec::new();
    let mut entry_index = 1usize;
    let mut pos = header_len as u64;
    let mut i = 4usize;
    while i + 8 <= header_len {
        let ty = u32_at(i)?;
        let n = u32_at(i + 4)?;
        i += 8;
        for _ in 0..n {
            let len = usize::try_from(*counts.get(entry_index)?).ok()?;
            chunks.push((ty, pos, len));
            pos = pos.checked_add(len as u64)?;
            entry_index += 1;
        }
    }
    for wanted in [INFO_TAG, LABL_TAG] {
        for &(ty, pos, len) in &chunks {
            if ty != wanted || len == 0 || len > (64 << 20) {
                continue;
            }
            let Some(bytes) = read_chunk(pos, len) else {
                continue;
            };
            let text = utf16(&bytes, endian);
            if let Some(mm) = summary_of(&text) {
                return Some(mm);
            }
            if let Ok(ascii) = std::str::from_utf8(&bytes)
                && let Some(mm) = summary_of(ascii)
            {
                return Some(mm);
            }
        }
    }
    None
}

fn summary_of(text: &str) -> Option<MicroManager> {
    let start = text.find('{')?;
    let stream =
        serde_json::Deserializer::from_str(&text[start..]).into_iter::<serde_json::Value>();
    for value in stream {
        let Ok(value) = value else {
            break;
        };
        let Some(summary) = value.get("Summary") else {
            continue;
        };
        let slices = summary
            .get("Slices")
            .and_then(json_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        let channels = summary
            .get("Channels")
            .and_then(json_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        let z_step_um = summary
            .get("z-step_um")
            .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse::<f64>().ok()))
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v as f32);
        return Some(MicroManager {
            slices,
            channels,
            z_step_um,
        });
    }
    None
}

fn json_u64(value: &serde_json::Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse::<u64>().ok())
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ImageJ {
    mm: Option<MicroManager>,
    channels: u32,
    slices: u32,
    frames: u32,
    declared: bool,
    spacing: Option<f32>,
    unit: Option<f32>,
    interval: Option<f32>,
}

impl ImageJ {
    pub(crate) fn parse(text: &str) -> Result<Option<Self>, String> {
        let Some(rest) = text.trim_start().strip_prefix(HEADER) else {
            return Ok(None);
        };
        let mut held = Self {
            channels: 1,
            slices: 1,
            frames: 1,
            ..Self::default()
        };
        let mut spacing = None;
        let mut declared_unit = None;
        let mut interval = None;
        let mut rate = None;
        let mut time_unit = None;
        for line in rest.split('\n').skip(VERSION) {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "channels" => {
                    held.channels = count(value, "channels")?;
                    held.declared = true;
                }
                "slices" => {
                    held.slices = count(value, "slices")?;
                    held.declared = true;
                }
                "frames" => {
                    held.frames = count(value, "frames")?;
                    held.declared = true;
                }
                "spacing" => spacing = Some(positive(value, "spacing")?),
                "unit" => declared_unit = unit(value)?,
                "finterval" => interval = Some(positive(value, "finterval")?),
                "fps" => rate = Some(positive(value, "fps")?),
                "tunit" => {
                    let value = value.trim().to_ascii_lowercase();
                    let value = match value.as_str() {
                        "sec" => "s",
                        "msec" => "ms",
                        other => other,
                    };
                    let factor = crate::tiff::family::ome::time_to_s(Some(value)).unwrap_or(1.0);
                    time_unit = Some(factor as f32);
                }
                _ => {}
            }
        }
        held.spacing = spacing
            .zip(declared_unit)
            .map(|(spacing, unit)| spacing * unit)
            .filter(|micrometres| *micrometres > 0.0);
        held.unit = declared_unit;
        held.interval = interval
            .map(|interval| interval * time_unit.unwrap_or(1.0))
            .or(rate.map(|rate| 1.0 / rate));
        Ok(Some(held))
    }

    pub(crate) fn with_mm(mm: MicroManager) -> Self {
        let mut held = Self::default();
        held.set_mm(mm);
        held
    }

    pub(crate) fn set_mm(&mut self, mm: MicroManager) {
        if self.spacing.is_none() {
            self.spacing = mm.z_step_um;
        }
        self.mm = Some(mm);
    }

    pub(crate) fn mm(&self) -> Option<MicroManager> {
        self.mm
    }

    pub(crate) fn sizes(&self) -> Option<[u32; 3]> {
        self.declared
            .then_some([self.frames, self.channels, self.slices])
    }

    pub(crate) fn spacing(&self) -> Option<f32> {
        self.spacing
    }

    pub(crate) fn unit(&self) -> Option<f32> {
        self.unit
    }

    pub(crate) fn interval(&self) -> Option<f32> {
        self.interval
    }
}

fn count(value: &str, key: &str) -> Result<u32, String> {
    match value.parse::<u32>() {
        Ok(count) if count > 0 => Ok(count),
        _ => Err(format!(
            "the ImageJ metadata declares `{key}={value}` outside the planes a stack holds"
        )),
    }
}

fn positive(value: &str, key: &str) -> Result<f32, String> {
    match value.parse::<f32>() {
        Ok(number) if number.is_finite() && number > 0.0 => Ok(number),
        _ => Err(format!(
            "the ImageJ metadata declares `{key}={value}` outside the magnitudes it holds"
        )),
    }
}

fn unit(value: &str) -> Result<Option<f32>, String> {
    let value = value
        .trim()
        .to_lowercase()
        .replace("\\u00b5", "µ")
        .replace("\\u03bc", "μ");
    let unit = match value.as_str() {
        "" | "pixel" | "pixels" | "px" => return Ok(None),
        "micron" | "microns" | "micrometer" | "micrometers" | "micrometre" | "micrometres" => "µm",
        "in" => "inch",
        "mil" => return Ok(Some(25.4)),
        "point" | "points" | "pt" => return Ok(Some(352.777_78)),
        other => other,
    };
    length_unit(Some(unit)).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(big_endian: bool, kind: u32, prefix_label: bool) -> (Vec<u64>, Vec<u8>, Vec<u8>) {
        let json = "{\"Summary\":{\"Slices\":2,\"Channels\":3,\"z-step_um\":1.5}}";
        let text = json;
        let payload: Vec<u8> = if big_endian {
            text.encode_utf16().flat_map(|u| u.to_be_bytes()).collect()
        } else {
            text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
        };
        let label_payload: Vec<u8> = if prefix_label {
            let t = "plain-slice-label";
            if big_endian {
                t.encode_utf16().flat_map(|u| u.to_be_bytes()).collect()
            } else {
                t.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
            }
        } else {
            Vec::new()
        };
        let u32b = |v: u32| {
            if big_endian {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let header_len = 12 + if prefix_label { 8 } else { 0 };
        let mut header = b"IJIJ".to_vec();
        let mut counts = vec![header_len as u64];
        let mut data = header.clone();
        data[0..4].copy_from_slice(b"IJIJ");
        if prefix_label {
            header.extend_from_slice(&u32b(LABL_TAG));
            header.extend_from_slice(&u32b(1));
            counts.push(label_payload.len() as u64);
        }
        header.extend_from_slice(&u32b(kind));
        header.extend_from_slice(&u32b(1));
        counts.push(payload.len() as u64);
        data = header.clone();
        data.extend_from_slice(&label_payload);
        data.extend_from_slice(&payload);
        (counts, data, header)
    }

    #[test]
    fn mm_summary_reads_info_and_skips_non_json_labels_in_both_endians() {
        for big in [false, true] {
            let (counts, data, header) = fixture(big, INFO_TAG, true);
            let mm = mm_from_binary(&counts, &header, big, |pos, len| {
                let p = pos as usize;
                data.get(p..p + len).map(<[u8]>::to_vec)
            })
            .expect("a summary block is found");
            assert_eq!(
                (mm.slices, mm.channels, mm.z_step_um),
                (Some(2), Some(3), Some(1.5))
            );
        }
    }
}

#[cfg(test)]
mod interval_tests {
    use super::*;

    #[test]
    fn imagej_time_unit_converts_finterval_to_seconds() {
        let text =
            "ImageJ=1.11a\nimages=5\nframes=5\nhyperstack=true\nunit=um\nfinterval=14.5\ntunit=min";
        let info = ImageJ::parse(text).unwrap().unwrap();
        assert_eq!(info.interval(), Some(870.0));
    }
}
