use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use grana_volume::Fingerprint;
use sha2::{Digest, Sha256};

const FULL: u64 = 8 << 20;

const SAMPLE: u64 = 1 << 20;

const BUFFER: usize = 256 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sampled {
    pub content: Fingerprint,
    pub bytes: u64,
    pub complete: bool,
}

pub fn sampled(
    path: &Path,
    cancelled: &AtomicBool,
    skip: &dyn Fn(&str) -> bool,
) -> io::Result<Option<Sampled>> {
    match std::fs::metadata(path) {
        Err(error) => Err(error),
        Ok(metadata) if metadata.is_dir() => directory_sampled(path, cancelled, skip),
        Ok(metadata) => {
            let mut hasher = Sha256::new();
            let complete = digest_file(&mut hasher, path, metadata.len(), cancelled)?;
            if cancelled.load(Ordering::Relaxed) {
                return Ok(None);
            }
            Ok(Some(Sampled {
                content: Fingerprint::new(hasher.finalize().into()),
                bytes: metadata.len(),
                complete,
            }))
        }
    }
}

fn directory_sampled(
    root: &Path,
    cancelled: &AtomicBool,
    skip: &dyn Fn(&str) -> bool,
) -> io::Result<Option<Sampled>> {
    let mut entries = Vec::new();
    if !collect(root, root, &mut entries, cancelled, skip)? {
        return Ok(None);
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    let mut hasher = Sha256::new();
    hasher.update((entries.len() as u64).to_le_bytes());
    let mut bytes = 0;
    let mut complete = true;
    for entry in &entries {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        hasher.update(entry.size.to_le_bytes());
        hasher.update((entry.name.len() as u64).to_le_bytes());
        hasher.update(entry.name.as_bytes());
        complete &= digest_file(&mut hasher, &root.join(&entry.name), entry.size, cancelled)?;
        bytes += entry.size;
    }
    if cancelled.load(Ordering::Relaxed) {
        return Ok(None);
    }
    Ok(Some(Sampled {
        content: Fingerprint::new(hasher.finalize().into()),
        bytes,
        complete,
    }))
}

struct Entry {
    name: String,
    size: u64,
}

fn collect(
    root: &Path,
    folder: &Path,
    entries: &mut Vec<Entry>,
    cancelled: &AtomicBool,
    skip: &dyn Fn(&str) -> bool,
) -> io::Result<bool> {
    if cancelled.load(Ordering::Relaxed) {
        return Ok(false);
    }
    let listing = std::fs::read_dir(folder)?;
    for entry in listing {
        let entry = entry?;
        let path = entry.path();
        let metadata = entry.metadata()?;
        if metadata.is_dir() {
            if !collect(root, &path, entries, cancelled, skip)? {
                return Ok(false);
            }
            continue;
        }
        let name = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if skip(&name) {
            continue;
        }
        entries.push(Entry {
            size: metadata.len(),
            name,
        });
    }
    Ok(true)
}

fn digest_file(
    hasher: &mut Sha256,
    path: &Path,
    size: u64,
    cancelled: &AtomicBool,
) -> io::Result<bool> {
    let mut file = File::open(path)?;
    hasher.update(size.to_le_bytes());
    if size <= FULL {
        let mut buffer = vec![0u8; BUFFER];
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(false);
            }
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        if cancelled.load(Ordering::Relaxed) {
            return Ok(false);
        }
        return Ok(true);
    }
    let mut buffer = vec![0u8; SAMPLE as usize];
    for offset in [0, size / 2 - SAMPLE / 2, size - SAMPLE] {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(offset))?;
        let mut filled = 0usize;
        while filled < buffer.len() {
            let count = file.read(&mut buffer[filled..])?;
            if count == 0 {
                break;
            }
            filled += count;
        }
        hasher.update(offset.to_le_bytes());
        hasher.update((filled as u64).to_le_bytes());
        hasher.update(&buffer[..filled]);
    }
    Ok(false)
}
