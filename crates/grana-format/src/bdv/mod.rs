mod check;
mod error;
mod image;
pub mod xml;

use std::path::Path;

pub(crate) use check::check;
pub use error::Error;
pub use image::{Image, Scene};
pub use xml::{Affine, Channel, Registration, Setup, SpimData};

pub(crate) const FORMAT_ID: &str = "bdv";

pub fn is_bdv(path: &Path) -> bool {
    let xml = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xml"));
    if !xml {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    use std::io::Read;
    let mut head = vec![0u8; 8192];
    let Ok(read) = file.read(&mut head) else {
        return false;
    };
    head.truncate(read);
    let text = String::from_utf8_lossy(&head);
    text.match_indices("<SpimData").any(|(at, _)| {
        matches!(
            text[at + "<SpimData".len()..].chars().next(),
            Some(' ' | '\t' | '\r' | '\n' | '>' | '/')
        )
    })
}
