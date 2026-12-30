use serde_json::{Map, Value, json};

use crate::core::{Error, Result};
use crate::tiff::family::FORMAT_ID;
use crate::tiff::family::dataset::{Attachment, Level, TiffDataset};

#[derive(Clone, Debug)]
pub(crate) struct Trestle {
    pub(crate) background: Option<[u8; 3]>,
    pub(crate) overlaps: Vec<(u32, u32)>,
    pub(crate) keys: Map<String, Value>,
}

impl Trestle {
    pub(crate) fn overlap(&self, page: usize) -> (u32, u32) {
        self.overlaps.get(page).copied().unwrap_or((0, 0))
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut map = self.keys.clone();
        if let Some(background) = self.background {
            map.insert(
                "background_color".into(),
                json!([background[0], background[1], background[2]]),
            );
        }
        map.insert("overlaps".into(), json!(self.overlaps));
        Value::Object(map)
    }
}

pub(crate) fn parse(desc: &str) -> Option<Trestle> {
    let mut keys = Map::new();
    let mut background = None;
    let mut overlaps = Vec::new();
    for field in desc.split(';') {
        let Some((key, value)) = field.trim().split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() {
            continue;
        }
        keys.insert(key.to_string(), json!(value));
        if key == "Background Color" {
            let hex = value.strip_prefix('#').unwrap_or(value);
            if hex.len() == 6
                && let Ok(raw) = u32::from_str_radix(hex, 16)
            {
                background = Some([(raw >> 16) as u8, (raw >> 8) as u8, raw as u8]);
            }
        } else if key == "OverlapsXY" {
            let values = value
                .split_whitespace()
                .map(str::parse::<u32>)
                .collect::<std::result::Result<Vec<_>, _>>()
                .ok()?;
            overlaps = values
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| (pair[0], pair[1]))
                .collect();
        }
    }
    Some(Trestle {
        background,
        overlaps,
        keys,
    })
}

impl TiffDataset {
    pub(crate) fn apply_trestle(
        &self,
        page: usize,
        layout: &mut crate::tiff::family::decode::PageLayout,
    ) {
        let Some(trestle) = &self.trestle else {
            return;
        };
        let (overlap_x, overlap_y) = trestle.overlap(page);
        if !layout.tiled || (overlap_x == 0 && overlap_y == 0) {
            return;
        }
        let across = layout.chunks_across();
        let down = layout.chunks_down();
        layout.stored_width = layout.width;
        layout.stored_height = layout.height;
        layout.step_width = layout.chunk_width.saturating_sub(overlap_x).max(1);
        layout.step_height = layout.chunk_height.saturating_sub(overlap_y).max(1);
        if layout.width >= layout.chunk_width && across > 0 {
            layout.width -= (across - 1) * overlap_x;
        }
        if layout.height >= layout.chunk_height && down > 0 {
            layout.height -= (down - 1) * overlap_y;
        }
    }

    pub(crate) fn build_trestle(&mut self) -> Result<()> {
        let ifds = self.main().ifds.clone();
        let base = self.layout(0, 0)?;
        if !base.tiled {
            return Err(Error::unsupported(
                FORMAT_ID,
                "Trestle TIFF page 0 is not tiled",
                "Trestle whole-slide images store tiled pages.",
            ));
        }
        let mut levels = Vec::new();
        for page in 1..ifds.len() {
            let layout = self.layout(0, page)?;
            if !layout.tiled {
                self.attachments.push(Attachment {
                    role: "associated".into(),
                    page,
                });
                continue;
            }
            levels.push(Level {
                width: layout.width,
                height: layout.height,
                page: Some(page),
                sub_ifd: None,
                pages: Vec::new(),
            });
        }
        let mut info = self.push_slide(None, &[0], &[], levels)?;
        let x = ifds[0].float(crate::tiff::family::tags::X_RESOLUTION);
        let y = ifds[0].float(crate::tiff::family::tags::Y_RESOLUTION);
        if let (Some(x), Some(y)) = (x, y)
            && x.is_finite()
            && y.is_finite()
            && x > 0.0
            && y > 0.0
        {
            info.physical_size =
                crate::core::model::PhysicalSize::micrometres(Some(x), Some(y), None);
        }
        info.instrument = crate::tiff::family::dataset::instrument_from_tags(&ifds[0]);
        if let Some(trestle) = &self.trestle {
            info.extra.insert("trestle".into(), trestle.to_json());
        }
        self.replace_last(info);
        Ok(())
    }
}
