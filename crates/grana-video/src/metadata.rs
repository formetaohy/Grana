use serde::{Deserialize, Serialize};

const SOFTWARE: &str = concat!("grana ", env!("CARGO_PKG_VERSION"));
const XMP_PADDING: usize = 2048;
const ORIENTATION_KEY: &str = "com.apple.quicktime.comment";
const TITLE_KEY: &str = "com.apple.quicktime.title";
const FRAMES_KEY: &str = "org.grana.orientation.frames";
const XMP_UUID: [u8; 16] = [
    0xbe, 0x7a, 0xcf, 0xcb, 0x97, 0xa9, 0x42, 0xe8, 0x9c, 0x71, 0x99, 0x94, 0x91, 0xe3, 0xaf, 0xac,
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MovieMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    orientation: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    frames: Vec<String>,
}

impl MovieMetadata {
    pub fn new(title: Option<String>, orientation: Option<String>) -> Self {
        Self {
            title,
            orientation,
            frames: Vec::new(),
        }
    }

    pub fn per_frame(title: Option<String>, orientations: Vec<String>) -> Self {
        let Some(first) = orientations.first() else {
            return Self::new(title, None);
        };
        if orientations.iter().all(|orientation| orientation == first) {
            return Self::new(title, Some(first.clone()));
        }
        Self {
            title,
            orientation: None,
            frames: orientations,
        }
    }

    pub fn software() -> &'static str {
        SOFTWARE
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn orientation(&self) -> Option<&str> {
        self.orientation.as_deref()
    }

    pub fn frame_orientations(&self) -> &[String] {
        &self.frames
    }

    pub fn orientation_for(&self, frame: usize) -> Option<&str> {
        match self.frames.is_empty() {
            true => self.orientation.as_deref(),
            false => self.frames.get(frame).map(String::as_str),
        }
    }

    fn frame_mapping(&self) -> Option<String> {
        (!self.frames.is_empty()).then(|| {
            self.frames
                .iter()
                .enumerate()
                .map(|(index, orientation)| format!("{index}={orientation}"))
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    pub fn items(&self) -> Vec<(&'static str, String)> {
        let mut items = Vec::new();
        if let Some(title) = self.title.as_deref().filter(|title| !title.is_empty()) {
            items.push((TITLE_KEY, title.to_string()));
        }
        if let Some(orientation) = self
            .orientation
            .as_deref()
            .filter(|orientation| !orientation.is_empty())
        {
            items.push((ORIENTATION_KEY, orientation.to_string()));
        }
        if let Some(mapping) = self.frame_mapping() {
            items.push((
                ORIENTATION_KEY,
                format!("per-frame orientation across {} frames", self.frames.len()),
            ));
            items.push((FRAMES_KEY, mapping));
        }
        items.push(("com.apple.quicktime.software", SOFTWARE.to_string()));
        items
    }

    pub fn xmp(&self) -> Vec<u8> {
        let mut text = String::new();
        text.push_str("<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n");
        text.push_str("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"grana\">\n");
        text.push_str(" <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n");
        text.push_str("  <rdf:Description rdf:about=\"\"\n");
        text.push_str("    xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n");
        text.push_str("    xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n");
        text.push_str("    xmlns:grana=\"https://github.com/formetaohy/Grana/ns/1.0/\">\n");
        if let Some(title) = self.title.as_deref().filter(|title| !title.is_empty()) {
            text.push_str("   <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">");
            text.push_str(&escape(title));
            text.push_str("</rdf:li></rdf:Alt></dc:title>\n");
        }
        if let Some(orientation) = self
            .orientation
            .as_deref()
            .filter(|orientation| !orientation.is_empty())
        {
            text.push_str("   <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">");
            text.push_str(&escape(orientation));
            text.push_str("</rdf:li></rdf:Alt></dc:description>\n");
            text.push_str("   <grana:orientation>");
            text.push_str(&escape(orientation));
            text.push_str("</grana:orientation>\n");
        }
        if !self.frames.is_empty() {
            text.push_str("   <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">");
            text.push_str(&format!(
                "per-frame orientation across {} frames",
                self.frames.len()
            ));
            text.push_str("</rdf:li></rdf:Alt></dc:description>\n");
            text.push_str("   <grana:orientationFrames><rdf:Seq>\n");
            for orientation in &self.frames {
                text.push_str("    <rdf:li>");
                text.push_str(&escape(orientation));
                text.push_str("</rdf:li>\n");
            }
            text.push_str("   </rdf:Seq></grana:orientationFrames>\n");
        }
        text.push_str("   <xmp:CreatorTool>");
        text.push_str(SOFTWARE);
        text.push_str("</xmp:CreatorTool>\n");
        text.push_str("  </rdf:Description>\n");
        text.push_str(" </rdf:RDF>\n");
        text.push_str("</x:xmpmeta>\n");
        text.push_str(&" ".repeat(XMP_PADDING));
        text.push_str("<?xpacket end=\"w\"?>");
        text.into_bytes()
    }
}

fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

fn unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

type Parsed<'a> = Vec<([u8; 4], &'a [u8])>;

fn boxes(bytes: &[u8]) -> Result<Parsed<'_>, String> {
    let mut found = Vec::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        if offset + 8 > bytes.len() {
            return Err(format!(
                "the movie box header at offset {offset} is truncated"
            ));
        }
        let size =
            u32::from_be_bytes(bytes[offset..offset + 4].try_into().expect("four bytes")) as u64;
        let kind: [u8; 4] = bytes[offset + 4..offset + 8]
            .try_into()
            .expect("four bytes");
        let (header, size) = if size == 1 {
            if offset + 16 > bytes.len() {
                return Err(format!(
                    "the large movie box at offset {offset} is truncated"
                ));
            }
            let large = u64::from_be_bytes(
                bytes[offset + 8..offset + 16]
                    .try_into()
                    .expect("eight bytes"),
            );
            (16u64, large)
        } else if size == 0 {
            (8u64, (bytes.len() - offset) as u64)
        } else {
            (8u64, size)
        };
        if size < header || offset + size as usize > bytes.len() {
            return Err(format!(
                "the movie box `{}` at offset {offset} declares {size} bytes beyond the {} available",
                String::from_utf8_lossy(&kind),
                bytes.len().saturating_sub(offset)
            ));
        }
        let start = offset + header as usize;
        let end = offset + size as usize;
        found.push((kind, &bytes[start..end]));
        offset = end;
    }
    Ok(found)
}

fn mapping_lines(text: &str) -> Result<Vec<String>, String> {
    let mut entries = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let (index, value) = line
            .split_once('=')
            .ok_or_else(|| format!("the frame orientation `{line}` has no index"))?;
        let index = index
            .parse::<usize>()
            .map_err(|_| format!("the frame orientation index `{index}` is not a number"))?;
        entries.push((index, value.to_string()));
    }
    entries.sort_by_key(|(index, _)| *index);
    if entries
        .iter()
        .enumerate()
        .any(|(position, (index, _))| position != *index)
    {
        return Err("the frame orientation indices are not contiguous".to_string());
    }
    Ok(entries.into_iter().map(|(_, value)| value).collect())
}

fn tag_text(xml: &str, open: &str, close: &str) -> Option<String> {
    let start = xml.find(open)? + open.len();
    let end = xml[start..].find(close)? + start;
    Some(unescape(&xml[start..end]))
}

fn xmp_metadata(xml: &str) -> Result<MovieMetadata, String> {
    if !xml.trim_start().starts_with("<?xpacket") {
        return Err(
            "the movie XMP metadata packet is malformed: it has no xpacket header".to_string(),
        );
    }
    if xml.contains("<grana:orientationFrames>") && !xml.contains("</grana:orientationFrames>") {
        return Err("the movie XMP frame orientation mapping is truncated".to_string());
    }
    let title = tag_text(
        xml,
        "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">",
        "</rdf:li>",
    );
    let frames = tag_text(xml, "<grana:orientationFrames><rdf:Seq>", "</rdf:Seq>").map(|seq| {
        let mut values = Vec::new();
        let mut rest = seq.as_str();
        while let Some(start) = rest.find("<rdf:li>") {
            let after = &rest[start + "<rdf:li>".len()..];
            let Some(end) = after.find("</rdf:li>") else {
                break;
            };
            values.push(unescape(&after[..end]));
            rest = &after[end + "</rdf:li>".len()..];
        }
        values
    });
    if xml.contains("<grana:orientationFrames>") && frames.as_ref().is_none_or(Vec::is_empty) {
        return Err("the movie XMP frame orientation mapping holds no frame".to_string());
    }
    let orientation = tag_text(xml, "<grana:orientation>", "</grana:orientation>");
    Ok(match frames.filter(|frames| !frames.is_empty()) {
        Some(frames) => MovieMetadata {
            title,
            orientation: None,
            frames,
        },
        None => MovieMetadata::new(title, orientation),
    })
}

fn quicktime_keys(payload: &[u8]) -> Result<Vec<String>, String> {
    if payload.len() < 8 {
        return Err("the QuickTime metadata keys box is truncated".to_string());
    }
    let count = u32::from_be_bytes(payload[4..8].try_into().expect("four bytes")) as usize;
    if count > (payload.len() - 8) / 8 {
        return Err("the QuickTime metadata keys box is truncated".to_string());
    }
    let mut names = Vec::with_capacity(count);
    let mut offset = 8usize;
    for _ in 0..count {
        if offset + 8 > payload.len() {
            return Err("the QuickTime metadata keys box is truncated".to_string());
        }
        let size = u32::from_be_bytes(payload[offset..offset + 4].try_into().expect("four bytes"))
            as usize;
        if size < 8 || offset + size > payload.len() {
            return Err("the QuickTime metadata keys box is damaged".to_string());
        }
        let key = std::str::from_utf8(&payload[offset + 8..offset + size])
            .map_err(|_| "a QuickTime metadata key is not UTF-8".to_string())?;
        names.push(key.to_string());
        offset += size;
    }
    Ok(names)
}

fn quicktime_metadata(top: &[([u8; 4], &[u8])]) -> Result<Option<MovieMetadata>, String> {
    let Some((_, moov)) = top.iter().find(|(kind, _)| *kind == *b"moov") else {
        return Ok(None);
    };
    let Some((_, udta)) = boxes(moov)?.into_iter().find(|(kind, _)| *kind == *b"udta") else {
        return Ok(None);
    };
    let children = boxes(udta)?;
    let mut xmp = None;
    for (kind, payload) in &children {
        if *kind == *b"XMP_" {
            let text = std::str::from_utf8(payload)
                .map_err(|_| "the movie XMP metadata packet is not UTF-8".to_string())?;
            xmp = Some(text.to_string());
        }
    }
    let Some((_, meta)) = children.iter().find(|(kind, _)| *kind == *b"meta") else {
        return xmp.as_deref().map(xmp_metadata).transpose();
    };
    if meta.len() < 4 {
        return Err("the QuickTime metadata meta box is truncated".to_string());
    }
    let meta_children = boxes(&meta[4..])?;
    let keys = meta_children
        .iter()
        .find(|(kind, _)| *kind == *b"keys")
        .map(|(_, payload)| quicktime_keys(payload))
        .transpose()?
        .unwrap_or_default();
    let mut values = std::collections::BTreeMap::<String, String>::new();
    if let Some((_, ilst)) = meta_children.iter().find(|(kind, _)| *kind == *b"ilst") {
        for (kind, payload) in boxes(ilst)? {
            let index = u32::from_be_bytes(kind) as usize;
            let Some(name) = keys.get(index.wrapping_sub(1)) else {
                continue;
            };
            let Some((_, data)) = boxes(payload)?
                .into_iter()
                .find(|(kind, _)| *kind == *b"data")
            else {
                continue;
            };
            if data.len() < 8 {
                return Err("the QuickTime metadata data box is truncated".to_string());
            }
            let value = std::str::from_utf8(&data[8..])
                .map_err(|_| format!("the QuickTime metadata value for `{name}` is not UTF-8"))?;
            values.insert(name.clone(), value.to_string());
        }
    }
    let title = values.get(TITLE_KEY).cloned();
    if let Some(mapping) = values.get(FRAMES_KEY) {
        return Ok(Some(MovieMetadata {
            title,
            orientation: None,
            frames: mapping_lines(mapping)?,
        }));
    }
    let orientation = values.get(ORIENTATION_KEY).cloned();
    if title.is_some() || orientation.is_some() {
        return Ok(Some(MovieMetadata::new(title, orientation)));
    }
    xmp.as_deref().map(xmp_metadata).transpose()
}

pub fn read(bytes: &[u8]) -> Result<MovieMetadata, String> {
    let top = boxes(bytes).map_err(|detail| format!("the movie metadata is damaged: {detail}"))?;
    if let Some((_, payload)) = top
        .iter()
        .find(|(kind, payload)| *kind == *b"uuid" && payload.starts_with(&XMP_UUID))
    {
        let text = std::str::from_utf8(&payload[XMP_UUID.len()..])
            .map_err(|_| "the movie XMP metadata packet is not UTF-8".to_string())?;
        return xmp_metadata(text);
    }
    quicktime_metadata(&top)?.ok_or_else(|| {
        "the movie carries no grana metadata; render it with grana to embed title and orientation metadata"
            .to_string()
    })
}
