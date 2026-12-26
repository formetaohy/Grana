use std::path::Path;

use serde::{Deserialize, Serialize};

use grana_base::sync::Cancel;
use grana_core::Fingerprint;
use grana_image::Source;

use crate::Error;

pub(crate) const FILE: &str = "stitch.toml";

const FORMAT: u32 = 4;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    rows: usize,
    columns: usize,
    channel: usize,
    series: usize,
    scene: bool,
    tiles: Vec<Tile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tile {
    name: String,
    bytes: u64,
    content: Fingerprint,
}

fn tile_name(tile: &Source) -> String {
    format!("{}#{}", tile.label(), tile.series())
}

struct Digests<'a> {
    cancel: &'a Cancel,
    files: std::collections::HashMap<std::path::PathBuf, (u64, Fingerprint)>,
    remotes: std::collections::HashMap<String, Option<(u64, Fingerprint)>>,
}

impl<'a> Digests<'a> {
    fn new(cancel: &'a Cancel) -> Self {
        Self {
            cancel,
            files: std::collections::HashMap::new(),
            remotes: std::collections::HashMap::new(),
        }
    }

    fn of(&mut self, tile: &Source) -> Result<Option<(u64, Fingerprint)>, Error> {
        if let Some(path) = tile.path() {
            if let Some(held) = self.files.get(path) {
                return Ok(Some(*held));
            }
            let held = grana_file::digested(path, self.cancel, &|_| false)
                .map_err(|error| Error::new(format!("failed to read {}: {error}", path.display())))?
                .ok_or_else(|| Error::new("the stitch was cancelled"))?;
            let held = (held.bytes, held.content);
            self.files.insert(path.to_path_buf(), held);
            return Ok(Some(held));
        }
        if self.cancel.cancelled() {
            return Err(Error::new("the stitch was cancelled"));
        }
        match tile {
            Source::Remote { url, .. } => {
                if let Some(held) = self.remotes.get(url) {
                    return Ok(*held);
                }
                if !url.starts_with("s3://") {
                    self.remotes.insert(url.clone(), None);
                    return Ok(None);
                }
                let held = grana_image::remote_digest(url)
                    .map(|digest| digest.map(|(content, bytes)| (bytes, content)))
                    .map_err(|error| Error::new(format!("failed to fingerprint {url}: {error}")))?;
                self.remotes.insert(url.clone(), held);
                Ok(held)
            }
            Source::File { .. } => unreachable!("a file tile names its path"),
        }
    }
}

pub(crate) fn text(
    tiles: &[Source],
    options: crate::Options,
    cancel: &Cancel,
) -> Result<Option<String>, Error> {
    let mut entries = Vec::with_capacity(tiles.len());
    let mut digests = Digests::new(cancel);
    for tile in tiles {
        let Some((bytes, content)) = digests.of(tile)? else {
            return Ok(None);
        };
        entries.push(Tile {
            name: tile_name(tile),
            bytes,
            content,
        });
    }
    toml::to_string(&Manifest {
        format: FORMAT,
        rows: options.rows,
        columns: options.columns,
        channel: options.channel,
        series: options.series,
        scene: options.scene,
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
    options: crate::Options,
    cancel: &Cancel,
) -> Result<String, Error> {
    let mut text = format!(
        "grana-stitch-v4\n{}\n{}\n{}\n{}\n{}\n{}",
        options.rows,
        options.columns,
        options.channel,
        options.series,
        options.scene,
        env!("CARGO_PKG_VERSION")
    );
    let mut digests = Digests::new(cancel);
    for tile in tiles {
        match digests.of(tile)? {
            Some((bytes, content)) => text.push_str(&format!(
                "\n{}|{}|{}|{}",
                tile_name(tile),
                bytes,
                content.hex(),
                tile.series()
            )),
            None => text.push_str(&format!("\n{}|{}|remote", tile_name(tile), tile.series())),
        }
    }
    Ok(hex(&grana_file::sha256_bytes(text.as_bytes())))
}

pub fn current(output: &Path, tiles: &[Source], options: crate::Options, cancel: &Cancel) -> bool {
    let Ok(text) = std::fs::read_to_string(output.join(FILE)) else {
        return false;
    };
    let Ok(manifest) = toml::from_str::<Manifest>(&text) else {
        return false;
    };
    if manifest.format != FORMAT
        || manifest.rows != options.rows
        || manifest.columns != options.columns
        || manifest.channel != options.channel
        || manifest.series != options.series
        || manifest.scene != options.scene
        || manifest.tiles.len() != tiles.len()
    {
        return false;
    }
    let mut digests = Digests::new(cancel);
    manifest.tiles.iter().zip(tiles).all(|(entry, tile)| {
        entry.name == tile_name(tile)
            && matches!(
                digests.of(tile),
                Ok(Some((bytes, content))) if bytes == entry.bytes && content == entry.content
            )
    })
}
