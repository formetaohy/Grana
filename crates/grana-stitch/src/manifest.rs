use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use grana_image::Source;
use grana_volume::Fingerprint;

use crate::Error;

pub const FILE: &str = "stitch.toml";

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
    complete: bool,
}

pub fn text(
    tiles: &[Source],
    rows: usize,
    columns: usize,
    channel: usize,
    series: usize,
    cancel: &AtomicBool,
) -> Result<String, Error> {
    let mut entries = Vec::with_capacity(tiles.len());
    for tile in tiles {
        let path = tile
            .path()
            .ok_or_else(|| Error::new("every tile of a stitched mosaic is read from a file"))?;
        let sampled = grana_file::sampled(path, cancel, &|_| false)
            .map_err(|error| Error::new(format!("failed to read {}: {error}", path.display())))?
            .ok_or_else(|| Error::new("the stitch was cancelled"))?;
        entries.push(Tile {
            name: tile.label(),
            bytes: sampled.bytes,
            content: sampled.content,
            complete: sampled.complete,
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
    .map_err(|error| Error::new(format!("failed to record the tile manifest: {error}")))
}

pub fn current(
    output: &Path,
    tiles: &[Source],
    rows: usize,
    columns: usize,
    channel: usize,
    series: usize,
    cancel: &AtomicBool,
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
            && tile.path().is_some_and(|path| {
                matches!(
                    grana_file::sampled(path, cancel, &|_| false),
                    Ok(Some(sampled))
                        if sampled.bytes == entry.bytes
                            && sampled.content == entry.content
                            && sampled.complete == entry.complete
                )
            })
    })
}
