use std::path::Path;

use crate::error::Error;

pub const NAME: &str = "res_track.txt";

pub fn text(rows: &[(u32, u32, u32, u32)]) -> String {
    let mut rows = rows.to_vec();
    rows.sort_unstable_by_key(|row| row.0);
    let mut text = String::with_capacity(rows.len() * 16);
    for (label, begin, end, parent) in rows {
        text.push_str(&format!("{label} {begin} {end} {parent}\n"));
    }
    text
}

pub fn write(path: &Path, rows: &[(u32, u32, u32, u32)]) -> Result<(), Error> {
    grana_file::write(path, text(rows).as_bytes()).map_err(|error| Error::Write {
        detail: format!("`{}`: {error}", path.display()),
    })
}
