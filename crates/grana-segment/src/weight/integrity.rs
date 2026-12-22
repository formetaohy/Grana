use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use grana_base::sync::{Cancel, Mutex};

use crate::weight::Error;
use crate::weight::model::Asset;

struct Record {
    source: String,
    normalized: String,
}

struct Held {
    stamp: grana_file::Stamp,
    normalized: String,
}

fn verified() -> &'static Mutex<HashMap<PathBuf, Held>> {
    static VERIFIED: OnceLock<Mutex<HashMap<PathBuf, Held>>> = OnceLock::new();
    VERIFIED.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sidecar(path: &Path) -> PathBuf {
    path.with_extension("sha256")
}

pub(crate) fn checked(asset: &Asset, path: &Path, cancel: &Cancel) -> Result<bool, Error> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(Error::storage(format!("`{}`: {error}", path.display())));
        }
    };
    if let Some(record) = recorded(path)?
        && record.source == asset.checksum
    {
        let stamp = grana_file::Stamp::of(path, &metadata);
        if verified()
            .lock_or_reset(|held| held.clear())
            .get(path)
            .is_some_and(|held| held.stamp == stamp && held.normalized == record.normalized)
        {
            return Ok(true);
        }
        let digest = digest(path, cancel)?;
        if digest != record.normalized {
            return Ok(false);
        }
        remember(path, &digest, stamp);
        return Ok(true);
    }
    if metadata.len() != asset.length {
        return Ok(false);
    }
    let raw = digest(path, cancel)?;
    if raw != asset.checksum {
        return Ok(false);
    }
    let normalized = crate::weight::archive::normalize(path, cancel, &raw)?;
    record(path, &raw, &normalized)?;
    Ok(true)
}

pub(crate) fn record_digest(path: &Path, source: &str, normalized: &str) -> Result<(), Error> {
    record(path, source, normalized)
}

fn record(path: &Path, source: &str, normalized: &str) -> Result<(), Error> {
    let stamp = grana_file::Stamp::held(path);
    let sidecar = sidecar(path);
    let text = format!("{source}\n{normalized}\n");
    grana_file::write(&sidecar, text.as_bytes())
        .map_err(|error| Error::storage(format!("`{}`: {error}", sidecar.display())))?;
    if let Some(stamp) = stamp {
        remember(path, normalized, stamp);
    }
    Ok(())
}

fn remember(path: &Path, normalized: &str, stamp: grana_file::Stamp) {
    verified().lock_or_reset(|held| held.clear()).insert(
        path.to_path_buf(),
        Held {
            stamp,
            normalized: normalized.to_string(),
        },
    );
}

fn recorded(path: &Path) -> Result<Option<Record>, Error> {
    let text = match fs::read_to_string(sidecar(path)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Error::storage(format!(
                "`{}`: {error}",
                sidecar(path).display()
            )));
        }
    };
    let mut lines = text.lines().map(str::trim);
    let (Some(source), Some(normalized)) = (lines.next(), lines.next()) else {
        return Ok(None);
    };
    if lines.next().is_some() || source.is_empty() || normalized.is_empty() {
        return Ok(None);
    }
    Ok(Some(Record {
        source: source.to_string(),
        normalized: normalized.to_string(),
    }))
}

pub(crate) fn digest(path: &Path, cancel: &Cancel) -> Result<String, Error> {
    match grana_file::sha256_cancellable(path, cancel)
        .map_err(|error| Error::storage(format!("`{}`: {error}", path.display())))?
    {
        Some(digest) => Ok(hex(&digest)),
        None => Err(Error::Cancelled),
    }
}

pub(crate) fn hex(digest: &[u8; 32]) -> String {
    let mut text = String::with_capacity(64);
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}
