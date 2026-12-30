//! Shared decoded-payload cache and bounded container inflation for volume readers.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use crate::core::error::{Error, Result};

type Key = (PathBuf, u64, usize);

fn cache() -> &'static Mutex<HashMap<Key, Weak<Vec<u8>>>> {
    static CACHE: OnceLock<Mutex<HashMap<Key, Weak<Vec<u8>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Return the decoded bytes for `key`, reusing a live buffer when another dataset handle still
/// holds one and calling `build` otherwise.
pub(crate) fn decoded(key: Key, build: impl FnOnce() -> Result<Vec<u8>>) -> Result<Arc<Vec<u8>>> {
    if let Some(buffer) = cache()
        .lock()
        .ok()
        .and_then(|cache| cache.get(&key).and_then(Weak::upgrade))
    {
        return Ok(buffer);
    }
    let buffer = Arc::new(build()?);
    let mut resolved = Arc::clone(&buffer);
    if let Ok(mut cache) = cache().lock() {
        cache.retain(|_, weak| weak.strong_count() > 0);
        let entry = cache.entry(key).or_insert_with(|| Arc::downgrade(&buffer));
        match entry.upgrade() {
            Some(existing) => resolved = existing,
            None => *entry = Arc::downgrade(&buffer),
        }
    }
    Ok(resolved)
}

/// Inflate one zlib or gzip stream from `input` and require exactly `expected` bytes.
pub(crate) fn inflate(
    input: impl Read,
    path: &Path,
    format: &'static str,
    expected: usize,
) -> Result<Vec<u8>> {
    let mut reader = BufReader::with_capacity(1 << 16, input);
    let gzip = {
        let head = reader.fill_buf().map_err(|error| Error::io(path, error))?;
        head.len() >= 2 && head[0] == 0x1f && head[1] == 0x8b
    };
    let mut decoder: Box<dyn Read> = if gzip {
        Box::new(flate2::read::GzDecoder::new(reader))
    } else {
        Box::new(flate2::read::ZlibDecoder::new(reader))
    };
    let mut output = Vec::with_capacity(expected.min(64 << 20));
    let mut buffer = [0u8; 1 << 16];
    loop {
        let count = decoder.read(&mut buffer).map_err(|error| {
            Error::corrupt(
                format,
                format!(
                    "{}: the compressed payload does not decode: {error}",
                    path.display()
                ),
            )
        })?;
        if count == 0 {
            break;
        }
        if output.len() + count > expected {
            return Err(Error::corrupt(
                format,
                format!(
                    "{}: the compressed payload decodes past the {expected} bytes its geometry declares",
                    path.display()
                ),
            ));
        }
        output.extend_from_slice(&buffer[..count]);
    }
    if output.len() != expected {
        return Err(Error::corrupt(
            format,
            format!(
                "{}: the compressed payload decodes to {} bytes; the geometry declares {expected}",
                path.display(),
                output.len()
            ),
        ));
    }
    Ok(output)
}
