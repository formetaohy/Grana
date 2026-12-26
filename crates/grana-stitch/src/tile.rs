use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_base::sync::Mutex;

use grana_file::Stamp;
use grana_image::{Image, Source};

use crate::Error;

const CACHE_LIMIT: usize = 8;

type Entry = (PathBuf, usize, Option<Stamp>, Arc<Folder>);

pub struct Folder {
    tiles: Vec<Source>,
    channels: Vec<String>,
    positions_um: Option<Vec<[f64; 2]>>,
    series: usize,
    rows: usize,
    columns: usize,
}

impl Folder {
    pub fn tiles(&self) -> &[Source] {
        &self.tiles
    }

    pub fn positions_um(&self) -> Option<&[[f64; 2]]> {
        self.positions_um.as_deref()
    }

    pub fn channels(&self) -> &[String] {
        &self.channels
    }

    pub fn channel(&self, name: &str) -> Result<usize, Error> {
        self.channels
            .iter()
            .position(|channel| channel == name)
            .ok_or_else(|| {
                Error::new(format!(
                    "the tiles name no channel {name}; they hold {}",
                    self.channels.join(", ")
                ))
            })
    }

    pub fn series(&self) -> usize {
        self.series
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn count(&self) -> usize {
        self.tiles.len()
    }
}

pub fn folder(path: &Path) -> Result<Arc<Folder>, Error> {
    folder_series(path, 0)
}

pub fn folder_series(path: &Path, series: usize) -> Result<Arc<Folder>, Error> {
    let stamp = Stamp::held(path);
    if let Some(found) = cached(path, series, stamp) {
        return Ok(found);
    }
    let scanned = Arc::new(unfold(path, series)?);
    store(path, series, stamp, Arc::clone(&scanned));
    Ok(scanned)
}

pub fn folder_remote(url: &str) -> Result<Arc<Folder>, Error> {
    folder_remote_series(url, 0)
}

pub fn folder_remote_series(url: &str, series: usize) -> Result<Arc<Folder>, Error> {
    Ok(Arc::new(unfold_remote(url, series)?))
}

pub(crate) fn unfold(path: &Path, series: usize) -> Result<Folder, Error> {
    if grana_image::is_image(path) {
        let count = grana_image::series_count(path)
            .map_err(|error| Error::new(format!("failed to open {}: {error}", path.display())))?;
        if count > 1 {
            let channels = channels_of(&Source::file(path.to_path_buf()), 0)?;
            let positions_um = grana_format::tiff::family::lsm::tile_positions(path)
                .filter(|positions| positions.len() == count)
                .map(|positions| {
                    positions
                        .into_iter()
                        .map(|center| [center[0] * 1.0e6, center[1] * 1.0e6])
                        .collect()
                });
            let (rows, columns) = default_grid(count);
            return Ok(Folder {
                tiles: (0..count)
                    .map(|index| Source::file_series(path.to_path_buf(), index))
                    .collect(),
                channels,
                positions_um,
                series: 1,
                rows,
                columns,
            });
        }
        let channels = channels_of(&Source::file(path.to_path_buf()), 0)?;
        let (rows, columns) = default_grid(1);
        return Ok(Folder {
            tiles: vec![Source::file(path.to_path_buf())],
            channels,
            positions_um: None,
            series: 1,
            rows,
            columns,
        });
    }
    let entries = std::fs::read_dir(path)
        .map_err(|error| Error::new(format!("failed to read {}: {error}", path.display())))?;
    let mut files = entries
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|error| Error::new(format!("failed to read {}: {error}", path.display())))
        })
        .collect::<Result<Vec<PathBuf>, Error>>()?
        .into_iter()
        .filter(|path| grana_image::is_image(path))
        .collect::<Vec<PathBuf>>();
    files.sort_by(|left, right| natural(left, right));
    let first = files
        .first()
        .ok_or_else(|| Error::new(format!("{} holds no image tile", path.display())))?;
    let available = series_of(&files)?;
    if series >= available {
        return Err(Error::new(format!(
            "the tiles hold {available} series and series {series} was chosen"
        )));
    }
    let channels = channels_of(&Source::file(first.clone()), series)?;
    let (rows, columns) = default_grid(files.len());
    Ok(Folder {
        tiles: files
            .into_iter()
            .map(|file| Source::file_series(file, series))
            .collect(),
        channels,
        positions_um: None,
        series: available,
        rows,
        columns,
    })
}

fn unfold_remote(url: &str, series: usize) -> Result<Folder, Error> {
    let mut tiles = remote_tiles(url)?;
    if tiles.len() == 1 {
        let Source::Remote { url: location, .. } = &tiles[0] else {
            return Err(Error::new(
                "a remote mosaic holds only remote tiles".to_string(),
            ));
        };
        let count = grana_image::remote_series_count(location)
            .map_err(|error| Error::new(format!("failed to open {location}: {error}")))?;
        if count > 1 {
            let channels = channels_of(&Source::remote(location.clone()), 0)?;
            let (rows, columns) = default_grid(count);
            return Ok(Folder {
                tiles: (0..count)
                    .map(|index| Source::remote_series(location.clone(), index))
                    .collect(),
                channels,
                positions_um: None,
                series: 1,
                rows,
                columns,
            });
        }
    }
    let available = remote_series_of(&tiles)?;
    if series >= available {
        return Err(Error::new(format!(
            "the tiles hold {available} series and series {series} was chosen"
        )));
    }
    let channels = channels_of(&tiles[0], series)?;
    tiles = tiles.iter().map(|tile| with_series(tile, series)).collect();
    let (rows, columns) = default_grid(tiles.len());
    Ok(Folder {
        tiles,
        channels,
        positions_um: None,
        series: available,
        rows,
        columns,
    })
}

fn channels_of(tile: &Source, series: usize) -> Result<Vec<String>, Error> {
    let source = with_series(tile, series);
    let image = Image::open(&source)
        .map_err(|error| Error::new(format!("failed to open {}: {error}", tile.label())))?;
    Ok(image
        .pyramid()
        .channels()
        .iter()
        .map(|channel| channel.name().to_string())
        .collect())
}

fn with_series(source: &Source, series: usize) -> Source {
    match source {
        Source::File {
            path, group: None, ..
        } => Source::file_series(path.clone(), series),
        Source::Remote {
            url, group: None, ..
        } => Source::remote_series(url.clone(), series),
        held => held.clone(),
    }
}

fn remote_series_of(tiles: &[Source]) -> Result<usize, Error> {
    let mut count = None;
    for tile in tiles {
        let Source::Remote { url, .. } = tile else {
            return Err(Error::new(
                "a remote mosaic holds only remote tiles".to_string(),
            ));
        };
        let scenes = grana_image::remote_series_count(url)
            .map_err(|error| Error::new(format!("failed to open {url}: {error}")))?;
        match count {
            None => count = Some(scenes),
            Some(known) if known == scenes => {}
            Some(known) => {
                return Err(Error::new(format!(
                    "{url} holds {scenes} series and the first tile holds {known}"
                )));
            }
        }
    }
    count.ok_or_else(|| Error::new("a mosaic holds at least one tile".to_string()))
}

fn remote_tiles(location: &str) -> Result<Vec<Source>, Error> {
    let location = location.trim_end_matches('/');
    let target =
        grana_net::Target::parse(location).map_err(|error| Error::new(error.to_string()))?;
    if let Some((_, key)) = target.s3_parts() {
        let listed = grana_net::Client::shared()
            .list_objects(location)
            .map_err(|error| Error::new(error.to_string()))?;
        let prefix = if key.is_empty() {
            String::new()
        } else {
            format!("{}/", key.trim_end_matches('/'))
        };
        let mut has_root = false;
        let mut roots: Vec<String> = Vec::new();
        for object in &listed {
            let Some(relative) = object.key.strip_prefix(&prefix) else {
                continue;
            };
            if relative == "zarr.json" || relative == ".zgroup" {
                has_root = true;
                continue;
            }
            for marker in ["/zarr.json", "/.zgroup"] {
                if let Some(group) = relative.strip_suffix(marker)
                    && !group.is_empty()
                {
                    roots.push(group.to_string());
                }
            }
        }
        if has_root {
            return Ok(vec![Source::remote(location.to_string())]);
        }
        roots.sort_by(|left, right| {
            left.matches('/')
                .count()
                .cmp(&right.matches('/').count())
                .then_with(|| left.cmp(right))
        });
        let mut held: Vec<String> = Vec::new();
        for root in roots {
            if held.iter().any(|known| {
                root == *known
                    || root
                        .strip_prefix(known.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            }) {
                continue;
            }
            held.push(root);
        }
        held.sort_by(|left, right| natural_text(left, right));
        return Ok(held
            .into_iter()
            .map(|root| Source::remote(format!("{location}/{root}")))
            .collect());
    }
    if Image::open(&Source::remote(location.to_string())).is_ok() {
        return Ok(vec![Source::remote(location.to_string())]);
    }
    let fetched = grana_net::Client::shared()
        .get(location, None)
        .map_err(|error| Error::new(error.to_string()))?
        .ok_or_else(|| {
            Error::new(format!(
                "{location} is neither a remote image nor a readable listing"
            ))
        })?;
    let text = String::from_utf8_lossy(&fetched.bytes);
    let mut links = Vec::new();
    for href in hrefs(&text) {
        if let Some(url) = resolve_link(location, href)
            && is_zarr_url(&url)
            && !links.contains(&url)
        {
            links.push(url);
        }
    }
    links.sort_by(|left, right| {
        let left = left.rsplit('/').next().unwrap_or(left);
        let right = right.rsplit('/').next().unwrap_or(right);
        natural_text(left, right)
    });
    if links.is_empty() {
        return Err(Error::new(format!("{location} lists no remote image tile")));
    }
    Ok(links.into_iter().map(Source::remote).collect())
}

fn hrefs(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0;
    while index + 5 <= bytes.len() {
        if bytes[index..index + 5].eq_ignore_ascii_case(b"href=") {
            let mut cursor = index + 5;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor < bytes.len() && (bytes[cursor] == b'"' || bytes[cursor] == b'\'') {
                let quote = bytes[cursor];
                let start = cursor + 1;
                let mut end = start;
                while end < bytes.len() && bytes[end] != quote {
                    end += 1;
                }
                if end < bytes.len()
                    && let Ok(value) = std::str::from_utf8(&bytes[start..end])
                {
                    found.push(value);
                    index = end + 1;
                    continue;
                }
            }
        }
        index += 1;
    }
    found
}

fn resolve_link(base: &str, link: &str) -> Option<String> {
    let link = link.trim();
    if link.is_empty() || link.starts_with('#') || link.contains("..") {
        return None;
    }
    let link = link.split(['?', '#']).next()?;
    if link.starts_with("http://") || link.starts_with("https://") {
        return Some(link.trim_end_matches('/').to_string());
    }
    let (scheme, rest) = base.split_once("://")?;
    let host_end = rest.find('/').unwrap_or(rest.len());
    let host = &rest[..host_end];
    if let Some(absolute) = link.strip_prefix('/') {
        return Some(format!(
            "{scheme}://{host}/{}",
            absolute.trim_end_matches('/')
        ));
    }
    if let Some(without) = link.strip_prefix("./") {
        let base_path = &rest[host_end..];
        let folder = base_path.trim_end_matches('/');
        return Some(format!(
            "{scheme}://{host}{folder}/{}",
            without.trim_end_matches('/')
        ));
    }
    let base_path = rest[host_end..].trim_end_matches('/');
    Some(format!(
        "{scheme}://{host}{base_path}/{}",
        link.trim_end_matches('/')
    ))
}

fn is_zarr_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.to_ascii_lowercase().ends_with(".zarr")
}

pub(crate) fn default_grid(count: usize) -> (usize, usize) {
    assert!(count > 0, "a tile grid holds at least one tile");
    let mut rows = (count as f64).sqrt().round().max(1.0) as usize;
    while !count.is_multiple_of(rows) && rows > 1 {
        rows -= 1;
    }
    (rows, count / rows)
}

fn series_of(files: &[PathBuf]) -> Result<usize, Error> {
    let mut count = None;
    for file in files {
        let scenes = grana_image::series_count(file)
            .map_err(|error| Error::new(format!("failed to open {}: {error}", file.display())))?;
        match count {
            None => count = Some(scenes),
            Some(known) if known == scenes => {}
            Some(known) => {
                return Err(Error::new(format!(
                    "{} holds {scenes} series and the first tile holds {known}",
                    file.display()
                )));
            }
        }
    }
    count.ok_or_else(|| Error::new("a mosaic holds at least one tile"))
}

fn cached(path: &Path, series: usize, stamp: Option<Stamp>) -> Option<Arc<Folder>> {
    let cache = cache().lock_or_reset(|cache| cache.clear());
    cache
        .iter()
        .find(|entry| entry.0 == path && entry.1 == series && entry.2 == stamp)
        .map(|entry| Arc::clone(&entry.3))
}

fn store(path: &Path, series: usize, stamp: Option<Stamp>, folder: Arc<Folder>) {
    let mut cache = cache().lock_or_reset(|cache| cache.clear());
    cache.retain(|entry| entry.0 != path || entry.1 != series);
    cache.push((path.to_path_buf(), series, stamp, folder));
    while cache.len() > CACHE_LIMIT {
        cache.remove(0);
    }
}

fn cache() -> &'static Mutex<Vec<Entry>> {
    static CACHE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
    &CACHE
}

fn natural(left: &Path, right: &Path) -> Ordering {
    let left = left
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let right = right
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    natural_text(&left, &right)
}

fn natural_text(left: &str, right: &str) -> Ordering {
    let mut left = left.chars().peekable();
    let mut right = right.chars().peekable();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) if a.is_ascii_digit() && b.is_ascii_digit() => {
                let (x, y) = (number(a, &mut left), number(b, &mut right));
                if x != y {
                    return x.cmp(&y);
                }
            }
            (Some(a), Some(b)) if a != b => return a.cmp(&b),
            _ => {}
        }
    }
}

fn number(first: char, rest: &mut std::iter::Peekable<std::str::Chars<'_>>) -> u64 {
    let mut value = digit(first);
    while let Some(next) = rest.peek().copied().filter(|digit| digit.is_ascii_digit()) {
        value = value * 10 + digit(next);
        rest.next();
    }
    value
}

fn digit(value: char) -> u64 {
    u64::from(value as u32 - '0' as u32)
}
