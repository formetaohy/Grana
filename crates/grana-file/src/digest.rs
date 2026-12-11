use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use grana_volume::Fingerprint;
use sha2::{Digest, Sha256};

const BUFFER: usize = 256 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Digested {
    pub content: Fingerprint,
    pub bytes: u64,
}

pub fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

pub fn sha256(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; BUFFER];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hasher.finalize().into())
}

pub fn digested(
    path: &Path,
    cancelled: &AtomicBool,
    skip: &dyn Fn(&str) -> bool,
) -> io::Result<Option<Digested>> {
    match std::fs::metadata(path) {
        Err(error) => Err(error),
        Ok(metadata) if metadata.is_dir() => directory_digested(path, cancelled, skip),
        Ok(metadata) => {
            let mut hasher = Sha256::new();
            if !digest_file(&mut hasher, path, metadata.len(), cancelled)?
                || cancelled.load(Ordering::Relaxed)
            {
                return Ok(None);
            }
            Ok(Some(Digested {
                content: Fingerprint::new(hasher.finalize().into()),
                bytes: metadata.len(),
            }))
        }
    }
}

fn directory_digested(
    root: &Path,
    cancelled: &AtomicBool,
    skip: &dyn Fn(&str) -> bool,
) -> io::Result<Option<Digested>> {
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    if !collect(root, root, &mut entries, cancelled, skip, &mut seen)? {
        return Ok(None);
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    let mut hasher = Sha256::new();
    hasher.update((entries.len() as u64).to_le_bytes());
    let mut bytes = 0;
    for entry in &entries {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        hasher.update(entry.size.to_le_bytes());
        hasher.update((entry.name.len() as u64).to_le_bytes());
        hasher.update(entry.name.as_bytes());
        if !digest_file(&mut hasher, &root.join(&entry.name), entry.size, cancelled)? {
            return Ok(None);
        }
        bytes += entry.size;
    }
    if cancelled.load(Ordering::Relaxed) {
        return Ok(None);
    }
    Ok(Some(Digested {
        content: Fingerprint::new(hasher.finalize().into()),
        bytes,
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
    seen: &mut HashSet<PathBuf>,
) -> io::Result<bool> {
    if cancelled.load(Ordering::Relaxed) {
        return Ok(false);
    }
    if !seen.insert(std::fs::canonicalize(folder)?) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the dataset directory contains a folder cycle",
        ));
    }
    let listing = std::fs::read_dir(folder)?;
    for entry in listing {
        let entry = entry?;
        let path = entry.path();
        let metadata = std::fs::metadata(&path)?;
        if metadata.is_dir() {
            if !collect(root, &path, entries, cancelled, skip, seen)? {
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
    Ok(true)
}
