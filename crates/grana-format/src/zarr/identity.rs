use std::path::Path;

use crate::zarr::witness;

const FNV_BASE: u64 = witness::START;

pub(crate) fn dataset(directory: Option<&Path>, levels: &[(String, Vec<u8>)]) -> Option<u64> {
    let mut hash = FNV_BASE;
    if let Some(directory) = directory {
        let metadata = std::fs::metadata(directory).ok()?;
        hash = witness::mix(
            hash,
            &grana_file::identity(directory, &metadata).to_le_bytes(),
        );
    }
    hash = witness::mix(hash, &(levels.len() as u64).to_le_bytes());
    for (path, metadata) in levels {
        hash = witness::mix(hash, path.as_bytes());
        hash = witness::mix(hash, &[0xff]);
        hash = witness::mix(hash, metadata);
    }
    Some(hash)
}

fn walk(directory: &Path) -> std::io::Result<Vec<(String, u64, u128, u128)>> {
    let mut pending = vec![directory.to_path_buf()];
    let mut entries = Vec::new();
    while let Some(node) = pending.pop() {
        for entry in std::fs::read_dir(&node)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            if metadata.file_type().is_symlink() {
                continue;
            }
            let path = entry.path();
            if metadata.is_dir() {
                pending.push(path);
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            let key = path
                .strip_prefix(directory)
                .expect("a walked file lies inside its scan root")
                .to_string_lossy()
                .replace('\\', "/");
            entries.push((
                key,
                metadata.len(),
                grana_file::modified(&metadata),
                grana_file::created(&metadata),
            ));
        }
    }
    entries.sort();
    Ok(entries)
}

fn scan(root: &Path, level: &str) -> std::io::Result<(u64, u64)> {
    let mut hash = witness::mix(FNV_BASE, level.as_bytes());
    let mut entries = 0u64;
    for (key, length, modified, created) in walk(&root.join(level.trim_matches('/')))? {
        entries += 1;
        hash = witness::mix(hash, key.as_bytes());
        hash = witness::mix(hash, &[0xff]);
        hash = witness::mix(hash, &length.to_le_bytes());
        hash = witness::mix(hash, &modified.to_le_bytes());
        hash = witness::mix(hash, &created.to_le_bytes());
    }
    Ok((hash, entries))
}

pub(crate) fn manifest(root: &Path, levels: &[String]) -> std::io::Result<(u64, u64)> {
    let mut hash = FNV_BASE;
    let mut entries = 0u64;
    for level in levels {
        let (level_hash, level_entries) = scan(root, level)?;
        entries += level_entries;
        hash = witness::mix(hash, &level_hash.to_le_bytes());
    }
    Ok((hash, entries))
}

pub(crate) fn chunks(
    keys: impl Iterator<Item = String>,
    metadata: impl Fn(&str) -> std::io::Result<Option<(u64, u128, u128)>>,
) -> std::io::Result<u64> {
    let mut hash = FNV_BASE;
    for key in keys {
        hash = witness::mix(hash, key.as_bytes());
        match metadata(&key)? {
            Some((length, modified, created)) => {
                hash = witness::mix(hash, &[1]);
                hash = witness::mix(hash, &length.to_le_bytes());
                hash = witness::mix(hash, &modified.to_le_bytes());
                hash = witness::mix(hash, &created.to_le_bytes());
            }
            None => hash = witness::mix(hash, &[0]),
        }
    }
    Ok(hash)
}

pub(crate) fn fold(origin: &str, content: u64) -> u64 {
    let hash = witness::mix(FNV_BASE, origin.as_bytes());
    witness::mix(hash, &content.to_le_bytes())
}
