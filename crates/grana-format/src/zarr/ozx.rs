use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use grana_base::sync::Mutex;
use grana_store::Pages;
use zarrs::storage::byte_range::{ByteRange, ByteRangeIterator};
use zarrs::storage::{
    Bytes, ListableStorageTraits, MaybeBytes, MaybeBytesIterator, ReadableStorageTraits,
    StorageError, StoreKey, StoreKeys, StoreKeysPrefixes, StorePrefix, StorePrefixes,
};
use zip::read::ZipArchive;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::zarr::Error;

const CACHE_BYTES: u64 = 256 << 20;
const COMMENT_VERSION: &str = "0.6";

static LIVE: AtomicUsize = AtomicUsize::new(0);

pub fn is_archive(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ozx"))
}

pub(crate) struct ZipStore {
    archive: Mutex<ZipArchive<File>>,
    entries: BTreeMap<String, Entry>,
    blocks: Pages<String, Vec<u8>, String>,
}

struct Entry {
    index: usize,
    size: u64,
    crc32: u32,
}

impl Drop for ZipStore {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

impl ZipStore {
    pub(crate) fn open(path: &Path) -> Result<Arc<Self>, Error> {
        let file = File::open(path).map_err(|error| Error::Open {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        let archive = ZipArchive::new(file).map_err(|error| Error::Metadata {
            path: path.display().to_string(),
            detail: format!("the single-file OME-Zarr archive is not a valid zip: {error}"),
        })?;
        validate_comment(path, archive.comment())?;
        let mut entries = BTreeMap::new();
        for index in 0..archive.len() {
            let entry = archive
                .by_index_data(index)
                .map_err(|error| Error::Metadata {
                    path: path.display().to_string(),
                    detail: error.to_string(),
                })?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().map_err(|error| Error::Metadata {
                path: path.display().to_string(),
                detail: error.to_string(),
            })?;
            if !safe_name(&name) {
                return Err(Error::Metadata {
                    path: path.display().to_string(),
                    detail: format!("the archive entry `{name}` is not a safe relative path"),
                });
            }
            if is_archive(Path::new(name.as_ref())) {
                return Err(Error::Metadata {
                    path: path.display().to_string(),
                    detail: format!("the archive embeds the nested archive `{name}`"),
                });
            }
            if entries
                .insert(
                    name.to_string(),
                    Entry {
                        index,
                        size: entry.size(),
                        crc32: entry.crc32(),
                    },
                )
                .is_some()
            {
                return Err(Error::Metadata {
                    path: path.display().to_string(),
                    detail: format!("the archive lists the entry `{name}` twice"),
                });
            }
        }
        if !entries.contains_key("zarr.json") {
            return Err(Error::Metadata {
                path: path.display().to_string(),
                detail: "the archive holds no root zarr.json".to_string(),
            });
        }
        let blocks = Pages::scoped(CACHE_BYTES, &LIVE, |bytes: &Vec<u8>| bytes.len() as u64);
        LIVE.fetch_add(1, Ordering::Relaxed);
        Ok(Arc::new(Self {
            archive: Mutex::new(archive),
            entries,
            blocks,
        }))
    }

    pub(crate) fn entry(&self, key: &str) -> Option<(u64, u32)> {
        self.entries.get(key).map(|entry| (entry.size, entry.crc32))
    }

    fn load(&self, key: &str) -> Result<Option<Arc<Vec<u8>>>, StorageError> {
        let Some(entry) = self.entries.get(key) else {
            return Ok(None);
        };
        if let Some(block) = self.blocks.fetch(&key.to_string()) {
            return Ok(Some(block));
        }
        let bytes = self.blocks.load(key.to_string(), || {
            let mut archive = self.archive.lock().map_err(|error| error.to_string())?;
            let mut file = archive
                .by_index(entry.index)
                .map_err(|error| error.to_string())?;
            let mut bytes = Vec::with_capacity(entry.size as usize);
            file.read_to_end(&mut bytes)
                .map_err(|error| error.to_string())?;
            Ok(bytes)
        })?;
        Ok(Some(bytes))
    }
}

fn validate_comment(path: &Path, comment: &[u8]) -> Result<(), Error> {
    if comment.is_empty() {
        return Ok(());
    }
    let text = std::str::from_utf8(comment).map_err(|error| Error::Metadata {
        path: path.display().to_string(),
        detail: format!("the archive comment is not valid utf-8: {error}"),
    })?;
    let document: serde_json::Value =
        serde_json::from_str(text).map_err(|error| Error::Metadata {
            path: path.display().to_string(),
            detail: format!("the archive comment is not valid json: {error}"),
        })?;
    let version = document
        .get("ome")
        .and_then(serde_json::Value::as_object)
        .and_then(|ome| ome.get("version"))
        .and_then(serde_json::Value::as_str)
        .filter(|version| !version.is_empty());
    if version.is_none() {
        return Err(Error::Metadata {
            path: path.display().to_string(),
            detail: "the archive comment names no ome version".to_string(),
        });
    }
    Ok(())
}

fn safe_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.contains('\\') || name.contains(':') {
        return false;
    }
    name.split('/')
        .all(|component| !component.is_empty() && component != "." && component != "..")
}

pub(crate) fn staging_path(target: &Path) -> Result<PathBuf, String> {
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("dataset");
    let staging = target.with_file_name(format!(
        ".{name}.{}-{}.ozx.part",
        std::process::id(),
        STAGING.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&staging).map_err(|error| {
        format!(
            "failed to stage the single-file OME-Zarr archive {}: {error}",
            target.display()
        )
    })?;
    Ok(staging)
}

static STAGING: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn pack(staging: &Path, target: &Path) -> Result<u64, String> {
    let version = root_version(staging);
    let mut files = Vec::new();
    collect(staging, staging, &mut files)?;
    files.sort_by(|left, right| {
        order(&left.0)
            .cmp(&order(&right.0))
            .then_with(|| left.0.cmp(&right.0))
    });
    let atomic = grana_file::Atomic::file(target).map_err(|error| {
        format!(
            "failed to reserve the single-file OME-Zarr archive {}: {error}",
            target.display()
        )
    })?;
    let file = File::create(atomic.staging()).map_err(|error| {
        format!(
            "failed to create the single-file OME-Zarr archive {}: {error}",
            target.display()
        )
    })?;
    let mut writer = ZipWriter::new(file);
    let comment = format!(
        "{{\"ome\":{{\"version\":\"{version}\",\"zipFile\":{{\"centralDirectory\":{{\"jsonFirst\":true}}}}}}}}"
    );
    writer
        .set_comment(comment)
        .map_err(|error| format!("failed to write the archive comment: {error}"))?;
    for (name, path) in &files {
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(true);
        writer
            .start_file(name.as_str(), options)
            .map_err(|error| format!("failed to add `{name}` to the archive: {error}"))?;
        let mut source = File::open(path).map_err(|error| {
            format!(
                "failed to read the staged file `{}`: {error}",
                path.display()
            )
        })?;
        std::io::copy(&mut source, &mut writer)
            .map_err(|error| format!("failed to write `{name}` to the archive: {error}"))?;
    }
    writer
        .finish()
        .map_err(|error| format!("failed to finish the archive: {error}"))?;
    atomic.commit().map_err(|error| {
        format!(
            "failed to publish the single-file OME-Zarr archive {}: {error}",
            target.display()
        )
    })?;
    std::fs::metadata(target)
        .map(|metadata| metadata.len())
        .map_err(|error| format!("failed to measure {}: {error}", target.display()))
}

fn root_version(staging: &Path) -> String {
    let text = std::fs::read_to_string(staging.join("zarr.json")).ok();
    text.and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|document| {
            document
                .get("attributes")
                .and_then(|attributes| attributes.get("ome"))
                .and_then(|ome| ome.get("version"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| COMMENT_VERSION.to_string())
}

fn order(name: &str) -> (usize, usize) {
    if name == "zarr.json" {
        return (0, 0);
    }
    if name.ends_with("/zarr.json") || name == "zarr.json" {
        return (1, name.matches('/').count());
    }
    (2, 0)
}

fn collect(
    root: &Path,
    directory: &Path,
    files: &mut Vec<(String, PathBuf)>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(directory).map_err(|error| {
        format!(
            "failed to read the staged folder {}: {error}",
            directory.display()
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            format!(
                "failed to read the staged folder {}: {error}",
                directory.display()
            )
        })?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|error| format!("failed to inspect {}: {error}", path.display()))?;
        if kind.is_dir() {
            collect(root, &path, files)?;
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let name = path
            .strip_prefix(root)
            .map_err(|_| {
                format!(
                    "the staged file {} lies outside the archive",
                    path.display()
                )
            })?
            .to_string_lossy()
            .replace('\\', "/");
        files.push((name, path));
    }
    Ok(())
}

impl ReadableStorageTraits for ZipStore {
    fn get(&self, key: &StoreKey) -> Result<MaybeBytes, StorageError> {
        let Some(bytes) = self.load(key.as_str())? else {
            return Ok(None);
        };
        Ok(Some(Bytes::copy_from_slice(&bytes)))
    }

    fn get_partial_many<'a>(
        &'a self,
        key: &StoreKey,
        byte_ranges: ByteRangeIterator<'a>,
    ) -> Result<MaybeBytesIterator<'a>, StorageError> {
        let Some(bytes) = self.load(key.as_str())? else {
            return Ok(None);
        };
        let ranges = byte_ranges.collect::<Vec<_>>();
        let size = bytes.len() as u64;
        let values = ranges
            .into_iter()
            .map(|range| {
                let (start, end) = bounds(range, size)?;
                Ok::<Bytes, StorageError>(Bytes::copy_from_slice(&bytes[start..end]))
            })
            .collect::<Vec<_>>();
        Ok(Some(Box::new(values.into_iter())))
    }

    fn size_key(&self, key: &StoreKey) -> Result<Option<u64>, StorageError> {
        Ok(self.entries.get(key.as_str()).map(|entry| entry.size))
    }

    fn supports_get_partial(&self) -> bool {
        true
    }
}

fn bounds(range: ByteRange, size: u64) -> Result<(usize, usize), StorageError> {
    let invalid = || {
        StorageError::Other(format!(
            "the byte range {range:?} lies outside the {size} stored bytes"
        ))
    };
    let (start, length) = match range {
        ByteRange::FromStart(offset, length) => (offset, length),
        ByteRange::Suffix(length) => {
            if length == 0 {
                return Err(invalid());
            }
            (size.saturating_sub(length), Some(length))
        }
    };
    if start > size {
        return Err(invalid());
    }
    let end = match length {
        Some(0) => return Err(invalid()),
        Some(length) => start.checked_add(length).ok_or_else(invalid)?,
        None => size,
    };
    if end > size {
        return Err(invalid());
    }
    Ok((start as usize, end as usize))
}

impl ListableStorageTraits for ZipStore {
    fn list(&self) -> Result<StoreKeys, StorageError> {
        self.entries
            .keys()
            .map(|key| StoreKey::new(key.clone()).map_err(StorageError::from))
            .collect()
    }

    fn list_prefix(&self, prefix: &StorePrefix) -> Result<StoreKeys, StorageError> {
        self.entries
            .keys()
            .filter(|key| StoreKey::new((*key).clone()).is_ok_and(|key| key.has_prefix(prefix)))
            .map(|key| StoreKey::new(key.clone()).map_err(StorageError::from))
            .collect()
    }

    fn list_dir(&self, prefix: &StorePrefix) -> Result<StoreKeysPrefixes, StorageError> {
        let mut keys = Vec::new();
        let mut prefixes = BTreeSet::new();
        for name in self.entries.keys() {
            let key = StoreKey::new(name.clone()).map_err(StorageError::from)?;
            if !key.has_prefix(prefix) {
                continue;
            }
            let stripped = key
                .as_str()
                .strip_prefix(prefix.as_str())
                .expect("the key carries the prefix")
                .strip_prefix('/')
                .unwrap_or_else(|| {
                    key.as_str()
                        .strip_prefix(prefix.as_str())
                        .expect("the key carries the prefix")
                });
            let components = stripped.split('/').collect::<Vec<_>>();
            if components.len() > 1 {
                prefixes.insert(StorePrefix::new(format!(
                    "{}{}/",
                    prefix.as_str(),
                    components[0]
                ))?);
            } else if key.parent().eq(prefix) {
                keys.push(key);
            }
        }
        let prefixes: StorePrefixes = prefixes.into_iter().collect();
        Ok(StoreKeysPrefixes::new(keys, prefixes))
    }

    fn size_prefix(&self, prefix: &StorePrefix) -> Result<u64, StorageError> {
        let mut total = 0u64;
        for key in self.list_prefix(prefix)? {
            if let Some(size) = self.size_key(&key)? {
                total = total.saturating_add(size);
            }
        }
        Ok(total)
    }
}
