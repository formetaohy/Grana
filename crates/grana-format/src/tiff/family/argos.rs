use serde_json::{Map, Value, json};

use crate::core::{Error, Result};
use crate::tiff::family::FORMAT_ID;
use crate::tiff::family::dataset::{
    Attachment, Level, TiffDataset, instrument_from_tags, text_value,
};
use crate::tiff::family::tags;

#[derive(Clone, Debug)]
pub(crate) struct Argos {
    pub(crate) z_stack: usize,
    pub(crate) keys: Map<String, Value>,
}

pub(crate) fn parse(xml: &str) -> Option<Argos> {
    let start = xml.find('<')?;
    let doc = roxmltree::Document::parse(xml[start..].trim_end_matches('\0')).ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "Argos.Scan.Metadata" {
        return None;
    }
    let child = |name: &str| -> Option<String> {
        root.children()
            .find(|node| node.is_element() && node.tag_name().name() == name)
            .and_then(|node| node.text())
            .map(str::trim)
            .map(str::to_string)
    };
    let min_z = child("MinZ")?.parse::<i64>().ok()?;
    let max_z = child("MaxZ")?.parse::<i64>().ok()?;
    let z_stack = usize::try_from((max_z - min_z).max(0) / 2).ok()?;
    let mut keys = Map::new();
    for node in root.children().filter(roxmltree::Node::is_element) {
        if let Some(text) = node.text() {
            keys.insert(node.tag_name().name().to_string(), json!(text.trim()));
        }
    }
    Some(Argos { z_stack, keys })
}

impl TiffDataset {
    pub(crate) fn build_argos(&mut self) -> Result<()> {
        let ifds = self.main().ifds.clone();
        let order = self.main().header.byte_order;
        let mut stack = 0usize;
        let mut previous_width = u64::MAX;
        let mut selected = Vec::new();
        let mut attachments = Vec::new();
        let wanted = self.argos.as_ref().map_or(0, |argos| argos.z_stack);
        for (page, ifd) in ifds.iter().enumerate() {
            if ifd.field(tags::TILE_WIDTH).is_none() {
                attachments.push(page);
                continue;
            }
            let width = ifd.uint(tags::IMAGE_WIDTH).unwrap_or(0);
            if previous_width != u64::MAX && width >= previous_width {
                stack += 1;
            }
            previous_width = width;
            if stack == wanted {
                selected.push(page);
            }
        }
        let Some((&base, levels_pages)) = selected.split_first() else {
            return Err(Error::unsupported(
                FORMAT_ID,
                "Argos AVS file holds no pyramid stack",
                "Argos whole-slide images need at least one tiled pyramid stack.",
            ));
        };
        let layout = crate::tiff::family::decode::PageLayout::from_ifd(&ifds[base], order)?;
        if !layout.tiled {
            return Err(Error::unsupported(
                FORMAT_ID,
                "Argos AVS base page is not tiled",
                "Argos whole-slide images store tiled pyramid pages.",
            ));
        }
        let mut levels = Vec::new();
        for &page in levels_pages {
            let level = crate::tiff::family::decode::PageLayout::from_ifd(&ifds[page], order)?;
            if level.width >= layout.width || level.height >= layout.height {
                return Err(Error::corrupt(
                    FORMAT_ID,
                    "Argos AVS pyramid levels do not shrink monotonically",
                ));
            }
            levels.push(Level {
                width: level.width,
                height: level.height,
                page: Some(page),
                sub_ifd: None,
                pages: Vec::new(),
            });
        }
        for page in attachments {
            self.attachments.push(Attachment {
                role: "associated".into(),
                page,
            });
        }
        let name = text_value(&ifds[base], tags::IMAGE_DESCRIPTION)
            .filter(|name| name.len() <= 256 && !name.contains('\n'));
        let mut info = self.push_slide(name, &[base], &[], levels)?;
        info.instrument = instrument_from_tags(&ifds[base]);
        if let Some(argos) = &self.argos {
            let mut map = argos.keys.clone();
            map.insert("selected_z_stack".into(), json!(argos.z_stack));
            info.extra.insert("argos".into(), Value::Object(map));
        }
        self.replace_last(info);
        Ok(())
    }
}
