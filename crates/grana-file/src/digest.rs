use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use grana_base::sync::Cancel;
use grana_core::Fingerprint;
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

pub fn sha256_cancellable(path: &Path, cancel: &Cancel) -> io::Result<Option<[u8; 32]>> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; BUFFER];
    loop {
        if cancel.cancelled() {
            return Ok(None);
        }
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(Some(hasher.finalize().into()))
}

pub fn digested(
    path: &Path,
    cancelled: &Cancel,
    skip: &dyn Fn(&str) -> bool,
) -> io::Result<Option<Digested>> {
    match std::fs::metadata(path) {
        Err(error) => Err(error),
        Ok(metadata) if metadata.is_dir() => directory_digested(path, cancelled, skip),
        Ok(metadata) => {
            let mut hasher = Sha256::new();
            if !digest_file(&mut hasher, path, metadata.len(), cancelled)? || cancelled.cancelled()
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

pub fn digested_scope(
    root: &Path,
    files: &[PathBuf],
    cancelled: &Cancel,
) -> io::Result<Option<Digested>> {
    let mut entries = files
        .iter()
        .map(|path| {
            let name = path
                .strip_prefix(root)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/");
            let size = std::fs::metadata(path)?.len();
            Ok((name, path.clone(), size))
        })
        .collect::<io::Result<Vec<_>>>()?;
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hasher = Sha256::new();
    hasher.update((entries.len() as u64).to_le_bytes());
    let mut bytes = 0;
    for (name, path, size) in &entries {
        if cancelled.cancelled() {
            return Ok(None);
        }
        hasher.update(size.to_le_bytes());
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name.as_bytes());
        if !digest_file(&mut hasher, path, *size, cancelled)? {
            return Ok(None);
        }
        bytes += size;
    }
    Ok(Some(Digested {
        content: Fingerprint::new(hasher.finalize().into()),
        bytes,
    }))
}

fn directory_digested(
    root: &Path,
    cancelled: &Cancel,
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
        if cancelled.cancelled() {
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
    if cancelled.cancelled() {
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
    cancelled: &Cancel,
    skip: &dyn Fn(&str) -> bool,
    ancestors: &mut HashSet<PathBuf>,
) -> io::Result<bool> {
    if cancelled.cancelled() {
        return Ok(false);
    }
    let canonical = std::fs::canonicalize(folder)?;
    if !ancestors.insert(canonical.clone()) {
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
            if !collect(root, &path, entries, cancelled, skip, ancestors)? {
                ancestors.remove(&canonical);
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
    ancestors.remove(&canonical);
    Ok(true)
}

fn digest_file(
    hasher: &mut Sha256,
    path: &Path,
    size: u64,
    cancelled: &Cancel,
) -> io::Result<bool> {
    let mut file = File::open(path)?;
    if file.metadata()?.len() != size {
        return Ok(false);
    }
    hasher.update(size.to_le_bytes());
    let mut buffer = vec![0u8; BUFFER];
    let mut read_total = 0u64;
    loop {
        if cancelled.cancelled() {
            return Ok(false);
        }
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        read_total += count as u64;
    }
    Ok(read_total == size)
}
