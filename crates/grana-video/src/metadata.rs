use serde::{Deserialize, Serialize};

const SOFTWARE: &str = concat!("grana ", env!("CARGO_PKG_VERSION"));
const XMP_PADDING: usize = 2048;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MovieMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<String>,
}

impl MovieMetadata {
    pub fn new(title: Option<String>, orientation: Option<String>) -> Self {
        Self { title, orientation }
    }

    pub fn software() -> &'static str {
        SOFTWARE
    }

    pub fn items(&self) -> Vec<(&'static str, String)> {
        let mut items = Vec::new();
        if let Some(title) = self.title.as_deref().filter(|title| !title.is_empty()) {
            items.push(("com.apple.quicktime.title", title.to_string()));
        }
        if let Some(orientation) = self
            .orientation
            .as_deref()
            .filter(|orientation| !orientation.is_empty())
        {
            items.push(("com.apple.quicktime.comment", orientation.to_string()));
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
