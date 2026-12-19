use std::path::Path;

use serde::{Deserialize, Serialize};

use grana_image::Source;
use grana_sync::Cancel;
use grana_volume::Fingerprint;

use crate::Error;

pub(crate) const FILE: &str = "stitch.toml";

const FORMAT: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    rows: usize,
    columns: usize,
    channel: usize,
    series: usize,
    tiles: Vec<Tile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tile {
    name: String,
    bytes: u64,
    content: Fingerprint,
}

fn digest(tile: &Source, cancel: &Cancel) -> Result<Option<(u64, Fingerprint)>, Error> {
    if let Some(path) = tile.path() {
        let held = grana_file::digested(path, cancel, &|_| false)
            .map_err(|error| Error::new(format!("failed to read {}: {error}", path.display())))?
            .ok_or_else(|| Error::new("the stitch was cancelled"))?;
        return Ok(Some((held.bytes, held.content)));
    }
    if cancel.cancelled() {
        return Err(Error::new("the stitch was cancelled"));
    }
    match tile {
        Source::Remote { url, .. } => {
            if !url.starts_with("s3://") {
                return Ok(None);
            }
            grana_image::remote_digest(url)
                .map(|digest| digest.map(|(content, bytes)| (bytes, content)))
                .map_err(|error| Error::new(format!("failed to fingerprint {url}: {error}")))
        }
        Source::File { .. } => unreachable!("a file tile names its path"),
    }
}

pub(crate) fn text(
    tiles: &[Source],
    rows: usize,
    columns: usize,
    channel: usize,
    series: usize,
    cancel: &Cancel,
) -> Result<Option<String>, Error> {
    let mut entries = Vec::with_capacity(tiles.len());
    for tile in tiles {
        let Some((bytes, content)) = digest(tile, cancel)? else {
            return Ok(None);
        };
        entries.push(Tile {
            name: tile.label(),
            bytes,
            content,
        });
    }
    toml::to_string(&Manifest {
        format: FORMAT,
        rows,
        columns,
        channel,
        series,
        tiles: entries,
    })
    .map(Some)
    .map_err(|error| Error::new(format!("failed to record the tile manifest: {error}")))
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

pub fn fingerprint(
    tiles: &[Source],
    rows: usize,
    columns: usize,
    channel: usize,
    series: usize,
    cancel: &Cancel,
) -> Result<String, Error> {
    let mut text = format!(
        "grana-stitch-v1\n{rows}\n{columns}\n{channel}\n{series}\n{}",
        env!("CARGO_PKG_VERSION")
    );
    for tile in tiles {
        match digest(tile, cancel)? {
            Some((bytes, content)) => {
                text.push_str(&format!("\n{}|{}|{}", tile.label(), bytes, content.hex()))
            }
            None => text.push_str(&format!("\n{}|remote", tile.label())),
        }
    }
    Ok(hex(&grana_file::sha256_bytes(text.as_bytes())))
}

pub fn current(
    output: &Path,
    tiles: &[Source],
    rows: usize,
    columns: usize,
    channel: usize,
    series: usize,
    cancel: &Cancel,
) -> bool {
    let Ok(text) = std::fs::read_to_string(output.join(FILE)) else {
        return false;
    };
    let Ok(manifest) = toml::from_str::<Manifest>(&text) else {
        return false;
    };
    if manifest.format != FORMAT
        || manifest.rows != rows
        || manifest.columns != columns
        || manifest.channel != channel
        || manifest.series != series
        || manifest.tiles.len() != tiles.len()
    {
        return false;
    }
    manifest.tiles.iter().zip(tiles).all(|(entry, tile)| {
        entry.name == tile.label()
            && matches!(
                digest(tile, cancel),
                Ok(Some((bytes, content))) if bytes == entry.bytes && content == entry.content
            )
    })
}
